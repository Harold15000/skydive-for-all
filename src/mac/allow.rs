//! The Mac allow-list for the tests (`only_new_windows`): what the screen shows, taken from the system window list
//! (front to back, including the desktop background and icons), and checked with the same `core::allow::check` as on
//! Windows and Linux.
//!
//! - The app → allowed.
//! - A window outside the normal layer (the menu bar, the Dock, the desktop background) whose owner is in
//!   `ignored_overlays`, by the name the system gives it («Dock», «Window Server») → furniture.
//! - Everything else, by its process: its app identifier (or the executable name, if it is not an app) in
//!   `allowed_apps`, started after the app and, if it is a browser, with the tests profile (`--user-data-dir`).
//!   Safari has no command-line profile: it never counts.
//!
//! - Only normal, non-transparent windows cover what is behind them, and not the app's windows (the capsule has
//!   transparent corners).
//! - Desktop icons are a Finder window that started before the app: they do not count. Finder does not count in any
//!   folder: without reading the title, you do not know which one it shows.
//! - On Mac there is no sandbox like Omarchy's: with `sandbox_marker` nothing counts.
//!
//! It does not depend on Mac: its tests also run on the other systems (`main.rs`). What reads the system is in
//! `mac::desktop`.

use std::collections::HashMap;

use crate::core::allow::{self, Kind, NewWindows, Shown, browser_profile, unix_path_key};
use crate::core::geometry::Rect;
use crate::core::os::Os;
use crate::core::safety::{Pid, is_blocked_app};

/// Browsers by their app identifier: they only count with the tests profile. Safari and Firefox do not open with
/// `--user-data-dir`, so they never count.
const BROWSERS: [&str; 10] = [
    "com.google.chrome",
    "com.google.chrome.canary",
    "org.chromium.chromium",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "company.thebrowser.browser",
    "com.apple.safari",
    "org.mozilla.firefox",
];

/// A window on screen, as given by the system, without the title.
#[derive(Clone, Debug, PartialEq)]
pub struct MacWindow {
    pub pid: Pid,
    /// The layer: 0, the one for normal windows. The desktop background and icons go below; the menu bar, the Dock
    /// and menus go above.
    pub layer: i64,
    pub alpha: f64,
    pub bounds: Rect,
    /// The name of its owner given by the system («Calculadora», «Dock»).
    pub owner: String,
}

/// What is needed to know about a window's process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    /// Its app identifier (`com.apple.calculator`), in lowercase; if it is not an app, the executable name.
    pub name: String,
    /// When it started, in ms since 1970.
    pub started_ms: Option<f64>,
    /// Its arguments.
    pub args: Vec<String>,
}

/// Ok if everything visible in `display` belongs to the tests. `windows`, front to back.
pub fn check_with(
    own: Pid,
    display: Rect,
    gate: &NewWindows,
    windows: &[MacWindow],
    proc_of: &dyn Fn(Pid) -> Option<Proc>,
) -> Result<(), String> {
    if gate.sandbox_marker.is_some() {
        return Err("macOS has no sandbox for `sandbox_marker`".into());
    }
    let mut seen: HashMap<Pid, Option<Proc>> = HashMap::new();
    let shown: Vec<Shown> = windows
        .iter()
        .map(|w| {
            let kind = if w.pid == own {
                Kind::Allowed
            } else if w.layer != 0 && gate.overlays.contains(&w.owner) {
                Kind::Furniture
            } else {
                let p = seen.entry(w.pid).or_insert_with(|| proc_of(w.pid));
                program_kind(p.as_ref(), w, gate)
            };
            let opaque = w.layer == 0 && w.alpha >= 1.0 && w.pid != own;
            // No threads that back menus: an app's menus are windows of its own process.
            Shown { thread: 0, bounds: w.bounds, opaque, popup: false, kind }
        })
        .collect();
    allow::check(display, &shown)
}

fn program_kind(p: Option<&Proc>, w: &MacWindow, gate: &NewWindows) -> Kind {
    let what = if w.layer == 0 { w.owner.clone() } else { format!("layer {} of {}", w.layer, w.owner) };
    let Some(p) = p else {
        return Kind::Foreign(format!("? ({what})"));
    };
    let name = p.name.as_str();
    if is_blocked_app(Os::Mac, Some(name)) {
        return Kind::Foreign(format!("{name} (blocked)"));
    }
    if !gate.apps.iter().any(|a| a == name) {
        return Kind::Foreign(format!("{name} ({what})"));
    }
    if !p.started_ms.is_some_and(|t| t >= gate.since_ms) {
        return Kind::Foreign(format!("{name} ({what}), older than the app"));
    }
    if BROWSERS.contains(&name) {
        let wanted = gate.browser_profile.as_ref().map(|d| unix_path_key(&d.to_string_lossy()));
        let used = browser_profile(&p.args).map(|d| unix_path_key(&d));
        if wanted.is_none() || wanted != used {
            return Kind::Foreign(format!("{name} with another profile"));
        }
    }
    Kind::Allowed
}

/// The arguments of a process, from what `sysctl` gives with `KERN_PROCARGS2`: the number of arguments (a 32-bit
/// integer), the executable path, padding zeros and the arguments, each null-terminated; then, the environment, which
/// is not read.
pub fn parse_procargs(raw: &[u8]) -> Vec<String> {
    let Some(count) = raw.get(..4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(i32::from_ne_bytes) else {
        return Vec::new();
    };
    let rest = &raw[4..];
    let Some(path_end) = rest.iter().position(|b| *b == 0) else { return Vec::new() };
    let start = rest[path_end..].iter().position(|b| *b != 0).map_or(rest.len(), |i| path_end + i);
    rest[start..].split(|b| *b == 0).take(count.max(0) as usize).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1470.0, 956.0);
    const OWN: Pid = 99;

    fn win(pid: Pid, owner: &str, layer: i64, bounds: Rect) -> MacWindow {
        MacWindow { pid, layer, alpha: 1.0, bounds, owner: owner.into() }
    }

    fn gate() -> NewWindows {
        NewWindows {
            since_ms: 1_000_000.0,
            apps: vec!["com.apple.calculator".into(), "org.chromium.chromium".into(), "osascript".into()],
            folder: None,
            browser_profile: Some(PathBuf::from("/srv/u/tests/data/skydive-for-all/../../profile")),
            overlays: vec!["Window Server".into(), "Dock".into()],
            sandbox_marker: None,
        }
    }

    fn procs(pid: Pid) -> Option<Proc> {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
        let new = |name: &str| Proc { name: name.into(), started_ms: Some(2_000_000.0), ..Default::default() };
        match pid {
            10 => Some(new("com.apple.calculator")),
            11 => Some(Proc { started_ms: Some(500_000.0), ..new("com.apple.calculator") }),
            12 => Some(Proc { args: args(&["Chromium", "--user-data-dir=/srv/u/tests/profile/"]), ..new("org.chromium.chromium") }),
            13 => Some(Proc { args: args(&["Chromium"]), ..new("org.chromium.chromium") }),
            14 => Some(new("osascript")),
            20 => Some(Proc { started_ms: Some(1.0), ..new("com.apple.finder") }),
            21 => Some(Proc { started_ms: Some(1.0), ..new("com.apple.dock") }),
            22 => Some(Proc { started_ms: Some(1.0), ..new("com.apple.controlcenter") }),
            30 => Some(new("com.apple.safari")),
            31 => Some(new("com.apple.keychainaccess")),
            _ => None,
        }
    }

    fn check(ws: &[MacWindow]) -> Result<(), String> {
        check_with(OWN, SCREEN, &gate(), ws, &|p| procs(p))
    }

    /// The usual on a Mac: the menu bar and the Dock (in `ignored_overlays`), and at the bottom, the desktop icons
    /// (Finder) and the wallpaper (Dock).
    fn furniture() -> Vec<MacWindow> {
        vec![
            win(0, "Window Server", 24, Rect::new(0.0, 0.0, 1470.0, 33.0)),
            win(21, "Dock", 20, Rect::new(0.0, 880.0, 1470.0, 76.0)),
        ]
    }

    fn desktop() -> Vec<MacWindow> {
        vec![win(20, "Finder", -2147483603, SCREEN), win(21, "Dock", -2147483624, SCREEN)]
    }

    fn screen(front: &[MacWindow]) -> Vec<MacWindow> {
        furniture().into_iter().chain(front.iter().cloned()).chain(desktop()).collect()
    }

    #[test]
    fn a_window_of_the_battery_over_the_whole_desktop_counts() {
        // A tests curtain (osascript) covers the desktop icons; the new Calculator is in front.
        let backdrop = win(14, "osascript", 0, SCREEN);
        let calculator = win(10, "Calculator", 0, Rect::new(500.0, 300.0, 230.0, 400.0));
        assert_eq!(check(&screen(&[calculator.clone(), backdrop.clone()])), Ok(()));
        // The app capsule, in front of everything, is valid and does not cover anything.
        let capsule = win(OWN, "Skydive for All", 3, Rect::new(600.0, 40.0, 270.0, 44.0));
        assert_eq!(check(&screen(&[capsule, calculator.clone(), backdrop.clone()])), Ok(()));
        // Without the curtain, the Finder desktop icons are visible: not valid.
        let bare = check(&screen(std::slice::from_ref(&calculator))).unwrap_err();
        assert!(bare.contains("com.apple.finder (layer -2147483603 of Finder)"), "{bare}");
        // With a semi-transparent curtain, also not valid.
        let faint = MacWindow { alpha: 0.9, ..backdrop.clone() };
        assert!(check(&screen(&[calculator, faint])).is_err());
    }

    #[test]
    fn only_what_the_battery_opened_counts_as_its_own() {
        let backdrop = win(14, "osascript", 0, SCREEN);
        let front = |w: MacWindow| check(&screen(&[w, backdrop.clone()]));
        let small = Rect::new(400.0, 200.0, 600.0, 500.0);
        // A Calculator that was already open before the app, no.
        assert!(front(win(11, "Calculator", 0, small)).unwrap_err().contains("older than the app"));
        // The Chromium of the tests, with its profile (compared without «..» or the final slash), yes; another one,
        // no.
        assert_eq!(front(win(12, "Chromium", 0, small)), Ok(()));
        assert!(front(win(13, "Chromium", 0, small)).unwrap_err().contains("org.chromium.chromium with another profile"));
        // Safari never, even if it is in the list: it has no command-line profile.
        let mut with_safari = gate();
        with_safari.apps.push("com.apple.safari".into());
        let safari = check_with(OWN, SCREEN, &with_safari, &screen(&[win(30, "Safari", 0, small), backdrop.clone()]), &|p| procs(p));
        assert!(safari.unwrap_err().contains("com.apple.safari with another profile"));
        // A blocked app is reported as blocked, even if it is in the list.
        let mut with_keychain = gate();
        with_keychain.apps.push("com.apple.keychainaccess".into());
        let keychain = check_with(OWN, SCREEN, &with_keychain, &screen(&[win(31, "Keychain Access", 0, small), backdrop.clone()]), &|p| procs(p));
        assert!(keychain.unwrap_err().contains("com.apple.keychainaccess (blocked)"));
        // A process that is no longer there, neither.
        assert!(front(win(77, "x", 0, small)).unwrap_err().contains("? (x)"));
    }

    #[test]
    fn only_the_listed_owners_are_furniture() {
        let backdrop = win(14, "osascript", 0, SCREEN);
        // A menu bar icon from another app (Control Center), not in `ignored_overlays`, cuts.
        let item = win(22, "Control Center", 25, Rect::new(1300.0, 0.0, 30.0, 33.0));
        let cut = check(&[item.clone(), backdrop.clone()]).unwrap_err();
        assert!(cut.contains("com.apple.controlcenter (layer 25 of Control Center)"), "{cut}");
        let mut more = gate();
        more.overlays.push("Control Center".into());
        assert_eq!(check_with(OWN, SCREEN, &more, &[item, backdrop.clone()], &|p| procs(p)), Ok(()));
        // A list owner in the normal layer is not movable: its process is checked.
        let docked = check(&[win(21, "Dock", 0, Rect::new(0.0, 0.0, 400.0, 400.0)), backdrop]).unwrap_err();
        assert!(docked.contains("com.apple.dock (Dock)"), "{docked}");
    }

    #[test]
    fn with_a_box_nothing_counts() {
        let mut boxed = gate();
        boxed.sandbox_marker = Some(PathBuf::from("/srv/u/.sandbox"));
        let all = check_with(OWN, SCREEN, &boxed, &[win(OWN, "Skydive for All", 0, SCREEN)], &|p| procs(p));
        assert!(all.unwrap_err().contains("no sandbox"));
    }

    #[test]
    fn arguments_are_read_from_procargs() {
        let mut raw = 3i32.to_ne_bytes().to_vec();
        raw.extend_from_slice(b"/Applications/Chromium.app/Contents/MacOS/Chromium\0\0\0\0");
        raw.extend_from_slice(b"Chromium\0--user-data-dir=/b/p\0about:blank\0HOME=/x\0PATH=/y\0");
        assert_eq!(parse_procargs(&raw), ["Chromium", "--user-data-dir=/b/p", "about:blank"]);
        // More arguments than available, truncated or empty: whatever is there, without the environment.
        let mut short = 5i32.to_ne_bytes().to_vec();
        short.extend_from_slice(b"/bin/x\0x\0");
        assert_eq!(parse_procargs(&short), ["x", ""]);
        assert!(parse_procargs(b"\x01\0").is_empty());
        assert!(parse_procargs(&[]).is_empty());
        assert!(parse_procargs(&1i32.to_ne_bytes()).is_empty());
    }
}
