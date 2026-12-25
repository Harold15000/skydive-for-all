//! The Linux user watcher: the talk key, Esc, and takeover. What it sees goes through `run::watch`, like on Windows.
//! Two sources, depending on what the system leaves available:
//!
//! - evdev (`/dev/input/event*`, if the user can read it: group `input`, where Omarchy puts them). Sees all physical input
//!   (keys, buttons, wheel, movement) and none of the app's virtual input, so no need to mark its own events. Nor does it see
//!   what comes from another computer (LAN Mouse).
//! - Hyprland without evdev: the talk key and Esc via global shortcuts that do not swallow the key (`bindn … global`,
//!   Hyprland shortcut protocol); while the app acts, also clicks. Shortcuts also fire on the app's keys and clicks: what
//!   arrives immediately after one of its own is echo. Other keys are not seen (like with `only_esc_stops`).
//!
//! In Hyprland, while the app acts, the pointer is also checked periodically via its socket, so a mouse that comes from
//! another computer stops a task too.
//!
//! In both cases there are keys that are not seen: the ones just said, or those that come from another computer. While a
//! guide waits for the user, and once they have been told that a task is done, the compositor tells when they do something
//! (`idle::listen`), and what is neither the pointer, a click nor the talk key counts as typing. It does not stop a task: it
//! also tells of what comes from the app itself, late, and of a video that begins.
//!
//! Without either (sway without group `input`), no one can stop the app from the keyboard: only the capsule and local
//! control.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::Value;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

use super::compositor::Compositor;
use super::keymap::KEY_ESC;
use super::protocols::global_shortcuts::{hyprland_global_shortcut_v1 as shortcut, hyprland_global_shortcuts_manager_v1 as manager};
use super::shm::dispatch_for;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::{Point, Rect};
use crate::core::rejection::Rejection;
use crate::core::screens::containing;
use crate::core::talk::{TalkGesture, TalkKey};
use crate::run::watch::{Raw, Reaction, Watch};

/// How often the key state is checked.
const CHECK_MS: u64 = 250;
/// A shortcut that fires this long after the app's key or click is its echo.
const ECHO_MS: f64 = 400.0;
/// After the app's last action, the pointer and clicks are still watched for this duration.
const ACTING_MS: f64 = 10_000.0;
const CURSOR_POLL_MS: f64 = 40.0;
/// It is a hand that moves the pointer when it has moved in this many looks, each one at most this long after the one before.
const HAND_LOOKS: u32 = 3;
const HAND_MS: f64 = 150.0;
/// How often new keyboards and mice are searched for in evdev.
const RESCAN_MS: f64 = 3_000.0;
/// The value of one touch panel step relative to a mouse pixel, to measure how much it moved.
const ABS_SCALE: f64 = 0.25;
/// How long the user is listened to after a guide says that it waits for them. It says so again every 3 s.
const GUIDING_MS: f64 = 5_000.0;
/// What the compositor tells this long after a click or a move of the pointer is not typing: the end of the same, or the
/// input method that wakes up in the field that was clicked. No hand gets to the keyboard so soon.
const NOT_TYPING_MS: f64 = 400.0;

/// What the watcher does with what it sees. Called from its thread: it must not wait for anything.
pub struct Handlers {
    pub talk: Box<dyn Fn(TalkGesture) + Send>,
    pub stop: Box<dyn Fn(Rejection) + Send>,
    /// The user did something, when only Esc stops a task: a guide may be waiting for it.
    pub input: Box<dyn Fn(Rejection) + Send>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Evdev,
    Hyprland,
    Nothing,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Evdev => "evdev",
            Source::Hyprland => "hyprland shortcuts",
            Source::Nothing => "none",
        }
    }
}

#[derive(Default)]
struct Own {
    /// The keys the app sent and when.
    keys: Vec<(u32, f64)>,
    button_at: f64,
    /// Where the app has moved the pointer, and when: the last place, and those of a moment before it.
    pointer: Vec<(Point, f64)>,
    /// The compositor is taking the pointer somewhere because the app asked for a window or a monitor.
    is_warping: bool,
}

impl Own {
    fn goes_to(&mut self, at: Point) {
        let now = now_ms();
        self.pointer.retain(|(_, then)| now - then < ECHO_MS);
        self.pointer.push((at, now));
    }

    /// The pointer is there because of the app. While it drags something, the compositor can be a step behind.
    fn moved_pointer(&self, to: Point) -> bool {
        self.is_warping || self.pointer.iter().any(|(own, _)| is_close(*own, to))
    }
}

fn is_close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= 1.5 && (a.y - b.y).abs() <= 1.5
}

/// What one look after another at the pointer says of who moves it.
#[derive(Default)]
struct Looks {
    last: Option<Point>,
    /// It moves, and it is not the app: from where that counts, in how many looks and when the last one was.
    moving: Option<(Point, u32, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Looked {
    Still,
    /// By the app, or by the compositor because of it.
    Taken,
    /// By a hand, from one place to another.
    Moved(Point, Point),
}

impl Looks {
    /// `is_own`: it is there because of the app. Hyprland takes it to a window too, when the workspace is another one or when a
    /// window asks for the focus, which can be a while after the app did something, and Omarchy comes with both. Those are one or
    /// two jumps, and a hand goes on.
    fn next(&mut self, at: Point, is_own: bool, now: f64) -> Looked {
        let Some(last) = self.last else {
            self.last = Some(at);
            return Looked::Taken;
        };
        if is_close(last, at) {
            // The place stays, or it would never move little by little.
            return Looked::Still;
        }
        self.last = Some(at);
        let (from, looks, _) = self.moving.take().filter(|(_, _, then)| now - then <= HAND_MS).unwrap_or((last, 0, now));
        if is_own {
            return Looked::Taken;
        }
        if looks + 1 < HAND_LOOKS {
            self.moving = Some((from, looks + 1, now));
            return Looked::Taken;
        }
        self.moving = Some((at, looks, now));
        Looked::Moved(from, at)
    }
}

/// It is on another monitor from one look to the next: a window has come up there and the compositor has taken the pointer
/// with it. A hand that takes it there moves it on both sides.
fn is_taken_along(monitors: &[Rect], from: Point, to: Point) -> bool {
    containing(monitors, from) != containing(monitors, to)
}

/// There is no talk key.
const NO_KEY: u32 = u32::MAX;

struct Shared {
    own: Mutex<Own>,
    /// The code of the talk key, or `NO_KEY`. It can change while the app runs.
    talk: AtomicU32,
    /// What a shortcut of the talk key has down. Its release is told with this same code, also when the talk key is another
    /// one by then or the shortcut is gone; if not, the watcher would go on counting it as down.
    pressed: Mutex<Option<u32>>,
    talk_down: AtomicBool,
    /// The talk key is held down and the focused app does not see it as a modifier: what sends input does not wait
    /// for it to be released.
    talk_free: AtomicBool,
    /// When the user last touched the mouse or keyboard (what is seen).
    last_user: AtomicU64,
    acting_until: AtomicU64,
    acting: Mutex<bool>,
    acting_signal: Condvar,
    guiding_until: AtomicU64,
    /// There is a thread for `idle::listen`.
    listening: AtomicBool,
    /// It has said that the user was still, so it would tell if they did something now.
    would_tell: AtomicBool,
    /// When something last happened that is not typing, or that the app did itself.
    not_typing_at: AtomicU64,
    /// Where the pointer would be if it only added up what the user moves. The devices do not say where it is.
    hand: Mutex<Point>,
    /// When a device of this computer last moved it.
    device_moved_at: AtomicU64,
    alive: AtomicBool,
    quit: AtomicBool,
}

impl Shared {
    fn new(talk: Option<u32>) -> Shared {
        Shared {
            own: Mutex::new(Own::default()),
            talk: AtomicU32::new(talk.unwrap_or(NO_KEY)),
            pressed: Mutex::new(None),
            talk_down: AtomicBool::new(false),
            talk_free: AtomicBool::new(false),
            last_user: AtomicU64::new(now_ms().to_bits()),
            acting_until: AtomicU64::new(0f64.to_bits()),
            acting: Mutex::new(false),
            acting_signal: Condvar::new(),
            guiding_until: AtomicU64::new(0f64.to_bits()),
            listening: AtomicBool::new(false),
            would_tell: AtomicBool::new(false),
            not_typing_at: AtomicU64::new(0f64.to_bits()),
            hand: Mutex::new(Point::default()),
            device_moved_at: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
            alive: AtomicBool::new(true),
            quit: AtomicBool::new(false),
        }
    }

    fn talk(&self) -> Option<u32> {
        Some(self.talk.load(Ordering::SeqCst)).filter(|code| *code != NO_KEY)
    }

    /// A shortcut of the talk key goes down. It means nothing if there is no longer a talk key.
    fn press(&self, tx: &Sender<Raw>, free: bool) {
        let mut pressed = self.pressed.lock().unwrap_or_else(|e| e.into_inner());
        let Some(code) = self.talk() else { return };
        *pressed = Some(code);
        self.talk_free.store(free, Ordering::SeqCst);
        self.talk_down.store(true, Ordering::SeqCst);
        let _ = tx.send(Raw::Key { code, down: true, own: false });
    }

    /// It goes up, or nobody is going to tell that it does.
    fn let_go(&self, tx: &Sender<Raw>) {
        let mut pressed = self.pressed.lock().unwrap_or_else(|e| e.into_inner());
        self.talk_free.store(false, Ordering::SeqCst);
        self.talk_down.store(false, Ordering::SeqCst);
        if let Some(code) = pressed.take() {
            let _ = tx.send(Raw::Key { code, down: false, own: false });
        }
    }

    fn user(&self) {
        self.last_user.store(now_ms().to_bits(), Ordering::SeqCst);
    }

    fn echo_of_key(&self, code: u32) -> bool {
        let now = now_ms();
        self.own.lock().unwrap_or_else(|e| e.into_inner()).keys.iter().any(|(k, at)| *k == code && now - at < ECHO_MS)
    }

    fn echo_of_button(&self) -> bool {
        now_ms() - self.own.lock().unwrap_or_else(|e| e.into_inner()).button_at < ECHO_MS
    }

    fn acting(&self) -> bool {
        now_ms() < f64::from_bits(self.acting_until.load(Ordering::SeqCst))
    }

    fn guiding(&self) -> bool {
        now_ms() < f64::from_bits(self.guiding_until.load(Ordering::SeqCst)) && !self.quit.load(Ordering::SeqCst)
    }

    /// Whether it would know that the user does something now. The devices are not enough: they say nothing of a mouse and a keyboard
    /// that come from another computer (LAN Mouse).
    fn hears(&self) -> bool {
        self.alive.load(Ordering::SeqCst) && self.would_tell.load(Ordering::SeqCst)
    }

    fn not_typing(&self) {
        self.not_typing_at.store(now_ms().to_bits(), Ordering::SeqCst);
    }

    fn hand(&self) -> std::sync::MutexGuard<'_, Point> {
        self.hand.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The pointer has gone from one place of the screen to another, and no device of this computer moved it. The devices tell
    /// what they move from a place of their own, so this goes on from there.
    fn moved_by_another(&self, from: Point, to: Point) -> [Raw; 2] {
        let mut hand = self.hand();
        let was = *hand;
        *hand = Point::new(was.x + to.x - from.x, was.y + to.y - from.y);
        [was, *hand].map(|at| Raw::Move { at, own: false })
    }
}

pub struct UserWatch {
    shared: Arc<Shared>,
    takeovers: Arc<AtomicU64>,
    source: Source,
    compositor: Compositor,
    /// To the watcher.
    raw: Sender<Raw>,
    binds: Mutex<Binds>,
    /// How shortcuts are set in this Hyprland; known when the first one is set.
    dialect: Mutex<Option<Dialect>>,
    /// The talk key, if there is one, and that the focused app does not see it.
    talk: Mutex<Option<(TalkKey, bool)>>,
    /// Only one thread at a time sets the shortcuts of Esc and the talk key.
    installing: Mutex<()>,
    /// How many times it has set them.
    installed: AtomicU64,
    /// How the talk key is heard now.
    plan: Mutex<TalkPlan>,
    /// There is a talk key, but the user already had a shortcut on it.
    unheard: AtomicBool,
    /// This Hyprland takes no shortcuts in any way that the app knows.
    takes_none: AtomicBool,
    /// Who is told what the system keeps from the app, each time that it can be something else.
    tells: Mutex<Option<Lacking>>,
    /// Hyprland did not answer something in time, and it is not known if it did it: it is tried again shortly.
    unsure: AtomicBool,
    /// With right Ctrl remapped on real keyboards, the XKB options to restore on exit.
    remapped_from: Mutex<Option<String>>,
    /// Where those options are noted, for whoever has to restore them if the app does not.
    marker: Option<PathBuf>,
    /// The process that restores the original state if the app exits without doing so.
    guard: Mutex<Option<std::process::Child>>,
}

/// It gets a sentence for the user, or None when nothing is missing.
pub type Lacking = Box<dyn Fn(Option<&'static str>) + Send>;

/// How the app hears the talk key in Hyprland.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TalkPlan {
    /// Right Ctrl, which the focused app sees: input waits for it to be released.
    Seen,
    /// A non-modifier key (Pause, F13…). A click while it is held down is a normal click.
    Key,
    /// Right Ctrl stops being Ctrl on real keyboards while the app is open (`korean:rctrl_hangul`), and the shortcut,
    /// by its code, swallows it. On virtual ones (LAN Mouse, with its own layout) it remains Ctrl: from them, it is
    /// expected.
    Remapped { physical: Vec<String> },
    /// There is no talk key: no voice, or the app on hold.
    Off,
}

impl TalkPlan {
    pub fn name(&self) -> &'static str {
        match self {
            TalkPlan::Off => "none",
            TalkPlan::Seen => "apps see it",
            TalkPlan::Key => "not a modifier",
            TalkPlan::Remapped { .. } => "Right Ctrl remapped on real keyboards",
        }
    }
}

/// The XKB option that leaves right Ctrl as Hangul: a non-modifier key.
const RCTRL_OPTION: &str = "korean:rctrl_hangul";
const RCTRL_NAME: &str = "Control_R";
/// Right Ctrl by its XKB code (evdev 97 + 8): the shortcut does not depend on its value on each keyboard.
const RCTRL_CODE: &str = "code:105";
/// Virtual keyboards in Hyprland: they bring their own layout, and the option does not change them.
const VIRTUAL_KEYBOARD: &str = "hl-virtual-keyboard";
/// How often to check for a new keyboard with right Ctrl remapped, and to try again what Hyprland did not answer.
const KEYBOARD_SCAN_MS: f64 = 3000.0;
/// How many times the app, as it closes, asks a Hyprland that does not answer.
const CLOSE_TRIES: usize = 2;
/// And the guard, that nobody waits for.
const GUARD_TRIES: usize = 20;

/// XKB options with right Ctrl as Hangul. Without repeating it, if it was already there.
fn with_rctrl(options: &str) -> String {
    if has_rctrl(options) {
        return options.to_string();
    }
    if options.is_empty() { RCTRL_OPTION.to_string() } else { format!("{options},{RCTRL_OPTION}") }
}

/// XKB options without it.
fn without_rctrl(options: &str) -> String {
    options.split(',').filter(|o| !o.is_empty() && *o != RCTRL_OPTION).collect::<Vec<_>>().join(",")
}

fn has_rctrl(options: &str) -> bool {
    options.split(',').any(|o| o == RCTRL_OPTION)
}

/// XKB options that can be written as-is (Hyprland's never carry anything else).
fn plain_options(options: &str) -> bool {
    options.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | ',' | '-' | '+' | '(' | ')'))
}

/// A shortcut that the app sets in Hyprland.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Bind {
    mods: &'static str,
    /// The key by name (`Control_R`, `mouse:272`) or by code (`code:105`).
    key: String,
    action: &'static str,
    /// It swallows the key: the focused app does not receive it.
    consuming: bool,
    /// Only these keyboards (`true`) or all except these (`false`). Lua only.
    devices: Option<(bool, Vec<String>)>,
    /// If it goes by code, what else that key is called.
    names: &'static [&'static str],
}

impl Bind {
    fn plain(mods: &'static str, key: &str, action: &'static str) -> Bind {
        Bind { mods, key: key.to_string(), action, consuming: false, devices: None, names: &[] }
    }

    /// A talk key that is not a modifier. By its code, because of what `keysyms` says.
    fn free_key(talk: TalkKey, consuming: bool) -> Bind {
        Bind { consuming, names: talk.keysyms(), ..Bind::plain("", &talk.xkb_code(), "talk_free") }
    }

    /// The same keys as an existing shortcut. One per code whose code could not be read (`UNKNOWN_CODE`) may be this:
    /// it counts as if it were.
    fn same_keys(&self, e: &Existing) -> bool {
        e.modmask == modmask(self.mods)
            && match self.key.strip_prefix("code:").and_then(|c| c.parse::<i64>().ok()) {
                Some(code) => e.keycode == code || (e.key.is_empty() && e.keycode == UNKNOWN_CODE),
                None => e.key == self.key.to_lowercase(),
            }
    }

    /// The user already has a shortcut on that key, with any of its names: both would go off. One of a submap only counts if it is
    /// written in the same way: Hyprland would remove it together with the one of the app.
    fn is_taken(&self, e: &Existing) -> bool {
        let named = e.modmask == modmask(self.mods) && self.names.iter().any(|name| e.key.eq_ignore_ascii_case(name));
        e.ours().is_none() && (named && !e.in_submap || self.same_keys(e))
    }
}

/// The code of a code-based shortcut that could not be read.
const UNKNOWN_CODE: i64 = -1;

/// In Lua (Hyprland 0.56), a code-based shortcut appears in `binds -j` without a key and with code 0: it is stored
/// separately (`sMkKeys`). The text list (`binds`) puts in its place what was given to `hl.bind` («CTRL + code:105»),
/// in the same order. This extracts, from the text list, what appears as the key for each shortcut; empty if not as
/// expected.
fn shown_keys(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut keys = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let header = line.strip_prefix("bind").is_some_and(|flags| flags.chars().all(|c| "lmrenadx".contains(c)));
        if !header || !lines.get(i + 1).is_some_and(|l| l.starts_with("\tmodmask: ")) {
            continue;
        }
        match lines.get(i + 3).and_then(|l| l.strip_prefix("\tkey: ")) {
            Some(key) => keys.push(key.to_string()),
            None => return Vec::new(),
        }
    }
    keys
}

/// The code of a shortcut, as written («CTRL + code:105» → 105). None if not code-based.
fn code_of(shown: &str) -> Option<i64> {
    shown.rsplit('+').next()?.trim().strip_prefix("code:")?.parse().ok()
}

/// How shortcuts are set in Hyprland. With classic configuration, using `keyword`. With `hyprland.lua` (Hyprland
/// 0.56; this is how Omarchy ships) `keyword` no longer works («Use eval») and they are set in Lua with `eval`. In
/// Lua the shortcut appears in the list as `__lua`, so it is recognized by its description (`skydive-for-all:…`). On
/// key release it notifies the same as with `global`: the CTRL shortcut fires on releasing Control_R. The app
/// shortcuts never carry `dont_inhibit` or `allow_input_capture`: while LAN Mouse sends the keyboard to another
/// machine, they do not fire, and the key belongs to that machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dialect {
    Keyword,
    Lua,
}

impl Dialect {
    fn bind(self, b: &Bind, tag: &str) -> String {
        match self {
            Dialect::Keyword => {
                format!("keyword {} {},{},global,{tag}", if b.consuming { "bind" } else { "bindn" }, b.mods, b.key)
            }
            Dialect::Lua => {
                let mut options = Vec::new();
                if !b.consuming {
                    options.push("non_consuming = true".to_string());
                }
                options.push(format!("description = \"{tag}\""));
                if let Some((inclusive, list)) = &b.devices {
                    let names: Vec<String> = list.iter().map(|n| super::compositor::lua_string(n)).collect();
                    options.push(format!("device = {{ inclusive = {inclusive}, list = {{ {} }} }}", names.join(", ")));
                }
                format!(
                    "eval hl.bind(\"{}\", hl.dsp.global(\"{tag}\"), {{ {} }})",
                    lua_keys(b.mods, &b.key),
                    options.join(", ")
                )
            }
        }
    }

    fn unbind(self, mods: &str, key: &str) -> String {
        match self {
            Dialect::Keyword => format!("keyword unbind {mods},{key}"),
            Dialect::Lua => format!("eval hl.unbind(\"{}\")", lua_keys(mods, key)),
        }
    }

    /// The XKB options of all keyboards (those that do not ship their own distribution).
    fn kb_options(self, value: &str) -> String {
        match self {
            Dialect::Keyword => format!("keyword input:kb_options {value}"),
            Dialect::Lua => format!("eval hl.config({{ [\"input.kb_options\"] = {} }})", super::compositor::lua_string(value)),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Dialect::Keyword => "keyword",
            Dialect::Lua => "lua",
        }
    }
}

/// The current XKB options of Hyprland.
fn read_kb_options(compositor: &Compositor) -> Option<String> {
    kb_options_in(&compositor.hypr(KB_OPTIONS).ok()?)
}

const KB_OPTIONS: &str = "j/getoption input:kb_options";

fn kb_options_in(answer: &str) -> Option<String> {
    let value: Value = serde_json::from_str(answer).ok()?;
    let options = value["str"].as_str()?.trim();
    Some(if options == "[[EMPTY]]" { String::new() } else { options.to_string() })
}

/// Removes the right Ctrl option if it was not in `original`. The rest of the current state remains, even if it
/// changed in the meantime. False if it is not known that it is gone: Hyprland did not answer in time.
fn restore_kb_options(compositor: &Compositor, dialect: Dialect, original: &str) -> bool {
    let Some(now) = read_kb_options(compositor) else { return false };
    if !has_rctrl(&now) || has_rctrl(original) {
        return true;
    }
    let _ = compositor.hypr(&dialect.kb_options(&without_rctrl(&now)));
    read_kb_options(compositor).is_some_and(|now| !has_rctrl(&now))
}

/// `keyboard-guard lua|keyword`: waits for its input to close (the app that started it holds it) and, if the marker
/// is still there, the app ended without leaving right Ctrl as it was: it leaves it.
pub fn keyboard_guard(dialect: Option<&str>) -> i32 {
    // With a different name, so it is not counted as the app (in `ps`, nor in what the tests app searches for).
    let _ = std::fs::write("/proc/self/comm", "skydive-keyboard");
    let dialect = if dialect == Some("keyword") { Dialect::Keyword } else { Dialect::Lua };
    let mut rest = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut rest);
    let Some(marker) = remap_marker() else { return 0 };
    let Ok(original) = std::fs::read_to_string(&marker) else { return 0 };
    // While Hyprland does not answer, again: nobody else is left to do it.
    for _ in 0..GUARD_TRIES {
        let compositor = Compositor::detect();
        // And removes its right Ctrl shortcuts by code: one swallows the key, and without the app no one hears it.
        let unbinds = [dialect.unbind("", RCTRL_CODE), dialect.unbind("CTRL", RCTRL_CODE)];
        let is_over = !matches!(compositor, Compositor::Hyprland(_));
        if is_over || restore_kb_options(&compositor, dialect, original.trim()) && compositor.hypr_batch(&unbinds).is_ok() {
            let _ = std::fs::remove_file(&marker);
            break;
        }
        sleep_ms(500.0);
    }
    0
}

/// «CTRL» and «Control_R» → «CTRL + Control_R», as in `hyprland.lua`.
fn lua_keys(mods: &str, key: &str) -> String {
    if mods.is_empty() { key.to_string() } else { format!("{mods} + {key}") }
}

/// What a shortcut carries so that Hyprland tells the app: `app:action`, with the app that registered in the global
/// shortcuts protocol.
fn shortcut_tag(app: &str, action: &str) -> String {
    format!("{app}:{action}")
}

/// What Hyprland returns for a `keyword` when the configuration is Lua. Since 0.57 it always is, and there is no `keyword`.
fn wants_lua(reply: &str) -> bool {
    ["non-legacy", "Use eval", "unknown request"].iter().any(|said| reply.contains(said))
}

/// Since Hyprland 0.57 a modifier by its name carries its own mask, written or not: «Control_R» is told, and goes off, as «CTRL +
/// Control_R». Its text list also has the flags apart; until then they were in the first line («bindnd»).
fn names_carry_their_mask(list: &str) -> bool {
    list.lines().nth(1).is_some_and(|line| line.starts_with("\tflags:"))
}

/// A shortcut already present in Hyprland.
#[derive(Clone)]
struct Existing {
    modmask: i64,
    /// In lowercase.
    key: String,
    keycode: i64,
    arg: String,
    description: String,
    /// It only goes off inside a submap. Those of the app are never in one.
    in_submap: bool,
}

impl Existing {
    /// How the app set it, now or in an earlier session. None: it is of the user.
    fn ours(&self) -> Option<Dialect> {
        let prefix = shortcut_tag(crate::brand::TECH, "");
        if self.arg.starts_with(&prefix) {
            Some(Dialect::Keyword)
        } else if self.description.starts_with(&prefix) {
            Some(Dialect::Lua)
        } else {
            None
        }
    }
}

/// Modifiers and key of a shortcut.
type Keys = (String, String);

/// The shortcuts the app set in Hyprland, or may have, to remove them on exit.
#[derive(Default)]
struct Binds {
    permanent: Vec<Keys>,
    clicks: Vec<Keys>,
}

/// The talk key shortcuts, depending on how it is heard. Each one, also with CTRL: on releasing right Ctrl, or with
/// left Ctrl held down, the modifiers carry it.
fn talk_binds(plan: &TalkPlan, talk: Option<(TalkKey, bool)>) -> Vec<Bind> {
    let Some((talk, swallow)) = talk else { return vec![] };
    let both = |bind: Bind| ["", "CTRL"].into_iter().map(|mods| Bind { mods, ..bind.clone() }).collect::<Vec<_>>();
    match plan {
        TalkPlan::Seen => both(Bind::plain("", RCTRL_NAME, "talk")),
        // Not a modifier: the focused app sees nothing that changes a click, whether it swallows it or not.
        TalkPlan::Key => both(Bind::free_key(talk, swallow)),
        TalkPlan::Remapped { physical } => {
            let on = |action, real| Bind { consuming: real, devices: Some((real, physical.clone())), ..Bind::plain("", RCTRL_CODE, action) };
            let mut binds = both(on("talk_free", true));
            binds.extend(both(on("talk", false)));
            binds
        }
        TalkPlan::Off => vec![],
    }
}

const ESC_NAME: &str = "Escape";
/// Escape by its number. Hyprland removes at once every shortcut whose keys are written alike, also those of a submap: with its name,
/// the one of the app would take along the one that gets the user out of theirs.
const ESC_KEY: &str = "0xff1b";
const CLICK_KEYS: [&str; 3] = ["mouse:272", "mouse:273", "mouse:274"];

fn esc_bind() -> Bind {
    Bind { names: &[ESC_NAME], ..Bind::plain("", ESC_KEY, "esc") }
}

fn click_binds() -> Vec<Bind> {
    CLICK_KEYS.iter().map(|key| Bind::plain("", key, "click")).collect()
}

fn modmask(mods: &str) -> i64 {
    match mods {
        "CTRL" => 4,
        _ => 0,
    }
}

impl UserWatch {
    /// Starts the best source available. Once per process. `talk`: the talk key, if there is one, and whether the focused
    /// app should not see it.
    pub fn start(
        compositor: Compositor,
        only_escape: bool,
        talk: Option<(TalkKey, bool)>,
        handlers: Handlers,
    ) -> Result<Arc<UserWatch>, String> {
        let shared = Arc::new(Shared::new(talk.map(|(key, _)| key.evdev())));
        let (tx, rx) = channel::<Raw>();
        let takeovers = Arc::new(AtomicU64::new(0));
        let mut source = Source::Nothing;
        let devices = evdev_devices();
        if !devices.is_empty() {
            source = Source::Evdev;
            let (tx, shared) = (tx.clone(), shared.clone());
            std::thread::Builder::new()
                .name("evdev".into())
                .spawn(move || evdev_loop(devices, tx, shared))
                .map_err(|e| format!("watcher: {e}"))?;
        } else if matches!(compositor, Compositor::Hyprland(_)) {
            let conn = super::connect()?;
            source = Source::Hyprland;
            let (tx2, shared2) = (tx.clone(), shared.clone());
            let label = talk.map_or(TalkKey::DEFAULT, |(key, _)| key).label();
            std::thread::Builder::new()
                .name("shortcuts".into())
                .spawn(move || shortcuts_loop(conn, tx2, shared2, label))
                .map_err(|e| format!("watcher: {e}"))?;
        }
        if matches!(compositor, Compositor::Hyprland(_)) {
            let (tx, shared, compositor) = (tx.clone(), shared.clone(), compositor.clone());
            std::thread::Builder::new()
                .name("pointer".into())
                .spawn(move || cursor_loop(compositor, source, tx, shared))
                .map_err(|e| format!("watcher: {e}"))?;
        }
        let counter = takeovers.clone();
        let watched = shared.clone();
        std::thread::Builder::new()
            .name("watcher".into())
            .spawn(move || watch(rx, only_escape, handlers, counter, watched))
            .map_err(|e| format!("watcher: {e}"))?;
        let me = Arc::new(UserWatch {
            shared,
            takeovers,
            source,
            compositor,
            raw: tx,
            binds: Mutex::new(Binds::default()),
            dialect: Mutex::new(None),
            talk: Mutex::new(talk),
            installing: Mutex::new(()),
            installed: AtomicU64::new(0),
            plan: Mutex::new(if talk.is_some() { TalkPlan::Seen } else { TalkPlan::Off }),
            unheard: AtomicBool::new(false),
            takes_none: AtomicBool::new(false),
            tells: Mutex::new(None),
            unsure: AtomicBool::new(false),
            remapped_from: Mutex::new(None),
            marker: remap_marker(),
            guard: Mutex::new(None),
        });
        if source == Source::Hyprland {
            // Without them the app opens too, as where there is nothing to watch with, and says so (`lacks`).
            if let Err(e) = me.install_permanent() {
                eprintln!("{}: {e}", crate::brand::TECH);
            }
            let again = Arc::downgrade(&me);
            if let Some(socket2) = me.socket2() {
                std::thread::Builder::new()
                    .name("hyprland-events".into())
                    .spawn(move || reload_loop(socket2, again))
                    .map_err(|e| format!("watcher: {e}"))?;
            }
        }
        Ok(me)
    }

    fn talk(&self) -> Option<(TalkKey, bool)> {
        *self.talk.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Another talk key, or none, while the app runs. Without one, right Ctrl is a normal key for everyone again.
    pub fn set_talk_key(&self, talk: Option<(TalkKey, bool)>) {
        *self.talk.lock().unwrap_or_else(|e| e.into_inner()) = talk;
        self.shared.talk.store(talk.map_or(NO_KEY, |(key, _)| key.evdev()), Ordering::SeqCst);
        self.shared.let_go(&self.raw);
        if self.source == Source::Hyprland {
            if let Err(e) = self.install_permanent() {
                eprintln!("{}: {e}", crate::brand::TECH);
            }
            // The shortcut that is gone could be pressed until a moment ago.
            self.shared.let_go(&self.raw);
        } else {
            *self.plan.lock().unwrap_or_else(|e| e.into_inner()) = if talk.is_some() { TalkPlan::Seen } else { TalkPlan::Off };
        }
    }

    /// Whether that talk key would be only for the app. Through the shortcuts of the desktop, not one that the user already has.
    pub fn is_free(&self, key: TalkKey) -> bool {
        let bind = if key.is_modifier() { Bind::plain("", RCTRL_NAME, "talk") } else { Bind::free_key(key, true) };
        self.source != Source::Hyprland || !self.existing().is_some_and(|list| list.iter().any(|e| bind.is_taken(e)))
    }

    /// Tells what of the keyboard the system keeps from the app: now, and each time that it can be something else.
    pub fn tell_lacks(&self, tell: Lacking) {
        *self.tells.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
        self.say_lacks();
    }

    fn say_lacks(&self) {
        // With the lock held, so that the last one to speak is right.
        if let Some(tell) = &*self.tells.lock().unwrap_or_else(|e| e.into_inner()) {
            tell(self.lacks());
        }
    }

    fn lacks(&self) -> Option<&'static str> {
        let is_blind = self.source == Source::Nothing || self.takes_none.load(Ordering::SeqCst);
        match self.source {
            _ if is_blind => Some("No keyboard access: the talk key and Esc will not work. See the README."),
            Source::Hyprland if self.unheard.load(Ordering::SeqCst) => {
                Some("Your desktop has a shortcut on the talk key, so the app does not hear it. Choose another key in Settings.")
            }
            _ => None,
        }
    }

    /// It is another number each time that the shortcuts of the app in Hyprland can be other ones.
    pub fn shortcuts(&self) -> u64 {
        self.installed.load(Ordering::SeqCst)
    }

    pub fn source(&self) -> Source {
        self.source
    }

    pub fn takeovers(&self) -> u64 {
        self.takeovers.load(Ordering::SeqCst)
    }

    /// How long the user has been idle from anything visible.
    pub fn user_idle_ms(&self) -> f64 {
        now_ms() - f64::from_bits(self.shared.last_user.load(Ordering::SeqCst))
    }

    pub fn talk_held(&self) -> bool {
        self.shared.talk_down.load(Ordering::SeqCst)
    }

    /// The talk key is held down and the focused app sees it as Ctrl: a click would be Ctrl+click. No, if the press
    /// came from a shortcut that swallows it without being a modifier.
    pub fn talk_seen(&self) -> bool {
        self.talk_held() && !self.shared.talk_free.load(Ordering::SeqCst) && self.talk().is_some_and(|(key, _)| key.is_modifier())
    }

    /// How the talk key is heard now.
    pub fn talk_plan(&self) -> TalkPlan {
        self.plan.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Without a live watcher, no one could stop the app.
    pub fn check_alive(&self) -> Result<(), Rejection> {
        if self.source == Source::Nothing || self.shared.alive.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(Rejection::ListeningLost)
        }
    }

    /// The app is about to act: it checks the pointer and, in Hyprland, sets the click shortcuts.
    pub fn acting(&self) {
        self.shared.not_typing();
        self.watch_mouse();
    }

    /// A guide waits for the user, or may be about to: their mouse is watched too, and the compositor tells of their keys.
    pub fn guiding(&self) {
        self.watch_mouse();
        self.shared.guiding_until.store((now_ms() + GUIDING_MS).to_bits(), Ordering::SeqCst);
        if self.shared.listening.swap(true, Ordering::SeqCst) {
            return;
        }
        let (shared, compositor, tx) = (self.shared.clone(), self.compositor.clone(), self.raw.clone());
        let spawned = std::thread::Builder::new().name("activity".into()).spawn(move || activity_loop(compositor, tx, shared));
        if spawned.is_err() {
            self.shared.listening.store(false, Ordering::SeqCst);
        }
    }

    /// Whether it would know that the user does something now: from a moment after `guiding`, if the compositor tells.
    pub fn hears_user(&self) -> bool {
        self.shared.hears()
    }

    fn watch_mouse(&self) {
        let was = self.shared.acting();
        self.shared.acting_until.store((now_ms() + ACTING_MS).to_bits(), Ordering::SeqCst);
        if !was {
            *self.shared.acting.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.shared.acting_signal.notify_all();
            if self.source == Source::Hyprland {
                self.install_clicks();
            }
        }
    }

    pub fn own_key(&self, code: u32) {
        let now = now_ms();
        let mut own = self.shared.own.lock().unwrap_or_else(|e| e.into_inner());
        own.keys.retain(|(_, at)| now - at < ECHO_MS);
        own.keys.push((code, now));
    }

    pub fn own_button(&self) {
        self.shared.own.lock().unwrap_or_else(|e| e.into_inner()).button_at = now_ms();
    }

    pub fn own_pointer(&self, at: Point) {
        self.shared.own.lock().unwrap_or_else(|e| e.into_inner()).goes_to(at);
    }

    /// Asks the compositor for a window or a monitor. It can take the pointer there, and that is not the user moving it.
    pub fn warping<T>(&self, ask: impl FnOnce() -> T) -> T {
        self.shared.own.lock().unwrap_or_else(|e| e.into_inner()).is_warping = true;
        let reply = ask();
        let at = self.compositor.cursor();
        let mut own = self.shared.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = at {
            own.goes_to(at);
        }
        own.is_warping = false;
        reply
    }

    /// The session is blocked: no input is sent.
    pub fn session_locked(&self) -> bool {
        self.compositor.session_locked()
    }

    fn socket2(&self) -> Option<PathBuf> {
        let Compositor::Hyprland(socket) = &self.compositor else { return None };
        Some(socket.with_file_name(".socket2.sock"))
    }

    /// What Hyprland answers. Without an answer in time, `unsure`: what was asked can be done all the same.
    fn ask(&self, request: &str) -> Result<String, String> {
        let answer = self.compositor.hypr(request);
        if answer.is_err() {
            self.unsure.store(true, Ordering::SeqCst);
        }
        answer
    }

    /// Existing Hyprland shortcuts, with their binding, argument, and description (from the user or a previous run of
    /// the app). None without an answer, which is not the same as none.
    fn existing(&self) -> Option<Vec<Existing>> {
        let text = self.ask("j/binds").ok()?;
        let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text) else { return Some(Vec::new()) };
        let key = |b: &Value| b["key"].as_str().unwrap_or_default().to_string();
        let blind = |b: &Value| key(b).is_empty() && b["keycode"].as_i64().unwrap_or(0) == 0;
        // Lua ones by code: their code, from the text list. Valid if it matches this one, shortcut by shortcut (those
        // with a key, with the same one); otherwise, unknown (`UNKNOWN_CODE`).
        let shown = list.iter().any(blind).then(|| self.ask("binds").ok()).flatten().map(|t| shown_keys(&t))
            .filter(|shown| {
                shown.len() == list.len() && list.iter().zip(shown).all(|(b, s)| key(b).is_empty() || key(b) == *s)
            });
        let mut found: Vec<Existing> = list
            .iter()
            .enumerate()
            .map(|(i, b)| Existing {
                modmask: b["modmask"].as_i64().unwrap_or(0),
                key: key(b).to_lowercase(),
                keycode: match &shown {
                    _ if !blind(b) => b["keycode"].as_i64().unwrap_or(0),
                    Some(shown) => code_of(&shown[i]).unwrap_or(0),
                    None => UNKNOWN_CODE,
                },
                arg: b["arg"].as_str().unwrap_or_default().to_string(),
                description: b["description"].as_str().unwrap_or_default().to_string(),
                in_submap: !b["submap"].as_str().unwrap_or_default().is_empty(),
            })
            .collect();
        // Right Ctrl by its name, where it is the same with CTRL and without it, counts as both.
        let of_right_ctrl = |e: &&Existing| e.key.eq_ignore_ascii_case(RCTRL_NAME) && e.modmask == modmask("CTRL");
        let mut alone: Vec<Existing> = found.iter().filter(of_right_ctrl).cloned().collect();
        if !alone.is_empty() && self.ask("binds").is_ok_and(|text| names_carry_their_mask(&text)) {
            alone.iter_mut().for_each(|e| e.modmask = 0);
            found.append(&mut alone);
        }
        Some(found)
    }

    /// Sets the shortcuts and returns the combinations that stay set, and whether all of them were. A combination that the
    /// user already has is left alone. Those of an earlier session of the app are removed and set again.
    fn install(&self, wanted: &[Bind]) -> (Vec<Keys>, bool) {
        let Some(existing) = self.existing() else {
            self.takes_none.store(self.dialect().is_none(), Ordering::SeqCst);
            return (Vec::new(), false);
        };
        let (mut usable, mut blocked) = (Vec::new(), Vec::new());
        for b in wanted {
            let keys = (b.mods.to_string(), b.key.clone());
            if usable.contains(&keys) || blocked.contains(&keys) {
                continue;
            }
            if existing.iter().any(|e| b.is_taken(e)) {
                blocked.push(keys);
                continue;
            }
            if let Some(found) = existing.iter().filter(|e| b.same_keys(e)).find_map(|e| e.ours()) {
                let dialect = *self.dialect.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(found);
                if !self.ask(&dialect.unbind(b.mods, &b.key)).is_ok_and(|r| r.trim() == "ok") {
                    blocked.push(keys);
                    continue;
                }
            }
            usable.push(keys);
        }
        let (mut added, mut all) = (Vec::new(), blocked.is_empty());
        for b in wanted {
            let keys = (b.mods.to_string(), b.key.clone());
            if !usable.contains(&keys) {
                continue;
            }
            if self.put(b) {
                if !added.contains(&keys) {
                    added.push(keys);
                }
            } else {
                all = false;
            }
        }
        (added, all)
    }

    /// Sets a shortcut. The first time, it determines if this Hyprland wants them in `keyword` or in Lua. Without an answer it
    /// counts as set: it can be, and it has to be removed.
    fn put(&self, b: &Bind) -> bool {
        let tag = shortcut_tag(crate::brand::TECH, b.action);
        let known = *self.dialect.lock().unwrap_or_else(|e| e.into_inner());
        let tries: &[Dialect] = match known {
            Some(Dialect::Keyword) => &[Dialect::Keyword],
            Some(Dialect::Lua) => &[Dialect::Lua],
            None => &[Dialect::Keyword, Dialect::Lua],
        };
        for &dialect in tries {
            match self.ask(&dialect.bind(b, &tag)) {
                Ok(reply) if reply.trim() == "ok" => {
                    *self.dialect.lock().unwrap_or_else(|e| e.into_inner()) = Some(dialect);
                    self.takes_none.store(false, Ordering::SeqCst);
                    return true;
                }
                Ok(reply) if dialect == Dialect::Keyword && wants_lua(&reply) => continue,
                Ok(_) => break,
                Err(_) => return true,
            }
        }
        self.takes_none.store(known.is_none(), Ordering::SeqCst);
        false
    }

    /// Esc and the talk key. Esc first: it says how shortcuts are set here, and that determines how the talk key is
    /// heard. If changing right Ctrl does not yield all its shortcuts, it is left as it was: with the option set and
    /// no shortcuts, right Ctrl would do nothing.
    fn install_permanent(&self) -> Result<(), String> {
        let done = self.put_permanent();
        self.installed.fetch_add(1, Ordering::SeqCst);
        self.say_lacks();
        done
    }

    fn put_permanent(&self) -> Result<(), String> {
        let _installing = self.installing.lock().unwrap_or_else(|e| e.into_inner());
        if self.shared.quit.load(Ordering::SeqCst) {
            return Ok(());
        }
        const NONE_SET: &str = "could not set the Hyprland shortcuts (talk key and Esc)";
        self.unsure.store(false, Ordering::SeqCst);
        let key = self.talk();
        // Everything that it may have set until now: what is not wanted goes, and what is not known to be gone stays noted.
        let mut past = self.binds.lock().unwrap_or_else(|e| e.into_inner()).permanent.clone();
        let (mut added, _) = self.install(&[esc_bind()]);
        if self.unsure.load(Ordering::SeqCst) {
            // It answers nothing now. All stays as it was until it is tried again.
            past.extend(added.into_iter().filter(|keys| !past.contains(keys)).collect::<Vec<_>>());
            self.binds.lock().unwrap_or_else(|e| e.into_inner()).permanent = past;
            return Err(NONE_SET.into());
        }
        let known = self.dialect().is_some();
        let mut plan = self.prepare_talk(key);
        let (mut talk, mut all) = self.install(&talk_binds(&plan, key));
        // If Esc did not say how they are set (the user already had one), it is known: again, with what applies.
        if !known && self.dialect().is_some() {
            let better = self.prepare_talk(key);
            if better != plan {
                self.remove(&talk);
                past.append(&mut talk);
                plan = better;
                (talk, all) = self.install(&talk_binds(&plan, key));
            }
        }
        if matches!(plan, TalkPlan::Remapped { .. }) && !all {
            self.remove(&talk);
            past.append(&mut talk);
            self.restore_remap();
            plan = TalkPlan::Seen;
            talk = self.install(&talk_binds(&plan, key)).0;
        }
        *self.plan.lock().unwrap_or_else(|e| e.into_inner()) = plan;
        added.extend(talk.iter().cloned());
        let is_empty = added.is_empty();
        let left = self.remove_stale(&added, past);
        // Nobody else is to blame for what has no answer.
        let is_known = !self.unsure.load(Ordering::SeqCst);
        self.unheard.store(is_known && key.is_some() && !talk.iter().any(|(mods, _)| mods.is_empty()), Ordering::SeqCst);
        added.extend(left);
        self.binds.lock().unwrap_or_else(|e| e.into_inner()).permanent = added;
        if is_empty && key.is_some() { Err(NONE_SET.into()) } else { Ok(()) }
    }

    fn dialect(&self) -> Option<Dialect> {
        *self.dialect.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The app's shortcuts on other keys would also trigger: out. Those that it set itself in the `past`, and the ones of a session that
    /// did not remove them. It returns what may still be there.
    fn remove_stale(&self, kept: &[Keys], past: Vec<Keys>) -> Vec<Keys> {
        let mut stale: Vec<Keys> = past.into_iter().filter(|keys| !kept.contains(keys)).collect();
        let existing = self.existing().unwrap_or_default();
        let tags = ["talk", "talk_free", "esc"].map(|action| shortcut_tag(crate::brand::TECH, action));
        let ours = |e: &Existing| tags.iter().any(|tag| e.arg == *tag || e.description == *tag);
        // Earlier versions set them all by name.
        let talk_keys = TalkKey::choices().into_iter().flat_map(|k| [k.keysyms()[0].to_string(), k.xkb_code()]);
        for key in talk_keys.chain([ESC_NAME.to_string()]) {
            // One whose code could not be read can only be right Ctrl: with another code, it could be a shortcut of the user that goes.
            let is_read = |e: &Existing| e.keycode != UNKNOWN_CODE || key == RCTRL_CODE;
            for mods in ["", "CTRL"] {
                let keys = (mods.to_string(), key.clone());
                let probe = Bind::plain(mods, &key, "talk");
                // One of the user on the same keys, that of a submap too, would go along.
                let is_shared = existing.iter().any(|e| probe.is_taken(e));
                if !is_shared && !kept.contains(&keys) && existing.iter().any(|e| ours(e) && is_read(e) && probe.same_keys(e)) {
                    stale.push(keys);
                }
            }
        }
        stale.sort();
        stale.dedup();
        if self.remove(&stale) { Vec::new() } else { stale }
    }

    /// How the talk key will be heard. With right Ctrl swallowed and the configuration in Lua (which allows keyboard
    /// shortcuts), right Ctrl stops being Ctrl on real keyboards.
    fn prepare_talk(&self, talk: Option<(TalkKey, bool)>) -> TalkPlan {
        let Some((talk, swallow)) = talk else {
            self.restore_remap();
            return TalkPlan::Off;
        };
        if talk != TalkKey::RightCtrl {
            self.restore_remap();
            return TalkPlan::Key;
        }
        let dialect = *self.dialect.lock().unwrap_or_else(|e| e.into_inner());
        if !swallow || dialect != Some(Dialect::Lua) || !self.remap(Dialect::Lua) {
            self.restore_remap();
            return TalkPlan::Seen;
        }
        TalkPlan::Remapped { physical: self.physical_keyboards() }
    }

    /// Real keyboards (those that are not virtual), by their name in Hyprland.
    fn physical_keyboards(&self) -> Vec<String> {
        let Ok(text) = self.ask("j/devices") else { return Vec::new() };
        let Ok(devices) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
        let mut names: Vec<String> = devices["keyboards"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| k["name"].as_str())
            .filter(|name| !name.starts_with(VIRTUAL_KEYBOARD))
            .map(str::to_string)
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn read_kb_options(&self) -> Option<String> {
        kb_options_in(&self.ask(KB_OPTIONS).ok()?)
    }

    /// The XKB options to restore, if right Ctrl is changed: by this session, or by one that did not end well (its marker says so).
    fn changed_from(&self) -> Option<String> {
        let mut from = self.remapped_from.lock().unwrap_or_else(|e| e.into_inner());
        if from.is_none() {
            *from = self.marker.as_ref().and_then(|m| std::fs::read_to_string(m).ok()).map(|s| s.trim().to_string());
        }
        from.clone()
    }

    /// Right Ctrl becomes Hangul on keyboards using Hyprland's XKB options. What was there is noted in a session
    /// directory marker, in case the app does not restore it on exit: the next one does. If it is not to be, what it did is for
    /// `restore_remap`.
    fn remap(&self, dialect: Dialect) -> bool {
        let Some(now) = self.read_kb_options() else { return false };
        if has_rctrl(&now) {
            // Already set. If no session of the app did it, it was the user, and then it is not removed on exit.
            let _ = self.changed_from();
            return true;
        }
        if !plain_options(&now) || !plain_options(&with_rctrl(&now)) {
            return false;
        }
        // Without a marker or guardian, it is not changed: if the app ended without restoring it, right Ctrl would
        // not become Ctrl again.
        let Some(m) = &self.marker else { return false };
        if std::fs::write(m, &now).is_err() || !self.start_guard(dialect) {
            let _ = std::fs::remove_file(m);
            return false;
        }
        let set = self.ask(&dialect.kb_options(&with_rctrl(&now)));
        // Also without an answer: it can be changed.
        *self.remapped_from.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
        set.is_ok_and(|r| r.trim() == "ok") && self.read_kb_options().is_some_and(|v| has_rctrl(&v))
    }

    /// Restores right Ctrl to how it was, if the app changed it. False if it is not known that it is: then it stays noted.
    fn restore_remap(&self) -> bool {
        let Some(original) = self.changed_from() else { return true };
        if !restore_kb_options(&self.compositor, self.dialect().unwrap_or(Dialect::Lua), &original) {
            self.unsure.store(true, Ordering::SeqCst);
            return false;
        }
        *self.remapped_from.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(m) = &self.marker {
            let _ = std::fs::remove_file(m);
        }
        true
    }

    /// The guardian: another process that, if this app exits without restoring the right Ctrl key (it is killed or
    /// crashes), restores it. It waits for its input to close, which the app holds; if the mark is still there, the
    /// app did not restore it. It runs in its own process group so signals that kill the app (like Ctrl+C in a
    /// terminal) do not reach it. One per process.
    fn start_guard(&self, dialect: Dialect) -> bool {
        let mut guard = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_mut().is_some_and(|g| g.try_wait().is_ok_and(|done| done.is_none())) {
            return true;
        }
        use std::os::unix::process::CommandExt;
        let Ok(exe) = super::app::program() else { return false };
        let child = std::process::Command::new(exe)
            .args(["keyboard-guard", dialect.name()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn();
        *guard = child.ok();
        guard.is_some()
    }

    /// On exit: the guardian sees its input close, the mark is gone, and it exits without touching anything.
    fn stop_guard(&self) {
        let Some(mut child) = self.guard.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        drop(child.stdin.take());
        for _ in 0..50 {
            if child.try_wait().is_ok_and(|done| done.is_some()) {
                return;
            }
            sleep_ms(20.0);
        }
    }

    /// If the right Ctrl key changes, a new keyboard (or one that is gone) changes who swallows it: the shortcuts are
    /// reset. And if something had no answer the last time.
    fn refresh_keyboards(&self) {
        if self.unsure.load(Ordering::SeqCst) {
            let _ = self.install_permanent();
            return;
        }
        let TalkPlan::Remapped { physical } = self.talk_plan() else { return };
        // If someone changed the XKB options (without reloading the configuration, which is already watched), they
        // are reset.
        let lost = self.read_kb_options().is_some_and(|v| !has_rctrl(&v));
        let now = self.physical_keyboards();
        if lost || (!now.is_empty() && now != physical) {
            let _ = self.install_permanent();
        }
    }

    fn install_clicks(&self) {
        let mut binds = self.binds.lock().unwrap_or_else(|e| e.into_inner());
        if binds.clicks.is_empty() {
            binds.clicks = self.install(&click_binds()).0;
        }
    }

    /// False if it is not known that they are gone.
    fn remove(&self, list: &[Keys]) -> bool {
        if list.is_empty() {
            return true;
        }
        // No dialect was set because none was reached.
        let Some(dialect) = self.dialect() else { return false };
        let commands: Vec<String> = list.iter().map(|(mods, key)| dialect.unbind(mods, key)).collect();
        let is_done = self.compositor.hypr_batch(&commands).is_ok();
        if !is_done {
            self.unsure.store(true, Ordering::SeqCst);
        }
        is_done
    }

    /// No longer active: remove the shortcuts from the clicks. Not those of a task that has just begun.
    fn idle(&self) {
        let mut binds = self.binds.lock().unwrap_or_else(|e| e.into_inner());
        if !self.shared.acting() && self.remove(&binds.clicks) {
            binds.clicks.clear();
        }
    }
}

impl UserWatch {
    /// For threads, remove the shortcuts set in the compositor and restore the right Ctrl key. It can be called more
    /// than once.
    pub fn close(&self) {
        self.shared.quit.store(true, Ordering::SeqCst);
        self.shared.acting_signal.notify_all();
        // What another thread was setting ends first, and nobody sets anything after this.
        let _installing = self.installing.lock().unwrap_or_else(|e| e.into_inner());
        let binds = std::mem::take(&mut *self.binds.lock().unwrap_or_else(|e| e.into_inner()));
        let all = [binds.clicks, binds.permanent].concat();
        let _ = (0..CLOSE_TRIES).any(|_| self.remove(&all));
        // If it does not get to know that right Ctrl is as it was, the guard goes on.
        let _ = (0..CLOSE_TRIES).any(|_| self.restore_remap());
        self.stop_guard();
    }
}

/// Where the previous XKB options are stored before changing the right Ctrl key: in the session directory, which
/// lasts as long as Hyprland.
fn remap_marker() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join(format!("{}-keyboard.txt", crate::brand::TECH)))
}

impl Drop for UserWatch {
    fn drop(&mut self) {
        self.close();
    }
}

fn react(reaction: Reaction, handlers: &Handlers, takeovers: &AtomicU64) {
    match reaction {
        Reaction::Talk(g) => (handlers.talk)(g),
        Reaction::Stop(r) => {
            takeovers.fetch_add(1, Ordering::SeqCst);
            (handlers.stop)(r);
        }
        Reaction::Input(r) => (handlers.input)(r),
    }
}

fn watch(rx: Receiver<Raw>, only_escape: bool, handlers: Handlers, takeovers: Arc<AtomicU64>, shared: Arc<Shared>) {
    let mut w = Watch::new(shared.talk(), KEY_ESC, only_escape);
    let mut down: HashSet<u32> = HashSet::new();
    let mut checked = now_ms();
    let mut lost_told = false;
    loop {
        let raw = rx.recv_timeout(Duration::from_millis(CHECK_MS));
        let talk = shared.talk();
        if let Some(r) = w.set_talk(talk) {
            react(r, &handlers, &takeovers);
        }
        match raw {
            Ok(raw) => {
                match raw {
                    Raw::Key { code, down: true, own: false } => {
                        down.insert(code);
                        shared.user();
                    }
                    Raw::Key { code, down: false, own: false } => {
                        down.remove(&code);
                    }
                    Raw::Button { own: false } | Raw::Wheel { own: false } | Raw::Move { own: false, .. } | Raw::Worked => shared.user(),
                    _ => {}
                }
                if !matches!(raw, Raw::Worked) && !matches!(raw, Raw::Key { code, .. } if Some(code) != talk) {
                    shared.not_typing();
                }
                for r in w.take(raw, now_ms()) {
                    react(r, &handlers, &takeovers);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if now_ms() - checked >= CHECK_MS as f64 {
            checked = now_ms();
            if let Some(r) = w.check(&|code| down.contains(&code)) {
                react(r, &handlers, &takeovers);
            }
            let lost = !shared.alive.load(Ordering::SeqCst);
            if lost && !lost_told {
                takeovers.fetch_add(1, Ordering::SeqCst);
                (handlers.stop)(Rejection::ListeningLost);
            }
            lost_told = lost;
        }
        if shared.quit.load(Ordering::SeqCst) {
            return;
        }
    }
}

// ---------------------------------------------------------------- evdev

/// The device is a keyboard, mouse, touchpad, or touchscreen (not a gamepad or power button), according to udev. If
/// there is no udev data, it counts.
fn wanted_device(event: &str) -> bool {
    let Ok(dev) = std::fs::read_to_string(format!("/sys/class/input/{event}/dev")) else { return true };
    let Ok(data) = std::fs::read_to_string(format!("/run/udev/data/c{}", dev.trim())) else { return true };
    let has = |name: &str| data.lines().any(|l| l == format!("E:{name}=1"));
    if has("ID_INPUT_JOYSTICK") || has("ID_INPUT_ACCELEROMETER") {
        return false;
    }
    ["ID_INPUT_KEYBOARD", "ID_INPUT_MOUSE", "ID_INPUT_TOUCHPAD", "ID_INPUT_TOUCHSCREEN", "ID_INPUT_POINTINGSTICK", "ID_INPUT_TABLET"]
        .iter()
        .any(|n| has(n))
}

struct Device {
    path: PathBuf,
    file: File,
    abs: (Option<i32>, Option<i32>),
}

/// The readable evdev devices. Empty if the user is not in the `input` group.
fn evdev_devices() -> Vec<Device> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/dev/input") else { return out };
    let mut names: Vec<String> = dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("event")).collect();
    names.sort();
    for name in names {
        if !wanted_device(&name) {
            continue;
        }
        let path = Path::new("/dev/input").join(&name);
        if let Ok(file) = std::fs::OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32).open(&path) {
            out.push(Device { path, file, abs: (None, None) });
        }
    }
    out
}

const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const BTN_MOUSE_FIRST: u16 = 0x110;
const BTN_MOUSE_LAST: u16 = 0x117;
const BTN_TOUCH: u16 = 0x14a;

fn is_button(kind: u16, code: u16) -> bool {
    kind == EV_KEY && ((BTN_MOUSE_FIRST..=BTN_MOUSE_LAST).contains(&code) || code == BTN_TOUCH)
}

/// An evdev event in the form understood by `run::watch`. `at` is the imaginary pointer that sums the movements.
fn evdev_raw(kind: u16, code: u16, value: i32, device: &mut Device, at: &mut Point) -> Option<Raw> {
    match kind {
        EV_KEY if (1..0x100).contains(&code) => Some(Raw::Key { code: code as u32, down: value != 0, own: false }),
        EV_KEY if is_button(kind, code) => (value == 1).then_some(Raw::Button { own: false }),
        EV_REL => match code {
            0 => {
                at.x += value as f64;
                Some(Raw::Move { at: *at, own: false })
            }
            1 => {
                at.y += value as f64;
                Some(Raw::Move { at: *at, own: false })
            }
            6 | 8 | 0x0b | 0x0c => Some(Raw::Wheel { own: false }),
            _ => None,
        },
        EV_ABS => {
            let (slot, other) = match code {
                0 | 0x35 => (&mut device.abs.0, false),
                1 | 0x36 => (&mut device.abs.1, true),
                _ => return None,
            };
            let before = slot.replace(value);
            let delta = (value - before?) as f64 * ABS_SCALE;
            if other { at.y += delta } else { at.x += delta }
            Some(Raw::Move { at: *at, own: false })
        }
        _ => None,
    }
}

fn evdev_loop(mut devices: Vec<Device>, tx: Sender<Raw>, shared: Arc<Shared>) {
    let mut scanned = now_ms();
    let mut buf = [0u8; 24 * 64];
    while !shared.quit.load(Ordering::SeqCst) {
        if devices.is_empty() {
            shared.alive.store(false, Ordering::SeqCst);
            sleep_ms(500.0);
        } else {
            shared.alive.store(true, Ordering::SeqCst);
            let ready: Vec<bool> = {
                let mut fds: Vec<PollFd> = devices.iter().map(|d| PollFd::new(&d.file, PollFlags::IN)).collect();
                let timeout = Timespec { tv_sec: 1, tv_nsec: 0 };
                if poll(&mut fds, Some(&timeout)).is_err() {
                    sleep_ms(50.0);
                    continue;
                }
                fds.iter().map(|f| !f.revents().is_empty()).collect()
            };
            let mut gone = Vec::new();
            for (i, device) in devices.iter_mut().enumerate() {
                if !ready[i] {
                    continue;
                }
                loop {
                    match device.file.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            for e in buf[..n].chunks_exact(24) {
                                let kind = u16::from_ne_bytes([e[16], e[17]]);
                                let code = u16::from_ne_bytes([e[18], e[19]]);
                                let value = i32::from_ne_bytes([e[20], e[21], e[22], e[23]]);
                                // When it comes up too, long after it went down.
                                if is_button(kind, code) {
                                    shared.not_typing();
                                }
                                let raw = evdev_raw(kind, code, value, device, &mut shared.hand());
                                if matches!(raw, Some(Raw::Move { .. })) {
                                    shared.device_moved_at.store(now_ms().to_bits(), Ordering::SeqCst);
                                }
                                if raw.is_some_and(|raw| tx.send(raw).is_err()) {
                                    return;
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            gone.push(i);
                            break;
                        }
                    }
                }
            }
            for i in gone.into_iter().rev() {
                devices.remove(i);
            }
        }
        if now_ms() - scanned > RESCAN_MS {
            scanned = now_ms();
            for d in evdev_devices() {
                if !devices.iter().any(|o| o.path == d.path) {
                    devices.push(d);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Hyprland shortcuts

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Talk,
    /// The talk key via a shortcut that swallows it without being a modifier.
    TalkFree,
    Escape,
    Click,
}

struct ShortcutState {
    tx: Sender<Raw>,
    shared: Arc<Shared>,
}

impl ShortcutState {
    fn on(&self, which: Shortcut, down: bool) {
        let raw = match which {
            // Because it is swallowed without being a modifier, the focused app does not see it: it does not wait for
            // release.
            Shortcut::Talk | Shortcut::TalkFree if down => return self.shared.press(&self.tx, which == Shortcut::TalkFree),
            Shortcut::Talk | Shortcut::TalkFree => return self.shared.let_go(&self.tx),
            Shortcut::Escape => Raw::Key { code: KEY_ESC, down, own: self.shared.echo_of_key(KEY_ESC) },
            Shortcut::Click if down => Raw::Button { own: self.shared.echo_of_button() },
            Shortcut::Click => return self.shared.not_typing(),
        };
        let _ = self.tx.send(raw);
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ShortcutState {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<manager::HyprlandGlobalShortcutsManagerV1, ()> for ShortcutState {
    fn event(_: &mut Self, _: &manager::HyprlandGlobalShortcutsManagerV1, _: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<shortcut::HyprlandGlobalShortcutV1, Shortcut> for ShortcutState {
    fn event(
        state: &mut Self,
        _: &shortcut::HyprlandGlobalShortcutV1,
        event: shortcut::Event,
        which: &Shortcut,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            shortcut::Event::Pressed { .. } => state.on(*which, true),
            shortcut::Event::Released { .. } => state.on(*which, false),
        }
    }
}

fn shortcuts_loop(conn: Connection, tx: Sender<Raw>, shared: Arc<Shared>, talk_label: &str) {
    let failed = |shared: &Shared| shared.alive.store(false, Ordering::SeqCst);
    let Ok((globals, mut queue)) = registry_queue_init::<ShortcutState>(&conn) else { return failed(&shared) };
    let qh = queue.handle();
    let Ok(m) = globals.bind::<manager::HyprlandGlobalShortcutsManagerV1, _, _>(&qh, 1..=1, ()) else { return failed(&shared) };
    let app = || crate::brand::TECH.to_string();
    let talk = concat!("Talk to ", app_name!());
    let _talk = m.register_shortcut("talk".into(), app(), talk.into(), talk_label.into(), &qh, Shortcut::Talk);
    let _free = m.register_shortcut("talk_free".into(), app(), talk.into(), talk_label.into(), &qh, Shortcut::TalkFree);
    let _esc = m.register_shortcut("esc".into(), app(), concat!("Stop ", app_name!()).into(), "Esc".into(), &qh, Shortcut::Escape);
    let _click = m.register_shortcut(
        "click".into(),
        app(),
        concat!("A click of the user while ", app_name!(), " acts").into(),
        "Click".into(),
        &qh,
        Shortcut::Click,
    );
    let mut state = ShortcutState { tx, shared: shared.clone() };
    if queue.roundtrip(&mut state).is_err() {
        return failed(&shared);
    }
    while !shared.quit.load(Ordering::SeqCst) {
        if dispatch_for(&mut queue, &mut state, 500.0).is_err() {
            return failed(&shared);
        }
    }
}

/// While the companion acts, where the pointer is: if it moved without the companion moving it, it is the user. Where the devices
/// of this computer are read, they tell of its mouse already, and what is left is the one that comes from another computer.
fn cursor_loop(compositor: Compositor, source: Source, tx: Sender<Raw>, shared: Arc<Shared>) {
    let mut looks = Looks::default();
    let mut looked_at = now_ms();
    while !shared.quit.load(Ordering::SeqCst) {
        if !shared.acting() {
            looks = Looks::default();
            let mut acting = shared.acting.lock().unwrap_or_else(|e| e.into_inner());
            *acting = false;
            while !*acting && !shared.quit.load(Ordering::SeqCst) {
                acting = shared.acting_signal.wait_timeout(acting, Duration::from_secs(1)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            continue;
        }
        let last_look = std::mem::replace(&mut looked_at, now_ms());
        if let Some(p) = compositor.cursor() {
            let is_own = shared.own.lock().unwrap_or_else(|e| e.into_inner()).moved_pointer(p)
                || looks.last.is_some_and(|l| !is_close(l, p) && is_taken_along(&compositor.places(), l, p));
            // The device can tell a moment later than the compositor.
            let by_device = f64::from_bits(shared.device_moved_at.load(Ordering::SeqCst)) >= last_look - CURSOR_POLL_MS;
            // From the previous location to the new one: the watcher measures the distance between the two.
            let told = match (looks.next(p, is_own, now_ms()), source) {
                (Looked::Moved(from, to), Source::Evdev) if !by_device => shared.moved_by_another(from, to).to_vec(),
                (_, Source::Evdev) | (Looked::Still, _) => vec![],
                (Looked::Moved(from, to), _) => vec![Raw::Move { at: from, own: false }, Raw::Move { at: to, own: false }],
                (Looked::Taken, _) => vec![Raw::Move { at: p, own: true }],
            };
            if told.into_iter().any(|raw| tx.send(raw).is_err()) {
                return;
            }
        }
        sleep_ms(CURSOR_POLL_MS);
    }
}

/// While a guide waits for the user, what they do that is not the pointer, a click or the talk key: they type.
fn activity_loop(compositor: Compositor, tx: Sender<Raw>, shared: Arc<Shared>) {
    loop {
        let mut pointer = compositor.cursor();
        let at_rest = || shared.would_tell.store(true, Ordering::SeqCst);
        let result = super::idle::listen(&|| shared.guiding(), &at_rest, &mut |began| {
            let at = compositor.cursor();
            let moved = std::mem::replace(&mut pointer, at) != at;
            let other = f64::from_bits(shared.not_typing_at.load(Ordering::SeqCst)) > began - NOT_TYPING_MS;
            if !moved && !other {
                let _ = tx.send(Raw::Worked);
            }
        });
        shared.would_tell.store(false, Ordering::SeqCst);
        if let Err(e) = result {
            // It would fail again: a guide goes on when the user says that they did the step.
            eprintln!("activity: {e}");
            return;
        }
        shared.listening.store(false, Ordering::SeqCst);
        // A guide asked for more just as this was leaving.
        if !shared.guiding() || shared.listening.swap(true, Ordering::SeqCst) {
            return;
        }
    }
}

/// Hyprland removes manually set shortcuts when it reloads its configuration: they are set again. And the click ones
/// are removed when the companion stops acting.
fn reload_loop(socket2: PathBuf, watch: std::sync::Weak<UserWatch>) {
    let Ok(stream) = UnixStream::connect(&socket2) else { return };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut scanned = now_ms();
    loop {
        let Some(me) = watch.upgrade() else { return };
        if me.shared.quit.load(Ordering::SeqCst) {
            return;
        }
        if !me.shared.acting() && !me.binds.lock().unwrap_or_else(|e| e.into_inner()).clicks.is_empty() {
            me.idle();
        }
        if now_ms() - scanned > KEYBOARD_SCAN_MS {
            scanned = now_ms();
            me.refresh_keyboards();
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) if line.starts_with("configreloaded>>") => {
                me.binds.lock().unwrap_or_else(|e| e.into_inner()).clicks.clear();
                let _ = me.install_permanent();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod hyprland;

    fn device() -> Device {
        Device { path: PathBuf::from("/dev/null"), file: File::open("/dev/null").unwrap(), abs: (None, None) }
    }

    /// The devices say nothing of a mouse that comes from another computer. The compositor tells of that one too, but not all of them
    /// do.
    #[test]
    fn it_knows_whether_it_hears_the_user() {
        let shared = Shared::new(None);
        assert!(!shared.hears());
        shared.would_tell.store(true, Ordering::SeqCst);
        assert!(shared.hears());
        shared.alive.store(false, Ordering::SeqCst);
        assert!(!shared.hears(), "the devices are gone");
    }

    #[test]
    fn the_pointer_that_goes_with_a_window_is_not_the_user() {
        let mut own = Own::default();
        assert!(!own.moved_pointer(Point::new(10.0, 10.0)));
        own.goes_to(Point::new(10.0, 10.0));
        assert!(own.moved_pointer(Point::new(11.0, 9.0)));
        assert!(!own.moved_pointer(Point::new(40.0, 10.0)));
        own.is_warping = true;
        assert!(own.moved_pointer(Point::new(2_000.0, 500.0)));
    }

    /// It drags something, and the compositor is still at the place before the last one.
    #[test]
    fn the_app_can_be_ahead_of_its_pointer() {
        let mut own = Own::default();
        own.goes_to(Point::new(10.0, 10.0));
        own.goes_to(Point::new(60.0, 10.0));
        assert!(own.moved_pointer(Point::new(60.0, 10.0)));
        assert!(own.moved_pointer(Point::new(10.0, 10.0)));
        assert!(!own.moved_pointer(Point::new(100.0, 10.0)));
    }

    /// The app goes to another workspace and to another window there, and each time Hyprland takes the pointer to it.
    #[test]
    fn a_pointer_that_jumps_is_not_the_user() {
        let at = |x: f64| Point::new(x, 540.0);
        let looked = |looks: &mut Looks, x: f64, now: f64| looks.next(at(x), false, now);
        let mut looks = Looks::default();
        assert_eq!(looked(&mut looks, 200.0, 0.0), Looked::Taken, "it only says where it is");
        assert_eq!(looked(&mut looks, 200.0, 40.0), Looked::Still);
        assert_eq!(looked(&mut looks, 900.0, 80.0), Looked::Taken);
        assert_eq!(looked(&mut looks, 500.0, 120.0), Looked::Taken);
        assert_eq!(looked(&mut looks, 500.0, 160.0), Looked::Still);
        // One more, some time later.
        assert_eq!(looked(&mut looks, 900.0, 600.0), Looked::Taken);
    }

    /// Slow, it is in another place only every other look. All that it did counts.
    #[test]
    fn a_hand_goes_on() {
        let at = |x: f64| Point::new(x, 540.0);
        for every in [40.0, 80.0] {
            let mut looks = Looks::default();
            let mut look = |x: f64, is_own: bool, step: f64| looks.next(at(x), is_own, step * every);
            assert_eq!(look(200.0, false, 0.0), Looked::Taken);
            assert_eq!(look(202.0, false, 1.0), Looked::Taken);
            assert_eq!(look(204.0, false, 2.0), Looked::Taken);
            assert_eq!(look(206.0, false, 3.0), Looked::Moved(at(200.0), at(206.0)));
            assert_eq!(look(208.0, false, 4.0), Looked::Moved(at(206.0), at(208.0)));
            // Where the app takes it is no part of that.
            assert_eq!(look(700.0, true, 5.0), Looked::Taken);
            assert_eq!(look(702.0, false, 6.0), Looked::Taken);
            assert_eq!(look(704.0, false, 7.0), Looked::Taken);
            assert_eq!(look(706.0, false, 8.0), Looked::Moved(at(700.0), at(706.0)));
        }
    }

    /// An app that a rule opens on another monitor, some time after it was launched.
    #[test]
    fn the_pointer_that_jumps_to_another_monitor_is_not_the_user() {
        let monitors = [Rect::new(0.0, 0.0, 1920.0, 1080.0), Rect::new(1920.0, 0.0, 2560.0, 1440.0)];
        let at = |x: f64| Point::new(x, 540.0);
        assert!(is_taken_along(&monitors, at(960.0), at(3_200.0)));
        assert!(is_taken_along(&monitors, at(3_200.0), at(960.0)));
        assert!(!is_taken_along(&monitors, at(200.0), at(1_900.0)));
        assert!(!is_taken_along(&monitors[..1], at(200.0), at(1_900.0)));
    }

    #[test]
    fn evdev_events_become_raw_input() {
        let mut d = device();
        let mut at = Point::new(0.0, 0.0);
        assert_eq!(evdev_raw(EV_KEY, 97, 1, &mut d, &mut at), Some(Raw::Key { code: 97, down: true, own: false }));
        assert_eq!(evdev_raw(EV_KEY, 97, 2, &mut d, &mut at), Some(Raw::Key { code: 97, down: true, own: false }));
        assert_eq!(evdev_raw(EV_KEY, 97, 0, &mut d, &mut at), Some(Raw::Key { code: 97, down: false, own: false }));
        assert_eq!(evdev_raw(EV_KEY, 0x110, 1, &mut d, &mut at), Some(Raw::Button { own: false }));
        assert_eq!(evdev_raw(EV_KEY, 0x110, 0, &mut d, &mut at), None);
        assert_eq!(evdev_raw(EV_REL, 0, 30, &mut d, &mut at), Some(Raw::Move { at: Point::new(30.0, 0.0), own: false }));
        assert_eq!(evdev_raw(EV_REL, 1, -5, &mut d, &mut at), Some(Raw::Move { at: Point::new(30.0, -5.0), own: false }));
        assert_eq!(evdev_raw(EV_REL, 8, 1, &mut d, &mut at), Some(Raw::Wheel { own: false }));
        // Touch panel: the first point only positions; the following ones move.
        assert_eq!(evdev_raw(EV_ABS, 0, 1000, &mut d, &mut at), None);
        assert_eq!(evdev_raw(EV_ABS, 0, 1040, &mut d, &mut at), Some(Raw::Move { at: Point::new(40.0, -5.0), own: false }));
        assert_eq!(evdev_raw(5, 0, 1, &mut d, &mut at), None);
    }

    #[test]
    fn hyprland_binds_in_both_config_languages() {
        // Commands tested manually on Omarchy's Hyprland 0.56.2 (with hyprland.lua) and on a classic one.
        let talk = Bind::plain("CTRL", "Control_R", "talk");
        assert_eq!(Dialect::Keyword.bind(&talk, "app:talk"), "keyword bindn CTRL,Control_R,global,app:talk");
        assert_eq!(
            Dialect::Lua.bind(&talk, "app:talk"),
            "eval hl.bind(\"CTRL + Control_R\", hl.dsp.global(\"app:talk\"), { non_consuming = true, description = \"app:talk\" })"
        );
        assert_eq!(Dialect::Lua.bind(&Bind::plain("", "mouse:272", "click"), "app:click").split('"').nth(1), Some("mouse:272"));
        assert_eq!(Dialect::Keyword.unbind("", "Escape"), "keyword unbind ,Escape");
        assert_eq!(Dialect::Lua.unbind("", "Escape"), "eval hl.unbind(\"Escape\")");
        // Neither the Hyprland batch (separated by «;») nor the Lua code use a semicolon.
        assert!(!Dialect::Lua.bind(&talk, "app:talk").contains(';'));
        assert!(wants_lua("keyword can't work with non-legacy parsers. Use eval."));
        let tag = shortcut_tag(crate::brand::TECH, "talk");
        assert_eq!(Dialect::Keyword.bind(&talk, &tag), "keyword bindn CTRL,Control_R,global,skydive-for-all:talk");
        assert!(!wants_lua("ok"));
    }

    #[test]
    fn the_talk_key_is_swallowed_only_from_real_keyboards() {
        // With right Ctrl changed: by its code, swallowed on real keyboards and not swallowed on virtual ones, which
        // still see it as Ctrl.
        let physical = vec!["at-translated-set-2-keyboard".to_string(), "odd \"keyboard\"".to_string()];
        let binds = talk_binds(&TalkPlan::Remapped { physical: physical.clone() }, Some((TalkKey::RightCtrl, true)));
        assert_eq!(binds.len(), 4);
        assert!(binds.iter().all(|b| b.key == RCTRL_CODE));
        let free: Vec<&Bind> = binds.iter().filter(|b| b.action == "talk_free").collect();
        assert!(free.iter().all(|b| b.consuming && b.devices == Some((true, physical.clone()))));
        let seen: Vec<&Bind> = binds.iter().filter(|b| b.action == "talk").collect();
        assert!(seen.iter().all(|b| !b.consuming && b.devices == Some((false, physical.clone()))));
        assert_eq!(
            Dialect::Lua.bind(free[0], "skydive-for-all:talk_free"),
            "eval hl.bind(\"code:105\", hl.dsp.global(\"skydive-for-all:talk_free\"), { description = \
             \"skydive-for-all:talk_free\", device = { inclusive = true, list = { \"at-translated-set-2-keyboard\", \
             \"odd \\\"keyboard\\\"\" } } })"
        );
        // Without changing it, as always: Control_R, not swallowed, and it waits for release.
        let plain = talk_binds(&TalkPlan::Seen, Some((TalkKey::RightCtrl, true)));
        assert!(plain.iter().all(|b| b.key == "Control_R" && b.action == "talk" && !b.consuming && b.devices.is_none()));
        // Another key: it is not a modifier; it is swallowed if requested.
        let pause = talk_binds(&TalkPlan::Key, Some((TalkKey::Pause, true)));
        assert!(pause.iter().all(|b| b.key == "code:127" && b.action == "talk_free" && b.consuming));
        assert_eq!(Dialect::Keyword.bind(&pause[1], "x:talk_free"), "keyword bind CTRL,code:127,global,x:talk_free");
        assert!(talk_binds(&TalkPlan::Key, Some((TalkKey::F(13), false))).iter().all(|b| b.key == "code:191" && !b.consuming));
    }

    #[test]
    fn a_talk_key_is_taken_whatever_the_user_calls_it() {
        let existing = |modmask, key: &str, keycode, arg: &str| Existing {
            modmask,
            key: key.to_lowercase(),
            keycode,
            arg: arg.into(),
            description: String::new(),
            in_submap: false,
        };
        // Many desktops mute the microphone with the key that XKB calls so, and it is F20.
        let f20 = Bind::free_key(TalkKey::F(20), true);
        for (key, code) in [("XF86AudioMicMute", 0), ("F20", 0), ("", 198)] {
            assert!(f20.is_taken(&existing(0, key, code, "wpctl")), "{key} {code}");
            assert!(!f20.is_taken(&existing(64, key, code, "wpctl")), "with Super it is another shortcut");
            assert!(!f20.is_taken(&existing(0, key, code, "skydive-for-all:talk_free")), "it is of the app");
            assert!(!Bind::free_key(TalkKey::F(19), true).is_taken(&existing(0, key, code, "wpctl")));
        }
    }

    #[test]
    fn a_press_is_over_when_its_shortcut_goes_away() {
        let shared = Arc::new(Shared::new(Some(97)));
        let (tx, rx) = channel();
        let state = ShortcutState { tx: tx.clone(), shared: shared.clone() };
        let told = || rx.try_iter().collect::<Vec<Raw>>();
        let key = |code, down| Raw::Key { code, down, own: false };
        state.on(Shortcut::TalkFree, true);
        assert!(shared.talk_down.load(Ordering::SeqCst) && shared.talk_free.load(Ordering::SeqCst));
        // The app goes on hold while the user holds the key: nobody will tell that it goes up.
        shared.talk.store(NO_KEY, Ordering::SeqCst);
        shared.let_go(&tx);
        assert_eq!(told(), [key(97, true), key(97, false)]);
        assert!(!shared.talk_down.load(Ordering::SeqCst) && !shared.talk_free.load(Ordering::SeqCst));
        // And if it is told, or the shortcut still fires once, it means nothing.
        state.on(Shortcut::TalkFree, false);
        state.on(Shortcut::TalkFree, true);
        assert!(told().is_empty());
        // With another key it is all as always. A release can be told twice, by the shortcut with Ctrl and the one without it.
        shared.talk.store(183, Ordering::SeqCst);
        state.on(Shortcut::Talk, true);
        state.on(Shortcut::Talk, false);
        state.on(Shortcut::Talk, false);
        assert_eq!(told(), [key(183, true), key(183, false)]);
    }

    #[test]
    fn a_shortcut_of_the_app_is_not_one_of_the_user() {
        let existing = |arg: &str, description: &str| Existing {
            modmask: 0,
            key: "f13".into(),
            keycode: 0,
            arg: arg.into(),
            description: description.into(),
            in_submap: false,
        };
        let tag = shortcut_tag(crate::brand::TECH, "talk_free");
        assert_eq!(existing(&tag, "").ours(), Some(Dialect::Keyword));
        assert_eq!(existing("7", &tag).ours(), Some(Dialect::Lua));
        assert_eq!(existing("firefox", "Open the browser").ours(), None);
    }

    #[test]
    fn the_keyboard_option_comes_and_goes_without_touching_the_rest() {
        assert_eq!(with_rctrl("compose:caps,shift:both_capslock_cancel"), "compose:caps,shift:both_capslock_cancel,korean:rctrl_hangul");
        assert_eq!(with_rctrl(""), "korean:rctrl_hangul");
        assert_eq!(with_rctrl("korean:rctrl_hangul"), "korean:rctrl_hangul");
        assert_eq!(without_rctrl("compose:caps,korean:rctrl_hangul,shift:both_capslock_cancel"), "compose:caps,shift:both_capslock_cancel");
        assert_eq!(without_rctrl("korean:rctrl_hangul"), "");
        assert!(has_rctrl("a:b,korean:rctrl_hangul") && !has_rctrl("korean:rctrl_hanja"));
        assert!(plain_options("compose:caps,grp:alt_shift_toggle") && !plain_options("a\"); os.exit() --"));
        assert_eq!(
            Dialect::Lua.kb_options("compose:caps,korean:rctrl_hangul"),
            "eval hl.config({ [\"input.kb_options\"] = \"compose:caps,korean:rctrl_hangul\" })"
        );
        assert_eq!(Dialect::Keyword.kb_options(""), "keyword input:kb_options ");
    }

    #[test]
    fn a_bind_by_code_matches_the_existing_one_by_its_code() {
        let existing = |modmask, key: &str, keycode| Existing {
            modmask,
            key: key.into(),
            keycode,
            arg: String::new(),
            description: String::new(),
            in_submap: false,
        };
        let by_code = Bind::plain("CTRL", RCTRL_CODE, "talk");
        assert!(by_code.same_keys(&existing(4, "", 105)));
        assert!(!by_code.same_keys(&existing(0, "", 105)));
        assert!(!by_code.same_keys(&existing(4, "control_r", 0)));
        // One per unreadable code: it might be this one.
        assert!(by_code.same_keys(&existing(4, "", UNKNOWN_CODE)));
        assert!(!by_code.same_keys(&existing(68, "", UNKNOWN_CODE)));
        // No key or code, and not by code (a catchall): no.
        assert!(!by_code.same_keys(&existing(4, "", 0)));
        assert!(Bind::plain("", "Control_R", "talk").same_keys(&existing(0, "control_r", 0)));
        assert!(!Bind::plain("", "Control_R", "talk").same_keys(&existing(0, "", UNKNOWN_CODE)));
    }

    #[test]
    fn the_code_of_a_lua_bind_comes_from_the_text_listing() {
        // As written by Hyprland 0.56 (HyprCtl.cpp): the empty key is replaced by what was given to `hl.bind`.
        let text = "binded\n\tmodmask: 64\n\tsubmap: \n\tkey: SUPER + code:10\n\tkeycode: 0\n\tcatchall: false\n\
                    \tdescription: Workspace 1\n\tdispatcher: __lua\n\targ: 7\n\n\
                    bindnd\n\tmodmask: 4\n\tsubmap: \n\tkey: CTRL + code:105\n\tkeycode: 0\n\tcatchall: false\n\
                    \tdescription: skydive-for-all:talk\n\tdispatcher: __lua\n\targ: 12\n\n\
                    bind\n\tmodmask: 0\n\tsubmap: \n\tkey: Escape\n\tkeycode: 0\n\tcatchall: false\n\
                    \tdescription: \n\tdispatcher: __lua\n\targ: 13\n\n";
        let shown = shown_keys(text);
        assert_eq!(shown, ["SUPER + code:10", "CTRL + code:105", "Escape"]);
        assert_eq!(shown.iter().map(|s| code_of(s)).collect::<Vec<_>>(), [Some(10), Some(105), None]);
        assert_eq!(code_of("code:105"), Some(105));
        assert_eq!(code_of("catchall"), None);
        // Another format: nothing.
        assert!(shown_keys("bind\n\tmodmask: 0\n\tsubmap: \n").is_empty());
    }
}
