//! Local control: HTTP on 127.0.0.1 with a token, so that an assistant (or another program of the same user) can send
//! tasks, read how they ended and look after the lessons. The token is in the file `token` of the data folder; the app
//! creates it when it starts and `skydive-for-all ctl` reads it from there. It does not answer web pages: with an `Origin`
//! header, or another `Host`, nothing. The calls are in `docs/LOCAL-API.md`.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::app::Shell;
use crate::core::clock::now_ms;
use crate::core::files::write_private;
use crate::core::geometry::Rect;
use crate::core::lessons::{Learned, Lessons};
use crate::core::log::Log;
use crate::core::memory::{Change, Memory};
use crate::core::screen::{FrameSource, capture_at, settled};
use crate::core::screens::Listed;

pub const TOKEN_FILE: &str = "token";
/// The maximum wait time for a request at the end of a task.
pub const MOST_WAIT_S: f64 = 600.0;
pub const DEFAULT_WAIT_S: f64 = 120.0;
const MOST_BODY: u64 = 64 * 1024;
/// `ctl talk`: the maximum hold time for the talk key, like `touch talk`.
const MOST_TALK_MS: f64 = 30_000.0;

/// The input token: reads it from the data folder, or creates it (random, 48 hex digits).
pub fn token(data: &Path) -> Result<String, String> {
    let path = data.join(TOKEN_FILE);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let text = text.trim().to_string();
        if text.len() >= 32 {
            return Ok(text);
        }
    }
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness for the token: {e}"))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    write_private(&path, &token).map_err(|e| format!("could not save the token: {e}"))?;
    Ok(token)
}

/// Compares without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What the input can inspect about the system, for diagnostics and for a companion.
pub struct Looks {
    pub frames: Arc<dyn FrameSource>,
    /// App windows: title, program, rectangle in screen pixels, whether it is in front.
    pub windows: Box<dyn Fn() -> Value + Send + Sync>,
    /// System data for `/status`, such as how long the session has been without mouse or keyboard.
    pub system: Box<dyn Fn() -> Value + Send + Sync>,
}

struct Ctx {
    port: u16,
    token: String,
    shell: Arc<Shell>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    log: Log,
    looks: Option<Looks>,
}

enum Reply {
    Json(u16, Value),
    /// An image, with its geometry in the `X-the app` header.
    Jpeg(Vec<u8>, Value),
}

impl From<(u16, Value)> for Reply {
    fn from((status, body): (u16, Value)) -> Reply {
        Reply::Json(status, body)
    }
}

/// The capture of the screen where the user is. None if the app may not see that one.
fn at_user(frames: &Arc<dyn FrameSource>) -> Option<Arc<dyn FrameSource>> {
    let mut screens = frames.screens();
    if screens.is_empty() {
        return Some(frames.clone());
    }
    let here = frames.user_on();
    let at = screens.iter().position(|s| Some(&s.monitor.id) == here.as_ref()).unwrap_or(0);
    screens.swap_remove(at).frames
}

/// What is visible now, or a crop in screen pixels at full resolution. Wakes the capture and waits for a new image. With
/// several screens, the one where the user is, or the one that has the crop.
fn picture(frames: &Arc<dyn FrameSource>, region: Option<Rect>) -> Result<(Vec<u8>, Value), (u16, Value)> {
    let frames = match region {
        Some(r) => capture_at(frames, r).ok_or((400, error("region", "That region is not on a screen that the app may see.")))?,
        None => at_user(frames).ok_or((403, error("screen", "The user is on a screen that the app may not see.")))?,
    };
    frames.wake();
    let asked = now_ms();
    let frame = settled(&*frames, asked, None, 3000.0, &|| false)
        .or_else(|| frames.latest())
        .ok_or((503, error("screen", "There is no image of the screen yet.")))?;
    let g = frame.geometry;
    let mut meta = json!({
        "display": [g.display.x, g.display.y, g.display.w, g.display.h],
        "image": [g.width, g.height],
        "age_ms": (now_ms() - frame.captured_at).round(),
    });
    let Some(r) = region else { return Ok((frame.jpeg().to_vec(), meta)) };
    let (sx, sy) = (g.scale_x(), g.scale_y());
    let detail = frame
        .detail((r.x - g.display.x) / sx, (r.y - g.display.y) / sy, r.w / sx, r.h / sy)
        .map_err(|e| (400, error("region", &format!("That region is not valid: {e}."))))?;
    let d = detail.region;
    meta["region"] = json!([g.display.x + d.x * sx, g.display.y + d.y * sy, d.w * sx, d.h * sy]);
    Ok((detail.jpeg, meta))
}

/// The monitors, in the order the app numbers them. Their corner is in the coordinates of the desktop, like the rectangles of
/// the windows, and their size in physical pixels.
fn screens(frames: &dyn FrameSource) -> Vec<Value> {
    let one = |s: Listed| {
        let m = s.monitor;
        json!({
            "id": m.id, "name": m.name, "place": s.place, "x": m.rect.x, "y": m.rect.y,
            "width": m.width, "height": m.height, "scale": m.scale, "pointer": s.has_user, "seen": s.is_seen,
        })
    };
    frames.listed().into_iter().map(one).collect()
}

pub struct Entry {
    server: Arc<Server>,
    closed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Entry {
    pub fn start(
        port: u16,
        token: String,
        shell: Arc<Shell>,
        lessons: Arc<Lessons>,
        memory: Arc<Memory>,
        log: Log,
        looks: Option<Looks>,
    ) -> Result<Entry, String> {
        let server = Arc::new(Server::http(("127.0.0.1", port)).map_err(|e| format!("could not open 127.0.0.1:{port}: {e}"))?);
        let closed = Arc::new(AtomicBool::new(false));
        let ctx = Arc::new(Ctx { port, token, shell, lessons, memory, log, looks });
        let (srv, done) = (server.clone(), closed.clone());
        let thread = std::thread::Builder::new()
            .name("control".into())
            .spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    match srv.recv_timeout(Duration::from_millis(500)) {
                        Ok(Some(request)) => {
                            let ctx = ctx.clone();
                            // A request waiting for the end of a task does not block others (status, stop).
                            let _ = std::thread::Builder::new().name("control-request".into()).spawn(move || handle(request, &ctx));
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Entry { server, closed, thread: Some(thread) })
    }

    pub fn close(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.server.unblock();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.close();
    }
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

fn error(code: &str, text: &str) -> Value {
    json!({"ok": false, "error": code, "message": text})
}

/// The wait is over and the task is not. `after` is the number to go on waiting with.
fn timed_out(text: &str, after: u64) -> Value {
    json!({"ok": false, "error": "timeout", "message": text, "after": after})
}

fn handle(mut request: Request, ctx: &Ctx) {
    let reply = route(&mut request, ctx);
    let path = request.url().split('?').next().unwrap_or("").to_string();
    let status = match &reply {
        Reply::Json(status, _) => *status,
        Reply::Jpeg(..) => 200,
    };
    ctx.log.write("entry_request", json!({"method": request.method().as_str(), "path": path, "status": status}));
    let header = |name: &str, value: &str| Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("an ASCII header");
    let _ = match reply {
        Reply::Json(status, body) => request.respond(
            Response::from_string(body.to_string())
                .with_status_code(status)
                .with_header(header("Content-Type", "application/json; charset=utf-8")),
        ),
        Reply::Jpeg(bytes, meta) => request.respond(
            Response::from_data(bytes).with_header(header("Content-Type", "image/jpeg")).with_header(header(crate::ctl::META_HEADER, &meta.to_string())),
        ),
    };
    if path == "/quit" && status == 200 {
        ctx.shell.quit();
    }
}

fn region(query: &str) -> Option<Rect> {
    let n = |k: &str| query_value(query, k).and_then(|v| v.parse::<f64>().ok());
    Some(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?))
}

fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn wait_s(value: Option<f64>) -> f64 {
    value.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(DEFAULT_WAIT_S).min(MOST_WAIT_S)
}

fn route(request: &mut Request, ctx: &Ctx) -> Reply {
    if header(request, "Origin").is_some() {
        return (403, error("origin", "Local control does not answer web pages.")).into();
    }
    let host_ok = header(request, "Host").is_some_and(|h| h == format!("127.0.0.1:{}", ctx.port) || h == format!("localhost:{}", ctx.port));
    if !host_ok {
        return (403, error("host", "Only through 127.0.0.1.")).into();
    }
    let authorized = header(request, "Authorization").and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|t| same(t.trim(), &ctx.token));
    if !authorized {
        return (401, error("token", "The token of the data folder is missing.")).into();
    }
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    match (request.method(), path, &ctx.looks) {
        (Method::Get, "/screen", Some(looks)) => {
            return match picture(&looks.frames, region(query)) {
                Ok((bytes, meta)) => Reply::Jpeg(bytes, meta),
                Err(e) => e.into(),
            };
        }
        (Method::Get, "/screens", Some(looks)) => return (200, json!({"ok": true, "screens": screens(&*looks.frames)})).into(),
        (Method::Get, "/windows", Some(looks)) => return(200, json!({"ok": true, "windows": (looks.windows)()})).into(),
        (Method::Get, "/status", looks) => {
            let mut state = ctx.shell.status();
            if let Some(looks) = looks {
                state["system"] = (looks.system)();
            }
            return (200, json!({"ok": true, "state": state})).into();
        }
        _ => {}
    }
    commands(request, ctx).into()
}

fn commands(request: &mut Request, ctx: &Ctx) -> (u16, Value) {
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let method = request.method().clone();
    let body: Value = if matches!(method, Method::Post | Method::Put) {
        let mut text = String::new();
        if request.as_reader().take(MOST_BODY).read_to_string(&mut text).is_err() {
            return (400, error("body", "The body is not UTF-8."));
        }
        if text.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => return (400, error("json", "The body is not JSON.")),
            }
        }
    } else {
        Value::Null
    };
    let text = body.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
    match (method, path) {
        // Exits after responding (in `handle`).
        (Method::Post, "/quit") => (200, json!({"ok": true})),
        (Method::Post, "/task") => {
            if text.is_empty() {
                return (400, error("text", "The text of the task is missing."));
            }
            let after = ctx.shell.last_run();
            ctx.shell.submit(&text);
            if !body.get("wait").and_then(Value::as_bool).unwrap_or(false) {
                return (202, json!({"ok": true, "after": after}));
            }
            let wait = wait_s(body.get("max_s").and_then(Value::as_f64));
            match ctx.shell.wait_result(after, wait * 1000.0) {
                Some(result) => (200, json!({"ok": true, "result": result})),
                None => (504, timed_out("The task goes on; ask for its end with /result.", after)),
            }
        }
        (Method::Get, "/result") => {
            let after = query_value(query, "after").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let wait = wait_s(query_value(query, "max_s").and_then(|v| v.parse::<f64>().ok()));
            match ctx.shell.wait_result(after, wait * 1000.0) {
                Some(result) => (200, json!({"ok": true, "result": result})),
                None => (504, timed_out("No newer task has ended yet.", after)),
            }
        }
        (Method::Post, "/stop") => {
            ctx.shell.stop();
            (200, json!({"ok": true}))
        }
        (Method::Post, "/talk") => {
            let ms = body.get("ms").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
            if ms <= 0.0 || ms > MOST_TALK_MS {
                return (400, error("ms", "ms is needed, from 1 to 30000."));
            }
            if ctx.shell.talk_for(ms) {
                (202, json!({"ok": true, "after": ctx.shell.last_run()}))
            } else {
                (403, error("voice", "Only with test_voice: with the real microphone it would record what people say."))
            }
        }
        (Method::Post, "/hands-free") => {
            let Some(on) = body.get("on").and_then(Value::as_bool) else {
                return (400, error("on", "on is needed: true or false."));
            };
            if ctx.shell.hands_free_for_test(on) {
                (202, json!({"ok": true, "after": ctx.shell.last_run()}))
            } else {
                (403, error("voice", "Only with test_voice: with the real microphone it would record what people say."))
            }
        }
        (Method::Post, "/resume") => {
            ctx.shell.resume();
            (200, json!({"ok": true}))
        }
        (Method::Get, "/lessons") => (200, json!({"ok": true, "lessons": ctx.lessons.text(), "length": ctx.lessons.length()})),
        (Method::Post, "/lessons") => {
            let learned = match ctx.lessons.learn(&text) {
                Learned::Kept => "kept",
                Learned::Cut => "kept_cut",
                Learned::Full => "full",
                Learned::Known => "known",
            };
            (200, json!({"ok": learned != "full", "outcome": learned}))
        }
        (Method::Put, "/lessons") => {
            if ctx.lessons.rewrite(&text) {
                (200, json!({"ok": true}))
            } else {
                (400, error("length", "The lessons are over the limit."))
            }
        }
        // What is learned: a companion reads it, adds recipes («teach it to do X») and removes what is not useful.
        // Its own goes through the same check as the reflection's.
        (Method::Get, "/recipes") => (200, json!({"ok": true, "memory": ctx.memory.export()})),
        (Method::Post, "/recipe") => {
            let field = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let list = |key: &str| -> Vec<String> {
                let items = body.get(key).and_then(Value::as_array);
                items.map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
            };
            let id = Some(field("id")).filter(|i| !i.is_empty());
            let change = Change::Recipe {
                id,
                when: field("when"),
                said: field("said"),
                app: field("app"),
                steps: list("steps"),
                avoid: list("avoid"),
            };
            match ctx.memory.apply(change, &HashSet::new(), "entry") {
                Ok(id) => (200, json!({"ok": true, "id": id})),
                Err(reason) => (400, error(reason, "The recipe did not pass the check: something is missing, or it has emails, long numbers or values in a URL.")),
            }
        }
        (Method::Post, "/recipe/delete") => {
            if ctx.memory.remove(body.get("id").and_then(Value::as_str).unwrap_or("")) {
                (200, json!({"ok": true}))
            } else {
                (404, error("id", "There is no recipe with that id."))
            }
        }
        (Method::Post, "/app-fact") => {
            let app = body.get("app").and_then(Value::as_str).unwrap_or("").to_string();
            match ctx.memory.apply(Change::Fact { app, text }, &HashSet::new(), "entry") {
                Ok(app) => (200, json!({"ok": true, "app": app})),
                Err(reason) => (400, error(reason, "The fact did not pass the check.")),
            }
        }
        // What was asked before and how it ended, which every task starts with.
        (Method::Get, "/conversation") => (200, json!({"ok": true, "conversation": ctx.memory.conversation.export()})),
        (Method::Post, "/forget") => {
            ctx.memory.conversation.clear();
            (200, json!({"ok": true}))
        }
        (Method::Post, "/memory") => match body.get("enabled").and_then(Value::as_bool) {
            Some(on) => {
                ctx.memory.set_enabled(on);
                (200, json!({"ok": true, "enabled": on}))
            }
            None => (400, error("enabled", "enabled is needed: true or false.")),
        },
        _ => (404, error("route", "Unknown route.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::captures::{Captures, Displays};
    use crate::core::event::{Event, EventKind};
    use crate::core::screen::{Bgra, Frame};
    use crate::core::screens::{Monitor, Rules, Seen};
    use crate::core::testkit::Several;
    use std::io::Write;
    use std::net::TcpStream;

    fn call(port: u16, token: &str, method: &str, path: &str, body: &str, extra: &str) -> (u16, Value) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out[9..12].parse().unwrap();
        let json = out.split_once("\r\n\r\n").map(|(_, b)| serde_json::from_str(b).unwrap_or(Value::Null)).unwrap();
        (status, json)
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn needs_the_token_and_no_origin() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let _entry = Entry::start(port, "t".repeat(48), shell, Arc::new(Lessons::in_memory()), mem(), Log::none(), None).unwrap();
        assert_eq!(call(port, "wrong", "GET", "/status", "", "").0, 401);
        assert_eq!(call(port, &"t".repeat(48), "GET", "/status", "", "Origin: http://evil.example\r\n").0, 403);
        let (status, body) = call(port, &"t".repeat(48), "GET", "/status", "", "");
        assert_eq!(status, 200);
        assert_eq!(body["state"]["phase"], "ready");
        assert_eq!(call(port, &"t".repeat(48), "GET", "/nothing", "", "").0, 404);
    }

    #[test]
    fn the_talk_key_is_pressed_only_with_a_test_voice() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "h".repeat(48);
        let _entry = Entry::start(port, token.clone(), shell.clone(), Arc::new(Lessons::in_memory()), mem(), Log::none(), None).unwrap();
        assert_eq!(call(port, &token, "POST", "/talk", r#"{"ms": 500}"#, "").0, 403);
        // Hands-free too: it would open the microphone for real.
        assert_eq!(call(port, &token, "POST", "/hands-free", r#"{"on": true}"#, "").0, 403);
        shell.set_test_voice(true);
        assert_eq!(call(port, &token, "POST", "/talk", r#"{"ms": 0}"#, "").0, 400);
        assert_eq!(call(port, &token, "POST", "/talk", r#"{"ms": 50}"#, "").0, 202);
        assert_eq!(call(port, &token, "POST", "/hands-free", r#"{"on": "yes"}"#, "").0, 400);
        assert_eq!(call(port, &token, "POST", "/hands-free", r#"{"on": false}"#, "").0, 202);
    }

    #[test]
    fn the_screen_comes_whole_or_in_part() {
        use crate::core::testkit::Frames;
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "p".repeat(48);
        // A 2560×1440 screen at x=-2560: the model image is 1280×720.
        let display = Rect::new(-2560.0, 0.0, 2560.0, 1440.0);
        let frame = Frame::from_capture(Bgra::filled(2560, 1440, 10, 20, 30), display, now_ms());
        let frames = Arc::new(Frames(std::sync::Mutex::new(Some(Arc::new(frame)))));
        let looks = Looks { frames, windows: Box::new(|| json!([])), system: Box::new(|| json!({"idle_ms": 5})) };
        let _entry = Entry::start(port, token.clone(), shell, Arc::new(Lessons::in_memory()), mem(), Log::none(), Some(looks)).unwrap();
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
            s.write_all(req.as_bytes()).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8_lossy(&out[..split]).to_string(), out[split + 4..].to_vec())
        };
        let (head, body) = get("/screen");
        assert!(head.contains("image/jpeg"), "{head}");
        assert_eq!(&body[..2], &[0xFF, 0xD8], "a JPEG");
        assert!(head.contains("\"image\":[1280,720]"), "{head}");
        let (head, _) = get("/screen?x=-2000&y=100&w=400&h=200");
        assert!(head.contains("\"region\":[-2000.0,100.0,400.0,200.0]"), "{head}");
        let (_, body) = get("/status");
        let state: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(state["state"]["system"]["idle_ms"], 5);
    }

    /// `left`, `main` (with the pointer) and `right`, which the user keeps for themselves.
    fn two_of(three: Arc<Several>) -> Arc<dyn FrameSource> {
        struct Desk(Arc<Several>);
        impl Displays for Desk {
            fn monitors(&self) -> Vec<Monitor> {
                self.0.all.lock().unwrap().iter().map(|s| s.monitor.clone()).collect()
            }
            fn user_on(&self) -> Option<String> {
                self.0.user_on()
            }
            fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
                self.0.one(&monitor.id)
            }
        }
        let captures = Captures::new(Box::new(Desk(three)));
        captures.obey(Arc::new(|| Rules { seen: Seen::parse("left, main"), ..Rules::default() }));
        Arc::new(captures)
    }

    #[test]
    fn the_screens_are_listed() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "s".repeat(48);
        let looks = Looks { frames: two_of(Several::three()), windows: Box::new(|| json!([])), system: Box::new(|| json!({})) };
        let _entry = Entry::start(port, token.clone(), shell, Arc::new(Lessons::in_memory()), mem(), Log::none(), Some(looks)).unwrap();
        let (status, body) = call(port, &token, "GET", "/screens", "", "");
        assert_eq!((status, &body["ok"]), (200, &json!(true)));
        let left = json!({
            "id": "left", "name": "Monitor left", "place": "left", "x": -400.0, "y": -40.0,
            "width": 800, "height": 480, "scale": 2.0, "pointer": false, "seen": true,
        });
        assert_eq!(body["screens"][0], left);
        let short = |i: usize| ["id", "pointer", "seen"].map(|key| body["screens"][i][key].clone());
        assert_eq!(short(1), [json!("main"), json!(true), json!(true)]);
        assert_eq!(short(2), [json!("right"), json!(false), json!(false)]);
    }

    #[test]
    fn a_region_is_of_the_screen_that_holds_it() {
        let several = Several::three();
        let left = several.one("left");
        let whole = Bgra::filled(left.monitor.width, left.monitor.height, 10, 20, 30);
        *left.image.lock().unwrap() = Some(Arc::new(Frame::from_capture(whole, left.monitor.rect, now_ms())));
        let frames = two_of(several);
        let area =|x, y, w, h| Some(Rect::new(x, y, w, h));
        let shown = |region| picture(&frames, region).map(|(_, meta)| meta["display"].clone());
        assert_eq!(shown(None).unwrap(), json!([0.0, 0.0, 400.0, 200.0]), "without one, where the user is");
        assert_eq!(shown(area(-300.0, 0.0, 100.0, 50.0)).unwrap(), json!([-400.0, -40.0, 400.0, 240.0]));
        for elsewhere in [area(450.0, 10.0, 50.0, 50.0), area(5000.0, 0.0, 10.0, 10.0)] {
            let (status, body) = shown(elsewhere).unwrap_err();
            assert_eq!((status, &body["error"]), (400, &json!("region")), "off limits or out of the desktop");
        }
    }

    #[test]
    fn with_the_user_on_a_screen_that_is_off_limits_there_is_no_picture() {
        let several = Several::three();
        *several.here.lock().unwrap() = "right".into();
        let asked = now_ms();
        let (status, body) = picture(&two_of(several.clone()), None).unwrap_err();
        assert_eq!((status, &body["error"]), (403, &json!("screen")));
        // Also if it is the only one that is left.
        several.unplug("left");
        several.unplug("main");
        assert_eq!(picture(&two_of(several), None).unwrap_err().0, 403);
        assert!(now_ms() - asked < 1_000.0, "there is nothing to wait for");
    }

    #[test]
    fn lessons_are_read_and_written() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let lessons = Arc::new(Lessons::in_memory());
        let token = "k".repeat(48);
        let _entry = Entry::start(port, token.clone(), shell, lessons.clone(), mem(), Log::none(), None).unwrap();
        let (_, body) = call(port, &token, "POST", "/lessons", r#"{"text": "In Calculator, Esc clears"}"#, "");
        assert_eq!(body["outcome"], "kept");
        assert_eq!(call(port, &token, "POST", "/lessons", r#"{"text": "In Calculator, Esc clears"}"#, "").1["outcome"], "known");
        assert_eq!(call(port, &token, "GET", "/lessons", "", "").1["lessons"], "- In Calculator, Esc clears");
        assert_eq!(call(port, &token, "PUT", "/lessons", r#"{"text": "one\ntwo"}"#, "").0, 200);
        assert_eq!(lessons.text(), "- one\n- two");
    }

    fn mem() -> Arc<Memory> {
        Arc::new(Memory::in_memory(crate::core::os::Os::Windows))
    }

    #[test]
    fn an_assistant_teaches_and_prunes_recipes() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "m".repeat(48);
        let memory = mem();
        let _entry = Entry::start(port, token.clone(), shell, Arc::new(Lessons::in_memory()), memory.clone(), Log::none(), None).unwrap();
        let recipe = r#"{"when": "play a video about {topic} on YouTube", "said": "pon un vídeo de {tema} en YouTube", "app": "chrome",
            "steps": ["key ctrl+l", "type youtube.com/results?search_query={topic}\\n"]}"#;
        let (status, body) = call(port, &token, "POST", "/recipe", recipe, "");
        assert_eq!(status, 200, "{body}");
        let id = body["id"].as_str().unwrap().to_string();
        assert_eq!(memory.search("pon un video de gatos en youtube", None, &[]).recipes[0].id, id);
        // The same check as the reflection: an email does not enter.
        let (status, body) = call(port, &token, "POST", "/recipe", r#"{"when": "write", "steps": ["type ana@example.org"]}"#, "");
        assert_eq!((status, body["error"].as_str()), (400, Some("email")));
        let fact = r#"{"app": "Chrome", "text": "ctrl+l goes to the address bar"}"#;
        assert_eq!(call(port, &token, "POST", "/app-fact", fact, "").0, 200);
        assert_eq!(memory.fact_for("chrome").as_deref(), Some("ctrl+l goes to the address bar"));
        let (_, all) = call(port, &token, "GET", "/recipes", "", "");
        assert_eq!(all["memory"]["recipes"][0]["when"], "play a video about {topic} on YouTube");
        assert_eq!(all["memory"]["recipes"][0]["said"], "pon un vídeo de {tema} en YouTube");
        assert_eq!(all["memory"]["app_facts"][0]["app"], "chrome");
        assert_eq!(call(port, &token, "POST", "/memory", r#"{"enabled": false}"#, "").0, 200);
        assert!(!memory.is_enabled());
        assert_eq!(call(port, &token, "POST", "/recipe/delete", &format!("{{\"id\": \"{id}\"}}"), "").0, 200);
        assert_eq!(call(port, &token, "POST", "/recipe/delete", &format!("{{\"id\": \"{id}\"}}"), "").0, 404);
        assert_eq!(memory.recipe_count(), 0);
    }

    #[test]
    fn a_result_waits_for_a_newer_task() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "r".repeat(48);
        let _entry = Entry::start(port, token.clone(), shell.clone(), Arc::new(Lessons::in_memory()), mem(), Log::none(), None).unwrap();
        shell.event(&Event::new(EventKind::Instruction, 4).note("old"));
        shell.event(&Event::new(EventKind::Finished, 4));
        let ender = shell.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            ender.event(&Event::new(EventKind::Instruction, 7).note("new"));
            ender.event(&Event::new(EventKind::FinishedUnverified, 7).note("Sent"));
        });
        let (status, body) = call(port, &token, "GET", "/result?after=4&max_s=5", "", "");
        t.join().unwrap();
        assert_eq!(status, 200);
        assert_eq!(body["result"]["run"], 7);
        assert_eq!(body["result"]["end"], "finished_unverified");
    }
}
