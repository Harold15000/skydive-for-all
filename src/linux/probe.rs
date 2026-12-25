//! `probe …`: each piece of Linux on its own, to test it without starting the app.
//!
//!   probe screen FILE              saves the capture of the monitor as JPEG (at full size)
//!   probe screens FOLDER           the monitors, as the app numbers them, and the capture of each one in that folder
//!   probe windows                 the windows and layers the compositor lists, from front to back
//!   probe click X Y [TIMES]        a click at logical coordinates
//!   probe key SHORTCUT             a key or shortcut, as in the commands (ctrl+a, return…)
//!   probe text TEXT                types the text
//!   probe text_after MS TEXT       the same, MS milliseconds after creating the virtual keyboard
//!   probe keymap                   which modifier types the characters outside the layout, and how many fit at once
//!   probe watch SECONDS            shows what the watcher of the user sees
//!   probe idle SECONDS             waits until the user has not touched the PC for SECONDS (or says that they are using it)
//!   probe activity SECONDS         when the user does something, as the compositor tells it (it sets nothing up)
//!   probe partials WAV [hands_free]  when each piece of the transcription of a recorded sentence arrives

use std::sync::Arc;

use super::capture::LinFrames;
use super::compositor::Compositor;
use super::input::LinInput;
use super::watch::{Handlers, UserWatch};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::KeyChord;
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::Point;
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::screen::{FrameSource, capture_of, settled};

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).cloned();
    let number = |i: usize| args.get(i).and_then(|v| v.parse::<f64>().ok());
    let result = match args.first().map(String::as_str) {
        Some("screen") => screen(arg(1)),
        Some("screens") => screens(arg(1)),
        Some("windows") => windows(),
        Some("click") => match (number(1), number(2)) {
            (Some(x), Some(y)) => act(InputAction::Click(Point::new(x, y), number(3).unwrap_or(1.0) as u32)),
            _ => Err("usage: probe click X Y [TIMES]".into()),
        },
        Some("key") => match arg(1).and_then(|k| KeyChord::parse(&k)) {
            Some(chord) => act(InputAction::Key(chord)),
            None => Err("usage: probe key SHORTCUT".into()),
        },
        Some("text") => match arg(1) {
            Some(t) => act(InputAction::Text(t)),
            None => Err("usage: probe text TEXT".into()),
        },
        Some("keymap") => {
            let map = super::input::typing_keymap();
            Ok(format!("AltGr: {}; room for {} characters", map.altgr(), map.capacity()))
        }
        Some("watch") => watcher(number(1).unwrap_or(10.0)),
        Some("idle") => {
            let seconds = number(1).unwrap_or(180.0);
            super::idle::wait_idle(seconds)
                .map(|idle| if idle { format!("idle: {seconds:.0} s without use") } else { "active: somebody is using it".into() })
        }
        Some("activity") => activity(number(1).unwrap_or(10.0)),
        Some("partials") => super::probe_voice::partials(arg(1), arg(2)),
        Some("text_after") => match (number(1), arg(2)) {
            (Some(ms), Some(t)) => act_after(ms, InputAction::Text(t)),
            _ => Err("usage: probe text_after MS TEXT".into()),
        },
        _ => Err(concat!("usage: ", tech_name!(), " probe screen|screens|windows|click|key|text|text_after|keymap|watch|idle|activity|partials …").to_string()),
    };
    match result {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(e) => {
            eprintln!("{} probe: {e}", crate::brand::TECH);
            1
        }
    }
}

fn screen(file: Option<String>) -> Result<String, String> {
    let file = file.ok_or("the file is missing")?;
    let started = now_ms();
    let frames: Arc<LinFrames> = LinFrames::start(Box::new(|| None))?;
    frames.wake();
    let opened = now_ms();
    while frames.latest().is_none() {
        if let Some(e) = frames.last_error() {
            return Err(e);
        }
        if now_ms() - opened > 5_000.0 {
            return Err("no frame came in 5 s".into());
        }
        sleep_ms(5.0);
    }
    let first = now_ms();
    let frame = frames.latest().ok_or("no frame")?;
    let original = frame.original.as_ref().ok_or("no original capture")?;
    std::fs::write(&file, original.jpeg(85)).map_err(|e| format!("{file}: {e}"))?;
    let d = frames.display();
    Ok(format!(
        "screen={}x{} model={}x{} monitor=({},{} {}x{}) connect_ms={:.0} first_frame_ms={:.0}",
        original.width,
        original.height,
        frame.image.width,
        frame.image.height,
        d.x,
        d.y,
        d.w,
        d.h,
        opened - started,
        first - opened
    ))
}

fn screens(folder: Option<String>) -> Result<String, String> {
    let folder = std::path::PathBuf::from(folder.ok_or("the folder is missing")?);
    let compositor = Compositor::detect();
    let frames: Arc<dyn FrameSource> = LinFrames::start(Box::new(move || compositor.focused_output()))?;
    frames.wake();
    let opened = now_ms();
    let mut lines = Vec::new();
    for (i, s) in frames.listed().iter().enumerate() {
        let (m, r) = (&s.monitor, s.monitor.rect);
        let capture = capture_of(&frames, r).ok_or("the monitor is gone")?;
        let frame = settled(&*capture, opened, None, 5_000.0, &|| false).ok_or(format!("no frame of {} came in 5 s", m.id))?;
        let first = now_ms() - opened;
        let original = frame.original.as_ref().ok_or("no original capture")?;
        let file = folder.join(format!("{}.jpg", i + 1));
        std::fs::write(&file, original.jpeg(85)).map_err(|e| format!("{}: {e}", file.display()))?;
        lines.push(format!(
            "{} {} place={:?} pointer={} rect=({},{} {}x{}) pixels={}x{} scale={} image={}x{} model={}x{} ready_ms={first:.0}",
            i + 1,
            m.id,
            s.place,
            s.has_user,
            r.x,
            r.y,
            r.w,
            r.h,
            m.width,
            m.height,
            m.scale,
            original.width,
            original.height,
            frame.image.width,
            frame.image.height,
        ));
    }
    Ok(lines.join("\n"))
}

fn windows() -> Result<String, String> {
    let c = Compositor::detect();
    let mut lines = vec![format!("compositor={} focused_monitor={:?}", c.name(), c.focused_output())];
    for w in c.windows() {
        lines.push(format!(
            "{:x} pid={} class={} layer={} focused={} rect=({},{} {}x{}) title={:?}",
            w.id, w.pid, w.class, w.layer, w.focused, w.rect.x, w.rect.y, w.rect.w, w.rect.h, w.title
        ));
    }
    Ok(lines.join("\n"))
}

/// A silent watcher for the test devices. Without a compositor: on Hyprland it sets no shortcuts, and when it ends it does
/// not remove those of an app that is running.
fn quiet_watch() -> Result<Arc<UserWatch>, String> {
    let handlers = Handlers { talk: Box::new(|_| {}), stop: Box::new(|_| {}), input: Box::new(|_| {}) };
    UserWatch::start(Compositor::Other, false, Some((crate::core::talk::TalkKey::RightCtrl, false)), handlers)
}

/// A test gesture of `touch`.
enum Gesture {
    /// Holds the talk key for that many milliseconds.
    Talk(f64),
    /// Holds the talk key for that many milliseconds and, halfway through, performs the gesture.
    TalkWith(f64, InputAction),
    /// Two taps of the talk key: hands-free.
    DoubleTap,
    Act(InputAction),
}

/// `touch [MS] [physical] [GESTURE…]`, as on Windows: gestures that the app takes for the user's. `talk MS` (at most 30 s),
/// `talk_with MS GESTURE` (the key held and, halfway, a click or a key), `hands_free`, `click X Y` (logical coordinates),
/// `key NAME` and `text TEXT`. They come from a virtual keyboard and mouse of this process, which the compositor treats like
/// real ones (shortcuts included). With `physical`, the talk key (Right Ctrl) comes from a uinput keyboard, which the
/// compositor treats like one that is plugged in, with its XKB options: it first waits for the app to see it (it looks every
/// 3 s).
pub fn touch(args: &[String]) -> i32 {
    let number = |i: usize| args.get(i).and_then(|v| v.parse::<f64>().ok());
    let mut i = 0;
    let mut delay = 0.0;
    if let Some(ms) = number(0) {
        delay = ms.clamp(0.0, 60_000.0);
        i = 1;
    }
    let mut real = false;
    let mut gestures = Vec::new();
    while i < args.len() {
        let action = |i: usize| match args.get(i).map(String::as_str) {
            Some("click") => number(i + 1).zip(number(i + 2)).map(|(x, y)| (InputAction::Click(Point::new(x, y), 1), 3)),
            Some("key") => args.get(i + 1).and_then(|k| KeyChord::parse(k)).map(|c| (InputAction::Key(c), 2)),
            Some("text") => args.get(i + 1).map(|t| (InputAction::Text(t.clone()), 2)),
            _ => None,
        };
        let gesture = match args[i].as_str() {
            "physical" => {
                real = true;
                i += 1;
                continue;
            }
            "talk" => number(i + 1).map(|ms| (Gesture::Talk(ms.clamp(0.0, 30_000.0)), 2)),
            "talk_with" => number(i + 1)
                .zip(action(i + 2))
                .map(|(ms, (a, used))| (Gesture::TalkWith(ms.clamp(0.0, 30_000.0), a), 2 + used)),
            "hands_free" => Some((Gesture::DoubleTap, 1)),
            _ => action(i).map(|(a, used)| (Gesture::Act(a), used)),
        };
        let Some((gesture, used)) = gesture else {
            eprintln!("{} touch: cannot read {:?}", crate::brand::TECH, args[i]);
            return 2;
        };
        gestures.push(gesture);
        i += used;
    }
    match touch_with(delay, real, &gestures) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{} touch: {e}", crate::brand::TECH);
            1
        }
    }
}

/// How long the app takes to see a new keyboard (polls every 3 s) and set its shortcuts.
const REAL_KEYBOARD_MS: f64 = 4500.0;

fn touch_with(delay: f64, real: bool, gestures: &[Gesture]) -> Result<(), String> {
    let frames = LinFrames::start(Box::new(|| None))?;
    let input = LinInput::start(frames, quiet_watch()?, Log::none())?;
    let rctrl = crate::core::talk::TalkKey::RightCtrl.evdev() as u16;
    let mut keyboard = if real { Some(super::uinput::RealKeyboard::create(&[rctrl])?) } else { None };
    sleep_ms(delay.max(if real { REAL_KEYBOARD_MS } else { NEW_SEAT_MS }));
    let failed = |e: Rejection| format!("not done: {}", e.code());
    let mut talk = |down: bool| match keyboard.as_mut() {
        Some(k) => k.key(rctrl, down),
        None => input.talk_key(down).map_err(failed),
    };
    for gesture in gestures {
        match gesture {
            Gesture::Talk(ms) => {
                talk(true)?;
                sleep_ms(*ms);
                talk(false)?;
            }
            Gesture::TalkWith(ms, action) => {
                talk(true)?;
                sleep_ms(ms / 2.0);
                let done = input.perform(action).map_err(failed);
                sleep_ms(ms / 2.0);
                talk(false)?;
                done?;
            }
            Gesture::DoubleTap => {
                for _ in 0..2 {
                    talk(true)?;
                    sleep_ms(60.0);
                    talk(false)?;
                    sleep_ms(120.0);
                }
            }
            Gesture::Act(action) => input.perform(action).map_err(failed)?,
        }
    }
    // Let the compositor process it before exiting (on close, the virtual devices disappear).
    sleep_ms(150.0);
    Ok(())
}

fn act(action: InputAction) -> Result<String, String> {
    act_after(0.0, action)
}

/// How long apps take to adopt a keyboard or mouse when the seat had none (a compositor without physical devices,
/// like the test sway): whatever arrives first is lost.
const NEW_SEAT_MS: f64 = 300.0;

/// Like `act`, waiting `ms` between creating the virtual devices and using them.
fn act_after(ms: f64, action: InputAction) -> Result<String, String> {
    let frames = LinFrames::start(Box::new(|| None))?;
    let watch = quiet_watch()?;
    let input = LinInput::start(frames, watch, Log::none())?;
    sleep_ms(ms.max(NEW_SEAT_MS));
    let started = now_ms();
    input.perform(&action).map_err(|e| format!("not done: {}", e.code()))?;
    // Let the compositor process it before exiting (on close, the virtual keyboard disappears).
    sleep_ms(150.0);
    Ok(format!("done in {:.0} ms", now_ms() - started))
}

fn activity(seconds: f64) -> Result<String, String> {
    let compositor = Compositor::detect();
    let until = now_ms() + seconds * 1000.0;
    let mut pointer = compositor.cursor();
    let at_rest = || println!("{:.0} at rest: from here on it tells", now_ms());
    super::idle::listen(&|| now_ms() < until, &at_rest, &mut |began| {
        let at = compositor.cursor();
        let moved = std::mem::replace(&mut pointer, at) != at;
        println!("{:.0} since {began:.0}, the pointer {}", now_ms(), if moved { "moved" } else { "did not move" });
    })?;
    Ok("end".into())
}

fn watcher(seconds: f64) -> Result<String, String> {
    let w = UserWatch::start(
        Compositor::detect(),
        false,
        Some((crate::core::talk::TalkKey::RightCtrl, false)),
        Handlers {
            talk: Box::new(|g| println!("{:.0} talk {g:?}", now_ms())),
            stop: Box::new(|r| println!("{:.0} stop {}", now_ms(), r.code())),
            input: Box::new(|what| println!("{:.0} {}", now_ms(), what.code())),
        },
    )?;
    println!("source={}", w.source().name());
    let mut heard = false;
    let until = now_ms() + seconds * 1000.0;
    while now_ms() < until {
        // As while a guide waits for the user: it also says when they type.
        w.guiding();
        if std::mem::replace(&mut heard, w.hears_user()) != heard {
            println!("{:.0} {}", now_ms(), if heard { "it hears the user" } else { "it does not hear the user" });
        }
        sleep_ms(200.0);
    }
    Ok("end".into())
}
