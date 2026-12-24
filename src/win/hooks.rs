//! Low-level keyboard and mouse hooks (WH_KEYBOARD_LL, WH_MOUSE_LL) on a dedicated thread with its own message loop.
//! Based on `win/monitor.rs` from the Freefall Windows client (MIT). All events follow their path (CallNextHookEx)
//! except one: the talk key, which is swallowed while in use, so the system does not see it pressed and a click of
//! the app is a normal click while the user is talking. A copy of each event goes through a channel to another
//! thread, which decides with `run::watch` (the talk key, Esc, and the takeover) and notifies via `Handlers`.
//!
//! Windows silently removes a hook that takes too long to respond, so before acting it checks that the hook is still
//! alive: if it has not seen anything for a while, the app moves the pointer to where it already is, with its mark,
//! and waits to see it pass. The same applies while the talk key is swallowed: if the hook were lost, its release
//! would not arrive.
//!
//! With the talk key swallowed and held down, another key is a shortcut (right Ctrl + C): the hook swallows that key
//! and sends the system the press of the talk key and then that key, with the mark of the app. From there the system
//! sees it held down until it is released.
//!
//! It only listens to the machine that has the pointer. The talk key passes through the lower hooks first
//! (CallNextHookEx returns what they decided). LAN Mouse, while the mouse and keyboard control another machine,
//! swallows everything and sends it: if it swallows the press, all of it belongs to that machine, and here it is
//! neither heard nor acted upon. If the LAN Mouse hook comes before this one, the key does not reach here.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
};

use super::input;
use crate::core::clock::{now_ms, sleep_ms, wall_ms};
use crate::core::geometry::Point;
use crate::core::rejection::Rejection;
use crate::core::talk::{TalkGesture, TalkKey};
use crate::keys::{EXTRA_INFO, TEST_INFO, VK_ESCAPE};
use crate::run::watch::{HookAction, HookKey, Raw, Reaction, TalkHold, TalkSetup, Watch, hook_key, is_unseen};

/// If nothing is seen in this time, check that the hook is still alive before acting.
const QUIET_MS: f64 = 2_000.0;
const PROBE_WAIT_MS: f64 = 400.0;
/// How often to check the actual state of the keys.
const CHECK_MS: u64 = 250;

static SINK: Mutex<Option<Sender<Raw>>> = Mutex::new(None);
/// When the hook last saw an event, from anyone (ms of `now_ms`, in f64 bits).
static LAST_SEEN: AtomicU64 = AtomicU64::new(0);
/// The message loop of the hooks thread has ended.
static LOST: AtomicBool = AtomicBool::new(false);
/// When the user (not the app) last touched the mouse or keyboard.
static LAST_USER: AtomicU64 = AtomicU64::new(0);
/// When there was last physical input: from a real keyboard or mouse, not injected by any program. Others also
/// inject: GlazeWM sends its own event to bring a window to the front, and that counts in LAST_USER (it does not
/// carry the mark of the app) even if no one touched anything. The task tests look at this one.
static LAST_PHYSICAL: AtomicU64 = AtomicU64::new(0);
/// Where the user last clicked.
static LAST_CLICK: Mutex<Option<Point>> = Mutex::new(None);
/// The virtual talk key (0: none) and whether the hook swallows it while in use.
static TALK_VK: AtomicU32 = AtomicU32::new(0);
static SWALLOW: AtomicBool = AtomicBool::new(false);
/// With the talk key swallowed, another key returns its press to the system first (it is a modifier: a shortcut).
static REPLAY: AtomicBool = AtomicBool::new(false);
/// Talk key presses that belonged to another program (`TalkHold::Away`), for the log.
static ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// The talk key according to the hook (`TalkHold`, in its code).
static TALK_HOLD: AtomicU8 = AtomicU8::new(0);
/// Since when (ms of `now_ms`, in f64 bits) it has been swallowed.
static TALK_SINCE: AtomicU64 = AtomicU64::new(0);
/// The scan code and whether it is extended, from its swallowed press: to return it to the system unchanged.
static TALK_SCAN: AtomicU32 = AtomicU32::new(0);
static TALK_EXTENDED: AtomicBool = AtomicBool::new(false);
/// Held and swallowed longer than this, it is considered released: if its release was lost without other notice, the
/// microphone does not stay open.
const SWALLOWED_HOLD_LIMIT_MS: f64 = 600_000.0;
/// LLKHF_EXTENDED: the key is extended (like right Ctrl).
const LLKHF_EXTENDED_BIT: u32 = 0x01;

/// How long the user has not touched mouse or keyboard; what the app and the test gestures send does not count.
pub fn user_idle_ms() -> f64 {
    now_ms() - f64::from_bits(LAST_USER.load(Ordering::SeqCst))
}

/// Whether what the user does now passes through the hooks: it does not if there has been something since that they have not seen.
pub fn hears_user() -> bool {
    let seen_ago = now_ms() - f64::from_bits(LAST_SEEN.load(Ordering::SeqCst));
    !LOST.load(Ordering::SeqCst) && !super::idle_ms().is_some_and(|input_ago| is_unseen(input_ago as f64, seen_ago))
}

/// The wall-clock time (ms) of the last physical input.
pub fn physical_wall_ms() -> f64 {
    wall_ms(f64::from_bits(LAST_PHYSICAL.load(Ordering::SeqCst)))
}

/// On exit: when the user last touched the PC, according to the hooks, and when it was saved (wall clock hours).
pub fn remember(path: &Path) {
    let user = wall_ms(f64::from_bits(LAST_USER.load(Ordering::SeqCst)));
    let text = serde_json::json!({"user_wall_ms": user.round(), "saved_wall_ms": wall_ms(now_ms()).round()});
    let _ = std::fs::write(path, text.to_string());
}

/// On startup, after `Hooks::start`: Windows only knows when the last input from anyone occurred, including the app
/// and tests. If there was none since the previous instance exited, what its hooks saw still applies and is used; if
/// there was, Windows' is kept, which is the safe one.
pub fn recall(path: &Path) {
    let Some(saved) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        return;
    };
    let (Some(user), Some(saved_at), Some(idle)) =
        (saved["user_wall_ms"].as_f64(), saved["saved_wall_ms"].as_f64(), super::idle_ms())
    else {
        return;
    };
    let wall_now = wall_ms(now_ms());
    let last_input = wall_now - idle as f64;
    if last_input <= saved_at && user <= last_input {
        LAST_USER.store((now_ms() - (wall_now - user)).to_bits(), Ordering::SeqCst);
    }
}

/// An event from anyone. If it is not from the app or a test gesture, the user just touched the PC.
fn note(info: usize, injected: bool) {
    LAST_SEEN.store(now_ms().to_bits(), Ordering::SeqCst);
    if info != EXTRA_INFO && info != TEST_INFO {
        LAST_USER.store(now_ms().to_bits(), Ordering::SeqCst);
    }
    if !injected {
        LAST_PHYSICAL.store(now_ms().to_bits(), Ordering::SeqCst);
    }
}

fn forward(raw: Raw) {
    if let Ok(guard) = SINK.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(raw);
        }
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the event continues its path through the lower hooks, which return what they decided.
    let next_hooks = || unsafe { CallNextHookEx(None, code, wparam, lparam) };
    if code != HC_ACTION as i32 {
        return next_hooks();
    }
    // SAFETY: with HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
    let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let down = k.flags.0 & LLKHF_UP.0 == 0;
    let own = k.dwExtraInfo == EXTRA_INFO;
    let extended = k.flags.0 & LLKHF_EXTENDED_BIT != 0;
    note(k.dwExtraInfo, k.flags.0 & LLKHF_INJECTED.0 != 0);
    let vk = TALK_VK.load(Ordering::SeqCst);
    let talk = (vk != 0).then(|| TalkSetup {
        vk,
        swallow: SWALLOW.load(Ordering::SeqCst),
        replay: REPLAY.load(Ordering::SeqCst),
    });
    // The talk key passes through the lower hooks first: if one swallows it (LAN Mouse controlling another machine),
    // it belongs to another program. Otherwise, it does not reach the system, unless it was already held down.
    let below = (vk != 0 && k.vkCode == vk && !own).then(next_hooks);
    let taken = below.is_some_and(|r| r.0 != 0);
    let hold = TalkHold::from_code(TALK_HOLD.load(Ordering::SeqCst));
    let already_down = below.is_some() && down && hold == TalkHold::Up && is_down(k.vkCode);
    let (next, action) = hook_key(hold, HookKey { code: k.vkCode, down, own }, talk, already_down, taken);
    if next == TalkHold::Swallowed && hold != TalkHold::Swallowed {
        TALK_SINCE.store(now_ms().to_bits(), Ordering::SeqCst);
        TALK_SCAN.store(k.scanCode, Ordering::SeqCst);
        TALK_EXTENDED.store(extended, Ordering::SeqCst);
    }
    // The state, before notifying the watcher: if it checks the key upon receiving the notification, it already finds
    // it. If the talk key has just changed, what this one was no longer matters.
    if TALK_VK.load(Ordering::SeqCst) == vk {
        TALK_HOLD.store(next.code(), Ordering::SeqCst);
    }
    if action == HookAction::Elsewhere {
        if hold != TalkHold::Away {
            ELSEWHERE.fetch_add(1, Ordering::SeqCst);
        }
        return below.unwrap_or_else(next_hooks);
    }
    forward(Raw::Key { code: k.vkCode, down, own });
    match action {
        HookAction::Pass | HookAction::Elsewhere => below.unwrap_or_else(next_hooks),
        HookAction::Swallow => LRESULT(1),
        HookAction::Replay => {
            let talk_down = (vk, TALK_SCAN.load(Ordering::SeqCst), TALK_EXTENDED.load(Ordering::SeqCst));
            // If Windows does not accept it, the key is lost: it would pass in front of the talk key, without the
            // shortcut.
            let _ = input::replay_downs(&[talk_down, (k.vkCode, k.scanCode, extended)]);
            LRESULT(1)
        }
    }
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with HC_ACTION, lparam points to an MSLLHOOKSTRUCT.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let own = m.dwExtraInfo == EXTRA_INFO;
        note(m.dwExtraInfo, m.flags & LLMHF_INJECTED != 0);
        let raw = match wparam.0 as u32 {
            WM_MOUSEMOVE => Some(Raw::Move { at: Point::new(m.pt.x as f64, m.pt.y as f64), own }),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                if !own && let Ok(mut last) = LAST_CLICK.lock() {
                    *last = Some(Point::new(m.pt.x as f64, m.pt.y as f64));
                }
                Some(Raw::Button { own })
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(Raw::Wheel { own }),
            _ => None,
        };
        if let Some(raw) = raw {
            forward(raw);
        }
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

pub fn last_click() -> Option<Point> {
    *LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the watcher does with what it sees. Called from its thread: it must not wait for anything.
pub struct Handlers {
    pub talk: Box<dyn Fn(TalkGesture) + Send>,
    pub stop: Box<dyn Fn(Rejection) + Send>,
    /// The user did something, when only Esc stops a task: a guide may be waiting for it.
    pub input: Box<dyn Fn(Rejection) + Send>,
    /// A press of the talk key belonged to another program (LAN Mouse controlling another machine): it was not heard.
    pub elsewhere: Box<dyn Fn() + Send>,
}

pub struct Hooks {
    thread: Mutex<u32>,
    /// Takeovers seen: writing a text is cut off as soon as it changes.
    takeovers: Arc<AtomicU64>,
}

/// Installs the two hooks in a new thread and returns its id.
fn install() -> Result<u32, String> {
    let (ready_tx, ready_rx) = channel::<Result<u32, String>>();
    LOST.store(false, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("hooks".into())
        .spawn(move || {
            // SAFETY: the hooks are set and removed in this thread, which has the message loop they need.
            unsafe {
                let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
                let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
                let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
                let (kb, ms) = match (kb, ms) {
                    (Ok(kb), Ok(ms)) => (kb, ms),
                    (kb, ms) => {
                        if let Ok(h) = kb {
                            let _ = UnhookWindowsHookEx(h);
                        }
                        if let Ok(h) = ms {
                            let _ = UnhookWindowsHookEx(h);
                        }
                        let _ = ready_tx.send(Err("could not install the keyboard and mouse hooks".into()));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(GetCurrentThreadId()));
                let mut msg = MSG::default();
                loop {
                    match GetMessageW(&mut msg, None, 0, 0).0 {
                        0 => break,
                        -1 => {
                            LOST.store(true, Ordering::SeqCst);
                            break;
                        }
                        _ => {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                let _ = UnhookWindowsHookEx(kb);
                let _ = UnhookWindowsHookEx(ms);
            }
        })
        .map_err(|e| format!("hooks: {e}"))?;
    ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "hooks: the thread did not start".to_string())?
}

fn quit(thread: u32) {
    // SAFETY: ends the message loop of the hooks thread, which removes them itself.
    unsafe {
        let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
    }
}

fn is_down(code: u32) -> bool {
    // SAFETY: only reads the state of a key.
    unsafe { GetAsyncKeyState(code as i32) < 0 }
}

/// If the key `code` is down. The swallowed talk key is not seen by the system: what the hook saw counts, as long as
/// it can see its release. It is not seen with the session locked or on the secure desktop (UAC, Ctrl+Alt+Del), with
/// a higher-privilege window in front, if Windows removed the hook, or after ten minutes (in case it was lost
/// otherwise). Then it is considered released, and the microphone does not stay open; if its release arrives, it
/// passes to the system.
fn key_down(code: u32, talk: Option<u32>) -> bool {
    if Some(code) != talk || TalkHold::from_code(TALK_HOLD.load(Ordering::SeqCst)) != TalkHold::Swallowed {
        return is_down(code);
    }
    let held = !LOST.load(Ordering::SeqCst)
        && now_ms() - f64::from_bits(TALK_SINCE.load(Ordering::SeqCst)) < SWALLOWED_HOLD_LIMIT_MS
        && input_desktop_is_default()
        && !front_is_higher()
        && (now_ms() - f64::from_bits(LAST_SEEN.load(Ordering::SeqCst)) < QUIET_MS || probe());
    if !held {
        let _ = TALK_HOLD.compare_exchange(
            TalkHold::Swallowed.code(),
            TalkHold::Up.code(),
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    held
}

/// The hook is still alive: it sees a pointer movement to where it already is.
fn probe() -> bool {
    let start = now_ms();
    let mut at = POINT::default();
    // SAFETY: valid output pointer.
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return false;
    }
    if input::move_to(Point::new(at.x as f64, at.y as f64)).is_err() {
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

/// The desktop receiving input is the normal one («Default»), not the lock screen or the secure one.
fn input_desktop_is_default() -> bool {
    // SAFETY: a desktop opened only to read its name, and closed right here.
    unsafe {
        let Ok(desk) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return false };
        let mut name = [0u16; 64];
        let mut needed = 0u32;
        let read = GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            (name.len() * 2) as u32,
            Some(&mut needed),
        );
        let _ = CloseDesktop(desk);
        let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        read.is_ok() && String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case("Default")
    }
}

/// The foreground window belongs to a higher-integrity process (admin): the hook does not see its keys. If unknown,
/// it counts as yes.
fn front_is_higher() -> bool {
    // SAFETY: only reads the foreground window and its process.
    let pid = unsafe {
        let front = GetForegroundWindow();
        if front.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(front, Some(&mut pid));
        pid
    };
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    // SAFETY: read-only access, closed right here.
    let theirs = unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let level = integrity(process);
        let _ = CloseHandle(process);
        level
    };
    // SAFETY: the own process is not closed.
    let ours = unsafe { integrity(GetCurrentProcess()) };
    match (theirs, ours) {
        (Some(t), Some(o)) => t > o,
        _ => true,
    }
}

/// The integrity level of a process (the last RID of its token label).
///
/// # Safety
/// `process` must be a valid handle with query permission.
unsafe fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    // SAFETY: guaranteed by the caller; the token is closed below.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    let mut buf = [0u8; 128];
    let mut needed = 0u32;
    // SAFETY: an output buffer with its size.
    let read = unsafe {
        GetTokenInformation(token, TokenIntegrityLevel, Some(buf.as_mut_ptr().cast()), buf.len() as u32, &mut needed)
    };
    let level = read.ok().map(|_| {
        // SAFETY: GetTokenInformation left a TOKEN_MANDATORY_LABEL with its SID behind in the buffer.
        unsafe {
            let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
            let sid = label.Label.Sid;
            let count = *GetSidSubAuthorityCount(sid);
            *GetSidSubAuthority(sid, u32::from(count.saturating_sub(1)))
        }
    });
    // SAFETY: the token is from here.
    unsafe {
        let _ = CloseHandle(token);
    }
    level
}

/// The talk key and whether the hook swallows it, or none. It can change while the app runs: without one, the key it was
/// goes to the system like any other, also if it is down.
pub fn set_talk_key(talk: Option<(TalkKey, bool)>) {
    TALK_VK.store(0, Ordering::SeqCst);
    TALK_HOLD.store(TalkHold::Up.code(), Ordering::SeqCst);
    let Some((key, swallow)) = talk else { return };
    SWALLOW.store(swallow, Ordering::SeqCst);
    REPLAY.store(key.is_modifier(), Ordering::SeqCst);
    TALK_VK.store(key.vk(), Ordering::SeqCst);
}

fn talk_vk() -> Option<u32> {
    Some(TALK_VK.load(Ordering::SeqCst)).filter(|vk| *vk != 0)
}

impl Hooks {
    /// Once per process. `talk`: as in `set_talk_key`.
    pub fn start(only_escape: bool, talk: Option<(TalkKey, bool)>, handlers: Handlers) -> Result<Arc<Hooks>, String> {
        let (tx, rx) = channel();
        *SINK.lock().map_err(|_| "hooks: broken lock")? = Some(tx);
        set_talk_key(talk);
        // What happened before startup was not seen by the hook: the last input Windows saw counts as user input.
        let before = super::idle_ms().map_or(0.0, |ms| ms as f64);
        LAST_USER.store((now_ms() - before).to_bits(), Ordering::SeqCst);
        LAST_PHYSICAL.store((now_ms() - before).to_bits(), Ordering::SeqCst);
        let thread = install()?;
        LAST_SEEN.store(now_ms().to_bits(), Ordering::SeqCst);
        let takeovers = Arc::new(AtomicU64::new(0));
        let counter = takeovers.clone();
        std::thread::Builder::new()
            .name("watcher".into())
            .spawn(move || watch(rx, only_escape, handlers, counter))
            .map_err(|e| format!("watcher: {e}"))?;
        Ok(Arc::new(Hooks { thread: Mutex::new(thread), takeovers }))
    }

    pub fn takeovers(&self) -> u64 {
        self.takeovers.load(Ordering::SeqCst)
    }

    /// The hook is still alive: it saw everything pass recently, or it now sees its own pointer movement to where it
    /// already is. Otherwise, it is set once again.
    pub fn check_alive(&self) -> Result<(), Rejection> {
        if !LOST.load(Ordering::SeqCst) && now_ms() - f64::from_bits(LAST_SEEN.load(Ordering::SeqCst)) < QUIET_MS {
            return Ok(());
        }
        if probe() {
            return Ok(());
        }
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        quit(*thread);
        match install() {
            Ok(t) => *thread = t,
            Err(_) => return Err(Rejection::ListeningLost),
        }
        drop(thread);
        if probe() { Ok(()) } else { Err(Rejection::ListeningLost) }
    }
}

/// For the test of the swallowed talk key (`touch swallow MS`): acts as a LAN Mouse controlling another machine,
/// which swallows the keyboard and mouse with a hook. This one only swallows test gestures (those carrying their
/// mark, from `touch`), never the input of the PC user, for MS milliseconds (at most one minute). Placed before the
/// app starts, the app hook goes first and passes the talk key on to it. Returns how many events were swallowed.
pub fn swallow_test_input(ms: u64) -> Result<u64, String> {
    static SWALLOWED: AtomicU64 = AtomicU64::new(0);
    unsafe extern "system" fn test_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: with HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        if code == HC_ACTION as i32 && unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) }.dwExtraInfo == TEST_INFO {
            SWALLOWED.fetch_add(1, Ordering::SeqCst);
            return LRESULT(1);
        }
        // SAFETY: the rest follows its path.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
    unsafe extern "system" fn test_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: with HC_ACTION, lparam points to an MSLLHOOKSTRUCT.
        if code == HC_ACTION as i32 && unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) }.dwExtraInfo == TEST_INFO {
            SWALLOWED.fetch_add(1, Ordering::SeqCst);
            return LRESULT(1);
        }
        // SAFETY: as above.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
    let ms = ms.min(60_000);
    // SAFETY: the hooks are set and removed on this thread, which has the message loop they need; another thread ends
    // it with WM_QUIT.
    unsafe {
        let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(test_keyboard), module, 0).map_err(|e| format!("hook: {e}"))?;
        let ms_hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(test_mouse), module, 0) {
            Ok(h) => h,
            Err(e) => {
                let _ = UnhookWindowsHookEx(kb);
                return Err(format!("hook: {e}"));
            }
        };
        let thread = GetCurrentThreadId();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            quit(thread);
        });
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(kb);
        let _ = UnhookWindowsHookEx(ms_hook);
    }
    Ok(SWALLOWED.load(Ordering::SeqCst))
}

/// Whether the system sees the key `vk` and Ctrl (either of them) down, according to `GetAsyncKeyState`: for `touch`.
/// What an app sees (its `GetKeyState`, Ctrl+click) is what the test page says.
pub fn system_sees(vk: u32) -> (bool, bool) {
    (is_down(vk), is_down(0x11))
}

impl Drop for Hooks {
    fn drop(&mut self) {
        if let Ok(mut sink) = SINK.lock() {
            *sink = None;
        }
        quit(*self.thread.lock().unwrap_or_else(|e| e.into_inner()));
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

fn watch(rx: Receiver<Raw>, only_escape: bool, handlers: Handlers, takeovers: Arc<AtomicU64>) {
    let mut w = Watch::new(talk_vk(), VK_ESCAPE as u32, only_escape);
    let mut checked = now_ms();
    let mut lost_told = false;
    let mut elsewhere = ELSEWHERE.load(Ordering::SeqCst);
    loop {
        let raw = rx.recv_timeout(Duration::from_millis(CHECK_MS));
        let talk = talk_vk();
        if let Some(r) = w.set_talk(talk) {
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
        let seen = ELSEWHERE.load(Ordering::SeqCst);
        if seen != elsewhere {
            elsewhere = seen;
            (handlers.elsewhere)();
        }
        if now_ms() - checked >= CHECK_MS as f64 {
            checked = now_ms();
            if let Some(r) = w.check(&|code| key_down(code, talk)) {
                react(r, &handlers, &takeovers);
            }
            // Without hooks, no one could stop the app: whatever is running stops.
            let lost = LOST.load(Ordering::SeqCst);
            if lost && !lost_told {
                takeovers.fetch_add(1, Ordering::SeqCst);
                (handlers.stop)(Rejection::ListeningLost);
            }
            lost_told = lost;
        }
    }
}
