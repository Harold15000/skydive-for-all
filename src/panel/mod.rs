//! The window of the settings: a page that the app itself serves, only for this computer, at a port and behind a door of its
//! own (`door.rs`). Whoever comes in sees how the app is (`state.rs`) and changes it (`changes.rs`); what shows the page is
//! in `window.rs`. Until somebody opens it, nothing of this runs.

mod changes;
pub mod door;
mod state;
#[cfg(test)]
mod tests;
pub mod window;

use std::borrow::Cow;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use serde_json::{Value, json};

use crate::app::Shell;
use crate::companion::{self, GateState};
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::entry::Visits;
use crate::http::{Method, Request, Server};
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

const MOST_BODY: usize = 64 * 1024;
/// How long a window waits for something new before it asks again.
const POLL_MS: f64 = 25_000.0;
const JSON: &str = "application/json; charset=utf-8";

/// The page, with `{app}` where the name of the app goes, and its pieces. They say nothing of the app or of the user.
const PAGE: &str = include_str!("page/index.html");
const PIECES: [(&str, &str, &[u8]); 3] = [
    ("/panel/page.css", "text/css; charset=utf-8", include_bytes!("page/page.css")),
    ("/panel/page.js", "text/javascript; charset=utf-8", include_bytes!("page/page.js")),
    ("/panel/icon.png", "image/png", include_bytes!("../../assets/icon.png")),
];

/// The drop, by the name of its light. The app paints it, so that it is the one of the capsule, and the page only shows it.
const DROP: &str = "/panel/drop/";
/// As big as the page shows it, with a screen at 300 %.
const DROP_SIDE: f64 = 3.0 * 104.0;

/// The drop with that light, painted the first time that somebody asks for it.
fn drop_in(state: GateState) -> &'static [u8] {
    static PAINTED: [OnceLock<Vec<u8>>; GateState::ALL.len()] = [const { OnceLock::new() }; GateState::ALL.len()];
    PAINTED[state as usize].get_or_init(|| companion::picture(state, DROP_SIDE))
}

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
    me: Weak<Panel>,
    pub door: Door,
    server: Mutex<Option<Server>>,
    /// The port and the token of local control: to ask it which screens there are.
    control: (u16, String),
    shell: Arc<Shell>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    log: Log,
    visits: Visits,
    startup: Startup,
}

impl Panel {
    pub fn new(control: (u16, String), shell: Arc<Shell>, lessons: Arc<Lessons>, memory: Arc<Memory>, log: Log, startup: Startup) -> Arc<Panel> {
        Arc::new_cyclic(|me| Panel {
            me: me.clone(),
            door: Door::new(),
            server: Mutex::new(None),
            control,
            shell,
            lessons,
            memory,
            visits: Visits::new(log.clone()),
            log,
            startup,
        })
    }

    fn server(&self) -> MutexGuard<'_, Option<Server>> {
        self.server.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An address that opens the settings once. The first one opens their port, any that is free: nobody can know it before.
    /// If it were always the same, another user of the computer could have it while the app is closed, and leave in the
    /// browser of this one a page that would come out later in the place of the settings.
    pub fn invitation(&self) -> Result<String, String> {
        let mut server = self.server();
        if server.is_none() {
            if self.shell.is_quitting() {
                return Err("the app is closing".into());
            }
            let open = || {
                let listener = crate::http::listen(0)?;
                self.door.open_at(listener.local_addr()?.port());
                let me = self.me.clone();
                Server::start(listener, move |request| {
                    if let Some(panel) = me.upgrade() {
                        panel.serve(request);
                    }
                })
            };
            *server = Some(open().map_err(|e: std::io::Error| format!("no port for the settings: {e}"))?);
        }
        self.door.invitation()
    }

    /// Nobody else comes in.
    pub fn close(&self) {
        self.server().take();
    }

    pub fn shell(&self) -> &Arc<Shell> {
        &self.shell
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    /// Local control knows nothing of the keys of the panel, nor the panel of the token of local control.
    fn serve(&self, mut request: Request) {
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
        let mut seal = None;
        let (status, kind, body): (u16, &str, Cow<'static, [u8]>) = match self.answer(&mut request, path, query, &mut seal) {
            Ok(Answer::Piece(kind, bytes)) => (200, kind, bytes),
            Ok(Answer::Json(value)) => (200, JSON, value.to_string().into_bytes().into()),
            Err(w) => {
                let body = json!({"ok": false, "error": w.code, "message": w.message});
                (w.status, JSON, body.to_string().into_bytes().into())
            }
        };
        // What anybody can have says nothing, and a window asks for these two all the time.
        if status != 200 || (seal.is_some() && !["/panel/state", "/panel/screens"].contains(&path)) {
            self.visits.note("panel_request", request.method(), path, status, seal.is_some());
        }
        let shown = seal.as_deref().map(|seal| (door::SEAL, seal));
        let headers: Vec<(&str, &str)> = std::iter::once(("Content-Type", kind)).chain(HEADERS).chain(shown).collect();
        request.answer(status, &headers, &body);
    }

    /// `seal` is there once it is known who asks: a window, with its key or with a good ticket.
    fn answer(&self, request: &mut Request, path: &str, query: &str, seal: &mut Option<String>) -> Result<Answer, Wrong> {
        self.door.check_origin(request, path == "/panel")?;
        let window = self.door.who(request).map(|(number, its)| {
            *seal = Some(its);
            number
        });
        let method = request.method();
        if method == Method::Get {
            if path == "/panel" {
                return Ok(Answer::Piece("text/html; charset=utf-8", crate::brand::fill(PAGE).into_bytes().into()));
            }
            if let Some((_, kind, bytes)) = PIECES.iter().find(|(at, ..)| *at == path) {
                return Ok(Answer::Piece(kind, (*bytes).into()));
            }
            if let Some(state) = path.strip_prefix(DROP).and_then(GateState::of) {
                return Ok(Answer::Piece("application/octet-stream", drop_in(state).into()));
            }
            if path == "/panel/texts" {
                return Ok(Answer::Json(json!({"lang": ui().code(), "texts": ui().panel_texts()})));
            }
        }
        if method == Method::Post && path == "/panel/enter" {
            return self.enter(request, seal);
        }
        // From here on, only with the key of a window.
        let window = window?;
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
    fn enter(&self, request: &mut Request, seal: &mut Option<String>) -> Result<Answer, Wrong> {
        let body = body(request)?;
        let (key, its) = self.door.enter(body["ticket"].as_str().unwrap_or(""), request.peer())?;
        *seal = Some(its);
        // What somebody has changed in the file by hand counts from now on.
        if let Some(live) = self.shell.live() {
            live.reload();
        }
        // One that took longer than the app waited is here after all.
        self.shell.take_back(window::NOT_OPENED);
        // The window that was open before learns that there is a newer one.
        self.shell.touch();
        Ok(Answer::Json(json!({"key": key})))
    }
}

fn body(request: &mut Request) -> Result<Value, Wrong> {
    let text = request.text(MOST_BODY).ok_or((400, "body"))?;
    serde_json::from_str(&text).ok().filter(Value::is_object).ok_or_else(|| (400, "json").into())
}
