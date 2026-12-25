//! GPT via the Responses API: first the session WebSocket; if it cannot handle a request and no response has arrived
//! yet, send the same full request over HTTPS (SSE). Port of `respond` from `LiveBrain` and `LiveAPI.read`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Value, json};

use super::http;
use super::key::Key;
use super::net::{self, Url};
use super::reply::{self, LAST_EVENTS, Reply, Usage};
use super::socket::{ResponsesSocket, SILENCE, SocketError, Timeouts};
use super::spend::Spend;
use super::ws::Ws;
use crate::core::clock::now_ms;
use crate::core::log::Log;
use crate::core::model::{Chain, Message, Model, ModelError, ModelOptions, ReplyBox, ReplySink, Request, TextRequest};
use crate::core::screen::synthetic_frame_of;

pub const API: &str = "https://api.openai.com/v1";
/// Warmup runs only if no request has been sent in this time window: after a recent one, the server is already warm
/// and the fixed block remains in the cache (lasts at least 30 minutes). OVC uses 20 s counting only warmups.
pub const WARM_UP_EVERY: f64 = 300_000.0;
/// The synthetic image for warmup: small, to keep it cheap (about 1 200 tokens less than a screen).
const WARM_UP_SIZE: (u32, u32) = (320, 200);

/// The model of an app without an OpenAI key: every task ends saying that the key is missing.
pub struct NoKey;

impl Model for NoKey {
    fn respond(&self, _: &Request, _: &Log, _: &AtomicBool, _: &ReplyBox, _: &mut dyn ReplySink) -> Result<(), ModelError> {
        Err(reply::error("missing_key"))
    }
}

pub struct OpenAi {
    key: Key,
    /// `https://api.openai.com/v1` or that of a fake server.
    base: Url,
    socket: Arc<ResponsesSocket>,
    timeouts: Timeouts,
    spend: Arc<Spend>,
    /// The server does not accept `service_tier` for this model: do not send it anymore.
    tier_refused: Arc<AtomicBool>,
    /// When the last request was sent, whether for warmup or a task.
    last_request: Mutex<Option<f64>>,
    /// Nobody asks it for anything else.
    retired: AtomicBool,
    /// Itself, so that the warmup requested by the brain can continue on another thread.
    me: Weak<OpenAi>,
}

impl OpenAi {
    pub fn new(key: Key, base: &str, model: &str, spend: Arc<Spend>, log: Log) -> Result<Arc<OpenAi>, String> {
        OpenAi::tuned(key, base, model, spend, log, Timeouts::default())
    }

    /// The same, with other time limits.
    pub fn tuned(key: Key, base: &str, model: &str, spend: Arc<Spend>, log: Log, timeouts: Timeouts) -> Result<Arc<OpenAi>, String> {
        let base = Url::parse(base)?;
        let socket_url = Url { tls: base.tls, host: base.host.clone(), port: base.port, path: format!("{}/responses", base.path.trim_end_matches('/')) };
        let connect_key = key.clone();
        let connect = Box::new(move || {
            let auth = connect_key.bearer();
            Ws::connect(&socket_url, &[("Authorization", auth.as_str())], timeouts.handshake as u64)
        });
        let counted = spend.clone();
        let name = model.to_string();
        let on_last = Box::new(move |event: &Value| {
            count(&counted, "turn", event["response"]["model"].as_str().unwrap_or(&name), false, event);
        });
        let cut = spend.clone();
        let on_cut = Box::new(move |model: &str, most: usize| {
            cut.add_cut("turn", model, false, most);
        });
        let socket = ResponsesSocket::new(timeouts, log, connect, on_last, on_cut);
        Ok(Arc::new_cyclic(|me| OpenAi {
            key,
            base,
            socket,
            timeouts,
            spend,
            tier_refused: Arc::new(AtomicBool::new(false)),
            last_request: Mutex::new(None),
            retired: AtomicBool::new(false),
            me: me.clone(),
        }))
    }

    /// Nobody asks it for anything else: a warmup that has not gone out stays here, and the connection closes as soon as it
    /// has said what the last request cost.
    pub fn retire(&self) {
        self.retired.store(true, Ordering::SeqCst);
        self.socket.retire();
    }

    pub fn spend(&self) -> &Spend {
        &self.spend
    }

    fn responses_url(&self) -> Url {
        self.base.with_path(&format!("{}/responses", self.base.path.trim_end_matches('/')))
    }

    fn strip_tier(&self, body: &mut Value) {
        if self.tier_refused.load(Ordering::SeqCst) {
            if let Some(o) = body.as_object_mut() {
                o.remove("service_tier");
            }
        }
    }

    /// The full context over HTTPS. As over the socket, what gets no word in `silence` is asked for again, once: not if it
    /// `was_silent` there.
    fn ask_http(
        &self,
        request: &Request,
        was_silent: bool,
        log: &Log,
        cancel: &AtomicBool,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError> {
        let is_patient = was_silent || self.tier_refused.load(Ordering::SeqCst);
        let silence = if is_patient { self.timeouts.gap } else { self.timeouts.silence(&request.options) };
        match self.read_http(request, silence, log, cancel, sink) {
            Err(e) if e.code == SILENCE => {
                log.write("request_retried", json!({"reason": SILENCE}));
                self.read_http(request, self.timeouts.gap, log, cancel, sink)
            }
            result => result,
        }
    }

    /// The full context over HTTPS, with the response in streaming. The error is `SILENCE` if it did not start in that time,
    /// when that is less than what a reply can be stopped (`Timeouts::gap`).
    fn read_http(
        &self,
        request: &Request,
        silence: f64,
        log: &Log,
        cancel: &AtomicBool,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError> {
        let mut body = request.body(None, true);
        self.strip_tier(&mut body);
        let bytes = body.to_string();
        log.write("request_sent", json!({"transport": "http", "chained": false, "body_bytes": bytes.len(), "host": self.base.host}));
        let auth = self.key.bearer();
        let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/json"), ("Accept", "text/event-stream")];
        let mut response = match http::post_unless(cancel, &self.responses_url(), &headers, bytes.as_bytes(), 10_000, 60_000) {
            Ok(r) => r,
            Err(_) if cancel.load(Ordering::SeqCst) => return Ok(()),
            Err(e) => return Err(reply::error(if net::is_later(&e) { "timeout" } else { "network" })),
        };
        if response.status != 200 {
            let text = response.text(65_536, 5000.0);
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            if response.status == 400 && text.contains("service_tier") && !self.tier_refused.swap(true, Ordering::SeqCst) {
                log.write("request_retried", json!({"reason": "tier_refused"}));
                return self.read_http(request, self.timeouts.gap, log, cancel, sink);
            }
            return Err(reply::from_status(response.status, &text));
        }
        let mut reply = Reply::default();
        loop {
            let limit = if reply.has_begun { self.timeouts.gap } else { silence };
            match response.line(cancel, limit) {
                Ok(Some(line)) => {
                    let Some(data) = line.strip_prefix("data:") else { continue };
                    let Ok(event) = serde_json::from_str::<Value>(data.trim()) else { continue };
                    let is_last = count(&self.spend, "turn", &request.options.model, false, &event);
                    match reply.take(&event, log, sink) {
                        Ok(true) => return Ok(()),
                        Ok(false) => {}
                        Err(e) => {
                            // A message that is cut closes before the reply does, and only the end of the reply says what it cost.
                            if !is_last {
                                self.finish_unread(response, &request.options.model, log, "turn", false, request.options.most_output());
                            }
                            return Err(e);
                        }
                    }
                }
                Ok(None) => return Err(reply::error("stream_ended")),
                Err(_) if cancel.load(Ordering::SeqCst) => {
                    self.finish_unread(response, &request.options.model, log, "turn", false, request.options.most_output());
                    return Ok(());
                }
                // Its connection closes here, which cancels it.
                Err(e) if net::is_later(&e) && limit < self.timeouts.gap => return Err(ModelError::new(SILENCE, "")),
                Err(e) => return Err(reply::error(if net::is_later(&e) { "timeout" } else { "stream_ended" })),
            }
        }
    }

    /// A response that is no longer read (the task ended or stopped, or the reflection was cut) keeps being read
    /// separately, without delivering anything, to track what it costs in spend and in the log, as the socket does. One that does
    /// not end, although it has `most` tokens at the most, is cut.
    fn finish_unread(&self, mut response: http::Response, model: &str, log: &Log, kind: &'static str, standard: bool, most: usize) {
        let (spend, model, log) = (self.spend.clone(), model.to_string(), log.clone());
        let _ = std::thread::Builder::new().name("rest".into()).spawn(move || {
            let never = AtomicBool::new(false);
            let mut events = 0;
            while let Ok(Some(line)) = response.line(&never, 60_000.0) {
                let Some(data) = line.strip_prefix("data:") else { continue };
                let Ok(event) = serde_json::from_str::<Value>(data.trim()) else { continue };
                if count(&spend, kind, &model, standard, &event) {
                    if event["type"] == "response.completed" {
                        reply::log_late(&log, &event["response"]);
                    }
                    return;
                }
                events += 1;
                if reply::is_endless(events, most) {
                    log.write("reply_cut", json!({"most_tokens": most}));
                    spend.add_cut(kind, &model, standard, most);
                    return;
                }
            }
        });
    }

    /// The first request of a session takes much longer than the following ones, so a throwaway one, with a synthetic
    /// image, absorbs that cost before the user asks for anything. Its response is ignored. It does not send the
    /// screen nor execute anything. Same instructions as tasks, so the prompt cache applies.
    pub fn warm_up(self: &Arc<Self>, options: &ModelOptions, instructions: Arc<String>, log: Log) {
        {
            let mut last = self.last_request.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|at| now_ms() - at < WARM_UP_EVERY) || self.spend.allow().is_err() {
                return;
            }
            *last = Some(now_ms());
        }
        let mut options = options.clone();
        options.effort = "low".into();
        let request = Request {
            options,
            instructions,
            history: vec![Message::user("Instruction: none yet. Write done.")],
            frame: Arc::new(synthetic_frame_of(WARM_UP_SIZE.0, WARM_UP_SIZE.1)),
            scene: None,
            chain: None,
            focus: String::new(),
            detail: None,
            notes: None,
            earlier: vec![],
            http_only: true,
            cache_tail: false,
        };
        let me = self.clone();
        let _ = std::thread::Builder::new().name("warm-up".into()).spawn(move || {
            struct First(Option<f64>);
            impl ReplySink for First {
                fn first(&mut self, at: f64) {
                    self.0.get_or_insert(at);
                }
                fn line(&mut self, _text: String, _at: f64) {}
            }
            let started = now_ms();
            let mut first = First(None);
            let quiet = Log::none();
            let result = me.read_http(&request, me.timeouts.gap, &quiet, &me.retired, &mut first);
            let mut fields = json!({"ok": result.is_ok() && !me.retired.load(Ordering::SeqCst)});
            if let Some(at) = first.0 {
                fields["first_output_ms"] = json!(((at - started) * 10.0).round() / 10.0);
            }
            log.write("prime_done", fields);
        });
    }
}

/// Whether `event` ends its reply, and then it counts what the reply cost, however it ended. `standard`: it was asked for at the
/// normal tier.
fn count(spend: &Spend, kind: &str, model: &str, standard: bool, event: &Value) -> bool {
    let is_last = event["type"].as_str().is_some_and(|kind| LAST_EVENTS.contains(&kind));
    if let Some(usage) = Usage::of(&event["response"]).filter(|_| is_last) {
        if standard {
            spend.add_standard(kind, model, &usage);
        } else {
            spend.add(kind, model, &usage);
        }
    }
    is_last
}

impl Model for OpenAi {
    fn respond(
        &self,
        request: &Request,
        log: &Log,
        cancel: &AtomicBool,
        reply: &ReplyBox,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError> {
        self.spend.allow()?;
        *self.last_request.lock().unwrap_or_else(|e| e.into_inner()) = Some(now_ms());
        let goes_whole = || {
            if request.chain.is_some() {
                reply.started_over.store(true, Ordering::SeqCst);
            }
        };
        let mut was_silent = false;
        let result = if request.http_only {
            Err(SocketError::Unavailable(String::new()))
        } else {
            let message = |chain: Option<&Chain>, lane: &str| {
                if chain.is_none() {
                    goes_whole();
                }
                let mut body = request.body(chain, false);
                body["type"] = json!("response.create");
                body["stream_id"] = json!(lane);
                self.strip_tier(&mut body);
                body
            };
            self.socket.respond(request, message, &self.tier_refused, &mut was_silent, log, cancel, sink)
        };
        match result {
            Ok(chain) => {
                *reply.chain.lock().unwrap_or_else(|e| e.into_inner()) = chain;
                Ok(())
            }
            Err(SocketError::Cancelled) => Ok(()),
            Err(SocketError::Model(e)) => Err(e),
            Err(SocketError::Unavailable(reason)) => {
                if !request.http_only {
                    reply.fell_back.store(true, Ordering::SeqCst);
                    log.write("transport_fallback", json!({"reason": reason}));
                }
                if cancel.load(Ordering::SeqCst) {
                    return Ok(());
                }
                goes_whole();
                self.ask_http(request, was_silent, log, cancel, sink)
            }
        }
    }

    fn open(&self) {
        self.socket.open();
    }

    fn prime(&self, options: &ModelOptions, instructions: Arc<String>, log: &Log) {
        if let Some(me) = self.me.upgrade() {
            me.warm_up(options, instructions, log.clone());
        }
    }

    /// Over HTTPS, never over the task WebSocket: so it shares nothing with them. It does not count as a request for
    /// warmup, because it does not carry the fixed block of tasks.
    fn reflect(&self, request: &TextRequest, log: &Log, cancel: &AtomicBool) -> Result<String, ModelError> {
        self.spend.allow()?;
        let mut body = request.body(true);
        self.strip_tier(&mut body);
        let standard = body.get("service_tier").is_none();
        let bytes = body.to_string();
        log.write("reflection_sent", json!({"body_bytes": bytes.len(), "standard": standard}));
        let auth = self.key.bearer();
        let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/json"), ("Accept", "text/event-stream")];
        let cancelled = || ModelError::new("cancelled", "");
        let mut response = match http::post_unless(cancel, &self.responses_url(), &headers, bytes.as_bytes(), 10_000, 60_000) {
            Ok(r) => r,
            Err(_) if cancel.load(Ordering::SeqCst) => return Err(cancelled()),
            Err(e) => return Err(reply::error(if net::is_later(&e) { "timeout" } else { "network" })),
        };
        if response.status != 200 {
            let text = response.text(65_536, 5000.0);
            return Err(if cancel.load(Ordering::SeqCst) { cancelled() } else { reply::from_status(response.status, &text) });
        }
        let (model, most) = (request.options.model.clone(), request.max_output as usize);
        let mut text = String::new();
        let mut events = 0;
        loop {
            match response.line(cancel, 60_000.0) {
                Ok(Some(line)) => {
                    let Some(data) = line.strip_prefix("data:") else { continue };
                    let Ok(event) = serde_json::from_str::<Value>(data.trim()) else { continue };
                    count(&self.spend, "reflection", &model, standard, &event);
                    match event["type"].as_str() {
                        Some("response.output_text.delta") => text.push_str(event["delta"].as_str().unwrap_or("")),
                        Some("response.completed") => {
                            log.write("reflection_answered", reply::done_fields(Some(&event["response"])));
                            return Ok(text);
                        }
                        Some("response.failed" | "response.incomplete" | "error") => {
                            return Err(reply::failure(reply::error_code(&event).as_deref()));
                        }
                        _ => {}
                    }
                    events += 1;
                    if reply::is_endless(events, most) {
                        self.spend.add_cut("reflection", &model, standard, most);
                        return Err(reply::error("endless_reply"));
                    }
                }
                Ok(None) => return Err(reply::error("stream_ended")),
                Err(_) if cancel.load(Ordering::SeqCst) => {
                    self.finish_unread(response, &model, log, "reflection", standard, most);
                    return Err(cancelled());
                }
                Err(e) => return Err(reply::error(if net::is_later(&e) { "timeout" } else { "stream_ended" })),
            }
        }
    }
}

impl Drop for OpenAi {
    fn drop(&mut self) {
        self.socket.retire();
    }
}
