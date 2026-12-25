//! One WebSocket for the whole session (the `LiveSocket` port), so a turn does not build a request from scratch and
//! can send only what is new. The protocol does not allow cancelling a response: each request has its own lane
//! (`stream_id`) on the connection, and a cancelled one is abandoned with its lane; anything that still arrives on it
//! goes nowhere. Nothing here is sent on its own. Opening the connection is a greeting with no content.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};

use super::reply::{self, LAST_EVENTS, Reply};
use super::ws::{Ws, WsError};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::log::Log;
use crate::core::model::{Chain, ModelError, ModelOptions, ReplySink, Request};

#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub handshake: f64,
    pub first_event: f64,
    /// From when a request is accepted until the model is at work, where replies start at once (`Timeouts::silence`).
    pub silence: f64,
    pub gap: f64,
    /// A connection idle for a long time may be dead without notice, and the server closes each one after an hour.
    pub idle: f64,
    pub age: f64,
}

impl Default for Timeouts {
    fn default() -> Timeouts {
        Timeouts { handshake: 3000.0, first_event: 10_000.0, silence: 6000.0, gap: 60_000.0, idle: 240_000.0, age: 3_300_000.0 }
    }
}

impl Timeouts {
    /// How long an accepted request can be without a word before asking again. In the fast tier, with little to think about, the
    /// first one took 2 s at most in 284 replies. The standard tier has a queue, of up to 19 s, and asking again is going back to
    /// the end of it. With more effort, the model thinks before it speaks, and another model may do it always.
    pub fn silence(&self, options: &ModelOptions) -> f64 {
        let has_little_to_think = options.model == TIMED && matches!(options.effort.as_str(), "none" | "low");
        if has_little_to_think && options.tier.as_deref() == Some("fast") { self.silence } else { self.gap }
    }
}

/// Images that a context may have on the server. A request that would exceed it starts over.
pub const MAX_PICTURES: usize = 6;
const MAX_LANES: usize = 32;
/// Why a request that was accepted is sent again: it got no word (`Timeouts::silence`).
pub const SILENCE: &str = "silence";
/// The only model whose first word has been timed.
const TIMED: &str = "gpt-6.1-terra";

/// Why the request did not go out over the socket.
#[derive(Debug, PartialEq)]
pub enum SocketError {
    /// The socket cannot handle it and no response arrived, so HTTPS can.
    Unavailable(String),
    Model(ModelError),
    Cancelled,
}

enum Exchange {
    Retry(&'static str, bool),
    Done(Result<Option<Chain>, SocketError>),
}

enum Inbound {
    Event(Value),
    Lost,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum LinkState {
    Opening,
    Open,
}

struct Link {
    state: LinkState,
    ws: Option<Arc<Ws>>,
    made_at: f64,
    used_at: f64,
    requests: usize,
    lanes: usize,
    free: Vec<String>,
    /// Where each lane delivers, with the number of the request that is in it.
    inboxes: HashMap<String, (usize, mpsc::Sender<Inbound>)>,
    /// In each lane, the request that was abandoned before its last event.
    late: HashMap<String, Late>,
}

struct Late {
    /// Its tokens are recorded there as they arrive.
    log: Log,
    model: String,
    /// The most that it can write, in tokens, and what it has sent since nobody reads it.
    most: usize,
    events: usize,
}

impl Late {
    fn is_endless(&self) -> bool {
        reply::is_endless(self.events, self.most)
    }
}

#[derive(Default)]
struct Shared {
    links: HashMap<u64, Link>,
    current: Option<u64>,
    count: u64,
    closed: bool,
    /// The last greeting failed, so the next one has little time before HTTPS takes over.
    handshake_failed: bool,
    /// Why this server does not answer over the socket. In this session it is not tried again.
    unusable: Option<String>,
}

pub type Connect = Box<dyn Fn() -> Result<Ws, WsError> + Send + Sync>;
/// Receives the last event of every response on the connection, complete or not, including one from an abandoned lane: it
/// costs the same.
pub type OnLast = Box<dyn Fn(&Value) + Send + Sync>;
/// Receives the model and the most tokens of a response that was cut because it did not end: it has no last event.
pub type OnCut = Box<dyn Fn(&str, usize) + Send + Sync>;

pub struct ResponsesSocket {
    connect: Connect,
    on_last: OnLast,
    on_cut: OnCut,
    timeouts: Timeouts,
    log: Log,
    shared: Mutex<Shared>,
}

/// When a request ends, its lane stops delivering: anything that still arrives goes to no one. If it is abandoned
/// before its last event, its response is still recorded in the request log (late `response_done`).
struct InboxGuard<'a> {
    socket: &'a ResponsesSocket,
    number: u64,
    lane: String,
    request: usize,
    rx: mpsc::Receiver<Inbound>,
    log: Log,
    options: &'a ModelOptions,
}

impl Drop for InboxGuard<'_> {
    fn drop(&mut self) {
        let mut unread = Vec::new();
        {
            let mut s = self.socket.lock();
            let Some(link) = s.links.get_mut(&self.number) else { return };
            // Its last event frees the lane, and another request can be in it already.
            let is_taken = link.inboxes.get(&self.lane).is_some_and(|(request, _)| *request != self.request);
            if !is_taken {
                link.inboxes.remove(&self.lane);
            }
            // With no mailbox, nothing more arrives; what arrived and was not read is checked here.
            let mut ended = is_taken || link.free.contains(&self.lane);
            while let Ok(Inbound::Event(fields)) = self.rx.try_recv() {
                let kind = fields["type"].as_str().unwrap_or_default();
                ended |= LAST_EVENTS.contains(&kind);
                if kind == "response.completed" {
                    unread.push(fields);
                }
            }
            if !ended {
                let late = Late { log: self.log.clone(), model: self.options.model.clone(), most: self.options.most_output(), events: 0 };
                link.late.insert(self.lane.clone(), late);
            }
        }
        for fields in unread {
            reply::log_late(&self.log, &fields["response"]);
        }
    }
}

impl ResponsesSocket {
    pub fn new(timeouts: Timeouts, log: Log, connect: Connect, on_last: OnLast, on_cut: OnCut) -> Arc<ResponsesSocket> {
        // With another key there is another client in the middle of a conversation, and what that one left in a connection of
        // the client before is not in any of this one: they cannot have the same number.
        static CLIENTS: AtomicU64 = AtomicU64::new(0);
        let shared = Shared { count: CLIENTS.fetch_add(1, Ordering::Relaxed) << 32, ..Shared::default() };
        Arc::new(ResponsesSocket { connect, on_last, on_cut, timeouts, log, shared: Mutex::new(shared) })
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    // MARK: Connection

    /// Ensures there is a connection or one is on the way.
    pub fn open(self: &Arc<Self>) {
        let (old, number, made_at) = {
            let mut s = self.lock();
            if s.closed || s.unusable.is_some() {
                return;
            }
            let now = now_ms();
            let mut old = None;
            if let Some(n) = s.current {
                if let Some(link) = s.links.get(&n) {
                    let is_old = now - link.made_at > self.timeouts.age;
                    if !(is_old || now - link.used_at > self.timeouts.idle) || !link.inboxes.is_empty() {
                        return;
                    }
                    old = Some((n, if is_old { "age" } else { "idle" }));
                }
            }
            s.count += 1;
            let number = s.count;
            let link = Link {
                state: LinkState::Opening,
                ws: None,
                made_at: now,
                used_at: now,
                requests: 0,
                lanes: 0,
                free: vec![],
                inboxes: HashMap::new(),
                late: HashMap::new(),
            };
            s.links.insert(number, link);
            s.current = Some(number);
            (old, number, now)
        };
        if let Some((n, reason)) = old {
            self.lose(n, reason);
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name(format!("socket-{}", number as u32)).spawn(move || {
            let ws = match (me.connect)() {
                Ok(ws) => Arc::new(ws),
                Err(_) => return me.lose(number, "handshake"),
            };
            if !me.mark_open(number, ws.clone()) {
                return ws.close();
            }
            me.log.write("socket_opened", json!({"connect_ms": now_ms() - made_at}));
            loop {
                match ws.receive(1000) {
                    Ok(Some(text)) => me.route(&text, number),
                    Ok(None) => {}
                    Err(_) => return me.lose(number, "connection_lost"),
                }
                me.close_if_done(number);
            }
        });
    }

    /// Nothing more is asked here. The connection ends at once or, if a request has gone out, when its response has said
    /// what it costs: an abandoned one costs the same, and only this connection can tell.
    pub fn retire(&self) {
        let current = {
            let mut s = self.lock();
            s.closed = true;
            s.current
        };
        if let Some(n) = current {
            self.close_if_done(n);
        }
    }

    /// Closes a connection where nothing more is asked and nothing is expected, and one where what was abandoned does not end: it is
    /// paid for as long as it goes on, and there is no other way to stop it. Another request that is in it ends first.
    fn close_if_done(&self, number: u64) {
        let s = self.lock();
        let Some(link) = s.links.get(&number) else { return };
        let is_quiet = link.inboxes.is_empty();
        let reason = if is_quiet && link.late.values().any(Late::is_endless) {
            "endless_reply"
        } else if s.closed && (is_quiet && link.late.is_empty() || now_ms() - link.used_at > self.timeouts.gap) {
            "session_ended"
        } else {
            return;
        };
        // Without letting go of it: a request that came in between would be lost with it.
        self.drop_link(s, number, reason);
    }

    fn mark_open(&self, number: u64, ws: Arc<Ws>) -> bool {
        let mut s = self.lock();
        let Some(link) = s.links.get_mut(&number) else { return false };
        (link.state, link.ws) = (LinkState::Open, Some(ws));
        s.handshake_failed = false;
        true
    }

    fn give_up(&self, reason: &str) -> SocketError {
        self.lock().unusable = Some(reason.to_string());
        SocketError::Unavailable(reason.to_string())
    }

    /// `reason` is a fixed name. Only the first one counts: closing also ends the read.
    fn lose(&self, number: u64, reason: &str) {
        self.drop_link(self.lock(), number, reason);
    }

    fn drop_link(&self, mut s: MutexGuard<'_, Shared>, number: u64, reason: &str) {
        let Some(link) = s.links.remove(&number) else { return };
        if link.state == LinkState::Opening {
            s.handshake_failed = true;
        }
        if s.current == Some(number) {
            s.current = None;
        }
        drop(s);
        let now = now_ms();
        self.log.write(
            "socket_closed",
            json!({"reason": reason, "alive_ms": now - link.made_at, "idle_ms": now - link.used_at, "requests": link.requests}),
        );
        if let Some(ws) = &link.ws {
            ws.close();
        }
        for (_, inbox) in link.inboxes.values() {
            let _ = inbox.send(Inbound::Lost);
        }
        for late in link.late.values().filter(|late| late.is_endless()) {
            late.log.write("reply_cut", json!({"most_tokens": late.most}));
            (self.on_cut)(&late.model, late.most);
        }
    }

    fn route(&self, text: &str, number: u64) {
        let Ok(fields) = serde_json::from_str::<Value>(text) else { return };
        let Some(kind) = fields["type"].as_str() else { return };
        let is_last = LAST_EVENTS.contains(&kind);
        if is_last {
            (self.on_last)(&fields);
        }
        let lane = fields["stream_id"].as_str();
        let mut s = self.lock();
        let Some(link) = s.links.get_mut(&number) else { return };
        link.used_at = now_ms();
        let late = match lane {
            Some(lane) if is_last && !link.inboxes.contains_key(lane) => link.late.remove(lane),
            _ => None,
        };
        if let Some(late) = lane.and_then(|lane| link.late.get_mut(lane)) {
            late.events += 1;
        }
        let targets: Vec<String> = match lane {
            Some(lane) => vec![lane.to_string()],
            None => {
                // An error in the connection itself, or a server that does not name lanes while only one is in use.
                let is_for_all = kind == "error" || link.lanes - link.free.len() == 1;
                if is_for_all { link.inboxes.keys().cloned().collect() } else { vec![] }
            }
        };
        for target in targets {
            // Nothing follows on this lane, so an abandoned one can be used again.
            if lane.is_some() && is_last && !link.free.contains(&target) {
                link.free.push(target.clone());
            }
            if let Some((_, inbox)) = link.inboxes.get(&target) {
                let _ = inbox.send(Inbound::Event(fields.clone()));
            }
        }
        drop(s);
        if let Some(late) = late.filter(|_| kind == "response.completed") {
            reply::log_late(&late.log, &fields["response"]);
        }
    }

    // MARK: Requests

    /// Sends a request and delivers each complete line as it arrives. Returns where the next one can continue. Only
    /// resends while no response has arrived, and at most once per reason. `was_silent` says that silence was one of them.
    #[allow(clippy::too_many_arguments)]
    pub fn respond(
        self: &Arc<Self>,
        request: &Request,
        body: impl Fn(Option<&Chain>, &str) -> Value,
        tier_refused: &AtomicBool,
        was_silent: &mut bool,
        log: &Log,
        cancel: &AtomicBool,
        sink: &mut dyn ReplySink,
    ) -> Result<Option<Chain>, SocketError> {
        let mut tried: HashSet<&'static str> = HashSet::new();
        let mut chain = request.chain.clone();
        loop {
            let began = now_ms();
            let number = self.ready(cancel)?;
            if chain.as_ref().is_some_and(|c| c.link != number) {
                chain = None;
            }
            if chain.as_ref().is_some_and(|c| c.pictures + request.pictures(true) > MAX_PICTURES) {
                chain = None;
            }
            let Some(lane) = self.take_lane(number, chain.as_ref().map(|c| c.lane.clone())) else {
                self.lose(number, "connection_limit");
                continue;
            };
            let connect_ms = now_ms() - began;
            // Asked again once: if OpenAI is slow for everybody, the second one has to get to its end.
            let is_patient = *was_silent || tier_refused.load(Ordering::SeqCst);
            let silence = if is_patient { self.timeouts.gap } else { self.timeouts.silence(&request.options) };
            match self.exchange(request, &body, tier_refused, chain.as_ref(), &lane, number, connect_ms, silence, log, cancel, sink) {
                Exchange::Done(result) => return result,
                Exchange::Retry(reason, drops_link) => {
                    if drops_link {
                        self.lose(number, reason);
                    }
                    *was_silent |= reason == SILENCE;
                    if !tried.insert(reason) {
                        return Err(SocketError::Unavailable(reason.to_string()));
                    }
                    chain = None;
                    log.write("request_retried", json!({"reason": reason}));
                }
            }
        }
    }

    fn ready(self: &Arc<Self>, cancel: &AtomicBool) -> Result<u64, SocketError> {
        self.open();
        let (current, closed, reason, hurry) = {
            let s = self.lock();
            (s.current, s.closed, s.unusable.clone(), s.handshake_failed)
        };
        if closed {
            return Err(SocketError::Cancelled);
        }
        let Some(number) = current else {
            return Err(SocketError::Unavailable(reason.unwrap_or_else(|| "handshake".into())));
        };
        let wait = if hurry { self.timeouts.handshake.min(300.0) } else { self.timeouts.handshake };
        let deadline = now_ms() + wait;
        loop {
            let (state, closed) = {
                let s = self.lock();
                (s.links.get(&number).map(|l| l.state), s.closed)
            };
            match state {
                _ if closed => return Err(SocketError::Cancelled),
                Some(LinkState::Open) => return Ok(number),
                None => return Err(SocketError::Unavailable("handshake".into())),
                Some(LinkState::Opening) => {
                    if now_ms() >= deadline {
                        self.lose(number, "handshake");
                        return Err(SocketError::Unavailable("handshake".into()));
                    }
                    if cancel.load(Ordering::SeqCst) {
                        return Err(SocketError::Cancelled);
                    }
                    sleep_ms(5.0);
                }
            }
        }
    }

    fn take_lane(&self, number: u64, wanted: Option<String>) -> Option<String> {
        let mut s = self.lock();
        let link = s.links.get_mut(&number)?;
        if let Some(lane) = wanted.or_else(|| link.free.last().cloned()) {
            link.free.retain(|l| *l != lane);
            return Some(lane);
        }
        if link.lanes >= MAX_LANES {
            return None;
        }
        link.lanes += 1;
        Some(format!("lane-{}", link.lanes))
    }

    #[allow(clippy::too_many_arguments)]
    fn exchange(
        self: &Arc<Self>,
        request: &Request,
        body: &impl Fn(Option<&Chain>, &str) -> Value,
        tier_refused: &AtomicBool,
        chain: Option<&Chain>,
        lane: &str,
        number: u64,
        connect_ms: f64,
        silence: f64,
        log: &Log,
        cancel: &AtomicBool,
        sink: &mut dyn ReplySink,
    ) -> Exchange {
        let encoding = now_ms();
        let message = body(chain, lane).to_string();
        let encoded = now_ms();
        let (tx, rx) = mpsc::channel();
        let is_over = |closed: bool| closed || cancel.load(Ordering::SeqCst);
        let link = {
            let mut s = self.lock();
            let over = is_over(s.closed);
            match s.links.get_mut(&number) {
                Some(link) if link.state == LinkState::Open && !over => {
                    link.requests += 1;
                    link.inboxes.insert(lane.to_string(), (link.requests, tx));
                    link.late.remove(lane);
                    link.used_at = encoded;
                    link.ws.clone().map(|ws| (ws, link.requests))
                }
                Some(link) => {
                    link.free.push(lane.to_string());
                    None
                }
                None => None,
            }
        };
        let Some((ws, in_link)) = link else {
            if is_over(self.lock().closed) {
                return Exchange::Done(Err(SocketError::Cancelled));
            }
            return Exchange::Retry("connection_lost", true);
        };
        // From here, nothing that arrives late on this lane reaches anyone.
        let (lane_name, options) = (lane.to_string(), &request.options);
        let guard = InboxGuard { socket: self, number, lane: lane_name, request: in_link, rx, log: log.clone(), options };
        log.write(
            "request_sent",
            json!({"transport": "ws", "host": "api.openai.com", "reused": in_link > 1, "chained": chain.is_some(),
                "connect_ms": connect_ms, "encode_ms": encoded - encoding, "body_bytes": message.len(),
                "effort": request.options.effort, "earlier_screens": if chain.is_none() { request.earlier.len() } else { 0 }}),
        );
        // Sending cannot be cancelled, so it must not delay a correction.
        {
            let me = self.clone();
            let log = log.clone();
            let _ = std::thread::Builder::new().name("send".into()).spawn(move || match ws.send(message) {
                Ok(()) => log.write("request_uploaded", json!({})),
                Err(_) => me.lose(number, "connection_lost"),
            });
        }
        let mut reply = Reply::default();
        let (mut last, mut any) = (now_ms(), false);
        loop {
            let limit = last
                + match (any, reply.has_begun) {
                    (false, _) => self.timeouts.first_event,
                    (true, false) => silence,
                    (true, true) => self.timeouts.gap,
                };
            let wait = (limit - now_ms()).clamp(0.0, 20.0);
            match guard.rx.recv_timeout(Duration::from_micros((wait * 1000.0) as u64)) {
                Ok(Inbound::Event(fields)) => {
                    (last, any) = (now_ms(), true);
                    if cancel.load(Ordering::SeqCst) {
                        return Exchange::Done(Err(SocketError::Cancelled));
                    }
                    if !reply.has_output {
                        if let Some(problem) = self.problem(&fields, tier_refused) {
                            return problem;
                        }
                    }
                    match reply.take(&fields, log, sink) {
                        Err(e) => return Exchange::Done(Err(SocketError::Model(e))),
                        Ok(false) => {}
                        Ok(true) => {
                            let pictures = chain.map_or(0, |c| c.pictures) + request.pictures(chain.is_some());
                            let next = reply.id.clone().filter(|_| pictures < MAX_PICTURES).map(|id| Chain {
                                response_id: id,
                                lane: lane.to_string(),
                                link: number,
                                pictures,
                                from: 0,
                                lines: reply.lines,
                            });
                            return Exchange::Done(Ok(next));
                        }
                    }
                }
                Ok(Inbound::Lost) | Err(RecvTimeoutError::Disconnected) => {
                    if is_over(self.lock().closed) {
                        return Exchange::Done(Err(SocketError::Cancelled));
                    }
                    if reply.has_output {
                        return Exchange::Done(Err(SocketError::Model(reply::error("stream_ended"))));
                    }
                    return Exchange::Retry("connection_lost", true);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::SeqCst) {
                        return Exchange::Done(Err(SocketError::Cancelled));
                    }
                    if now_ms() >= limit {
                        // Closing the connection cancels the reply: nothing of it is written after that. OpenAI does not say
                        // what it charges for having read it.
                        if any && !reply.has_begun && silence < self.timeouts.gap {
                            return Exchange::Retry(SILENCE, true);
                        }
                        self.lose(number, "no_answer");
                        if reply.has_output {
                            return Exchange::Done(Err(SocketError::Model(reply::error("timeout"))));
                        }
                        return Exchange::Done(Err(self.give_up("no_answer")));
                    }
                }
            }
        }
    }

    /// What to do with an error that arrived instead of a response. Only codes are checked; server text is not
    /// stored.
    fn problem(&self, event: &Value, tier_refused: &AtomicBool) -> Option<Exchange> {
        let kind = event["type"].as_str();
        if kind != Some("error") && kind != Some("response.failed") {
            return None;
        }
        let code = reply::error_code(event);
        match code.as_deref() {
            Some("previous_response_not_found") => return Some(Exchange::Retry("chain_missing", false)),
            Some("websocket_connection_limit_reached" | "websocket_stream_limit_reached" | "invalid_stream_id") => {
                return Some(Exchange::Retry("connection_limit", true));
            }
            _ => {}
        }
        let status = event["status"].as_u64().filter(|s| *s >= 400);
        let Some(status) = status else {
            return Some(Exchange::Done(Err(SocketError::Model(reply::failure(code.as_deref())))));
        };
        let error = event.get("response").and_then(|r| r.get("error")).or_else(|| event.get("error"));
        let text = error.map(Value::to_string).unwrap_or_default();
        if status == 400 && !tier_refused.load(Ordering::SeqCst) && text.contains("service_tier") {
            tier_refused.store(true, Ordering::SeqCst);
            return Some(Exchange::Retry("tier_refused", false));
        }
        // A request the socket does not accept may work over HTTPS, and if not, that will say why.
        if [400, 404, 405, 426].contains(&status) {
            return Some(Exchange::Done(Err(self.give_up("not_supported"))));
        }
        Some(Exchange::Done(Err(SocketError::Model(reply::from_status(status as u16, &text)))))
    }
}
