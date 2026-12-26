#![allow(dead_code)]
// On Windows, without a console window: what people see is the capsule.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[macro_use]
mod brand;
mod app;
// The capsule: what it looks like and when it is open, common to the three systems.
mod capsule;
mod companion;
mod config;
mod core;
mod ctl;
mod cursor;
mod entry;
mod http;
mod keys;
mod live;
mod locale;
mod openai;
// The marks on the screen: the drawing, common to the three systems.
mod overlay;
mod run;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
// The rules of the allow list of the Mac do not depend on the Mac: their tests also run here.
#[cfg(all(test, not(target_os = "macos")))]
#[path = "mac/allow.rs"]
mod mac_allow;
#[cfg(all(test, not(target_os = "macos")))]
#[path = "mac/agent.rs"]
mod mac_agent;
mod panel;
// An iPhone in the place of this computer.
mod phone;
// The engine inside the app of the iPhone (`lib.rs`): nothing of it needs one but the microphone, and its tests also run here.
#[cfg(all(test, unix))]
mod ios;
#[cfg(windows)]
mod win;

/// Opens the app without the window of the settings: with the session of the user, only the capsule.
pub const BACKGROUND: &str = "--background";

/// With `{app}` and `{bin}`, which `brand::fill` puts in.
const USAGE: &str = "{app}: talk, and the model uses your desktop.

  {bin}                 opens the app (a capsule at the top of the screen; hold Right Ctrl to talk) and its settings;
                                  if it is already open, only the settings
  {bin} --background    opens the app without the window of the settings
  {bin} ctl …           sends tasks to the running app and reads how they ended (for scripts and assistants)
  {bin} --version       the version

The settings are also in {bin}.conf, in the data folder: data\\ next to the executable on Windows,
~/.local/share/{bin} on macOS and Linux.";

fn console() {
    #[cfg(windows)]
    win::attach_console();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            console();
            println!("{} {}", brand::TECH, env!("CARGO_PKG_VERSION"));
        }
        Some("--help" | "-h" | "help") => {
            console();
            println!("{}\n\n{}\n\n{}", brand::fill(USAGE), ctl::usage(), phone::usage());
        }
        Some("ctl") => {
            console();
            std::process::exit(ctl::main(&args[1..]));
        }
        Some("idle") => std::process::exit(idle(args.get(1))),
        Some("touch") => std::process::exit(touch(&args[1..])),
        Some("microphone") => std::process::exit(microphone(&args[1..])),
        Some("companion") => std::process::exit(companion_probe(&args[1..])),
        Some("cursor") => std::process::exit(cursor_probe(&args[1..])),
        Some("marks") => std::process::exit(marks_probe(&args[1..])),
        Some("instructions") => std::process::exit(instructions(&args[1..])),
        #[cfg(target_os = "linux")]
        Some("probe") => std::process::exit(linux::probe::main(&args[1..])),
        // The app starts it on Hyprland when it remaps Right Ctrl: if the app ends without putting it back, this does.
        #[cfg(target_os = "linux")]
        Some("keyboard-guard") => std::process::exit(linux::watch::keyboard_guard(args.get(1).map(String::as_str))),
        #[cfg(target_os = "macos")]
        Some(mac::permissions::CHECK) => std::process::exit(mac::permissions::check()),
        // The app starts it to show the settings in a window of the system.
        #[cfg(target_os = "macos")]
        Some(mac::window::COMMAND) => {
            locale::choose(&config::language());
            if let Err(e) = mac::window::main() {
                eprintln!("{}: {e}", brand::TECH);
                std::process::exit(1);
            }
        }
        Some("write") => std::process::exit(write_task()),
        Some("phone") => {
            console();
            locale::choose(&config::language());
            std::process::exit(phone::main(&args[1..], start));
        }
        None | Some(BACKGROUND) => {
            locale::choose(&config::language());
            start(args.is_empty());
        }
        Some(other) => {
            console();
            eprintln!("{}: unknown command: {other}\n\n{}", brand::TECH, brand::fill(USAGE));
            std::process::exit(2);
        }
    }
}

/// `companion STATE SECONDS [yes|still|no] [FILE] [TEXT]`: the capsule alone, with the drop in one state, and what the
/// process spends meanwhile. STATE: ready, listening (with a made-up voice), thinking, working, done,
/// failed or paused. Started in the desktop session of Windows, it writes the result to FILE. TEXT goes under the title.
fn companion_probe(args: &[String]) -> i32 {
    let Some((gate, tone, title)) = args.first().and_then(|s| companion::probe_state(s)) else {
        console();
        eprintln!(
            "usage: {} companion ready|listening|thinking|working|done|failed|paused SECONDS [yes|still|no] [FILE] [TEXT]",
            brand::TECH
        );
        return 2;
    };
    let seconds = args.get(1).and_then(|v| v.parse::<f64>().ok()).unwrap_or(10.0).clamp(1.0, 120.0);
    let mode = args.get(2).and_then(|v| companion::Companion::parse(v)).unwrap_or_default();
    let screen = app::Screen {
        title: title.into(),
        detail: Some(args.get(4).cloned().unwrap_or_else(|| "Measuring the drop".into())),
        // As in the app: with nothing to tell, it closes after a moment.
        rests: matches!(gate, companion::GateState::Idle | companion::GateState::Resting),
        hint: String::new(),
        tone,
        hands_free: false,
        active: false,
        resumable: false,
        gate,
        companion: mode,
        cursor: None,
        max_turns: 0,
        paused: false,
        said: false,
        told: false,
        unseen: false,
        lost: None,
    };
    if gate == companion::GateState::Voice {
        companion::fake_voice(crate::core::clock::now_ms() + (seconds + 1.0) * 1000.0);
    }
    #[cfg(target_os = "linux")]
    let measured = linux::capsule::companion_probe(screen, seconds);
    #[cfg(windows)]
    let measured = win::capsule::companion_probe(screen, seconds);
    #[cfg(not(any(windows, target_os = "linux")))]
    let measured: Result<(f64, u64), String> = {
        let _ = (screen, seconds);
        Err("the companion can only be measured on Windows and Linux".into())
    };
    let line = match measured {
        Ok((cpu_ms, frames)) => format!(
            "companion state={} mode={} seconds={seconds:.0} cpu_ms={cpu_ms:.0} cpu_pct={:.2} frames={frames} fps={:.1}\n",
            args[0],
            mode.word(),
            cpu_ms / (seconds * 10.0),
            frames as f64 / seconds
        ),
        Err(e) => format!("companion: {e}\n"),
    };
    report(&line, args.get(3))
}

/// `cursor SECONDS FLIGHTS [FILE]`: the custom cursor alone, with FLIGHTS trips spread over SECONDS, and what the process
/// spends. With 0 trips, at rest. Only on Windows.
fn cursor_probe(args: &[String]) -> i32 {
    let seconds = args.first().and_then(|v| v.parse::<f64>().ok()).unwrap_or(10.0).clamp(1.0, 120.0);
    let flights = args.get(1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(5).min(100);
    #[cfg(windows)]
    let measured = win::cursor::probe(seconds, flights);
    #[cfg(not(windows))]
    let measured: Result<(f64, u64, f64), String> = Err("the custom cursor is only on Windows".into());
    let line = match measured {
        Ok((cpu_ms, frames, ask_us)) => format!(
            "cursor seconds={seconds:.0} flights={flights} cpu_ms={cpu_ms:.0} cpu_pct={:.2} frames={frames} \
ask_flight_us_max={ask_us:.0}\n",
            cpu_ms / (seconds * 10.0)
        ),
        Err(e) => format!("cursor: {e}\n"),
    };
    report(&line, args.get(2))
}

/// `marks [TIMES] [FILE]`: the layer of the marks alone. Draws a red circle in the centre of the monitor and looks whether
/// the capture of the app sees it: on Windows and macOS, with the window allowed in captures and left out of them; on
/// Linux, the continuous capture and the one taken with the layer aside, and how long moving it aside takes. It only
/// counts pixels: the images are not kept. Started in the desktop session of Windows, it writes the line to FILE.
fn marks_probe(args: &[String]) -> i32 {
    let times = args.first().and_then(|v| v.parse::<u32>().ok()).unwrap_or(5).clamp(1, 50);
    #[cfg(windows)]
    let measured = win::overlay::probe(times);
    #[cfg(target_os = "linux")]
    let measured = linux::overlay::probe(times);
    #[cfg(target_os = "macos")]
    let measured = mac::overlay::probe(times);
    let line = measured.unwrap_or_else(|e| format!("marks: {e}\n"));
    report(&line, args.get(1))
}

/// `instructions windows|linux|macos|phone [FILE]`: the fixed text that the requests begin with on that system, with no lessons
/// yet, whatever this one is. `tools/first_line.py` measures it.
fn instructions(args: &[String]) -> i32 {
    let os = match args.first().map(String::as_str) {
        Some("windows") => core::os::Os::Windows,
        Some("linux") => core::os::Os::Linux,
        Some("macos") => core::os::Os::Mac,
        Some("phone") => {
            core::os::drive_a_phone();
            core::os::Os::Mac
        }
        _ => {
            console();
            eprintln!("{}: instructions windows|linux|macos|phone [FILE]", brand::TECH);
            return 2;
        }
    };
    report(&core::prompt::instructions(os), args.get(1))
}

/// A measurement: to FILE if there is one (started in the desktop session of Windows), otherwise to the console.
fn report(line: &str, file: Option<&String>) -> i32 {
    match file {
        Some(path) => i32::from(std::fs::write(path, line).is_err()),
        None => {
            console();
            print!("{line}");
            0
        }
    }
}

/// `idle [FILE]`: how long the session has been without mouse or keyboard, to look before taking control. Started in the
/// desktop session it opens no window; it writes `idle_ms=… session=…` to the file (or the output).
#[cfg(windows)]
fn idle(out: Option<&String>) -> i32 {
    let Some(ms) = win::idle_ms() else { return 1 };
    let line = format!("idle_ms={ms} session={}\n", win::session_id().map_or("?".into(), |s| s.to_string()));
    match out {
        Some(path) => i32::from(std::fs::write(path, line).is_err()),
        None => {
            console();
            print!("{line}");
            0
        }
    }
}

#[cfg(not(windows))]
fn idle(_out: Option<&String>) -> i32 {
    eprintln!("{}: idle is only for Windows.", brand::TECH);
    2
}

/// `touch [MS] [GESTURE…]`: to test the takeover, the menu and the task box without the mouse or the keyboard of whoever
/// uses the PC. It waits MS (at most a minute) and makes the gestures without the mark of the app, as if it were the user:
/// `shift` (what it does without gestures), `click X Y` (screen pixels), `key NAME` (as in the commands: `down`,
/// `return`…), `text TEXT`, `talk MS` (holds the talk key for MS milliseconds, at most 30 s; with `test_voice`, while the
/// sentence plays) and `hands_free` (two taps of that key). They carry the mark of the tests: they stop tasks like the
/// user, but do not count as use of the PC. Started in the desktop session it opens no window.
#[cfg(windows)]
fn touch(args: &[String]) -> i32 {
    use crate::core::commands::KeyChord;
    use crate::core::geometry::Point;
    use win::input::UserGesture;
    let number = |i: usize| args.get(i).and_then(|v| v.parse::<f64>().ok());
    // `touch swallow MS [report FILE]`: plays the part of LAN Mouse driving another computer: a hook that swallows the test
    // gestures for MS milliseconds.
    if args.first().map(String::as_str) == Some("swallow") {
        let ms = number(1).unwrap_or(10_000.0).clamp(0.0, 60_000.0) as u64;
        let done = win::hooks::swallow_test_input(ms);
        if let Some(path) = args.iter().position(|a| a == "report").and_then(|i| args.get(i + 1)) {
            let line = match &done {
                Ok(n) => format!("touch=ok swallowed={n}\n"),
                Err(e) => format!("touch=error {e}\n"),
            };
            let _ = std::fs::write(path, line);
        }
        return i32::from(done.is_err());
    }
    let mut i = 0;
    let mut delay = 0.0;
    if let Some(ms) = number(0) {
        delay = ms.clamp(0.0, 60_000.0);
        i = 1;
    }
    let mut gestures = Vec::new();
    // `report FILE`: what the system saw while the talk key was held, in one line.
    let mut report = None;
    while i < args.len() {
        let simple = |i: usize| match args[i].as_str() {
            "shift" => Some((UserGesture::Shift, 1)),
            "click" => number(i + 1).zip(number(i + 2)).map(|(x, y)| (UserGesture::Click(Point::new(x, y)), 3)),
            "key" => args.get(i + 1).and_then(|k| KeyChord::parse(k)).map(|c| (UserGesture::Key(c), 2)),
            "text" => args.get(i + 1).map(|t| (UserGesture::Text(t.clone()), 2)),
            "talk" => number(i + 1).map(|ms| (UserGesture::Talk(ms.clamp(0.0, 30_000.0)), 2)),
            "hands_free" => Some((UserGesture::DoubleTap, 1)),
            _ => None,
        };
        let gesture = match args[i].as_str() {
            // `talk_with MS GESTURE…`: holds the key and, halfway, makes the gesture (a click or a key).
            "talk_with" => number(i + 1).zip(simple(i + 2)).map(|(ms, (other, used))| {
                (UserGesture::TalkWith(ms.clamp(0.0, 30_000.0), Box::new(other)), 2 + used)
            }),
            "report" if args.get(i + 1).is_some() => {
                report = args.get(i + 1).cloned();
                i += 2;
                continue;
            }
            _ => simple(i),
        };
        let Some((gesture, used)) = gesture else {
            console();
            eprintln!("{} touch: cannot read {:?}", brand::TECH, args[i]);
            return 2;
        };
        gestures.push(gesture);
        i += used;
    }
    if gestures.is_empty() {
        gestures.push(UserGesture::Shift);
    }
    // Real pixels, like the app (otherwise Windows scales the measures of the screen).
    win::init();
    std::thread::sleep(std::time::Duration::from_millis(delay as u64));
    let done = win::input::as_user(&gestures);
    if let Some(path) = report {
        let line = match &done {
            Ok(s) => format!("touch=ok samples={} key_down={} ctrl_down={}\n", s.samples, s.talk, s.ctrl),
            Err(e) => format!("touch=error {e:?}\n"),
        };
        let _ = std::fs::write(path, line);
    }
    i32::from(done.is_err())
}

#[cfg(target_os = "linux")]
fn touch(args: &[String]) -> i32 {
    linux::probe::touch(args)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn touch(_args: &[String]) -> i32 {
    eprintln!("{}: touch is only for Windows and Linux.", brand::TECH);
    2
}

/// `microphone [MS] [FILE]`: opens the microphone like the voice does (24 kHz, mono), listens for MS (1500 by default, at
/// most 10 s) and says how many samples came and their level, without keeping any sound. If Windows does not let desktop
/// apps use the microphone, exact silence comes (level 0). Started in the desktop session it opens no window; it writes the
/// line to the file (or the output). On Linux it uses pw-record or parecord, like the voice.
#[cfg(any(windows, target_os = "linux"))]
fn microphone(args: &[String]) -> i32 {
    use crate::openai::voice::AudioSource;
    use std::sync::{Arc, Mutex};
    let ms = args.first().and_then(|v| v.parse::<u64>().ok()).unwrap_or(1500).min(10_000);
    // Samples, sum of squares and peak.
    let heard = Arc::new(Mutex::new((0u64, 0f64, 0i32)));
    let sink = heard.clone();
    #[cfg(windows)]
    let mic = win::audio::WinMic::default();
    #[cfg(target_os = "linux")]
    let mic = linux::audio::LinMic::default();
    let started = mic.start(Box::new(move |chunk| {
        let Some(bytes) = chunk else { return };
        let mut h = sink.lock().unwrap_or_else(|e| e.into_inner());
        for s in bytes.chunks_exact(2) {
            let v = i32::from(i16::from_le_bytes([s[0], s[1]]));
            h.0 += 1;
            h.1 += f64::from(v) * f64::from(v);
            h.2 = h.2.max(v.abs());
        }
    }));
    let line = match started {
        Err(e) => format!("microphone=error {e}\n"),
        Ok(()) => {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            mic.stop();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let h = *heard.lock().unwrap_or_else(|e| e.into_inner());
            let rms = if h.0 > 0 { (h.1 / h.0 as f64).sqrt() } else { 0.0 };
            format!("microphone=ok ms={ms} samples={} level_rms={rms:.0} peak={}\n", h.0, h.2)
        }
    };
    match args.get(1) {
        Some(path) => i32::from(std::fs::write(path, &line).is_err()),
        None => {
            console();
            print!("{line}");
            i32::from(!line.starts_with("microphone=ok"))
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn microphone(_args: &[String]) -> i32 {
    eprintln!("{}: microphone is only for Windows and Linux.", brand::TECH);
    2
}

/// `show`: with the window of the settings.
#[cfg(windows)]
fn start(show: bool) {
    if let Err(e) = win::app::main(show) {
        win::app::alert(&locale::ui().diagnostic(&e));
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn start(show: bool) {
    if let Err(e) = linux::app::main(show) {
        eprintln!("{}: {e}", brand::TECH);
        // Started from the app menu there is no terminal: the notice also goes to the notifications, if there are any.
        let lang = locale::ui();
        let title = lang.text(concat!(app_name!(), " did not start"), concat!(app_name!(), " no arrancó"));
        let _ = std::process::Command::new("notify-send")
            .args([concat!("--app-name=", app_name!()), title, &lang.diagnostic(&e)])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
fn start(show: bool) {
    if let Err(e) = mac::app::main(show) {
        mac::app::alert(&locale::ui().diagnostic(&e));
        std::process::exit(1);
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn start(_show: bool) {
    eprintln!("{}: this system is not supported.", brand::TECH);
    std::process::exit(1);
}

/// `write`: the box of «Type a task…» of the capsule on Linux.
fn write_task() -> i32 {
    console();
    locale::choose(&config::language());
    ctl::type_task(&mut std::io::stdin().lock(), &mut ctl::send_task)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tools/first_line.py` has to measure what decides which server answers: all that goes before the lessons.
    #[test]
    fn the_text_that_is_measured_is_the_block_that_everybody_has() {
        let file = std::env::temp_dir().join(format!("skydive-instructions-{}.txt", std::process::id()));
        assert_eq!(instructions(&["linux".to_string(), file.to_string_lossy().into_owned()]), 0);
        let text = std::fs::read_to_string(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        assert_eq!(text, core::prompt::instructions(core::os::Os::Linux));
    }
}
