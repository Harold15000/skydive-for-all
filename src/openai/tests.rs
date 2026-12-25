//! Client against the fake server: no network and no cost.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::client::OpenAi;
use super::fake::{Fake, reply_events};
use super::http;
use super::key::Key;
use super::net::Url;
use super::socket::Timeouts;
use super::spend::Spend;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::log::Log;
use crate::core::conversation::Told;
use crate::core::model::{Chain, Message, Model, ModelOptions, ReplyBox, ReplySink, Request, TextRequest};
use crate::core::screen::synthetic_frame;

/// Return the response as soon as its first line arrives: under load, with a timer, it was being dropped before it
/// was received.
struct LeaveAtLine(Collect, Arc<AtomicBool>);

impl ReplySink for LeaveAtLine {
    fn first(&mut self, at: f64) {
        self.0.first(at);
    }

    fn line(&mut self, text: String, at: f64) {
        self.0.line(text, at);
        self.1.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(crate) struct Collect {
    first: Option<f64>,
    pub lines: Vec<String>,
}

impl ReplySink for Collect {
    fn first(&mut self, at: f64) {
        self.first.get_or_insert(at);
    }

    fn line(&mut self, text: String, _at: f64) {
        self.lines.push(text);
    }
}

pub(crate) fn request(history: Vec<Message>, chain: Option<Chain>) -> Request {
    Request {
        options: ModelOptions::default(),
        instructions: Arc::new("instrucciones".into()),
        history,
        frame: Arc::new(synthetic_frame()),
        scene: None,
        chain,
        focus: String::new(),
        detail: None,
        notes: None,
        earlier: vec![],
        http_only: false,
        cache_tail: true,
    }
}

pub(crate) fn client(fake: &Fake, spend: Arc<Spend>) -> Arc<OpenAi> {
    OpenAi::new(Key::new("not-a-real-key").unwrap(), &fake.base, "gpt-6.1-terra", spend, Log::none()).unwrap()
}

fn ask(client: &OpenAi, request: &Request) -> (Result<(), crate::core::model::ModelError>, ReplyBox, Collect) {
    let reply = ReplyBox::default();
    let mut sink = Collect::default();
    let result = client.respond(request, &Log::none(), &AtomicBool::new(false), &reply, &mut sink);
    (result, reply, sink)
}

#[test]
fn what_was_asked_before_is_marked_for_the_cache_in_two_blocks() {
    let content = |stable: usize| {
        let told = Message::told(Told { text: "What the user asked\n- «ñ»\n- new".into(), stable });
        request(vec![told, Message::user("Instruction: x")], None).body(None, false)["input"][1]["content"].clone()
    };
    let first = "What the user asked\n- «ñ»";
    let parts = content(first.len());
    assert_eq!((parts[0]["text"].as_str(), parts[1]["text"].as_str()), (Some(first), Some("\n- new")));
    assert!(parts.as_array().unwrap().iter().all(|p| p["prompt_cache_breakpoint"]["mode"] == "explicit"));
    // While there are few, there is only one.
    assert_eq!(content(0).as_array().unwrap().len(), 1);
}

#[test]
fn streams_lines_over_the_socket() {
    let fake = Fake::start(true, |_| reply_events("resp_1", "click 10 20\ndone"));
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = client(&fake, spend.clone());
    let (log, lines) = Log::memory();
    let reply = ReplyBox::default();
    let mut sink = Collect::default();
    let r = request(vec![Message::user("Instruction: pulsa")], None);
    client.respond(&r, &log, &AtomicBool::new(false), &reply, &mut sink).unwrap();
    assert_eq!(sink.lines, ["click 10 20", "done"]);
    assert!(sink.first.is_some());
    let chain = reply.chain().unwrap();
    assert_eq!((chain.response_id.as_str(), chain.lane.as_str(), chain.link as u32, chain.pictures, chain.lines), ("resp_1", "lane-1", 1, 1, 2));
    let sent = fake.seen.socket.lock().unwrap()[0].clone();
    assert_eq!(sent["type"], "response.create");
    assert_eq!(sent["stream_id"], "lane-1");
    // Cache: the fixed block first, with its explicit point, and implicit mode for the rest.
    assert_eq!(sent["input"][0]["role"], "developer");
    assert_eq!(sent["input"][0]["content"][0]["prompt_cache_breakpoint"]["mode"], "explicit");
    assert_eq!(sent["prompt_cache_options"]["mode"], "implicit");
    assert!(sent.get("instructions").is_none());
    assert!(sent.get("stream").is_none());
    assert_eq!(sent["store"], false);
    assert_eq!(fake.seen.authorizations.lock().unwrap()[0], "Bearer not-a-real-key");
    assert_eq!(fake.seen.paths.lock().unwrap()[0], "/v1/responses");
    assert!(!reply.fell_back());
    assert!((spend.total() - (1000.0 * 2e-6 + 4000.0 * 0.1e-6 + 10.0 * 10e-6)).abs() < 1e-9);
    let events: Vec<String> = lines.lock().unwrap().iter().map(|l| l["event"].as_str().unwrap().to_string()).collect();
    for wanted in ["request_sent", "request_accepted", "first_output", "response_done"] {
        assert!(events.iter().any(|e| e == wanted), "{wanted} is missing: {events:?}");
    }
}

#[test]
fn a_chained_request_sends_only_what_is_new() {
    let fake = Fake::start(true, |body| {
        let id = if body.get("previous_response_id").is_some() { "resp_2" } else { "resp_1" };
        reply_events(id, "done")
    });
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (_, reply, _) = ask(&client, &request(vec![Message::user("Instruction: pulsa")], None));
    let mut chain = reply.chain().unwrap();
    let history = vec![Message::user("Instruction: pulsa"), Message::assistant("click 1 1"), Message::user("Results:\n#1 click: sent")];
    chain.from = 2;
    let (result, reply, _) = ask(&client, &request(history, Some(chain)));
    result.unwrap();
    let sent = fake.seen.socket.lock().unwrap()[1].clone();
    assert_eq!(sent["previous_response_id"], "resp_1");
    assert_eq!(sent["stream_id"], "lane-1");
    let input = sent["input"].as_array().unwrap();
    assert_eq!(input.len(), 2);
    assert_eq!(input[0]["content"], "Results:\n#1 click: sent");
    assert_eq!(reply.chain().unwrap().pictures, 2);
    // One connection for both.
    assert_eq!(fake.seen.paths.lock().unwrap().len(), 1);
}

/// With another key there is another client in the middle of a conversation, and nothing of the one before is in its
/// connection, which is the first one too.
#[test]
fn what_another_client_left_open_is_not_followed() {
    let fake = Fake::start(true, |_| reply_events("resp_1", "done"));
    let [before, after] = [(); 2].map(|()| client(&fake, Arc::new(Spend::in_memory(0.0))));
    let (_, reply, _) = ask(&before, &request(vec![Message::user("Instruction: pulsa")], None));
    let history = vec![Message::user("Instruction: pulsa"), Message::assistant("click 1 1"), Message::user("Results:\n#1 click: sent")];
    let (result, reply, _) = ask(&after, &request(history, Some(Chain { from: 2, ..reply.chain().unwrap() })));
    result.unwrap();
    let sent = fake.seen.socket.lock().unwrap()[1].clone();
    assert!(sent.get("previous_response_id").is_none() && sent.to_string().contains("Instruction: pulsa"));
    assert_eq!(reply.chain().unwrap().pictures, 1);
}

#[test]
fn a_lost_chain_is_sent_again_whole() {
    let fake = Fake::start(true, |body| {
        if body.get("previous_response_id").is_some() {
            vec![json!({"type": "error", "status": 400, "error": {"code": "previous_response_not_found", "message": "x"}})]
        } else {
            reply_events("resp_1", "done")
        }
    });
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (_, reply, _) = ask(&client, &request(vec![Message::user("Instruction: a")], None));
    let chain = reply.chain().unwrap();
    let (log, lines) = Log::memory();
    let reply = ReplyBox::default();
    let mut sink = Collect::default();
    let r = request(vec![Message::user("Instruction: a"), Message::user("New words from the user: b")], Some(chain));
    client.respond(&r, &log, &AtomicBool::new(false), &reply, &mut sink).unwrap();
    assert_eq!(sink.lines, ["done"]);
    let sent = fake.seen.socket.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert!(sent[1].get("previous_response_id").is_some());
    assert!(sent[2].get("previous_response_id").is_none());
    assert!(lines.lock().unwrap().iter().any(|l| l["event"] == "request_retried" && l["reason"] == "chain_missing"));
}

/// What was sent before the response it goes on from, images included, is no longer there.
#[test]
fn it_says_when_a_request_had_to_start_over() {
    let words = |n: usize| (0..n).map(|i| Message::user(format!("words {i}"))).collect::<Vec<_>>();
    let fake = Fake::start(true, |body| {
        if body["previous_response_id"] == "resp_gone" {
            vec![json!({"type": "error", "status": 400, "error": {"code": "previous_response_not_found", "message": "x"}})]
        } else {
            reply_events("resp_1", "done")
        }
    });
    let to = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (_, first, _) = ask(&to, &request(words(1), None));
    assert!(!first.starts_over(), "there was nothing before");
    let chain = first.chain().unwrap();
    let (_, next, _) = ask(&to, &request(words(2), Some(chain.clone())));
    assert!(!next.starts_over());
    // The server lost it, it has too many images, or it was on another connection.
    for broken in [Chain { response_id: "resp_gone".into(), ..chain.clone() }, Chain { pictures: 6, ..chain.clone() }, Chain { link: 99, ..chain.clone() }] {
        let (result, reply, sink) = ask(&to, &request(words(3), Some(broken.clone())));
        result.unwrap();
        assert_eq!(sink.lines, ["done"]);
        assert!(reply.starts_over(), "{broken:?}");
    }
    // Over HTTPS there is no chain.
    let fake = Fake::start(false, |_| reply_events("resp_h", "done"));
    let (_, reply, _) = ask(&client(&fake, Arc::new(Spend::in_memory(0.0))), &request(words(2), Some(chain)));
    assert!(reply.fell_back() && reply.starts_over());
}

#[test]
fn without_sockets_it_falls_back_to_https() {
    let fake = Fake::start(false, |_| reply_events("resp_h", "scroll 640 400 down 3\ndone"));
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = client(&fake, spend.clone());
    let (result, reply, sink) = ask(&client, &request(vec![Message::user("Instruction: baja")], None));
    result.unwrap();
    assert_eq!(sink.lines, ["scroll 640 400 down 3", "done"]);
    assert!(reply.fell_back());
    assert!(reply.chain().is_none());
    let sent = fake.seen.http.lock().unwrap()[0].clone();
    assert_eq!(sent["stream"], true);
    assert!(sent.get("previous_response_id").is_none());
    assert!(spend.total() > 0.0);
}

#[test]
fn http_errors_say_what_happened() {
    let fake = Fake::start(false, |_| vec![json!({"type": "_status", "status": 401, "body": {"error": {"code": "invalid_api_key"}}})]);
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (result, _, _) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
    assert_eq!(result.unwrap_err().code, "unauthorized");
}

#[test]
fn a_refused_tier_is_left_out_from_then_on() {
    let fake = Fake::start(true, |body: &Value| {
        if body.get("service_tier").is_some() {
            vec![json!({"type": "error", "status": 400, "error": {"code": "invalid_value", "param": "service_tier"}})]
        } else {
            reply_events("resp_t", "done")
        }
    });
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (result, _, sink) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
    result.unwrap();
    assert_eq!(sink.lines, ["done"]);
    let sent = fake.seen.socket.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].get("service_tier").is_none());
}

#[test]
fn a_failed_reply_reports_its_code() {
    let fake = Fake::start(true, |_| vec![json!({"type": "response.failed", "response": {"error": {"code": "insufficient_quota"}}})]);
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (result, _, _) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
    assert_eq!(result.unwrap_err().code, "quota_exceeded");
}

#[test]
fn cancelling_abandons_the_reply_at_once() {
    let fake = Fake::start(true, |_| {
        let mut events = vec![
            json!({"type": "response.created", "response": {"id": "r"}}),
            json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": "wait 100\n"}),
            json!({"type": "_wait", "ms": 3000}),
        ];
        events.extend(reply_events("r", "done"));
        events
    });
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let cancel = Arc::new(AtomicBool::new(false));
    let reply = ReplyBox::default();
    let mut sink = LeaveAtLine(Collect::default(), cancel.clone());
    client.respond(&request(vec![Message::user("Instruction: x")], None), &Log::none(), &cancel, &reply, &mut sink).unwrap();
    // From the line on: with the computer loaded, getting there takes its time.
    let took = now_ms() - sink.0.first.unwrap();
    assert!(took < 1500.0, "it took {took} ms");
    assert_eq!(sink.0.lines, ["wait 100"]);
    assert!(reply.chain().is_none());
}

/// The task can be stopped when its request is ready and has not gone out: then the screen does not leave the computer.
#[test]
fn a_request_cancelled_before_it_goes_out_is_not_sent() {
    let is_cancelled = AtomicBool::new(true);
    for sockets in [true, false] {
        let fake = Fake::start(sockets, |_| reply_events("r", "done"));
        let sent = || (fake.seen.socket.lock().unwrap().len(), fake.seen.http.lock().unwrap().len());
        let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
        // With the connection open, which is the shortest way out.
        assert!(ask(&client, &request(vec![Message::user("Instruction: x")], None)).0.is_ok());
        let before = sent();
        assert_eq!(before, if sockets { (1, 0) } else { (0, 1) });
        let mut sink = Collect::default();
        let next = request(vec![Message::user("Instruction: y")], None);
        client.respond(&next, &Log::none(), &is_cancelled, &ReplyBox::default(), &mut sink).unwrap();
        // It is cancelled while it connects.
        let url = Url::parse(&format!("{}/responses", fake.base)).unwrap();
        assert!(http::post_unless(&is_cancelled, &url, &[], b"{}", 1000, 1000).is_err());
        sleep_ms(100.0);
        assert_eq!((sent(), sink.lines), (before, vec![]));
    }
}

/// A client that waits 150 ms for the first word, and a reply that is accepted and takes `ms` to say it.
fn hurried(fake: &Fake, spend: Arc<Spend>) -> Arc<OpenAi> {
    let timeouts = Timeouts { silence: 150.0, gap: 5000.0, ..Timeouts::default() };
    OpenAi::tuned(Key::new("not-a-real-key").unwrap(), &fake.base, "gpt-6.1-terra", spend, Log::none(), timeouts).unwrap()
}

fn silent(ms: u64, id: &str, text: &str) -> Vec<Value> {
    let mut events = reply_events(id, text);
    events.insert(1, json!({"type": "_wait", "ms": ms}));
    events
}

/// Seen once: OpenAI accepted a request and took 20 s to say the first word. Its connection is closed before asking again, which
/// is how a reply is cancelled there, so nothing of it is run, and what it would have written is not paid.
#[test]
fn a_reply_that_does_not_start_is_asked_for_again_without_running_or_paying_it_twice() {
    for sockets in [true, false] {
        let asked = AtomicUsize::new(0);
        let fake = Fake::start(sockets, move |_| match asked.fetch_add(1, Ordering::SeqCst) {
            0 => silent(700, "resp_1", "click 1 1"),
            _ => reply_events("resp_2", "done"),
        });
        let spend = Arc::new(Spend::in_memory(0.0));
        let client = hurried(&fake, spend.clone());
        let (log, lines) = Log::memory();
        let mut sink = Collect::default();
        let r = request(vec![Message::user("Instruction: pulsa")], None);
        client.respond(&r, &log, &AtomicBool::new(false), &ReplyBox::default(), &mut sink).unwrap();
        // The first one would have ended by now.
        sleep_ms(900.0);
        assert_eq!(sink.lines, ["done"], "socket: {sockets}");
        let seen = if sockets { &fake.seen.socket } else { &fake.seen.http };
        assert_eq!(seen.lock().unwrap().len(), 2, "socket: {sockets}");
        assert!((spend.total() - (1000.0 * 2e-6 + 4000.0 * 0.1e-6 + 10.0 * 10e-6)).abs() < 1e-9, "{} (socket: {sockets})", spend.total());
        let lines = lines.lock().unwrap();
        assert!(lines.iter().any(|l| l["event"] == "request_retried" && l["reason"] == "silence"), "socket: {sockets}");
        assert_eq!(lines.iter().filter(|l| l["event"] == "response_done").count(), 1, "socket: {sockets}");
    }
}

/// With OpenAI slow for everybody, asking again and again would never get to the end.
#[test]
fn a_reply_that_does_not_start_is_asked_for_again_only_once() {
    for sockets in [true, false] {
        let fake = Fake::start(sockets, |_| silent(500, "resp_1", "done"));
        let client = hurried(&fake, Arc::new(Spend::in_memory(0.0)));
        let (result, _, sink) = ask(&client, &request(vec![Message::user("Instruction: pulsa")], None));
        result.unwrap();
        assert_eq!(sink.lines, ["done"], "socket: {sockets}");
        assert_eq!(fake.seen.socket.lock().unwrap().len() + fake.seen.http.lock().unwrap().len(), 2, "socket: {sockets}");
    }
}

/// Its first event says that it thinks, and it can take a while: it is not a request that nobody answers.
#[test]
fn a_reply_that_says_that_it_thinks_is_not_asked_for_again() {
    for sockets in [true, false] {
        let fake = Fake::start(sockets, |_| {
            let mut events = silent(500, "resp_1", "done");
            events.insert(1, json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "reasoning", "id": "rs_1"}}));
            events
        });
        let client = hurried(&fake, Arc::new(Spend::in_memory(0.0)));
        let (result, _, sink) = ask(&client, &request(vec![Message::user("Instruction: pulsa")], None));
        result.unwrap();
        assert_eq!(sink.lines, ["done"], "socket: {sockets}");
        assert_eq!(fake.seen.socket.lock().unwrap().len() + fake.seen.http.lock().unwrap().len(), 1, "socket: {sockets}");
    }
}

/// Once in all: when the socket has asked again and gives up, HTTPS waits to the end.
#[test]
fn a_silence_over_the_socket_counts_for_https_too() {
    let fake = Fake::start(true, |_| silent(3000, "resp_1", "done"));
    let timeouts = Timeouts { silence: 150.0, gap: 600.0, ..Timeouts::default() };
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = OpenAi::tuned(Key::new("not-a-real-key").unwrap(), &fake.base, "gpt-6.1-terra", spend, Log::none(), timeouts).unwrap();
    let (result, _, _) = ask(&client, &request(vec![Message::user("Instruction: pulsa")], None));
    assert_eq!(result.unwrap_err().code, "timeout");
    assert_eq!((fake.seen.socket.lock().unwrap().len(), fake.seen.http.lock().unwrap().len()), (2, 1));
}

/// The standard tier puts the requests in a queue, and asking again is going back to the end. With more effort, or with a model
/// that nobody has timed, it may think first.
#[test]
fn where_replies_queue_or_think_first_there_is_more_patience() {
    let fast = Some("fast");
    for (tier, effort, model) in [(None, "low", "gpt-6.1-terra"), (fast, "high", "gpt-6.1-terra"), (fast, "low", "another-model")] {
        let fake = Fake::start(true, |_| silent(500, "resp_1", "done"));
        let client = hurried(&fake, Arc::new(Spend::in_memory(0.0)));
        let mut r = request(vec![Message::user("Instruction: pulsa")], None);
        (r.options.tier, r.options.effort, r.options.model) = (tier.map(str::to_string), effort.to_string(), model.to_string());
        let (result, _, sink) = ask(&client, &r);
        result.unwrap();
        assert_eq!(sink.lines, ["done"], "{tier:?} {effort} {model}");
        assert_eq!(fake.seen.socket.lock().unwrap().len(), 1, "{tier:?} {effort} {model}");
    }
}

/// An abandoned response (the task ended early) costs the same: its tokens go to the cost and the log of its task,
/// over the socket and over HTTPS.
#[test]
fn an_abandoned_reply_still_counts_its_tokens() {
    for sockets in [true, false] {
        let fake = Fake::start(sockets, |_| {
            let mut events = vec![
                json!({"type": "response.created", "response": {"id": "r"}}),
                json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": "answer 56\n"}),
                json!({"type": "_wait", "ms": 600}),
            ];
            events.extend(reply_events("r", ""));
            events
        });
        let spend = Arc::new(Spend::in_memory(0.0));
        let client = client(&fake, spend.clone());
        let (log, lines) = Log::memory();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut sink = LeaveAtLine(Collect::default(), cancel.clone());
        let request = request(vec![Message::user("Instruction: x")], None);
        client.respond(&request, &log.scoped(json!({"task": 7})), &cancel, &ReplyBox::default(), &mut sink).unwrap();
        assert_eq!(sink.0.lines, ["answer 56"]);
        let started = now_ms();
        let late = loop {
            let found = lines.lock().unwrap().iter().find(|l| l["event"] == "response_done").cloned();
            if let Some(line) = found {
                break line;
            }
            assert!(now_ms() - started < 3000.0, "no response_done (socket: {sockets})");
            sleep_ms(20.0);
        };
        assert_eq!(late["late"], true);
        assert_eq!(late["task"], 7);
        assert_eq!(late["input_tokens"], 5000);
        assert!(spend.total() > 0.0, "no spending (socket: {sockets})");
    }
}

/// One that is cut or that fails half way is paid too: what it says that it cost counts, also when nobody reads it any more.
#[test]
fn a_reply_that_ends_badly_counts_its_tokens() {
    let broken = |kind: &'static str| {
        move |_: &Value| {
            vec![
                json!({"type": "response.created", "response": {"id": "r"}}),
                json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": "answer 56\n"}),
                json!({"type": "_wait", "ms": 200}),
                // What there is of the message closes first.
                json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m1", "status": "incomplete"}}),
                json!({"type": kind, "response": {"id": "r",
                    "usage": {"input_tokens": 5000, "input_tokens_details": {"cached_tokens": 4000}, "output_tokens": 10}}}),
            ]
        }
    };
    let paid = 1000.0 * 2e-6 + 4000.0 * 0.1e-6 + 10.0 * 10e-6;
    let counts = |spend: &Spend, usd: f64, which: String| {
        let started = now_ms();
        while spend.total() == 0.0 && now_ms() - started < 2000.0 {
            sleep_ms(10.0);
        }
        assert!((spend.total() - usd).abs() < 1e-9, "{which}: {}", spend.total());
    };
    for kind in ["response.incomplete", "response.failed"] {
        for (sockets, is_left) in [(true, false), (true, true), (false, false), (false, true)] {
            let fake = Fake::start(sockets, broken(kind));
            let spend = Arc::new(Spend::in_memory(0.0));
            let client = client(&fake, spend.clone());
            let cancel = Arc::new(AtomicBool::new(false));
            let mut sink = LeaveAtLine(Collect::default(), if is_left { cancel.clone() } else { Arc::default() });
            let r = request(vec![Message::user("Instruction: x")], None);
            let result = client.respond(&r, &Log::none(), &cancel, &ReplyBox::default(), &mut sink);
            assert_eq!(result.is_ok(), is_left, "{result:?}");
            counts(&spend, paid, format!("{kind} (socket: {sockets}, left: {is_left})"));
        }
        // The reflection goes at the normal tier, which costs half.
        for is_left in [false, true] {
            let fake = Fake::start(false, broken(kind));
            let spend = Arc::new(Spend::in_memory(0.0));
            let client = client(&fake, spend.clone());
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            std::thread::spawn(move || {
                sleep_ms(100.0);
                stop.store(is_left, Ordering::SeqCst);
            });
            let options = ModelOptions { tier: None, ..ModelOptions::default() };
            let r = TextRequest { options, instructions: "i".into(), input: "x".into(), images: vec![], max_output: 100 };
            assert!(client.reflect(&r, &Log::none(), &cancel).is_err());
            counts(&spend, paid / 2.0, format!("{kind} (reflection, left: {is_left})"));
        }
    }
}

/// One line, and then events that say nothing, more than a reply can have.
fn endless(event: &Value) -> Vec<Value> {
    let mut events = vec![
        json!({"type": "response.created", "response": {"id": "r"}}),
        json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": "answer 56\n"}),
        // Whoever leaves at the line has time to ask for something else.
        json!({"type": "_wait", "ms": 300}),
    ];
    events.extend(std::iter::repeat_n(event.clone(), 8_000));
    events
}

fn unheard_of() -> Value {
    json!({"type": "response.unheard_of.delta", "item_id": "m2", "delta": "x"})
}

/// Seen on 25 December 2026: OpenAI wrote one line and went on sending events without a word, for four minutes, until the
/// program was closed. Each event put the clock back to zero, so the task would have waited for ever.
#[test]
fn a_reply_that_goes_on_without_a_word_is_not_waited_for() {
    let blank = json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": " \n"});
    for (sockets, event) in [(true, unheard_of()), (false, unheard_of()), (true, blank.clone()), (false, blank)] {
        let which = format!("{} (socket: {sockets})", event["type"]);
        let fake = Fake::start(sockets, move |_| endless(&event));
        let client = hurried(&fake, Arc::new(Spend::in_memory(0.0)));
        let (result, _, sink) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
        let e = result.unwrap_err();
        assert_eq!((e.code.as_str(), sink.lines), ("endless_reply", vec!["answer 56".to_string()]), "{which}");
        assert_ne!(crate::locale::Locale::Es.message(&e.hint), e.hint, "in Spanish too");
    }
}

/// What nobody reads any more is still read to its end, which says what it cost. One that has none is paid until its connection
/// closes: there is no other way to stop it. It counts then as much as it was allowed to write.
#[test]
fn a_reply_that_is_left_and_does_not_end_is_cut() {
    let paid = 1000.0 * 2e-6 + 4000.0 * 0.1e-6 + 10.0 * 10e-6;
    let most = request(vec![], None).body(None, false)["max_output_tokens"].as_f64().unwrap_or(0.0) * 10e-6;
    for sockets in [true, false] {
        let fake = Fake::start(sockets, |body| match body.to_string().contains("Instruction: next") {
            true => reply_events("resp", "done"),
            false => endless(&unheard_of()),
        });
        let spend = Arc::new(Spend::in_memory(0.0));
        let client = client(&fake, spend.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut sink = LeaveAtLine(Collect::default(), cancel.clone());
        let [first, next] = ["first", "next"].map(|words| request(vec![Message::user(format!("Instruction: {words}"))], None));
        client.respond(&first, &Log::none(), &cancel, &ReplyBox::default(), &mut sink).unwrap();
        // The next one goes in the same connection, which stays as long as somebody waits for something in it.
        let (result, _, sink) = ask(&client, &next);
        assert!(result.is_ok() && sink.lines == ["done"], "{result:?} (socket: {sockets})");
        assert!(!sockets || fake.seen.paths.lock().unwrap().len() == 1, "it did not wait for the next one");
        let started = now_ms();
        while (fake.seen.open.load(Ordering::SeqCst) > 0 || spend.total() < paid + most) && now_ms() - started < 5000.0 {
            sleep_ms(10.0);
        }
        assert_eq!(fake.seen.open.load(Ordering::SeqCst), 0, "it is still open (socket: {sockets})");
        assert!(most > 0.0 && (spend.total() - paid - most).abs() < 1e-9, "{} (socket: {sockets})", spend.total());
    }
}

/// Nobody waits for a reflection, so nobody would see that it does not end.
#[test]
fn a_reflection_that_does_not_end_is_cut() {
    let fake = Fake::start(false, |_| endless(&unheard_of()));
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = client(&fake, spend.clone());
    let options = ModelOptions { tier: None, ..ModelOptions::default() };
    let r = TextRequest { options, instructions: "i".into(), input: "x".into(), images: vec![], max_output: 100 };
    assert_eq!(client.reflect(&r, &Log::none(), &AtomicBool::new(false)).unwrap_err().code, "endless_reply");
    // At the normal tier, half as much.
    assert!((spend.total() - 100.0 * 10e-6 / 2.0).abs() < 1e-9, "{}", spend.total());
}

/// Without a limit, one that does not end writes as much as the model can: 128,000 tokens, more than a dollar.
#[test]
fn a_reply_has_a_limit() {
    let most = |effort: &str| {
        let mut r = request(vec![], None);
        r.options.effort = effort.into();
        r.body(None, false)["max_output_tokens"].as_u64()
    };
    // What the model thinks is in it.
    assert_eq!((most("low"), most("high")), (Some(6_000), Some(25_000)));
    let usage = json!({"input_tokens": 1000, "output_tokens": 6000});
    let cut = json!({"type": "response.incomplete", "response": {"id": "r", "incomplete_details": {"reason": "max_output_tokens"}, "usage": usage}});
    for sockets in [true, false] {
        let cut = cut.clone();
        let fake = Fake::start(sockets, move |_| vec![json!({"type": "response.created", "response": {"id": "r"}}), cut.clone()]);
        let spend = Arc::new(Spend::in_memory(0.0));
        let (result, _, _) = ask(&client(&fake, spend.clone()), &request(vec![Message::user("Instruction: x")], None));
        assert_eq!(result.unwrap_err().code, "endless_reply", "socket: {sockets}");
        assert!((spend.total() - 1000.0 * 2e-6 - 6000.0 * 10e-6).abs() < 1e-9, "{} (socket: {sockets})", spend.total());
    }
}

#[test]
fn no_warm_up_right_after_a_task_request() {
    let fake = Fake::start(true, |_| reply_events("r", "done"));
    let client = client(&fake, Arc::new(Spend::in_memory(0.0)));
    let (result, _, _) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
    result.unwrap();
    let (log, lines) = Log::memory();
    client.warm_up(&ModelOptions::default(), Arc::new("instrucciones".into()), log);
    sleep_ms(200.0);
    assert!(fake.seen.http.lock().unwrap().is_empty());
    assert!(!lines.lock().unwrap().iter().any(|l| l["event"] == "prime_done"));
}

#[test]
fn the_warm_up_goes_once_and_costs_like_a_turn() {
    let fake = Fake::start(false, |_| reply_events("r", "done"));
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = client(&fake, spend.clone());
    let (log, lines) = Log::memory();
    let options = ModelOptions { effort: "none".into(), ..ModelOptions::default() };
    client.warm_up(&options, Arc::new("instrucciones".into()), log.clone());
    client.warm_up(&options, Arc::new("instrucciones".into()), log);
    for _ in 0..200 {
        if lines.lock().unwrap().iter().any(|l| l["event"] == "prime_done") {
            break;
        }
        sleep_ms(10.0);
    }
    let done: Vec<Value> = lines.lock().unwrap().iter().filter(|l| l["event"] == "prime_done").cloned().collect();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["ok"], true);
    assert!(done[0]["first_output_ms"].as_f64().is_some());
    let sent = fake.seen.http.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    // Always with low effort, which every model accepts, and with the same instructions as a task: first, in a
    // developer message with the cache point, so the task reads them from the cache.
    assert_eq!(sent[0]["reasoning"]["effort"], "low");
    assert!(sent[0].get("instructions").is_none());
    let developer = &sent[0]["input"][0];
    assert_eq!(developer["role"], "developer");
    assert_eq!(developer["content"][0]["text"], "instrucciones");
    assert_eq!(developer["content"][0]["prompt_cache_breakpoint"]["mode"], "explicit");
    // Only the fixed block goes to the cache: the synthetic image and the fill command are not written.
    assert_eq!(sent[0]["prompt_cache_options"]["mode"], "explicit");
    assert!(spend.total() > 0.0);
}

/// The reply that the user interrupts can end by itself just when the next request goes out, which then goes in the lane that it has
/// left free. When who was reading it leaves, that lane is no longer theirs: the next one would seem lost, and it would be asked for,
/// and paid, twice.
#[test]
fn a_reply_that_is_left_late_does_not_take_the_lane_of_the_next_one() {
    struct Slow(Arc<AtomicBool>);
    impl ReplySink for Slow {
        fn first(&mut self, _at: f64) {}
        fn line(&mut self, _text: String, _at: f64) {
            self.0.store(true, Ordering::SeqCst);
            sleep_ms(400.0);
        }
    }
    let fake = Fake::start(true, |body| {
        let mut events = reply_events("resp", "done\n");
        if body.to_string().contains("Instruction: next") {
            events.insert(1, json!({"type": "_wait", "ms": 1000}));
        }
        events
    });
    let spend = Arc::new(Spend::in_memory(0.0));
    let client = client(&fake, spend.clone());
    let (cancel, is_reading) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (first, stop, reads) = (client.clone(), cancel.clone(), is_reading.clone());
    let left = std::thread::spawn(move || {
        first.respond(&request(vec![Message::user("Instruction: first")], None), &Log::none(), &stop, &ReplyBox::default(), &mut Slow(reads))
    });
    while !is_reading.load(Ordering::SeqCst) || spend.total() == 0.0 {
        sleep_ms(1.0);
    }
    cancel.store(true, Ordering::SeqCst);
    let (result, _, sink) = ask(&client, &request(vec![Message::user("Instruction: next")], None));
    assert!(left.join().unwrap().is_ok());
    assert!(result.is_ok() && sink.lines == ["done"], "{result:?} {:?}", sink.lines);
    assert_eq!(fake.seen.socket.lock().unwrap().len(), 2, "each one is asked for once");
}

#[test]
fn nothing_is_sent_past_the_cap() {
    let fake = Fake::start(true, |_| reply_events("r", "done"));
    let spend = Arc::new(Spend::in_memory(0.001));
    spend.add("turn", "gpt-6.1-terra", &super::reply::Usage { input: 1000, ..Default::default() });
    let client = client(&fake, spend);
    let (result, _, _) = ask(&client, &request(vec![Message::user("Instruction: x")], None));
    assert_eq!(result.unwrap_err().code, "budget_spent");
    assert!(fake.seen.socket.lock().unwrap().is_empty());
}
