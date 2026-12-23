//! The window of the settings: a page that the app itself serves, only for this computer and behind a door of its own
//! (`door.rs`). Whoever comes in sees how the app is (`state.rs`) and changes it (`changes.rs`); what shows the page is in
//! `window.rs`. While nobody has it open, nothing of this runs.

mod changes;
pub mod door;
mod state;
#[cfg(test)]
mod tests;
pub mod window;

use std::borrow::Cow;
use std::io::Read;
use std::sync::Arc;

use serde_json::{Value, json};
use tiny_http::{Header, Method, Request, Response};

use crate::app::Shell;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
#[cfg(all(target_os = "linux", not(test)))]
use crate::linux::autostart;
use crate::locale::ui;
#[cfg(all(target_os = "macos", not(test)))]
use crate::mac::autostart;
#[cfg(all(windows, not(test)))]
use crate::win::autostart;
use door::{Door, Refusal};
// The tests do not touch what the computer opens.
#[cfg(test)]
use tests::autostart;

const MOST_BODY: u64 = 64 * 1024;
/// How long a window waits for something new before it asks again.
const POLL_MS: f64 = 25_000.0;
const JSON: &str = "application/json; charset=utf-8";

/// The page, with `{app}` where the name of the app goes, and its pieces. They say nothing of the app or of the user.
const PAGE: &str = include_str!("page/index.html");
const PIECES: [(&str, &str, &[u8]); 4] = [
    ("/panel/page.css", "text/css; charset=utf-8", include_bytes!("page/page.css")),
    ("/panel/page.js", "text/javascript; charset=utf-8", include_bytes!("page/page.js")),
    ("/panel/pilot.webp", "image/webp", include_bytes!("../../assets/pilot.webp")),
    ("/panel/icon.png", "image/png", include_bytes!("../../assets/icon.png")),
];

/// The page runs only what comes from here, asks only here, and nobody can put it inside another one.
const HEADERS: [(&str, &str); 7] = [
    (
        "Content-Security-Policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'",
    ),
    ("X-Frame-Options", "DENY"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cross-Origin-Opener-Policy", "same-origin"),
    ("Cross-Origin-Resource-Policy", "same-origin"),
    // Without it the browser would send `Origin: null` from here.
    ("Referrer-Policy", "same-origin"),
    ("Cache-Control", "no-store"),
];

/// Opening with the computer, as each system does it.
#[derive(Clone, Copy)]
pub struct Startup {
    pub is_on: fn() -> bool,
    pub set: fn(bool) -> Result<(), String>,
    /// What the user has to add by hand where the desktop does not open programs by itself.
    pub by_hand: fn() -> Option<String>,
}

/// The one of this system.
pub const STARTUP: Startup = Startup { is_on: autostart::is_on, set: autostart::set, by_hand: autostart::by_hand };

/// Why something was not done: the status, a fixed code and what the page says.
#[derive(Debug, PartialEq)]
pub struct Wrong {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl Wrong {
    /// With a text of the panel.
    fn say(status: u16, code: &'static str, text: &str) -> Wrong {
        Wrong { status, code, message: ui().panel(text).to_string() }
    }
}

impl From<Refusal> for Wrong {
    fn from((status, code): Refusal) -> Wrong {
        Wrong { status, code, message: String::new() }
    }
}

enum Answer {
    Piece(&'static str, Cow<'static, [u8]>),
    Json(Value),
}

pub struct Panel {
    pub door: Door,
    port: u16,
    /// The one of local control: to ask it which screens there are.
    token: String,
    shell: Arc<Shell>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    log: Log,
    startup: Startup,
}

/// Whether a path is of the panel and not of local control.
pub fn is_here(path: &str) -> bool {
    path == "/panel" || path.starts_with("/panel/")
}

impl Panel {
    pub fn new(port: u16, token: String, shell: Arc<Shell>, lessons: Arc<Lessons>, memory: Arc<Memory>, log: Log, startup: Startup) -> Panel {
        Panel { door: Door::new(port), port, token, shell, lessons, memory, log, startup }
    }

    pub fn shell(&self) -> &Arc<Shell> {
        &self.shell
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    /// Answers a request for one of its paths. Local control knows nothing of the keys of the panel, nor the panel of the
    /// token of local control.
    pub fn serve(&self, mut request: Request) {
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
        let (status, kind, body): (u16, &str, Cow<'static, [u8]>) = match self.answer(&mut request, path, query) {
            Ok(Answer::Piece(kind, bytes)) => (200, kind, bytes),
            Ok(Answer::Json(value)) => (200, JSON, value.to_string().into_bytes().into()),
            Err(w) => {
                let body = json!({"ok": false, "error": w.code, "message": w.message});
                (w.status, JSON, body.to_string().into_bytes().into())
            }
        };
        // A window asks for these all the time.
        if status != 200 || !["/panel/state", "/panel/screens"].contains(&path) {
            self.log.write("panel_request", json!({"method": request.method().as_str(), "path": path, "status": status}));
        }
        let header = |name: &str, value: &str| Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("an ASCII header");
        let mut response = Response::from_data(body.into_owned()).with_status_code(status).with_header(header("Content-Type", kind));
        for (name, value) in HEADERS {
            response.add_header(header(name, value));
        }
        let _ = request.respond(response);
    }

    fn answer(&self, request: &mut Request, path: &str, query: &str) -> Result<Answer, Wrong> {
        self.door.check_origin(request, path == "/panel")?;
        let method = request.method().clone();
        if method == Method::Get {
            if path == "/panel" {
                return Ok(Answer::Piece("text/html; charset=utf-8", crate::brand::fill(PAGE).into_bytes().into()));
            }
            if let Some((_, kind, bytes)) = PIECES.iter().find(|(at, ..)| *at == path) {
                return Ok(Answer::Piece(kind, (*bytes).into()));
            }
            if path == "/panel/texts" {
                return Ok(Answer::Json(json!({"lang": ui().code(), "texts": ui().panel_texts()})));
            }
        }
        if method == Method::Post && path == "/panel/enter" {
            return self.enter(request);
        }
        // From here on, only with the key of a window.
        let window = self.door.who(request)?;
        match (method, path) {
            (Method::Get, "/panel/state") => {
                let after = query.strip_prefix("after=").and_then(|v| v.parse::<u64>().ok());
                let now = self.door.waiting(window, || self.shell.shown(after, POLL_MS));
                Ok(Answer::Json(self.state(window, now)?))
            }
            (Method::Get, "/panel/memory") => Ok(Answer::Json(self.learned())),
            (Method::Get, "/panel/screens") => Ok(Answer::Json(json!({"screens": self.screens()}))),
            (Method::Post, "/panel/change") => {
                let body = body(request)?;
                let what = body["what"].as_str().unwrap_or("");
                let said = self.change(what, &body["value"])?;
                let note = said.map_or("", |text| ui().panel(text));
                Ok(Answer::Json(json!({"ok": true, "message": note, "state": self.state(window, self.shell.shown(None, 0.0))?})))
            }
            (Method::Get | Method::Post, _) => Err((404, "route").into()),
            _ => Err((405, "method").into()),
        }
    }

    /// The ticket of the app for the key of a window.
    fn enter(&self, request: &mut Request) -> Result<Answer, Wrong> {
        let body = body(request)?;
        let peer = request.remote_addr().copied();
        let key = self.door.enter(body["ticket"].as_str().unwrap_or(""), peer.as_ref())?;
        // What somebody has changed in the file by hand counts from now on.
        if let Some(live) = self.shell.live() {
            live.reload();
        }
        // The window that was open before learns that there is a newer one.
        self.shell.touch();
        Ok(Answer::Json(json!({"key": key})))
    }
}

fn body(request: &mut Request) -> Result<Value, Wrong> {
    let mut text = String::new();
    let read = request.as_reader().take(MOST_BODY + 1).read_to_string(&mut text);
    if read.is_err() || text.len() as u64 > MOST_BODY {
        return Err((400, "body").into());
    }
    serde_json::from_str(&text).ok().filter(Value::is_object).ok_or_else(|| (400, "json").into())
}
