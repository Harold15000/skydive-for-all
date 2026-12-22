//! The input watcher on Mac: a session «event tap», like OVC's `Takeover` (MIT, commit f343f64). It is active
//! (requests Accessibility, not Input Monitoring), but lets every event pass through unchanged. A copy goes over a
//! channel to another thread, which decides using `run::watch` (the talk key, Esc, and takeover), as on Windows.
//!
//! The talk key is the right Cmd, OVC's key (a MacBook Air has no right Ctrl), or another modifier of that side. macOS
//! disables a slow tap: it is re-enabled, and before sending input it checks that the tap is still alive.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use objc2_application_services::AXIsProcessTrusted;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType, CGPreflightPostEventAccess,
};

use crate::core::clock::{now_ms, sleep_ms, wall_ms};
use crate::core::geometry::Point;
use crate::core::rejection::Rejection;
use crate::core::talk::{TalkGesture, TalkKey};
use crate::run::watch::{Raw, Reaction, Watch};

/// The mark of what the app sends («SkyDiv» in ASCII): what it carries is not from the user.
pub const MARK: i64 = 0x536B_7944_6976;
/// There is no talk key.
const NO_KEY: u32 = u32::MAX;
/// The key code of the talk key: right Cmd, OVC's key, unless the settings say another.
static TALK_CODE: AtomicU32 = AtomicU32::new(NO_KEY);
const ESCAPE_CODE: u32 = 53;
/// Having seen nothing in this time, it checks that the tap is still alive before acting.
const QUIET_MS: f64 = 2_000.0;
const PROBE_WAIT_MS: f64 = 400.0;
/// How often to check the actual state of the keys.
const CHECK_MS: u64 = 250;

static SINK: Mutex<Option<Sender<Raw>>> = Mutex::new(None);
/// The running tap, to re-enable it from its own call.
static PORT: AtomicPtr<CFMachPort> = AtomicPtr::new(std::ptr::null_mut());
static LAST_SEEN: AtomicU64 = AtomicU64::new(0);
static LOST: AtomicBool = AtomicBool::new(false);
/// When the user (not the app) last touched the mouse or keyboard.
static LAST_USER: AtomicU64 = AtomicU64::new(0);
/// When there was physical input (from the HID system, not set by any program).
static LAST_PHYSICAL: AtomicU64 = AtomicU64::new(0);

/// Where the user last clicked.
static LAST_CLICK: Mutex<Option<Point>> = Mutex::new(None);
/// When the app last sent something.
static LAST_OWN: AtomicU64 = AtomicU64::new(0);
/// When a program, and not a keyboard, pressed the talk key; 0 if it was a keyboard.
static PROGRAM_TALK: AtomicU64 = AtomicU64::new(0);

/// The modifiers the user holds, a bit per key code (54 to 62). What the app sends does not count: macOS keeps the flags
/// of the last event of anyone as the state of the keyboard, so after a Cmd+A of ours it still says «Cmd is down».
static USER_HELD: AtomicU64 = AtomicU64::new(0);
/// Cmd, Shift, Option and Control of both sides.
const HELD_KEYS: [u32; 8] = [54, 55, 56, 58, 59, 60, 61, 62];

/// The talk key, or none. It can change while the app runs.
pub fn set_talk_key(key: Option<TalkKey>) {
    TALK_CODE.store(key.map_or(NO_KEY, TalkKey::mac_code), Ordering::SeqCst);
}

fn talk_code() -> Option<u32> {
    Some(TALK_CODE.load(Ordering::SeqCst)).filter(|code| *code != NO_KEY)
}

/// The modifiers the user holds after this event of theirs.
fn held_after(held: u64, code: u32, flags: CGEventFlags) -> u64 {
    if !(54..=62).contains(&code) {
        return held;
    }
    // No modifier in the flags: none is down, also one whose release was lost.
    if !any_modifier(flags) {
        return 0;
    }
    if modifier_down(code, flags) { held | 1 << code } else { held & !(1 << code) }
}

fn any_modifier(flags: CGEventFlags) -> bool {
    [CGEventFlags::MaskCommand, CGEventFlags::MaskShift, CGEventFlags::MaskAlternate, CGEventFlags::MaskControl]
        .iter()
        .any(|m| flags.contains(*m))
}

/// The user holds Cmd, Shift, Option or Control. The talk key does not count: every event of the app carries its own
/// flags, so a click while the user speaks is a plain click. If the system says that nothing is down, a release was lost.
pub fn modifiers_held() -> bool {
    makes_it_wait(USER_HELD.load(Ordering::SeqCst), talk_code())
        && any_modifier(CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState))
}

fn makes_it_wait(held: u64, talk: Option<u32>) -> bool {
    HELD_KEYS.iter().any(|k| Some(*k) != talk && held & (1 << k) != 0)
}

pub fn last_click() -> Option<Point> {
    *LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the user has been without touching mouse or keyboard; what the app sends does not count.
pub fn user_idle_ms() -> f64 {
    now_ms() - f64::from_bits(LAST_USER.load(Ordering::SeqCst))
}

/// The wall-clock time (ms) of the last physical input.
pub fn physical_wall_ms() -> f64 {
    wall_ms(f64::from_bits(LAST_PHYSICAL.load(Ordering::SeqCst)))
}

/// The modifier of each key and its side bits (`NX_DEVICE…KEYMASK`): its own and its twin's.
fn modifier(code: u32) -> Option<(CGEventFlags, u64, u64)> {
    Some(match code {
        54 => (CGEventFlags::MaskCommand, 0x10, 0x8),
        55 => (CGEventFlags::MaskCommand, 0x8, 0x10),
        56 => (CGEventFlags::MaskShift, 0x2, 0x4),
        60 => (CGEventFlags::MaskShift, 0x4, 0x2),
        58 => (CGEventFlags::MaskAlternate, 0x20, 0x40),
        61 => (CGEventFlags::MaskAlternate, 0x40, 0x20),
        59 => (CGEventFlags::MaskControl, 0x1, 0x2000),
        62 => (CGEventFlags::MaskControl, 0x2000, 0x1),
        63 => (CGEventFlags::MaskSecondaryFn, 0, 0),
        57 => (CGEventFlags::MaskAlphaShift, 0, 0),
        _ => return None,
    })
}

/// Whether a modifier is down according to the flags. Some keyboards do not set the side bits: then either one counts
/// (like OVC's `isDown`).
fn modifier_down(code: u32, flags: CGEventFlags) -> bool {
    let Some((mask, own, twin)) = modifier(code) else { return false };
    let raw = flags.0;
    flags.contains(mask) && (own == 0 || raw & own != 0 || raw & twin == 0)
}

/// macOS keeps the state of the two keys of a modifier under the left one.
fn state_code(code: u32) -> u32 {
    match code {
        54 => 55,
        60 => 56,
        61 => 58,
        62 => 59,
        other => other,
    }
}

/// Whether a key is still down, to notice a release that was lost. All of it has to say no: a false «up» would cut the
/// user off mid-sentence (OVC). The flags are not enough: anything the app sends without Cmd, such as a click while the
/// user speaks, clears them for everybody. What a keyboard pressed stays in the state of the key. What a program pressed,
/// such as LAN Mouse or a remote desktop, goes with the flags: after something of the app nobody knows, so it counts as
/// down, and its release or the next key of the user tells.
fn is_down(code: u32) -> bool {
    let state = CGEventSourceStateID::CombinedSessionState;
    CGEventSource::key_state(state, state_code(code) as u16)
        || CGEventSource::key_state(state, code as u16)
        || modifier(code).is_some_and(|(mask, _, _)| CGEventSource::flags_state(state).contains(mask))
        || Some(code) == talk_code() && unknown_since(PROGRAM_TALK.load(Ordering::SeqCst), LAST_OWN.load(Ordering::SeqCst))
}

/// A program pressed the talk key at `pressed` (0: it was a keyboard), and the app has sent something since. Both are the
/// bits of a time.
fn unknown_since(pressed: u64, own: u64) -> bool {
    pressed != 0 && f64::from_bits(own) >= f64::from_bits(pressed)
}

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _user: *mut c_void,
) -> *mut CGEvent {
    let now = now_ms();
    LAST_SEEN.store(now.to_bits(), Ordering::SeqCst);
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        let port = PORT.load(Ordering::SeqCst);
        // SAFETY: the port lives while its thread runs; this call runs in that thread.
        if let Some(port) = unsafe { port.as_ref() } {
            CGEvent::tap_enable(port, true);
            if !CGEvent::tap_is_enabled(port) {
                LOST.store(true, Ordering::SeqCst);
            }
        }
        return event.as_ptr();
    }
    // SAFETY: the event is valid during the call.
    let e = unsafe { event.as_ref() };
    let own = CGEvent::integer_value_field(Some(e), CGEventField::EventSourceUserData) == MARK;
    if !own {
        LAST_USER.store(now.to_bits(), Ordering::SeqCst);
        if CGEvent::integer_value_field(Some(e), CGEventField::EventSourceStateID)
            == i64::from(CGEventSourceStateID::HIDSystemState.0)
        {
            LAST_PHYSICAL.store(now.to_bits(), Ordering::SeqCst);
        }
    } else {
        LAST_OWN.store(now.to_bits(), Ordering::SeqCst);
    }
    let code = CGEvent::integer_value_field(Some(e), CGEventField::KeyboardEventKeycode) as u32;
    if !own && kind == CGEventType::FlagsChanged {
        let held = held_after(USER_HELD.load(Ordering::SeqCst), code, CGEvent::flags(Some(e)));
        USER_HELD.store(held, Ordering::SeqCst);
        if Some(code) == talk_code() && modifier_down(code, CGEvent::flags(Some(e))) {
            // Only what a program sends says which one.
            let by_program = CGEvent::integer_value_field(Some(e), CGEventField::EventSourceUnixProcessID) != 0;
            PROGRAM_TALK.store(if by_program { now.to_bits() } else { 0 }, Ordering::SeqCst);
        }
    }
    let raw = match kind {
        CGEventType::KeyDown => Some(Raw::Key { code, down: true, own }),
        CGEventType::KeyUp => Some(Raw::Key { code, down: false, own }),
        CGEventType::FlagsChanged => Some(Raw::Key { code, down: modifier_down(code, CGEvent::flags(Some(e))), own }),
        CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown => {
            if !own && let Ok(mut last) = LAST_CLICK.lock() {
                let at = CGEvent::location(Some(e));
                *last = Some(Point::new(at.x, at.y));
            }
            Some(Raw::Button { own })
        }
        CGEventType::ScrollWheel => Some(Raw::Wheel { own }),
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let at = CGEvent::location(Some(e));
            Some(Raw::Move { at: Point::new(at.x, at.y), own })
        }
        _ => None,
    };
    if let Some(raw) = raw
        && let Ok(sink) = SINK.lock()
        && let Some(tx) = sink.as_ref()
    {
        let _ = tx.send(raw);
    }
    event.as_ptr()
}

/// Spawns the tap on a new thread with its loop. Fails without Accessibility permission.
fn install() -> Result<(), String> {
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();
    LOST.store(false, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("hooks".into())
        .spawn(move || {
            let kinds = [
                CGEventType::KeyDown,
                CGEventType::KeyUp,
                CGEventType::FlagsChanged,
                CGEventType::MouseMoved,
                CGEventType::LeftMouseDown,
                CGEventType::RightMouseDown,
                CGEventType::OtherMouseDown,
                CGEventType::LeftMouseDragged,
                CGEventType::RightMouseDragged,
                CGEventType::OtherMouseDragged,
                CGEventType::ScrollWheel,
            ];
            let mask: CGEventMask = kinds.iter().fold(0, |m, k| m | (1 << k.0));
            // SAFETY: the call only reads the event and lets it pass; it does not use `user_info`.
            let port: Option<CFRetained<CFMachPort>> = unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::SessionEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    mask,
                    Some(tap_callback),
                    std::ptr::null_mut(),
                )
            };
            let Some(port) = port else {
                let _ = ready_tx.send(Err("cannot watch the keyboard and the mouse without the Accessibility permission".into()));
                return;
            };
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
                port.invalidate();
                let _ = ready_tx.send(Err("the watcher has no run loop".into()));
                return;
            };
            let Some(run_loop) = CFRunLoop::current() else {
                port.invalidate();
                let _ = ready_tx.send(Err("the watcher has no run loop".into()));
                return;
            };
            // SAFETY: a system constant.
            let mode = unsafe { kCFRunLoopDefaultMode };
            run_loop.add_source(Some(&source), mode);
            CGEvent::tap_enable(&port, true);
            PORT.store(CFRetained::as_ptr(&port).as_ptr(), Ordering::SeqCst);
            let _ = ready_tx.send(Ok(()));
            while port.is_valid() && !LOST.load(Ordering::SeqCst) {
                CFRunLoop::run_in_mode(mode, 0.25, false);
                if !CGEvent::tap_is_enabled(&port) {
                    CGEvent::tap_enable(&port, true);
                    if !CGEvent::tap_is_enabled(&port) {
                        LOST.store(true, Ordering::SeqCst);
                    }
                }
                // Removing the permission ends this watcher.
                if !unsafe { AXIsProcessTrusted() } {
                    LOST.store(true, Ordering::SeqCst);
                }
            }
            PORT.store(std::ptr::null_mut(), Ordering::SeqCst);
            port.invalidate();
            LOST.store(true, Ordering::SeqCst);
        })
        .map_err(|e| format!("hooks: {e}"))?;
    ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "hooks: the thread did not start".to_string())?
}

pub struct Handlers {
    pub talk: Box<dyn Fn(TalkGesture) + Send>,
    pub stop: Box<dyn Fn(Rejection) + Send>,
    /// The user did something, when only Esc stops a task: a guide may be waiting for it.
    pub input: Box<dyn Fn(Rejection) + Send>,
}

pub struct Hooks {
    takeovers: Arc<AtomicU64>,
    /// Prevents two taps from being set simultaneously during the check.
    reinstall: Mutex<()>,
}

impl Hooks {
    /// Once per process.
    pub fn start(only_escape: bool, handlers: Handlers) -> Result<Arc<Hooks>, String> {
        let (tx, rx) = channel();
        *SINK.lock().map_err(|_| "hooks: broken lock")? = Some(tx);
        LAST_USER.store(now_ms().to_bits(), Ordering::SeqCst);
        LAST_PHYSICAL.store(now_ms().to_bits(), Ordering::SeqCst);
        install()?;
        LAST_SEEN.store(now_ms().to_bits(), Ordering::SeqCst);
        let takeovers = Arc::new(AtomicU64::new(0));
        let counter = takeovers.clone();
        std::thread::Builder::new()
            .name("watcher".into())
            .spawn(move || watch(rx, only_escape, handlers, counter))
            .map_err(|e| format!("watcher: {e}"))?;
        Ok(Arc::new(Hooks { takeovers, reinstall: Mutex::new(()) }))
    }

    pub fn takeovers(&self) -> u64 {
        self.takeovers.load(Ordering::SeqCst)
    }

    /// The tap stays alive and the app can send input: it recently saw it pass, or it now sees its own pointer
    /// movement to where it already is. Otherwise, it is set again once.
    pub fn check_alive(&self) -> Result<(), Rejection> {
        if !(unsafe { AXIsProcessTrusted() }) || !CGPreflightPostEventAccess() {
            return Err(Rejection::ListeningLost);
        }
        if !LOST.load(Ordering::SeqCst) && now_ms() - f64::from_bits(LAST_SEEN.load(Ordering::SeqCst)) < QUIET_MS {
            return Ok(());
        }
        if !LOST.load(Ordering::SeqCst) && probe() {
            return Ok(());
        }
        let _one = self.reinstall.lock().unwrap_or_else(|e| e.into_inner());
        LOST.store(true, Ordering::SeqCst);
        // The previous thread ends on its own upon seeing LOST; it waits for the port to be released.
        let start = now_ms();
        while !PORT.load(Ordering::SeqCst).is_null() && now_ms() - start < 1000.0 {
            sleep_ms(10.0);
        }
        install().map_err(|_| Rejection::ListeningLost)?;
        if probe() { Ok(()) } else { Err(Rejection::ListeningLost) }
    }
}

/// A movement marked to where the pointer already is, to see if the tap catches it passing.
fn probe() -> bool {
    let start = now_ms();
    let at = CGEvent::location(CGEvent::new(None).as_deref());
    if super::input::move_to(Point::new(at.x, at.y)).is_err() {
        return false;
    }
    while now_ms() - start < PROBE_WAIT_MS {
        if f64::from_bits(LAST_SEEN.load(Ordering::SeqCst)) >= start && !LOST.load(Ordering::SeqCst) {
            return true;
        }
        sleep_ms(5.0);
    }
    false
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

fn watch(rx: Receiver<Raw>, only_escape: bool, handlers: Handlers, takeovers: Arc<AtomicU64>) {
    let mut w = Watch::new(talk_code(), ESCAPE_CODE, only_escape);
    let mut checked = now_ms();
    let mut lost_told = false;
    loop {
        let raw = rx.recv_timeout(Duration::from_millis(CHECK_MS));
        if let Some(r) = w.set_talk(talk_code()) {
            react(r, &handlers, &takeovers);
        }
        match raw {
            Ok(raw) => {
                for r in w.take(raw, now_ms()) {
                    react(r, &handlers, &takeovers);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if now_ms() - checked >= CHECK_MS as f64 {
            checked = now_ms();
            if let Some(r) = w.check(&is_down) {
                react(r, &handlers, &takeovers);
            }
            // Without a watcher, no one could stop the app: what is running stops, and the talk key is considered
            // released.
            let lost = LOST.load(Ordering::SeqCst);
            if lost && !lost_told {
                takeovers.fetch_add(1, Ordering::SeqCst);
                (handlers.stop)(Rejection::ListeningLost);
                (handlers.talk)(TalkGesture::Cancelled);
            }
            lost_told = lost;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT_CMD: u64 = 0x10_0010;
    const LEFT_CMD: u64 = 0x10_0008;
    const LEFT_SHIFT: u64 = 0x2_0002;

    #[test]
    fn a_talk_key_pressed_by_a_program_is_not_given_up_after_something_of_the_app() {
        let at = |ms: f64| ms.to_bits();
        assert!(!unknown_since(0, at(5_000.0)), "a keyboard pressed it: its state tells");
        assert!(!unknown_since(at(1_000.0), 0) && !unknown_since(at(1_000.0), at(900.0)));
        assert!(unknown_since(at(1_000.0), at(1_200.0)));
        assert_eq!([54, 55, 60, 61, 62, 53].map(state_code), [55, 55, 56, 58, 59, 53]);
    }

    #[test]
    fn what_the_user_holds_is_told_by_their_own_keys() {
        let held = held_after(0, 54, CGEventFlags(RIGHT_CMD));
        assert_eq!(held, 1 << 54);
        // The talk key never makes the app wait, whichever it is.
        assert!(!makes_it_wait(held, Some(54)) && makes_it_wait(held, Some(61)) && !makes_it_wait(1 << 61, Some(61)));
        assert!(makes_it_wait(held, None), "without a talk key it is a key like the others");
        let both = held_after(held, 56, CGEventFlags(RIGHT_CMD | LEFT_SHIFT));
        assert_eq!(both, 1 << 54 | 1 << 56);
        assert_eq!(held_after(both, 56, CGEventFlags(RIGHT_CMD)), 1 << 54);
        // The other Cmd is a different key.
        assert_eq!(held_after(0, 55, CGEventFlags(LEFT_CMD)), 1 << 55);
        // With no flag left nothing is down, even if a release was lost.
        assert_eq!(held_after(both, 56, CGEventFlags(0)), 0);
        // A letter changes nothing.
        assert_eq!(held_after(both, 0, CGEventFlags(0)), both);
    }
}
