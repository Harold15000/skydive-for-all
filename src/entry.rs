//! Local control: HTTP on 127.0.0.1 with a token, so that an assistant (or another program of the same user) can send
//! tasks, read how they ended and look after the lessons. The token is in the file `token` of the data folder; the app
//! creates it when it starts and `skydive-for-all ctl` reads it from there. It does not answer web pages: with an `Origin`
//! header, or another `Host`, nothing. The calls are in `docs/LOCAL-API.md`. The window of the settings is not here: it has a
//! port and a door of its own (`src/panel/`).

use std::collections::HashSet;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use crate::app::Shell;
use crate::core::clock::now_ms;
use crate::core::files::{replace_for_now, write_private};
use crate::core::geometry::Rect;
use crate::core::lessons::{Learned, Lessons};
use crate::core::log::Log;
use crate::core::memory::{Change, Memory};
use crate::core::screen::{FrameSource, capture_at, settled};
use crate::core::screens::Listed;
use crate::http::{Method, Request, Server};
use crate::panel::Panel;
use crate::panel::door::same;

pub const TOKEN_FILE: &str = "token";
/// The port, while the app is open.
const PORT_FILE: &str = "port";
/// The maximum wait time for a request at the end of a task.
pub const MOST_WAIT_S: f64 = 600.0;
pub const DEFAULT_WAIT_S: f64 = 120.0;
const MOST_BODY: usize = 64 * 1024;
/// `ctl talk`: the maximum hold time for the talk key, like `touch talk`.
const MOST_TALK_MS: f64 = 30_000.0;
/// What acts, listens or looks: with the app on hold, nobody does, whoever asks.
const NOT_ON_HOLD: [&str; 6] = ["/task", "/talk", "/hands-free", "/screen", "/windows", "/marks"];

/// The input token: random, 48 hex digits. It is another one each time the app starts: while it is closed, any user of the
/// computer can take its port, and `ctl` or the SDK would send them the one of before.
fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness for the token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn save_token(data: &Path, token: &str) -> std::io::Result<()> {
    let path = data.join(TOKEN_FILE);
    // On Windows, it cannot be replaced while somebody reads it.
    replace_for_now(&path, token.as_bytes()).or_else(|_| write_private(&path, token))
}

/// Where the app of this data folder answers. None if it is not open.
pub fn port(data: &Path) -> Option<u16> {
    std::fs::read_to_string(data.join(PORT_FILE)).ok()?.trim().parse().ok()
}

/// What the input can inspect about the system, for diagnostics and for a companion.
pub struct Looks {
    pub frames: Arc<dyn FrameSource>,
    /// App windows: title, program, rectangle in screen pixels, whether it is in front.
    pub windows: Box<dyn Fn() -> Value + Send + Sync>,
    /// System data for `/status`, such as how long the session has been without mouse or keyboard.
    pub system: Box<dyn Fn() -> Value + Send + Sync>,
}

/// What came in, for the log. Any page can ask here as many times as it wants, so of what stays outside only the first ones
/// are written.
pub struct Visits {
    log: Log,
    refused: AtomicUsize,
}

impl Visits {
    pub const MOST_REFUSED: usize = 200;

    pub fn new(log: Log) -> Visits {
        Visits { log, refused: AtomicUsize::new(0) }
    }

    /// `is_known` if whoever asked has shown a token or a key.
    pub fn note(&self, event: &str, method: Method, path: &str, status: u16, is_known: bool) {
        let refused = if is_known { 0 } else { self.refused.fetch_add(1, Ordering::Relaxed) + 1 };
        if refused <= Visits::MOST_REFUSED {
            let path: String = path.chars().take(80).collect();
            let last = (refused == Visits::MOST_REFUSED).then_some(true);
            self.log.write(event, json!({"method": method.name(), "path": path, "status": status, "no_more_refused": last}));
        }
    }
}

struct Ctx {
    port: u16,
    token: String,
    shell: Arc<Shell>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    visits: Visits,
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
    meta["image"] = json!([detail.width, detail.height]);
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
    server: Server,
    panel: Arc<Panel>,
    /// The file with the port, if it was opened for the app of a data folder.
    port_file: Option<PathBuf>,
}

fn listen(port: u16) -> Result<TcpListener, String> {
    crate::http::listen(port).map_err(|e| format!("could not open 127.0.0.1:{port}: {e}"))
}

impl Entry {
    /// At the port of the settings or, if somebody else has it (another user of the computer with the app open), at any
    /// other one. It is written down for `ctl` and the SDK: the one of the settings can be another by now.
    pub fn open(
        data: &Path,
        port: u16,
        shell: Arc<Shell>,
        lessons: Arc<Lessons>,
        memory: Arc<Memory>,
        log: Log,
        looks: Option<Looks>,
    ) -> Result<Entry, String> {
        let (listener, taken) = match listen(port) {
            Ok(listener) => (listener, None),
            Err(e) => (listen(0)?, Some(e)),
        };
        let own = listener.local_addr().map_err(|e| e.to_string())?.port();
        if let Some(error) = taken {
            log.write("entry_port", json!({"port": own, "error": error}));
        }
        let (file, token) = (data.join(PORT_FILE), new_token()?);
        let _ = std::fs::remove_file(&file);
        // The port before the token, and they are read the other way round: nobody sends the new one to the old port. Without
        // room on the disk, `ctl` does not come in; the window of the settings needs none of these files.
        if let Err(e) = write_private(&file, &own.to_string()).and_then(|()| save_token(data, &token)) {
            log.write("entry_files", json!({"error": e.to_string()}));
        }
        let mut entry = Entry::over(listener, token, shell, lessons, memory, log, looks)?;
        entry.port_file = Some(file);
        Ok(entry)
    }

    pub fn start(
        port: u16,
        token: String,
        shell: Arc<Shell>,
        lessons: Arc<Lessons>,
        memory: Arc<Memory>,
        log: Log,
        looks: Option<Looks>,
    ) -> Result<Entry, String> {
        Entry::over(listen(port)?, token, shell, lessons, memory, log, looks)
    }

    fn over(
        listener: TcpListener,
        token: String,
        shell: Arc<Shell>,
        lessons: Arc<Lessons>,
        memory: Arc<Memory>,
        log: Log,
        looks: Option<Looks>,
    ) -> Result<Entry, String> {
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let control = (port, token.clone());
        let panel = Panel::new(control, shell.clone(), lessons.clone(), memory.clone(), log.clone(), crate::panel::STARTUP);
        let ctx = Ctx { port, token, shell, lessons, memory, visits: Visits::new(log), looks };
        let server = Server::start(listener, move |request| handle(request, &ctx)).map_err(|e| e.to_string())?;
        Ok(Entry { server, panel, port_file: None })
    }

    pub fn panel(&self) -> Arc<Panel> {
        self.panel.clone()
    }

    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.server.port()
    }

    pub fn close(&mut self) {
        self.server.close();
        self.panel.close();
        if let Some(file) = self.port_file.take() {
            let _ = std::fs::remove_file(file);
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.close();
    }
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers(name).next()
}

fn error(code: &str, text: &str) -> Value {
    json!({"ok": false, "error": code, "message": text})
}

/// The wait is over and the task is not. `after` is the number to go on waiting with.
fn timed_out(text: &str, after: u64) -> Value {
    json!({"ok": false, "error": "timeout", "message": text, "after": after})
}

fn handle(mut request: Request, ctx: &Ctx) {
    let path = request.url().split('?').next().unwrap_or("").to_string();
    let reply = route(&mut request, ctx);
    let status = match &reply {
        Reply::Json(status, _) => *status,
        Reply::Jpeg(..) => 200,
    };
    ctx.visits.note("entry_request", request.method(), &path, status, !matches!(status, 401 | 403));
    match reply {
        Reply::Json(status, body) => request.answer(status, &[("Content-Type", "application/json; charset=utf-8")], body.to_string().as_bytes()),
        Reply::Jpeg(bytes, meta) => {
            request.answer(200, &[("Content-Type", "image/jpeg"), (crate::ctl::META_HEADER, &meta.to_string())], &bytes);
        }
    }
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

/// Answers when what was asked for is in place, or says that it still is not.
fn in_place(ctx: &Ctx) -> (u16, Value) {
    if ctx.shell.live().is_none_or(|live| live.is_in_place()) {
        (200, json!({"ok": true}))
    } else {
        (504, error("timeout", "It takes longer than usual: some part of the app has not changed yet."))
    }
}

fn wait_s(value: Option<f64>) -> f64 {
    value.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(DEFAULT_WAIT_S).min(MOST_WAIT_S)
}

/// What it is learning from the tasks of before would bring back what is deleted.
fn learn_no_more(ctx: &Ctx) {
    if let Some(live) = ctx.shell.live() {
        live.learn_no_more();
    }
}

fn on_hold(ctx: &Ctx, path: &str) -> Option<(u16, Value)> {
    let no = || (409, error("paused", "The app is on hold: it does not listen, look or act. POST /resume first."));
    (ctx.shell.is_paused() && NOT_ON_HOLD.contains(&path)).then(no)
}

fn route(request: &mut Request, ctx: &Ctx) -> Reply {
    if header(request, "Origin").is_some() {
        return (403, error("origin", "Local control does not answer web pages.")).into();
    }
    let host = header(request, "Host").unwrap_or("");
    let (name, port) = host.split_once(':').unwrap_or((host, "80"));
    if !["127.0.0.1", "localhost"].contains(&name) || port != ctx.port.to_string() {
        return (403, error("host", "Only through 127.0.0.1.")).into();
    }
    let authorized = header(request, "Authorization").and_then(|v| v.strip_prefix("Bearer ")).is_some_and(|t| same(t.trim(), &ctx.token));
    if !authorized {
        return (401, error("token", "The token of the data folder is missing.")).into();
    }
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    if let Some(no) = on_hold(ctx, path) {
        return no.into();
    }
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
    let method = request.method();
    let body: Value = if matches!(method, Method::Post | Method::Put) {
        let Some(text) = request.text(MOST_BODY) else {
            return (400, error("body", "The body is not UTF-8, is not all here or has more than 64 KB."));
        };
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
            // The pause can come while the text is on its way: then this has not started, or it has ended there.
            if let Some(no) = on_hold(ctx, path) {
                return no;
            }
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
        // The whole app on hold. The answer comes when nothing listens any more.
        (Method::Post, "/pause") => {
            ctx.shell.set_paused(true);
            in_place(ctx)
        }
        (Method::Post, "/resume") => {
            ctx.shell.resume();
            in_place(ctx)
        }
        (Method::Post, "/show-panel") => {
            if ctx.shell.open_panel() {
                (202, json!({"ok": true}))
            } else {
                (503, error("panel", "The window of the settings cannot be opened yet."))
            }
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
        (Method::Get, "/marks") => crate::core::brain::context::drawn(ctx.lessons.context.board().as_deref()),
        // Draws without an order and without the model, with the same lines that it writes.
        (Method::Post, "/marks") if ctx.looks.is_some() => {
            // The pause can come while the lines are on their way.
            if let Some(no) = on_hold(ctx, path) {
                return no;
            }
            let frames = &*ctx.looks.as_ref().expect("just seen").frames;
            crate::core::brain::context::draw(ctx.lessons.context.board().as_deref(), frames, &body)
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
            learn_no_more(ctx);
            if ctx.memory.remove(body.get("id").and_then(Value::as_str).unwrap_or("")) {
                (200, json!({"ok": true}))
            } else {
                (404, error("id", "There is no recipe with that id."))
            }
        }
        (Method::Post, "/app-fact") => {
            let app = body.get("app").and_then(Value::as_str).unwrap_or("").to_string();
            if text.is_empty() {
                learn_no_more(ctx);
            }
            match ctx.memory.apply(Change::Fact { app, text }, &HashSet::new(), "entry") {
                Ok(app) => (200, json!({"ok": true, "app": app})),
                Err(reason) => (400, error(reason, "The fact did not pass the check.")),
            }
        }
        // What was asked before and how it ended, which every task starts with.
        (Method::Get, "/conversation") => (200, json!({"ok": true, "conversation": ctx.memory.conversation.export()})),
        (Method::Post, "/forget") => {
            ctx.lessons.context.forget();
            match ctx.shell.live().map(|live| live.forget_asked()) {
                Some(true) => (200, json!({"ok": true})),
                Some(false) => (500, error("failed", "It could not be deleted from the disk.")),
                None => (503, error("closing", "The app is closing.")),
            }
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
    use std::io::{Read, Write};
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
        // Nor with another name.
        let from = |host: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let token = "t".repeat(48);
            s.write_all(format!("GET /status HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out[9..12].to_string()
        };
        assert_eq!(from(&format!("localhost:{port}")), "200");
        for wrong in ["127.0.0.1", "localhost", "127.0.0.1:1", "127.0.0.1:", "", &format!("evil.example:{port}"), &format!("127.0.0.1:{port}:{port}"), &format!("0127.0.0.1:{port}")] {
            assert_eq!(from(wrong), "403", "{wrong}");
        }
    }

    #[test]
    fn what_stays_outside_does_not_fill_the_log() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "v".repeat(48);
        let (log, lines) = Log::memory();
        let _entry = Entry::start(port, token.clone(), shell, Arc::new(Lessons::in_memory()), mem(), log, None).unwrap();
        let long = format!("/{}", "a".repeat(5000));
        for _ in 0..Visits::MOST_REFUSED + 20 {
            assert_eq!(call(port, "wrong", "GET", &long, "", "").0, 401);
        }
        assert_eq!(call(port, &token, "GET", "/status", "", "").0, 200);
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), Visits::MOST_REFUSED + 1);
        assert_eq!(lines[0]["path"].as_str().unwrap().len(), 80);
        assert_eq!((&lines[0]["no_more_refused"], &lines[Visits::MOST_REFUSED - 1]["no_more_refused"]), (&Value::Null, &json!(true)));
        // What it does answer is always there.
        assert_eq!((&lines.last().unwrap()["path"], &lines.last().unwrap()["status"]), (&json!("/status"), &json!(200)));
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
    fn on_hold_nobody_acts_or_looks_through_here() {
        let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        let port = free_port();
        let token = "q".repeat(48);
        let _entry = Entry::start(port, token.clone(), shell.clone(), Arc::new(Lessons::in_memory()), mem(), Log::none(), None).unwrap();
        assert_eq!(call(port, &token, "POST", "/pause", "", "").0, 200);
        assert!(shell.is_paused());
        assert_eq!(call(port, &token, "GET", "/status", "", "").1["state"]["paused"], true);
        for (method, path) in
            [("POST", "/task"), ("POST", "/talk"), ("POST", "/hands-free"), ("GET", "/screen"), ("GET", "/windows"), ("POST", "/marks")]
        {
            let (status, body) = call(port, &token, method, path, r#"{"text": "x", "ms": 5, "on": true}"#, "");
            assert_eq!((status, body["error"].as_str()), (409, Some("paused")), "{path}");
        }
        // What was learned can still be read, and the pause needs the token like the rest.
        assert_eq!(call(port, &token, "GET", "/recipes", "", "").0, 200);
        assert_eq!(call(port, "wrong", "POST", "/resume", "", "").0, 401);
        assert_eq!(call(port, &token, "POST", "/resume", "", "").0, 200);
        assert!(!shell.is_paused());
        assert_eq!(call(port, &token, "POST", "/task", r#"{"text": "x"}"#, "").0, 202);
        // Without a window to show, it says so.
        assert_eq!(call(port, &token, "POST", "/show-panel", "", "").0, 503);

        // The app goes on hold while the text of an order is on its way.
        let (mut s, text) = (TcpStream::connect(("127.0.0.1", port)).unwrap(), r#"{"text": "x"}"#);
        let head = format!("Host: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close", text.len());
        s.write_all(format!("POST /task HTTP/1.1\r\n{head}\r\n\r\n").as_bytes()).unwrap();
        crate::core::clock::sleep_ms(150.0);
        shell.set_paused(true);
        s.write_all(text.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 409") && out.contains("paused"), "{out}");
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

    /// Another user of the computer can have the app open, and so the port of the settings.
    #[test]
    fn with_the_port_taken_it_answers_at_another_one() {
        let data = std::env::temp_dir().join(format!("skydive-port-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let open_in = |data: &Path, port_in_settings: u16| {
            let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
            Entry::open(data, port_in_settings, shell, Arc::new(Lessons::in_memory()), mem(), Log::none(), None).unwrap()
        };
        let open = |port_in_settings: u16| open_in(&data, port_in_settings);
        let works = |port: u16, token: &str| call(port, token, "GET", "/status", "", "").0 == 200;
        let token = || std::fs::read_to_string(data.join(TOKEN_FILE)).unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let usual = taken.local_addr().unwrap().port();
        let mut before = {
            let entry = open(usual);
            let own = port(&data).unwrap();
            assert!(own != usual && token().len() == 48 && works(own, &token()));
            assert_eq!(entry.port(), own);
            token()
        };
        // Once closed, nobody is sent there; and with the port free, everything is as always.
        assert_eq!(port(&data), None);
        // With nowhere to write that, the settings are there all the same.
        assert!(open_in(&data.join("nowhere"), usual).panel().invitation().is_ok());
        drop(taken);
        for _ in 0..2 {
            let _entry = open(usual);
            // Whoever changes the port in the settings with the app open sends nothing to somebody else.
            assert!(port(&data) == Some(usual) && works(usual, &token()));
            // Whoever had the port while the app was closed can have been sent the one of before.
            assert!(before != token() && !works(usual, &before));
            before = token();
        }
        std::fs::remove_dir_all(&data).unwrap();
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
            std::thread::sleep(std::time::Duration::from_millis(150));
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
