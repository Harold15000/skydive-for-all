//! What shows the page. The app asks for a window to what the system has, always in another process: with the settings
//! closed, nothing of this is left. Each system says which ways there are, the best first and the browser of the user last;
//! one is good when its window comes in through the door.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::Panel;
use crate::core::clock::now_ms;

/// How long a window may take to come in: the first time, a browser makes its folder.
const WAIT_MS: f64 = 12_000.0;
/// The size of the window, where it can be asked for.
pub const SIZE: (u32, u32) = (980, 700);

/// A way to show an address.
pub struct Way {
    /// For the log: a program.
    pub name: String,
    pub open: Box<dyn FnOnce(&str) -> Result<(), String>>,
    /// Brings the window to the front, once it is there. For the systems that do not do it by themselves.
    pub front: Option<Box<dyn FnOnce()>>,
    /// It ended without a window: there is nothing to wait for. A browser ends at once when it passes the address to the
    /// one that was already open, so only who knows better says it.
    pub gone: Option<Box<dyn Fn() -> bool>>,
}

impl Way {
    pub fn new(name: &str, open: impl FnOnce(&str) -> Result<(), String> + 'static) -> Way {
        Way { name: name.into(), open: Box::new(open), front: None, gone: None }
    }
}

pub struct Window {
    panel: Arc<Panel>,
    /// They are looked for each time: the user can install a browser while the app is open.
    ways: Box<dyn Fn() -> Vec<Way> + Send + Sync>,
    wait_ms: f64,
    /// Whoever asks twice gets one window.
    opening: AtomicBool,
    /// The one that worked the last time.
    good: Mutex<Option<String>>,
}

impl Window {
    pub fn new(panel: Arc<Panel>, ways: Box<dyn Fn() -> Vec<Way> + Send + Sync>) -> Arc<Window> {
        Window::with_wait(panel, ways, WAIT_MS)
    }

    pub fn with_wait(panel: Arc<Panel>, ways: Box<dyn Fn() -> Vec<Way> + Send + Sync>, wait_ms: f64) -> Arc<Window> {
        Arc::new(Window { panel, ways, wait_ms, opening: AtomicBool::new(false), good: Mutex::new(None) })
    }

    /// Opens a window without making whoever asks wait. The one that was open before closes when the new one comes in.
    pub fn open(self: &Arc<Window>) {
        if self.opening.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let started = std::thread::Builder::new().name("panel-window".into()).spawn(move || {
            if !me.show() && !me.panel.shell().is_quitting() {
                me.panel.shell().notice("The window of the settings could not be opened.");
            }
            me.opening.store(false, Ordering::SeqCst);
        });
        if started.is_err() {
            self.opening.store(false, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    pub fn is_opening(&self) -> bool {
        self.opening.load(Ordering::SeqCst)
    }

    fn show(&self) -> bool {
        let (door, log) = (&self.panel.door, self.panel.log());
        let mut ways = (self.ways)();
        let good = self.good.lock().unwrap_or_else(|e| e.into_inner()).clone();
        ways.sort_by_key(|way| Some(&way.name) != good.as_ref());
        let before = door.entered();
        let mut asked = Vec::new();
        for Way { name, open, front, gone } in ways {
            let started = now_ms();
            let address = door.invitation();
            let opened = address.clone().and_then(|address| open(&address));
            let no_use = || self.panel.shell().is_quitting() || gone.as_ref().is_some_and(|gone| gone());
            let came = opened.is_ok() && door.wait_entered(before, self.wait_ms, &no_use);
            asked.push((address.unwrap_or_default(), started, name, front));
            // The window of a slow one can come in while the next one is tried.
            let whose = asked.iter().position(|(address, ..)| came && door.came_with(address)).unwrap_or(asked.len() - 1);
            let (_, started, name, front) = &mut asked[whose];
            log.write("panel_window", json!({"with": name, "came": came, "ms": (now_ms() - *started).round(), "error": opened.err()}));
            if came {
                if let Some(front) = front.take() {
                    front();
                }
                *self.good.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.clone());
                return true;
            }
            if self.panel.shell().is_quitting() {
                break;
            }
        }
        false
    }
}

/// The arguments for a browser of the Chromium family to show an address in a window with nothing of a browser around it.
/// With a `folder` of its own it does not share anything with the browser of the user: neither the history, nor the
/// extensions, which can read any page. Without one, it says nothing that could change the browser of the user.
pub fn alone(address: &str, folder: Option<&Path>) -> Vec<String> {
    let mut args = vec![format!("--app={address}"), format!("--window-size={},{}", SIZE.0, SIZE.1)];
    if let Some(folder) = folder {
        args.push(format!("--user-data-dir={}", folder.display()));
        let quiet = [
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-crash-restore-bubble",
            "--disable-extensions",
            "--disable-default-apps",
            "--disable-sync",
            "--disable-component-update",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-features=Translate",
        ];
        args.extend(quiet.map(String::from));
        // Nothing is kept with a password here: without this, some desktops would ask for one.
        if cfg!(target_os = "linux") {
            args.push("--password-store=basic".into());
        }
    }
    args
}
