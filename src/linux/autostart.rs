//! Opening with the desktop: a `.desktop` file in the autostart folder of the user, which GNOME, KDE, Xfce and the sessions
//! run by systemd start on their own. A compositor alone (Sway, Hyprland without uwsm) does not look there: the user gets the
//! line to add to its settings.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// With it the app opens without the window of the settings.
const BACKGROUND: &str = crate::BACKGROUND;
const FILE: &str = concat!(tech_name!(), ".desktop");
/// The desktops that look at the autostart folder, as they name themselves in `XDG_CURRENT_DESKTOP`.
const DESKTOPS: [&str; 15] = [
    "gnome", "kde", "xfce", "lxqt", "lxde", "mate", "cinnamon", "x-cinnamon", "budgie", "cosmic", "pantheon", "unity", "deepin", "dde",
    "enlightenment",
];

fn folder() -> Option<PathBuf> {
    let own = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let base = own.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("autostart"))
}

/// This program. After an update with the app open, the system says that the file it came from is gone.
fn program() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = exe.to_str().ok_or("the path of the app has odd letters")?;
    Ok(path.strip_suffix(" (deleted)").unwrap_or(path).to_string())
}

pub fn is_on() -> bool {
    folder().is_some_and(|dir| is_on_in(&dir))
}

pub fn set(on: bool) -> Result<(), String> {
    let dir = folder().ok_or("HOME is not set")?;
    set_in(&dir, on, &program()?)
}

/// The line for the settings of the compositor, if the desktop does not look at the autostart folder.
pub fn by_hand() -> Option<String> {
    static ANSWER: OnceLock<Option<String>> = OnceLock::new();
    let answer = ANSWER.get_or_init(|| {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        // The sessions of uwsm and others start those programs through systemd, whatever the compositor.
        let by_systemd = || {
            let ask = ["--user", "--quiet", "is-active", "xdg-desktop-autostart.target"];
            Command::new("systemctl").args(ask).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        };
        if looks_there(&desktop) || by_systemd() { None } else { program().ok().map(|exe| line(&desktop, &exe)) }
    });
    answer.clone()
}

fn looks_there(desktop: &str) -> bool {
    desktop.split(':').any(|name| DESKTOPS.contains(&name.to_lowercase().as_str()))
}

fn line(desktop: &str, exe: &str) -> String {
    match desktop.to_lowercase().as_str() {
        "hyprland" => format!("exec-once = {exe} {BACKGROUND}"),
        "sway" => format!("exec {exe} {BACKGROUND}"),
        "niri" => format!("spawn-at-startup \"{exe}\" \"{BACKGROUND}\""),
        _ => format!("{exe} {BACKGROUND}"),
    }
}

/// The desktops turn an entry off without deleting it.
fn is_on_in(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| {
        let off = |l: &str| matches!(l.replace(' ', "").to_lowercase().as_str(), "hidden=true" | "x-gnome-autostart-enabled=false");
        !text.lines().any(off)
    })
}

fn set_in(dir: &Path, on: bool, exe: &str) -> Result<(), String> {
    let path = dir.join(FILE);
    let explain = |e: std::io::Error| format!("{}: {e}", path.display());
    if on {
        std::fs::create_dir_all(dir).map_err(explain)?;
        return crate::core::files::replace_private(&path, entry(exe).as_bytes()).map_err(explain);
    }
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(explain(e)),
        _ => Ok(()),
    }
}

fn entry(exe: &str) -> String {
    // Between quotes, these four need a backslash, which the file writes double; and a percent sign is a code.
    let quoted: String = exe
        .chars()
        .map(|c| match c {
            '"' | '`' | '$' => format!("\\\\{c}"),
            '\\' => "\\\\\\\\".to_string(),
            '%' => "%%".to_string(),
            _ => c.to_string(),
        })
        .collect();
    let name = crate::brand::NAME;
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec=\"{quoted}\" {BACKGROUND}\nTerminal=false\nStartupNotify=false\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_with_the_desktop_until_it_is_turned_off() {
        let dir = std::env::temp_dir().join(format!("skydive-autostart-{}", std::process::id())).join("autostart");
        assert!(!is_on_in(&dir));
        assert_eq!(set_in(&dir, false, "/x"), Ok(()), "with nothing there, there is nothing to do");
        set_in(&dir, true, "/home/ana/my apps/skydive").unwrap();
        assert!(is_on_in(&dir));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("\nExec=\"/home/ana/my apps/skydive\" --background\n"), "{text}");
        // The desktop turns it off in its own way; turning it on here puts it back.
        std::fs::write(dir.join(FILE), format!("{text}Hidden=true\n")).unwrap();
        assert!(!is_on_in(&dir));
        set_in(&dir, true, "/x").unwrap();
        assert!(is_on_in(&dir));
        set_in(&dir, false, "/x").unwrap();
        assert!(!is_on_in(&dir) && !dir.join(FILE).exists());
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn odd_paths_are_written_as_the_format_asks() {
        assert!(entry("/a/100% \"b\" $c").contains("Exec=\"/a/100%% \\\\\"b\\\\\" \\\\$c\" --background"));
    }

    #[test]
    fn a_compositor_alone_needs_a_line() {
        assert!(looks_there("ubuntu:GNOME") && looks_there("KDE") && looks_there("X-Cinnamon"));
        assert!(!looks_there("Hyprland") && !looks_there("sway") && !looks_there(""));
        assert_eq!(line("Hyprland", "/x"), "exec-once = /x --background");
        assert_eq!(line("sway", "/x"), "exec /x --background");
        assert_eq!(line("river", "/x"), "/x --background");
    }
}
