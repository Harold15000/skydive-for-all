//! The real input of Windows: SendInput with the mark of the app in `dwExtraInfo`, absolute coordinates over the
//! virtual desktop, and the text character by character. Based on `win/input.rs` and `keys.rs` of the Freefall client
//! for Windows (MIT).

use std::sync::{Arc, Mutex};

use serde_json::json;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyExW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId, IsChild,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WindowFromPoint,
};

use super::hooks::Hooks;
use super::winlist;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::log::Log;
use crate::core::commands::{KeyChord, Modifier};
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::Point;
use crate::core::rejection::Rejection;
use crate::keys::{
    self, EXTRA_INFO, KeyRecord, TEST_INFO, MODIFIER_VKS, WinKey, absolute, chord_records, layout_modifiers, type_gap_ms_in,
    us_punctuation, wheel_events,
};

const MOVE: u32 = 0x0001;
const LEFT_DOWN: u32 = 0x0002;
const LEFT_UP: u32 = 0x0004;
const RIGHT_DOWN: u32 = 0x0008;
const RIGHT_UP: u32 = 0x0010;
const WHEEL: u32 = 0x0800;
const VIRTUAL_DESK: u32 = 0x4000;
const ABSOLUTE: u32 = 0x8000;
/// Between moving the pointer and pressing: the page or app sees the movement before the button.
const HOVER_MS: f64 = 8.0;
/// The maximum time to wait for the user to release a modifier (the talk key) before acting.
const MODIFIER_WAIT_MS: f64 = 1_000.0;

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: MOUSE_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: EXTRA_INFO,
            },
        },
    }
}

fn key(r: &KeyRecord) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(r.vk),
                wScan: r.scan,
                dwFlags: KEYBD_EVENT_FLAGS(r.flags),
                time: 0,
                dwExtraInfo: EXTRA_INFO,
            },
        },
    }
}

/// What `touch` does, as if it were the user: used to test the takeover, the menu, and the capsule text box without
/// anyone's mouse or keyboard.
pub enum UserGesture {
    /// Shift alone: does nothing in any app, but it is a user key.
    Shift,
    /// A left click on a desktop pixel.
    Click(Point),
    /// A key or combination, with the command names (`shift`, `down`, `return`…).
    Key(KeyChord),
    Text(String),
    /// Hold the talk key (right Ctrl) for that many milliseconds, like someone speaking.
    Talk(f64),
    /// Two consecutive taps of the talk key: hands-free.
    DoubleTap,
    /// Hold it for that many milliseconds and, halfway through, make another gesture (a click or a key) without
    /// releasing it.
    TalkWith(f64, Box<UserGesture>),
}

/// What the system saw while `touch` held the talk key: how many times it checked and how many times it saw the key
/// and Ctrl down, according to `GetAsyncKeyState`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub samples: u32,
    pub talk: u32,
    pub ctrl: u32,
}

/// Wait `ms` checking every 20 ms if the system sees the talk key and Ctrl.
fn hold(ms: f64, seen: &mut Seen) {
    let start = now_ms();
    while now_ms() - start < ms {
        let (talk, ctrl) = super::hooks::system_sees(u32::from(keys::VK_RCONTROL));
        seen.samples += 1;
        seen.talk += u32::from(talk);
        seen.ctrl += u32::from(ctrl);
        sleep_ms(20.0_f64.min(ms - (now_ms() - start)).max(1.0));
    }
}

/// The same event, with the test flag instead of the app's flag: the watcher takes it for the user.
fn untagged(mut input: INPUT) -> INPUT {
    // Write to the field of the type specified by `r#type` (writing to a union does not require `unsafe`).
    if input.r#type == INPUT_MOUSE {
        input.Anonymous.mi.dwExtraInfo = TEST_INFO;
    } else {
        input.Anonymous.ki.dwExtraInfo = TEST_INFO;
    }
    input
}

fn send_untagged(inputs: Vec<INPUT>) -> Result<(), Rejection> {
    send(&inputs.into_iter().map(untagged).collect::<Vec<_>>())
}

/// The talk key (right Ctrl, an extended key), with the test marker.
fn talk_key(up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(keys::VK_RCONTROL),
                wScan: 0x1D,
                dwFlags: KEYBD_EVENT_FLAGS(0x0001 | if up { 0x0002 } else { 0 }),
                time: 0,
                dwExtraInfo: TEST_INFO,
            },
        },
    }
}

/// Performs the gestures one after another, with a pause between them, using the test marker instead of the app's
/// marker.
pub fn as_user(gestures: &[UserGesture]) -> Result<Seen, Rejection> {
    let mut seen = Seen::default();
    for (i, gesture) in gestures.iter().enumerate() {
        if i > 0 {
            sleep_ms(400.0);
        }
        gesture_as_user(gesture, &mut seen)?;
    }
    Ok(seen)
}

fn gesture_as_user(gesture: &UserGesture, seen: &mut Seen) -> Result<(), Rejection> {
    match gesture {
        UserGesture::Shift => {
            let record = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0x10),
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(flags),
                        time: 0,
                        dwExtraInfo: TEST_INFO,
                    },
                },
            };
            send(&[record(0), record(0x0002)])?;
        }
        UserGesture::Click(p) => {
            send_untagged(vec![absolute_move(*p)?])?;
            sleep_ms(30.0);
            send_untagged(vec![mouse(0, 0, 0, LEFT_DOWN), mouse(0, 0, 0, LEFT_UP)])?;
        }
        UserGesture::Key(c) => send_untagged(chord(c)?.iter().map(key).collect())?,
        UserGesture::Text(t) => {
            let gap = type_gap_here();
            for records in keys::typed(t) {
                send_untagged(records.iter().map(key).collect())?;
                sleep_ms(gap);
            }
        }
        UserGesture::Talk(ms) => {
            send(&[talk_key(false)])?;
            hold(*ms, seen);
            send(&[talk_key(true)])?;
        }
        UserGesture::DoubleTap => {
            for i in 0..2 {
                if i > 0 {
                    sleep_ms(120.0);
                }
                send(&[talk_key(false)])?;
                sleep_ms(60.0);
                send(&[talk_key(true)])?;
            }
        }
        UserGesture::TalkWith(ms, other) => {
            send(&[talk_key(false)])?;
            hold(ms / 2.0, seen);
            // Without releasing the talk key, no matter what happens with the other gesture.
            let done = gesture_as_user(other, seen);
            hold(ms / 2.0, seen);
            send(&[talk_key(true)])?;
            done?;
        }
    }
    Ok(())
}

/// One call to SendInput; it fails if Windows did not accept everything (for example, the window in front belongs to
/// an administrator).
fn send(inputs: &[INPUT]) -> Result<(), Rejection> {
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: complete INPUT records.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) } as usize;
    if sent == inputs.len() { Ok(()) } else { Err(Rejection::InputFailed) }
}

/// The event that moves the pointer to a pixel on the virtual desktop.
fn absolute_move(p: Point) -> Result<INPUT, Rejection> {
    // SAFETY: reads of system metrics.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let dx = absolute(p.x, x, w).ok_or(Rejection::OutOfBounds)?;
    let dy = absolute(p.y, y, h).ok_or(Rejection::OutOfBounds)?;
    Ok(mouse(dx, dy, 0, MOVE | ABSOLUTE | VIRTUAL_DESK))
}

/// Moves the pointer, with the app's marker.
pub fn move_to(p: Point) -> Result<(), Rejection> {
    send(&[absolute_move(p)?])
}

/// Key-down events exactly as the hook saw them (virtual key, scan code, extended), with the app's marker: the hook
/// lets them pass and the watcher does not treat them as user input. For the shortcut with the swallowed talk key: it
/// first, then the other.
pub fn replay_downs(keys: &[(u32, u32, bool)]) -> Result<(), Rejection> {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, scan, extended)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk as u16),
                    wScan: scan as u16,
                    dwFlags: KEYBD_EVENT_FLAGS(u32::from(extended)),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        })
        .collect();
    send(&inputs)
}

/// The keyboard layout of the front window.
fn layout() -> HKL {
    // SAFETY: side-effect-free reads.
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) }
}

/// The events of a shortcut. The punctuation is looked up in the front layout: «ctrl+/» on a Spanish keyboard is
/// Ctrl+Shift+7, which is what types «/».
pub fn chord(c: &KeyChord) -> Result<Vec<KeyRecord>, Rejection> {
    let layout = layout();
    // SAFETY: a pure query to the layout.
    let scan = |vk: u16| unsafe { MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC, Some(layout)) } as u16;
    match keys::windows_key(&c.key).ok_or(Rejection::Invalid)? {
        WinKey::Code { vk, extended } => Ok(chord_records(&c.modifiers, vk, extended, &scan)),
        WinKey::Char(ch) => {
            // SAFETY: a pure query to the layout.
            let found = unsafe { VkKeyScanExW(ch as u16, layout) };
            let (vk, extra) = if found == -1 {
                (us_punctuation(ch).ok_or(Rejection::Invalid)?, Vec::new())
            } else {
                ((found as u16) & 0xFF, layout_modifiers(((found as u16) >> 8) as u8))
            };
            let mut modifiers: Vec<Modifier> = c.modifiers.clone();
            modifiers.extend(extra);
            Ok(chord_records(&modifiers, vk, false, &scan))
        }
    }
}

/// After a click, the maximum time to wait for the app to process it before typing.
const CLICK_SETTLE_MS: f64 = 150.0;
/// A click older than this is already processed.
const CLICK_FRESH_MS: f64 = 500.0;

/// The front window and the one that has the keyboard in its thread.
fn keyboard_owner() -> (HWND, HWND) {
    // SAFETY: side-effect-free reads; a dedicated struct with its own size.
    unsafe {
        let front = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(front, None);
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() { (front, info.hwndFocus) } else { (front, HWND::default()) }
    }
}

/// The pause between letters in the window that has the keyboard now. It is looked at once per text, not once per letter.
fn type_gap_here() -> f64 {
    type_gap_ms_in(&winlist::class_name(keyboard_owner().1))
}

/// The keyboard is on the clicked window or on something inside it.
fn holds_keyboard(focus: HWND, clicked: HWND) -> bool {
    // SAFETY: reads over handles that may have died (fails safely).
    !focus.0.is_null() && (focus == clicked || unsafe { IsChild(clicked, focus) }.as_bool())
}

struct LastClick {
    at: f64,
    /// The window under the click.
    window: HWND,
}

// HWND is a pointer, but here it is only compared.
unsafe impl Send for LastClick {}

pub struct WinInput {
    hooks: Arc<Hooks>,
    log: Log,
    last_click: Mutex<Option<LastClick>>,
}

impl WinInput {
    pub fn new(hooks: Arc<Hooks>, log: Log) -> WinInput {
        WinInput { hooks, log, last_click: Mutex::new(None) }
    }

    /// Windows dispatches keys based on who holds the keyboard when they are processed, and an app receives the click
    /// slightly after sending it: without waiting, text typed right after a click is lost in the previous window.
    /// Wait, up to `CLICK_SETTLE_MS`, for the keyboard to be on the clicked window.
    fn settle_click(&self) {
        let Some(click) = self.last_click.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let since = now_ms() - click.at;
        if since > CLICK_FRESH_MS {
            return;
        }
        let start = now_ms();
        let mut held = holds_keyboard(keyboard_owner().1, click.window);
        while !held && now_ms() - start < CLICK_SETTLE_MS {
            sleep_ms(2.0);
            held = holds_keyboard(keyboard_owner().1, click.window);
        }
        let (front, focus) = keyboard_owner();
        self.log.write(
            "keys_after_click",
            json!({
                "since_click_ms": since.round(),
                "waited_ms": (now_ms() - start).round(),
                "in_clicked": held,
                "front_class": winlist::class_name(front),
                "focus_class": winlist::class_name(focus),
            }),
        );
    }

    /// The user has no modifier held down: with one, a click or key would mean something else. The usual case is the
    /// talk key about to be released, so wait a bit.
    fn modifiers_up(&self) -> Result<(), Rejection> {
        let start = now_ms();
        loop {
            if !modifiers_held() {
                return Ok(());
            }
            if now_ms() - start > MODIFIER_WAIT_MS {
                return Err(Rejection::InputFailed);
            }
            sleep_ms(10.0);
        }
    }

    fn press(&self, p: Point, down: u32, up: u32, count: u32) -> Result<(), Rejection> {
        self.modifiers_up()?;
        send(&[absolute_move(p)?])?;
        sleep_ms(HOVER_MS);
        let mut buttons = Vec::new();
        for _ in 0..count.clamp(1, 3) {
            buttons.push(mouse(0, 0, 0, down));
            buttons.push(mouse(0, 0, 0, up));
        }
        // SAFETY: side-effect-free read.
        let window = unsafe { WindowFromPoint(POINT { x: p.x.floor() as i32, y: p.y.floor() as i32 }) };
        send(&buttons)?;
        *self.last_click.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastClick { at: now_ms(), window });
        Ok(())
    }

    /// One character per call, with the pause of the window that gets them. If the user takes over midway, stop there.
    fn text(&self, text: &str) -> Result<(), Rejection> {
        self.modifiers_up()?;
        self.settle_click();
        let seen = self.hooks.takeovers();
        let gap = type_gap_here();
        let characters = keys::typed(text);
        for (i, records) in characters.iter().enumerate() {
            if i > 0 {
                sleep_ms(gap);
                if self.hooks.takeovers() != seen {
                    return Err(Rejection::PartialInput);
                }
            }
            let inputs: Vec<INPUT> = records.iter().map(key).collect();
            send(&inputs)?;
        }
        Ok(())
    }
}

impl InputSink for WinInput {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        match action {
            InputAction::Click(p, count) => self.press(*p, LEFT_DOWN, LEFT_UP, *count),
            InputAction::RightClick(p) => self.press(*p, RIGHT_DOWN, RIGHT_UP, 1),
            InputAction::Move(p) | InputAction::DragMove(p) => send(&[absolute_move(*p)?]),
            InputAction::DragDown(p) => {
                self.modifiers_up()?;
                send(&[absolute_move(*p)?])?;
                sleep_ms(HOVER_MS);
                send(&[mouse(0, 0, 0, LEFT_DOWN)])
            }
            InputAction::DragUp(p) => send(&[absolute_move(*p)?, mouse(0, 0, 0, LEFT_UP)]),
            InputAction::Scroll(p, lines) => {
                send(&[absolute_move(*p)?])?;
                sleep_ms(HOVER_MS);
                let wheel: Vec<INPUT> = wheel_events(*lines).into_iter().map(|d| mouse(0, 0, d, WHEEL)).collect();
                send(&wheel)
            }
            InputAction::Key(c) => {
                self.modifiers_up()?;
                self.settle_click();
                let records = chord(c)?;
                let inputs: Vec<INPUT> = records.iter().map(key).collect();
                send(&inputs)
            }
            InputAction::Text(t) => self.text(t),
        }
    }

    fn check_listening(&self) -> Result<(), Rejection> {
        self.hooks.check_alive()
    }

    fn keys_held(&self) -> bool {
        modifiers_held()
    }
}

/// The user has a modifier held down (the talk key is one).
fn modifiers_held() -> bool {
    // SAFETY: only reads key states. The operator leaves no key held down between actions.
    MODIFIER_VKS.iter().any(|vk| unsafe { GetAsyncKeyState(*vk as i32) } < 0)
}
