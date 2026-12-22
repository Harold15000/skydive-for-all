//! The allow list for the tests on Linux (`only_new_windows`): what the screen shows, taken from the compositor
//! (windows and layers, front to back), and checked with the same `core::allow::check` as Windows.
//!
//! - The app → allowed.
//! - A layer whose namespace is in `ignored_overlays` (the wallpaper, a bar that shows nothing from anyone) →
//!   furniture.
//! - Everything else, by its process: the name (`/proc/PID/comm`) in `allowed_apps`, started after the app and, if it
//!   is a browser, with the tests profile (`--user-data-dir` or Epiphany's `--profile`).
//!
//! All count as non-opaque: Omarchy makes some windows transparent, and what is behind is visible. Sway does not
//! provide its layers (bars, notifications): there only windows are checked.

use std::collections::HashMap;

use super::compositor::Window;
use crate::core::allow::{self, Kind, NewWindows, Shown, browser_profile, unix_path_key as path_key};
use crate::core::geometry::Rect;
use crate::core::os::Os;
use crate::core::safety::{Pid, is_blocked_app};

/// Browsers by process name: only valid with the tests profile.
const BROWSERS: [&str; 6] = ["chromium", "chrome", "brave", "vivaldi-bin", "epiphany", "opera"];

/// What is needed to know about a window's process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    /// `/proc/PID/comm`, in lowercase.
    pub name: String,
    /// When it started, in ms since 1970.
    pub started_ms: Option<f64>,
    /// Its command line, argument by argument.
    pub args: Vec<String>,
    /// Sees the mark of the sandbox of the tests (`sandbox_marker`): the tests opened it, inside their sandbox.
    pub in_box: bool,
}

/// Ok if everything visible in `display` belongs to the tests. `windows`, front to back.
pub fn check(own: Pid, display: Rect, gate: &NewWindows, windows: &[Window]) -> Result<(), String> {
    // If the app sees the mark, the sandbox isolates nothing: then no window is valid.
    if gate.sandbox_marker.as_ref().is_some_and(|m| m.exists()) {
        return Err("the sandbox marker is visible outside the sandbox".into());
    }
    let boot = std::fs::read_to_string("/proc/stat").ok().and_then(|s| boot_ms(&s));
    let marker = gate.sandbox_marker.as_deref();
    check_with(own, display, gate, windows, &|pid| read_proc(pid, boot, marker))
}

pub fn check_with(
    own: Pid,
    display: Rect,
    gate: &NewWindows,
    windows: &[Window],
    proc_of: &dyn Fn(Pid) -> Option<Proc>,
) -> Result<(), String> {
    let mut seen: HashMap<Pid, Option<Proc>> = HashMap::new();
    let shown: Vec<Shown> = windows
        .iter()
        .map(|w| {
            let kind = if w.pid == own {
                Kind::Allowed
            } else if w.layer != 0 && gate.overlays.contains(&w.class) {
                Kind::Furniture
            } else {
                let p = seen.entry(w.pid).or_insert_with(|| proc_of(w.pid));
                program_kind(p.as_ref(), w, gate)
            };
            // No threads backing menus: in Wayland, a menu goes inside its window's surface.
            Shown { thread: 0, bounds: w.rect, opaque: false, popup: false, kind }
        })
        .collect();
    allow::check(display, &shown)
}

fn program_kind(p: Option<&Proc>, w: &Window, gate: &NewWindows) -> Kind {
    let what = if w.layer == 0 { w.class.clone() } else { format!("layer {}", w.class) };
    let Some(p) = p else {
        return Kind::Foreign(format!("? ({what})"));
    };
    let name = p.name.as_str();
    if is_blocked_app(Os::Linux, Some(name)) {
        return Kind::Foreign(format!("{name} (blocked)"));
    }
    if !gate.apps.iter().any(|a| a == name) {
        return Kind::Foreign(format!("{name} ({what})"));
    }
    if !p.started_ms.is_some_and(|t| t >= gate.since_ms) {
        return Kind::Foreign(format!("{name} ({what}), older than the app"));
    }
    // In Omarchy: only what the tests opened in its sandbox, which sees nothing from the user. An allowed program
    // that opened another (a user app opened by name, one of their Flatpaks) is not valid.
    if gate.sandbox_marker.is_some() && !p.in_box {
        return Kind::Foreign(format!("{name} ({what}), outside the sandbox"));
    }
    if BROWSERS.contains(&name) {
        let wanted = gate.browser_profile.as_ref().map(|d| path_key(&d.to_string_lossy()));
        let used = browser_profile(&p.args).map(|d| path_key(&d));
        if wanted.is_none() || wanted != used {
            return Kind::Foreign(format!("{name} with another profile"));
        }
    }
    Kind::Allowed
}

/// System boot time, in ms since 1970, from `/proc/stat` (`btime`).
pub fn boot_ms(proc_stat: &str) -> Option<f64> {
    proc_stat.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|v| v.trim().parse::<u64>().ok()).map(|s| s as f64 * 1000.0)
}

/// When a process started, in ms since boot, from its `/proc/PID/stat` (field 22, in 1/100 s ticks: Linux USER_HZ on
/// x86_64 and arm64).
pub fn started_after_boot_ms(stat: &str) -> Option<f64> {
    // The name (field 2) is in parentheses and may contain spaces: count from the last «)».
    let rest = &stat[stat.rfind(')')? + 1..];
    let ticks: u64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    Some(ticks as f64 * 10.0)
}

fn read_proc(pid: Pid, boot: Option<f64>, marker: Option<&std::path::Path>) -> Option<Proc> {
    let dir = format!("/proc/{pid}");
    // What the process sees from its root: inside the sandbox, its home is different.
    let in_box = marker.is_some_and(|m| {
        std::path::Path::new(&format!("{dir}/root")).join(m.strip_prefix("/").unwrap_or(m)).exists()
    });
    let name = std::fs::read_to_string(format!("{dir}/comm")).ok()?.trim().to_lowercase();
    let started_ms = std::fs::read_to_string(format!("{dir}/stat"))
        .ok()
        .and_then(|s| started_after_boot_ms(&s))
        .and_then(|after| boot.map(|b| b + after));
    let args = std::fs::read(format!("{dir}/cmdline"))
        .map(|raw| raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
        .unwrap_or_default();
    Some(Proc { name, started_ms, args, in_box })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn win(pid: Pid, class: &str, layer: i32, rect: Rect) -> Window {
        Window { id: pid as u64, pid, class: class.into(), title: "not looked at".into(), rect, focused: false, layer }
    }

    fn gate() -> NewWindows {
        NewWindows {
            since_ms: 1_000_000.0,
            apps: vec!["epiphany".into(), "gnome-calculator".into()],
            folder: None,
            browser_profile: Some(PathBuf::from("/srv/u/tests/profile")),
            overlays: vec!["omarchy-background".into(), "omarchy-bar".into()],
            sandbox_marker: None,
        }
    }

    fn procs(pid: Pid) -> Option<Proc> {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
        let new = |name: &str| Proc { name: name.into(), started_ms: Some(2_000_000.0), ..Default::default() };
        let profile = "--profile=/srv/u/tests/profile/";
        match pid {
            10 => Some(Proc { args: args(&["epiphany", profile, "http://x"]), ..new("epiphany") }),
            11 => Some(Proc { args: args(&["epiphany", "http://x"]), ..new("epiphany") }),
            12 => Some(Proc { started_ms: Some(500_000.0), ..new("gnome-calculator") }),
            13 => Some(new("gnome-calculator")),
            14 => Some(Proc { in_box: true, ..new("gnome-calculator") }),
            15 => Some(Proc { in_box: true, args: args(&["epiphany", profile]), ..new("epiphany") }),
            20 => Some(Proc { started_ms: Some(1.0), ..new("hyprpaper") }),
            21 => Some(Proc { started_ms: Some(1.0), ..new("waybar") }),
            30 => Some(new("alacritty")),
            _ => None,
        }
    }

    #[test]
    fn in_omarchy_only_what_is_in_the_box_counts() {
        // With `sandbox_marker`, an allowed program started later is valid only if the tests opened it in its sandbox
        // (its process sees the mark): a user app opened by name does not see it.
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let full = Rect::new(0.0, 28.0, 1600.0, 760.0);
        let mut boxed = gate();
        boxed.sandbox_marker = Some(PathBuf::from("/srv/u/.sandbox"));
        let run = |g: &NewWindows, pid: Pid| check_with(99, screen, g, &[win(pid, "c", 0, full)], &|p| procs(p));
        assert_eq!(run(&boxed, 14), Ok(()));
        assert_eq!(run(&boxed, 15), Ok(()));
        let outside = run(&boxed, 13).unwrap_err();
        assert!(outside.contains("gnome-calculator (c), outside the sandbox"), "{outside}");
        // The usual rule holds: older than the app or with a different profile, it is invalid, whether in the sandbox
        // or not.
        assert!(run(&boxed, 12).unwrap_err().contains("older than the app"));
        // Without the mark in the configuration, as in sway: the process is enough.
        assert_eq!(run(&gate(), 13), Ok(()));
    }

    #[test]
    fn only_what_the_battery_opened_counts_as_its_own() {
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let full = Rect::new(0.0, 40.0, 1920.0, 1040.0);
        let bar = win(21, "omarchy-bar", 1, Rect::new(0.0, 0.0, 1920.0, 40.0));
        let wallpaper = win(20, "omarchy-background", -1, screen);
        let ok = |ws: &[Window]| check_with(99, screen, &gate(), ws, &|p| procs(p));
        // The Epiphany of the tests, with the bar and Omarchy's background (in `ignored_overlays`).
        assert_eq!(ok(&[bar.clone(), win(10, "org.gnome.epiphany", 0, full), wallpaper.clone()]), Ok(()));
        // An Epiphany with a different profile (the user's), no.
        let other = ok(&[bar.clone(), win(11, "org.gnome.epiphany", 0, full), wallpaper.clone()]).unwrap_err();
        assert!(other.contains("epiphany with another profile"), "{other}");
        // A calculator already open before the app, no; a new one, yes.
        assert!(ok(&[win(12, "org.gnome.calculator", 0, full), wallpaper.clone()]).unwrap_err().contains("older than the app"));
        assert_eq!(ok(&[win(13, "org.gnome.calculator", 0, full), wallpaper.clone()]), Ok(()));
        // A terminal (blocked or not allowed), no; and it is identified by its process, never by its title.
        let term = ok(&[win(30, "alacritty", 0, full), wallpaper.clone()]).unwrap_err();
        assert!(term.contains("alacritty") && !term.contains("not looked at"), "{term}");
        // The bar, not in `ignored_overlays`, cuts off.
        let mut strict = gate();
        strict.overlays.clear();
        let cut = check_with(99, screen, &strict, &[bar, win(10, "org.gnome.epiphany", 0, full)], &|p| procs(p));
        assert!(cut.unwrap_err().contains("waybar (layer omarchy-bar)"));
        // A process that is no longer there, neither.
        assert!(ok(&[win(77, "x", 0, full)]).is_err());
        // The app itself is always valid.
        assert_eq!(ok(&[win(99, "skydive-for-all", 1, Rect::new(800.0, 0.0, 300.0, 40.0)), win(13, "c", 0, full), wallpaper]), Ok(()));
    }

    #[test]
    fn the_profile_of_the_configuration_is_compared_without_dots() {
        // On Omarchy: the configuration profile, relative to the data folder, remains with «..».
        let mut relative = gate();
        relative.browser_profile = Some(PathBuf::from("/srv/u/tests/data/skydive-for-all/../../profile"));
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let ok = |ws: &[Window]| check_with(99, screen, &relative, ws, &|p| procs(p));
        assert_eq!(ok(&[win(10, "org.gnome.epiphany", 0, screen)]), Ok(()));
        assert!(ok(&[win(11, "org.gnome.epiphany", 0, screen)]).unwrap_err().contains("with another profile"));
    }

    #[test]
    fn proc_files_are_read() {
        assert_eq!(boot_ms("cpu  1 2 3\nbtime 1797800000\nprocesses 9\n"), Some(1_797_800_000_000.0));
        // Field 22 (starttime), with a name containing spaces and parentheses.
        let stat = "4242 (Web Content (x)) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 7 0 123456 1000 50";
        assert_eq!(started_after_boot_ms(stat), Some(1_234_560.0));
    }
}
