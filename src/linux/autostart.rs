//! Opening with the desktop: a `.desktop` file in the autostart folder of the user, which GNOME, KDE, Xfce and the sessions
//! run by systemd start on their own. A compositor alone (Sway, Hyprland without uwsm) does not look there: the user gets the
//! line to add to its settings.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::app::{find, quoted};
use super::compositor::{Compositor, lua_string};
use crate::core::files::is_same;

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
    folder().zip(program().ok()).is_some_and(|(dir, exe)| is_on_in(&dir, &exe))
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
        let ask = ["--user", "--quiet", "is-active", "xdg-desktop-autostart.target"];
        let by_systemd = || says_yes(Command::new("systemctl").args(ask), Duration::from_secs(1));
        let is_lua = || Compositor::detect().hypr_lua();
        if looks_there(&desktop) || by_systemd() { None } else { program().ok().map(|exe| line(&desktop, &exe, is_lua)) }
    });
    answer.clone()
}

/// Whether this command ends well, and in this time: the window of the settings waits for it.
fn says_yes(command: &mut Command, time: Duration) -> bool {
    let until = Instant::now() + time;
    let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

fn looks_there(desktop: &str) -> bool {
    desktop.split(':').any(|name| DESKTOPS.contains(&name.to_lowercase().as_str()))
}

/// The line as that compositor writes its settings; `is_lua` says it of a Hyprland. With another one, only the command.
fn line(desktop: &str, exe: &str, is_lua: impl FnOnce() -> bool) -> String {
    let is_plain = exe.chars().all(|c| c.is_alphanumeric() || "/._-+".contains(c));
    let command = format!("{} {BACKGROUND}", if is_plain { exe.to_string() } else { quoted(exe) });
    let desktop = desktop.to_lowercase();
    let is = |name: &str| desktop.split(':').any(|one| one == name);
    if is("hyprland") {
        if is_lua() {
            return format!("hl.on(\"hyprland.start\", function() hl.exec_cmd({}) end)", lua_string(&command));
        }
        // There a `#` starts a comment, but for two together.
        return format!("exec-once = {}", command.replace('#', "##"));
    }
    if is("sway") {
        return format!("exec {command}");
    }
    if is("niri") {
        // It takes the program as it is, without a shell, and its texts escape the same letters.
        return format!("spawn-at-startup {} \"{BACKGROUND}\"", lua_string(exe));
    }
    command
}

/// The desktops turn an entry off without deleting it. One of another copy, or of a folder that is not there any more, does
/// not open this app.
fn is_on_in(dir: &Path, exe: &str) -> bool {
    std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| {
        let off = |l: &str| matches!(l.replace(' ', "").to_lowercase().as_str(), "hidden=true" | "x-gnome-autostart-enabled=false");
        let is_this = |program: String| {
            let exe = Path::new(exe);
            is_same(Path::new(&program), exe) || find(&program).is_some_and(|found| is_same(&found, exe))
        };
        !text.lines().any(off) && program_in(&text).is_some_and(is_this)
    })
}

/// The program that an entry opens: the first word of its command, as the format writes it.
fn program_in(text: &str) -> Option<String> {
    let command = text.lines().filter_map(|l| l.split_once('=')).find(|(name, _)| name.trim() == "Exec")?.1;
    // The file writes each backslash double.
    let command = command.trim().replace("\\\\", "\\");
    let is_quoted = command.starts_with('"');
    let mut letters = command.chars().skip(usize::from(is_quoted));
    let mut program = String::new();
    while let Some(c) = letters.next() {
        match c {
            '"' if is_quoted => break,
            ' ' if !is_quoted => break,
            '\\' if is_quoted => program.extend(letters.next()),
            '%' => program.extend(letters.next()),
            _ => program.push(c),
        }
    }
    Some(program)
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
        assert!(!is_on_in(&dir, "/x"));
        assert_eq!(set_in(&dir, false, "/x"), Ok(()), "with nothing there, there is nothing to do");
        set_in(&dir, true, "/opt/my apps/skydive").unwrap();
        assert!(is_on_in(&dir, "/opt/my apps/skydive"));
        // That entry opens another copy, or one that was there before.
        assert!(!is_on_in(&dir, "/x"));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("\nExec=\"/opt/my apps/skydive\" --background\n"), "{text}");
        // The desktop turns it off in its own way; turning it on here puts it back.
        std::fs::write(dir.join(FILE), format!("{text}Hidden=true\n")).unwrap();
        assert!(!is_on_in(&dir, "/opt/my apps/skydive"));
        set_in(&dir, true, "/x").unwrap();
        assert!(is_on_in(&dir, "/x"));
        // One written by hand, or by the desktop, finds its program as a terminal does.
        let shell = find("sh").unwrap();
        std::fs::write(dir.join(FILE), "[Desktop Entry]\nExec = sh --background\n").unwrap();
        assert!(is_on_in(&dir, shell.to_str().unwrap()) && !is_on_in(&dir, "/x"));
        set_in(&dir, false, "/x").unwrap();
        assert!(!is_on_in(&dir, "/x") && !dir.join(FILE).exists());
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn odd_paths_are_written_as_the_format_asks() {
        assert!(entry("/a/100% \"b\" $c").contains("Exec=\"/a/100%% \\\\\"b\\\\\" \\\\$c\" --background"));
        for path in ["/x", "/a/100% \"b\" $c", "/a\\b `c`/it's %f"] {
            assert_eq!(program_in(&entry(path)).as_deref(), Some(path));
        }
        assert_eq!(program_in("[Desktop Entry]\nExec=/opt/x --background %U\n").as_deref(), Some("/opt/x"));
        assert_eq!(program_in("[Desktop Entry]\nTryExec=/opt/x\n"), None);
    }

    #[test]
    fn whoever_does_not_answer_says_no() {
        let says = |does: &str| says_yes(Command::new("sh").args(["-c", does]), Duration::from_millis(400));
        assert!(says("true") && !says("exit 3"));
        assert!(!says_yes(&mut Command::new("/nowhere/x"), Duration::from_millis(400)));
        let began = Instant::now();
        assert!(!says("exec sleep 20") && began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_compositor_alone_needs_a_line() {
        assert!(looks_there("ubuntu:GNOME") && looks_there("KDE") && looks_there("X-Cinnamon"));
        assert!(!looks_there("Hyprland") && !looks_there("sway") && !looks_there(""));
        let plain = |desktop, exe| line(desktop, exe, || false);
        assert_eq!(plain("Hyprland", "/x"), "exec-once = /x --background");
        assert_eq!(plain("sway:wlroots", "/opt/ñandú/x-1.0"), "exec /opt/ñandú/x-1.0 --background");
        assert_eq!(plain("niri", "/x"), "spawn-at-startup \"/x\" \"--background\"");
        assert_eq!(plain("river", "/x"), "/x --background");
        let lua = "hl.on(\"hyprland.start\", function() hl.exec_cmd(\"/x --background\") end)";
        assert_eq!(line("Hyprland", "/x", || true), lua);
    }

    #[test]
    fn a_line_with_an_odd_path_starts_the_same_program() {
        let exe = "/opt/my apps/it's \"#1\"";
        let plain = |desktop| line(desktop, exe, || false);
        assert_eq!(plain("sway"), r###"exec '/opt/my apps/it'\''s "#1"' --background"###);
        assert_eq!(plain("Hyprland"), r###"exec-once = '/opt/my apps/it'\''s "##1"' --background"###);
        assert_eq!(plain("niri"), r###"spawn-at-startup "/opt/my apps/it's \"#1\"" "--background""###);
        let lua = r###"hl.on("hyprland.start", function() hl.exec_cmd("'/opt/my apps/it'\\''s \"#1\"' --background") end)"###;
        assert_eq!(line("Hyprland", exe, || true), lua);
    }
}
