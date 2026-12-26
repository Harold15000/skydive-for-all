//! A fake OpenAI server on 127.0.0.1 to test the client without network or cost: Responses and transcription
//! WebSockets, and SSE over HTTP. A script decides which events to send in response to each message. Special script
//! events: `{"type": "_wait", "ms": N}` waits, `{"type": "_close"}` closes the connection, and `{"type": "_status",
//! "status": N, "body": {...}}` (HTTP only) responds with that status.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::core::clock::sleep_ms;

pub type Script = Arc<dyn Fn(&Value) -> Vec<Value> + Send + Sync>;

#[derive(Clone, Default)]
pub struct Seen {
    pub socket: Arc<Mutex<Vec<Value>>>,
    pub http: Arc<Mutex<Vec<Value>>>,
    pub authorizations: Arc<Mutex<Vec<String>>>,
    pub paths: Arc<Mutex<Vec<String>>>,
    /// WebSockets that are open now.
    pub open: Arc<AtomicUsize>,
}

/// The tests keep many made-up servers open at once: more files than the 256 that a Mac gives a process, or the 1024 of
/// many Linux. Without them, connections fail and some test waits for ever.
pub fn more_files() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: two calls of the system, with a structure of its own size.
        ONCE.call_once(|| unsafe {
            let mut limit: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < 8192 {
                limit.rlim_cur = limit.rlim_max.min(8192);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        });
    }
}

pub struct Fake {
    /// `http://127.0.0.1:PUERTO/v1`
    pub base: String,
    pub port: u16,
    pub seen: Seen,
}

impl Fake {
    /// `sockets: false` rejects WebSockets with a 404, like a server that does not support them.
    pub fn start(sockets: bool, script: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> Fake {
        more_files();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Seen::default();
        let script: Script = Arc::new(script);
        {
            let seen = seen.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (seen, script) = (seen.clone(), script.clone());
                    std::thread::spawn(move || handle(stream, sockets, &seen, &script));
                }
            });
        }
        Fake { base: format!("http://127.0.0.1:{port}/v1"), port, seen }
    }
}

/// A normal response with this text.
pub fn reply_events(id: &str, text: &str) -> Vec<Value> {
    vec![
        json!({"type": "response.created", "response": {"id": id}}),
        json!({"type": "response.output_text.delta", "item_id": "m1", "content_index": 0, "delta": text}),
        json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m1", "status": "completed"}}),
        json!({"type": "response.completed", "response": {"id": id, "model": "gpt-6.1-terra",
            "usage": {"input_tokens": 5000, "input_tokens_details": {"cached_tokens": 4000}, "output_tokens": 10}}}),
    ]
}

fn head(stream: &TcpStream) -> String {
    let mut buf = vec![0u8; 16 * 1024];
    for _ in 0..1000 {
        let n = stream.peek(&mut buf).unwrap_or(0);
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        if text.contains("\r\n\r\n") || n == 0 {
            return text;
        }
        sleep_ms(2.0);
    }
    String::new()
}

/// A WebSocket until it closes.
fn talk(mut ws: WebSocket<TcpStream>, seen: &Seen, script: &Script) {
    loop {
        match ws.read() {
            Ok(Message::Text(text)) => {
                let Ok(body) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                seen.socket.lock().unwrap().push(body.clone());
                let lane = body["stream_id"].clone();
                for mut event in script(&body) {
                    match event["type"].as_str() {
                        Some("_wait") => sleep_ms(event["ms"].as_f64().unwrap_or(0.0)),
                        Some("_close") => return,
                        _ => {
                            if event.get("stream_id").is_none() && lane.is_string() {
                                event["stream_id"] = lane.clone();
                            }
                            if ws.send(Message::Text(event.to_string().into())).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

fn handle(mut stream: TcpStream, sockets: bool, seen: &Seen, script: &Script) {
    let head = head(&stream);
    let Some(end) = head.find("\r\n\r\n") else { return };
    let head = head[..end].to_string();
    if let Some(path) = head.split_whitespace().nth(1) {
        seen.paths.lock().unwrap().push(path.to_string());
    }
    for line in head.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("authorization") {
                seen.authorizations.lock().unwrap().push(value.trim().to_string());
            }
        }
    }
    if head.to_ascii_lowercase().contains("upgrade: websocket") {
        if !sockets {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let Ok(mut ws) = tungstenite::accept(stream) else { return };
        // The transcription speaks first, and a wrong key is only known there.
        if head.contains("/realtime") {
            let wrong = json!({"type": "error", "error": {"type": "invalid_request_error", "code": "invalid_api_key"}});
            let is_wrong = head.contains("Bearer sk-wrong");
            let first = if is_wrong { wrong } else { json!({"type": "session.created", "session": {}}) };
            if ws.send(Message::Text(first.to_string().into())).is_err() || is_wrong {
                return;
            }
        }
        seen.open.fetch_add(1, Ordering::SeqCst);
        talk(ws, seen, script);
        seen.open.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    // HTTP: the header followed by `Content-Length` bytes of body.
    let mut skip = vec![0u8; end + 4];
    if stream.read_exact(&mut skip).is_err() {
        return;
    }
    let length = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case("content-length")))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    seen.http.lock().unwrap().push(body.clone());
    let events = script(&body);
    if let Some(status) = events.first().filter(|e| e["type"] == "_status") {
        let text = status["body"].to_string();
        let answer = format!(
            "HTTP/1.1 {} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            status["status"],
            text.len()
        );
        let _ = stream.write_all(answer.as_bytes());
        return;
    }
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n");
    for event in events {
        match event["type"].as_str() {
            Some("_wait") => sleep_ms(event["ms"].as_f64().unwrap_or(0.0)),
            Some("_close") => return,
            kind => {
                let chunk = format!("event: {}\ndata: {event}\n\n", kind.unwrap_or(""));
                if stream.write_all(format!("{:x}\r\n{chunk}\r\n", chunk.len()).as_bytes()).is_err() {
                    return;
                }
            }
        }
    }
    let _ = stream.write_all(b"0\r\n\r\n");
}
