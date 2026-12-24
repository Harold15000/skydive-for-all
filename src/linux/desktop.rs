//! The Linux desktop for the core: compositor windows and layers, `.desktop` apps, the captured monitor, and the
//! capsule.
//!
//! Without accessibility (AT-SPI), it is unknown what element is under the pointer or if a field is a password:
//! `target` and `focus` say «desconocido», like in Windows with an app that does not expose its tree. Password
//! managers are still blocked, by window class or by program.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use super::apps;
use super::capsule::LinCapsule;
use super::capture::LinFrames;
use super::compositor::{Compositor, Window};
use super::watch::UserWatch;
use crate::core::desktop::{AppInfo, AppLaunch, Desktop};
use crate::core::geometry::{Point, Rect};
use crate::core::os::Os;
use crate::core::safety::{ElementRef, Pid, Target, WindowStamp, is_blocked_app};
use crate::core::screen::FrameSource;
use crate::core::screens::holding;

/// The capsule's number in the window list. It does not clash with the compositor's: Hyprland gives memory addresses
/// and sway small numbers.
pub const CAPSULE_ID: u64 = u64::MAX - 7;

pub struct LinDesktop {
    frames: Arc<LinFrames>,
    compositor: Compositor,
    /// The capsule arrives later: it is created with the desktop already running.
    capsule: OnceLock<Arc<LinCapsule>>,
    own: Pid,
    /// When the session lock state was last checked, and what the result was.
    locked: Mutex<(f64, bool)>,
    /// `launch_prefix`: the command that precedes each app opened (the sandbox for the tests in Omarchy).
    launch_prefix: Option<String>,
    /// The user watcher, to listen to them while a guide waits for them.
    watch: OnceLock<Arc<UserWatch>>,
}

/// How often to re-check for a screen locker.
const LOCK_CHECK_MS: f64 = 250.0;

/// Programs that lock the session with a password (`comm`, truncated to 15 characters).
const LOCKERS: [&str; 6] = ["hyprlock", "swaylock", "gtklock", "waylock", "i3lock", "kscreenlocker_g"];

/// A screen locker is running: anything typed goes to its password field. Reads `comm`, which does not wait for
/// process memory (unlike `cmdline`).
fn screen_locked() -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        let name = e.file_name();
        let Some(pid) = name.to_str().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) else {
            return false;
        };
        std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| is_locker(&c))
    })
}

/// `comm` ends with a newline.
fn is_locker(comm: &str) -> bool {
    LOCKERS.contains(&comm.trim_end())
}

/// The program of a process: the executable name (without path), in lowercase.
fn program(pid: Pid) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let from_exe = std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let from_cmdline = || {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let first = raw.split(|b| *b == 0).next()?;
        let text = String::from_utf8_lossy(first).into_owned();
        text.rsplit('/').next().map(str::to_string)
    };
    from_exe.or_else(from_cmdline).map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty())
}

/// The app name of a window for vetoes and for the model: the class, unless the program is blocked and the class is
/// not (so a `pinentry` is seen even if its window is named differently).
fn name_of(class: &str, pid: Pid) -> Option<String> {
    let class = class.trim().to_lowercase();
    if let Some(program) = program(pid) {
        if is_blocked_app(Os::Linux, Some(&program)) && !is_blocked_app(Os::Linux, Some(&class)) {
            return Some(program);
        }
        if class.is_empty() {
            return Some(program);
        }
    }
    (!class.is_empty()).then_some(class)
}

impl LinDesktop {
    pub fn new(frames: Arc<LinFrames>, compositor: Compositor, launch_prefix: Option<String>) -> LinDesktop {
        LinDesktop {
            frames,
            compositor,
            capsule: OnceLock::new(),
            own: std::process::id(),
            locked: Mutex::new((f64::NEG_INFINITY, false)),
            launch_prefix,
            watch: OnceLock::new(),
        }
    }

    pub fn listen_with(&self, watch: Arc<UserWatch>) {
        let _ = self.watch.set(watch);
    }

    pub fn set_capsule(&self, capsule: Arc<LinCapsule>) {
        let _ = self.capsule.set(capsule);
    }

    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// Asks the compositor for a window or a monitor, which can take the pointer with it.
    fn ask<T>(&self, ask: impl FnOnce() -> T) -> T {
        match self.watch.get() {
            Some(watch) => watch.warping(ask),
            None => ask(),
        }
    }

    /// The name of the monitor at `display`.
    fn output_at(&self, display: Rect) -> Option<String> {
        self.frames.screens().into_iter().find(|s| s.monitor.rect == display).map(|s| s.monitor.id)
    }

    /// The capsule as seen by the compositor (Hyprland lists it among its layers) or where it placed itself.
    fn capsule_stamp(&self, listed: &[Window]) -> Option<WindowStamp> {
        let capsule = self.capsule.get()?;
        if !capsule.visible() {
            return None;
        }
        let bounds = listed
            .iter()
            .find(|w| w.pid == self.own && w.layer == 1 && w.class == super::capsule::NAMESPACE)
            .map(|w| w.rect)
            .unwrap_or_else(|| capsule.rect());
        Some(WindowStamp { id: CAPSULE_ID, pid: self.own, bounds, is_own: true, layer: 1 })
    }
}

impl Desktop for LinDesktop {
    fn expect_user(&self) {
        if let Some(watch) = self.watch.get() {
            watch.guiding();
        }
    }

    fn hears_user(&self) -> bool {
        self.watch.get().is_some_and(|watch| watch.hears_user())
    }

    fn target(&self, _at: Point) -> Target {
        Target::default()
    }

    fn screen_is_new(&self, gate: &crate::core::allow::NewWindows, display: Rect) -> Result<(), String> {
        if self.compositor == Compositor::Other {
            return Err("this compositor does not list the windows".into());
        }
        // The lock screen does not appear in the window list or the layer list, and it covers everything (Omarchy).
        if self.compositor.session_locked() {
            return Err("the session is locked".into());
        }
        let windows = self.compositor.windows();
        if windows.is_empty() {
            return Err("the compositor listed no windows".into());
        }
        super::allow::check(self.own, display, gate, &windows)
    }

    fn focus(&self) -> Target {
        Target::default()
    }

    fn focused_element(&self) -> Option<ElementRef> {
        None
    }

    fn display(&self) -> Rect {
        self.frames.display()
    }

    fn front_app(&self) -> Option<AppInfo> {
        let w = self.compositor.focused()?;
        Some(AppInfo { pid: w.pid, name: name_of(&w.class, w.pid) })
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        let class = self.compositor.windows().into_iter().find(|w| w.pid == pid && w.layer == 0).map(|w| w.class);
        name_of(class.as_deref().unwrap_or_default(), pid)
    }

    fn windows(&self) -> Vec<WindowStamp> {
        let listed = self.compositor.windows();
        let mut out: Vec<WindowStamp> = self.capsule_stamp(&listed).into_iter().collect();
        for w in &listed {
            // Native layers are already on top, like the capsule.
            if w.pid == self.own && w.layer != 0 {
                continue;
            }
            out.push(WindowStamp { id: w.id, pid: w.pid, bounds: w.rect, is_own: w.pid == self.own, layer: w.layer });
        }
        out
    }

    /// The compositor says which one it is: an app can have a window on each monitor.
    fn front_window(&self) -> Option<WindowStamp> {
        let w = self.compositor.focused().filter(|w| w.pid != self.own && w.layer == 0 && !w.rect.is_empty())?;
        Some(WindowStamp { id: w.id, pid: w.pid, bounds: w.rect, is_own: false, layer: w.layer })
    }

    fn owns_keyboard(&self) -> bool {
        self.compositor.focused().is_some_and(|w| w.pid == self.own)
    }

    /// With the session locked, the keyboard goes to the lock screen's password field: nothing is typed.
    fn secure_input(&self) -> bool {
        let mut l = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        if crate::core::clock::now_ms() - l.0 > LOCK_CHECK_MS {
            *l = (crate::core::clock::now_ms(), screen_locked());
        }
        l.1
    }

    fn text_of(&self, _field: &ElementRef) -> Option<String> {
        None
    }

    fn apps(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for w in self.compositor.windows() {
            if w.layer != 0 || w.pid == self.own {
                continue;
            }
            if let Some(name) = name_of(&w.class, w.pid) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        apps::find(&self.compositor, name, self.own, None)
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        self.ask(|| apps::launch(&self.compositor, app, self.launch_prefix.as_deref()))
    }

    fn find_app_on(&self, name: &str, display: Rect) -> Option<AppLaunch> {
        let monitors = self.frames.places();
        let is_there = |w: &Window| holding(&monitors, &w.rect).is_some_and(|at| monitors[at] == display);
        apps::find(&self.compositor, name, self.own, Some(&is_there))
    }

    /// A new window opens on the monitor that has the keyboard.
    fn launch_on(&self, app: &AppLaunch, display: Rect) -> Result<(), String> {
        if let (None, Some(output)) = (app.window, self.output_at(display)) {
            let _ = self.ask(|| self.compositor.focus_output(&output));
        }
        self.launch(app)
    }

    fn out_of_view(&self, app: &AppLaunch) -> Vec<u64> {
        apps::every_window(&self.compositor, app)
    }

    /// Sway opens without the keyboard a window that a rule sends to another monitor.
    fn bring_new(&self, app: &AppLaunch, known: &HashSet<u64>) {
        if let Some(window) = apps::newcomer(app, &self.compositor.windows(), known) {
            let _ = self.ask(|| self.compositor.focus_window(window));
        }
    }

    fn move_window(&self, window: u64, display: Rect) -> Result<(), String> {
        let output = self.output_at(display).ok_or("that monitor is gone")?;
        self.ask(|| self.compositor.move_to_output(window, &output))
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        apps::is_in_front(&self.compositor, app)
    }

    fn capsule_window(&self) -> Option<u64> {
        self.capsule.get().filter(|c| c.visible()).map(|_| CAPSULE_ID)
    }

    fn move_capsule_aside(&self) {
        if let Some(c) = self.capsule.get() {
            c.move_aside();
        }
    }

    fn own_pid(&self) -> Pid {
        self.own
    }

    /// Hyprland says so; it is unknown in sway.
    fn pointer(&self) -> Option<Point> {
        self.compositor.cursor()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_prefer_a_blocked_program() {
        // This same process: your program is not blocked, so it sends the class.
        let own = std::process::id();
        assert_eq!(name_of("Org.Gnome.Calculator", own).as_deref(), Some("org.gnome.calculator"));
        assert!(name_of("", own).is_some());
        assert_eq!(name_of("", 0), None);
        assert_eq!(name_of("KeePassXC", 0).as_deref(), Some("keepassxc"));
    }

    #[test]
    fn a_screen_locker_counts_as_a_password_field() {
        assert!(is_locker("hyprlock\n"));
        assert!(is_locker("swaylock\n"));
        assert!(!is_locker("hyprland\n"));
        assert!(!is_locker("hypridle\n"));
        // There is no lock screen here.
        assert!(!screen_locked());
    }
}
