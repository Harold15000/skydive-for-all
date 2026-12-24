//! Mac input: Quartz events with the app's mark. Port of OVC's `EventSink` (MIT, commit f343f64):
//! - the same key codes (US layout) and the same flags a real keyboard sets: «plus» is Shift+equals, the numpad marks
//!   its keys, and the function row and Delete carry the fn flag;
//! - text goes in chunks of at most 8 characters, with its Unicode string (no newlines: those are Enter).
//!
//! Names match the core: «delete» is Delete (on Mac, «forward delete») and «backspace» is the usual backspace. As on
//! Windows, nothing is sent if the watcher is not listening or if a secure field (password) has keyboard focus.

use std::sync::{Arc, Mutex};

use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, CGScrollEventUnit,
};
use serde_json::json;

use super::desktop::use_window_at;
use super::hooks::{Hooks, MARK, modifiers_held};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::{KeyChord, Modifier};
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::Point;
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::keys::type_gap_ms;

/// What is expected with the pointer over before pressing, as on Windows.
const HOVER_MS: f64 = 8.0;
/// The maximum time to wait for the user to release a modifier.
const MODIFIER_WAIT_MS: f64 = 1_000.0;
/// The text, in chunks like OVC's.
const CHUNK_CHARS: usize = 8;
const CHUNK_UNITS: usize = 20;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// A secure field (password) has the keyboard: nothing sent would be seen by it.
    fn IsSecureEventInputEnabled() -> u8;
}

/// Mac key codes (US layout), OVC's with core names.
fn key_code(name: &str) -> Option<u16> {
    Some(match name {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "equal" | "plus" => 24,
        "9" => 25,
        "7" => 26,
        "minus" => 27,
        "8" => 28,
        "0" => 29,
        "bracketright" => 30,
        "o" => 31,
        "u" => 32,
        "bracketleft" => 33,
        "i" => 34,
        "p" => 35,
        "return" => 36,
        "l" => 37,
        "j" => 38,
        "quote" => 39,
        "k" => 40,
        "semicolon" => 41,
        "backslash" => 42,
        "comma" => 43,
        "slash" => 44,
        "n" => 45,
        "m" => 46,
        "period" => 47,
        "tab" => 48,
        "space" => 49,
        "grave" => 50,
        "backspace" => 51,
        "escape" => 53,
        "f17" => 64,
        "numpaddecimal" => 65,
        "numpadmultiply" => 67,
        "numpadplus" => 69,
        "numpaddivide" => 75,
        "numpadenter" => 76,
        "numpadminus" => 78,
        "numpad0" => 82,
        "numpad1" => 83,
        "numpad2" => 84,
        "numpad3" => 85,
        "numpad4" => 86,
        "numpad5" => 87,
        "numpad6" => 88,
        "numpad7" => 89,
        "numpad8" => 91,
        "numpad9" => 92,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f3" => 99,
        "f8" => 100,
        "f9" => 101,
        "f11" => 103,
        "f10" => 109,
        "f12" => 111,
        "home" => 115,
        "pageup" => 116,
        "delete" => 117,
        "f4" => 118,
        "end" => 119,
        "f2" => 120,
        "pagedown" => 121,
        "f1" => 122,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => return None,
    })
}

fn is_function_key(name: &str) -> bool {
    name.len() > 1 && name.starts_with('f') && name[1..].chars().all(|c| c.is_ascii_digit())
}

/// Combination flags, as set by a real keyboard (OVC).
fn chord_flags(c: &KeyChord) -> CGEventFlags {
    let mut flags = CGEventFlags(0);
    for (m, f) in [
        (Modifier::Win, CGEventFlags::MaskCommand),
        (Modifier::Shift, CGEventFlags::MaskShift),
        (Modifier::Alt, CGEventFlags::MaskAlternate),
        (Modifier::Ctrl, CGEventFlags::MaskControl),
    ] {
        if c.has(m) {
            flags.0 |= f.0;
        }
    }
    if c.key == "plus" {
        flags.0 |= CGEventFlags::MaskShift.0;
    }
    if c.key.starts_with("numpad") {
        flags.0 |= CGEventFlags::MaskNumericPad.0;
    }
    if c.key == "delete" || is_function_key(&c.key) {
        flags.0 |= CGEventFlags::MaskSecondaryFn.0;
    }
    flags
}

fn mark(event: &CGEvent) {
    CGEvent::set_integer_value_field(Some(event), CGEventField::EventSourceUserData, MARK);
}

fn post(events: &[objc2_core_foundation::CFRetained<CGEvent>]) {
    for e in events {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(e));
    }
}

fn point(p: Point) -> Result<CGPoint, Rejection> {
    if p.x.is_finite() && p.y.is_finite() { Ok(CGPoint { x: p.x, y: p.y }) } else { Err(Rejection::Invalid) }
}

fn mouse(
    kind: CGEventType,
    button: CGMouseButton,
    p: Point,
    clicks: i64,
) -> Result<objc2_core_foundation::CFRetained<CGEvent>, Rejection> {
    let event = CGEvent::new_mouse_event(None, kind, point(p)?, button).ok_or(Rejection::InputFailed)?;
    CGEvent::set_integer_value_field(Some(&event), CGEventField::MouseEventClickState, clicks);
    CGEvent::set_flags(Some(&event), CGEventFlags(0));
    mark(&event);
    Ok(event)
}

/// Press and release a key, with its flags and, for text, its string.
fn key_pair(
    code: u16,
    flags: CGEventFlags,
    text: Option<&[u16]>,
) -> Result<Vec<objc2_core_foundation::CFRetained<CGEvent>>, Rejection> {
    let mut out = Vec::new();
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(None, code, down).ok_or(Rejection::InputFailed)?;
        CGEvent::set_flags(Some(&event), flags);
        if let Some(units) = text {
            // SAFETY: the pointer and length are from `units`, which lives for the duration of the call.
            unsafe { CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr()) };
        }
        mark(&event);
        out.push(event);
    }
    Ok(out)
}

/// A movement with the mark: also serves to check if the watcher is still alive.
pub fn move_to(p: Point) -> Result<(), Rejection> {
    post(&[mouse(CGEventType::MouseMoved, CGMouseButton::Left, p, 0)?]);
    Ok(())
}

/// Text in chunks: normal characters together (at most 8), and each newline or tab, its key.
enum Piece {
    Text(Vec<u16>),
    Key(u16),
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut chunk: Vec<u16> = Vec::new();
    let mut chars = 0;
    let flush = |chunk: &mut Vec<u16>, chars: &mut usize, out: &mut Vec<Piece>| {
        if !chunk.is_empty() {
            out.push(Piece::Text(std::mem::take(chunk)));
            *chars = 0;
        }
    };
    let mut buf = [0u16; 2];
    for ch in text.replace("\r\n", "\n").chars() {
        match ch {
            '\n' | '\r' => {
                flush(&mut chunk, &mut chars, &mut out);
                out.push(Piece::Key(36));
            }
            '\t' => {
                flush(&mut chunk, &mut chars, &mut out);
                out.push(Piece::Key(48));
            }
            c if c.is_control() => {}
            c => {
                let units = c.encode_utf16(&mut buf);
                if chars >= CHUNK_CHARS || chunk.len() + units.len() > CHUNK_UNITS {
                    flush(&mut chunk, &mut chars, &mut out);
                }
                chunk.extend_from_slice(units);
                chars += 1;
            }
        }
    }
    flush(&mut chunk, &mut chars, &mut out);
    out
}

pub struct MacInput {
    hooks: Arc<Hooks>,
    log: Log,
    /// The last input that takes a moment to have its effect: the following keys wait for it.
    last: Mutex<Option<Late>>,
    /// When the last click or key of any kind went out: another window does not come to the front before its app has it.
    out_at: Mutex<f64>,
}

/// A click, until the keyboard reaches what was clicked, or a shortcut with Cmd. Those go through the menu of the app,
/// which does them on its own time: Chrome selects everything some 25 ms after Cmd+A, and a text sent at once goes in
/// before the selection, not instead of it.
#[derive(Clone, Copy)]
struct Late {
    at: f64,
    shortcut: bool,
}

/// What is expected after a recent click before sending keys (as on Windows, without being able to check focus here).
const CLICK_SETTLE_MS: f64 = 60.0;
/// The same after a shortcut with Cmd.
const SHORTCUT_SETTLE_MS: f64 = 90.0;
/// What an app can take to pick up what was sent to it. If another of its windows is in use by then, a click only brings its own
/// back, and what is under it never hears of it; a key goes to the wrong one.
const PICKED_UP_MS: f64 = 60.0;

impl Late {
    /// What is left to wait at `now`.
    fn left(self, now: f64) -> f64 {
        let settle = if self.shortcut { SHORTCUT_SETTLE_MS } else { CLICK_SETTLE_MS };
        (self.at + settle - now).max(0.0)
    }
}

impl MacInput {
    pub fn new(hooks: Arc<Hooks>, log: Log) -> MacInput {
        MacInput { hooks, log, last: Mutex::new(None), out_at: Mutex::new(f64::NEG_INFINITY) }
    }

    /// The user is holding a modifier: a click would be Cmd+click, for example. Wait for them to release it.
    fn modifiers_up(&self) -> Result<(), Rejection> {
        let start = now_ms();
        while modifiers_held() {
            if now_ms() - start > MODIFIER_WAIT_MS {
                return Err(Rejection::InputFailed);
            }
            sleep_ms(10.0);
        }
        Ok(())
    }

    fn sent(&self, shortcut: bool) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Late { at: now_ms(), shortcut });
    }

    /// A click or a key has just gone out.
    fn is_out(&self) {
        *self.out_at.lock().unwrap_or_else(|e| e.into_inner()) = now_ms();
    }

    /// Before another window comes to the front: what went out has been picked up by the one that was there.
    fn hand_over(&self) {
        let left = *self.out_at.lock().unwrap_or_else(|e| e.into_inner()) + PICKED_UP_MS - now_ms();
        if left > 0.0 {
            sleep_ms(left);
        }
    }

    /// Before any key: the previous click or shortcut has had its effect.
    fn settle(&self) {
        let Some(last) = self.last.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let now = now_ms();
        let left = last.left(now);
        if left > 0.0 {
            sleep_ms(left);
        }
        let event = if last.shortcut { "keys_after_shortcut" } else { "keys_after_click" };
        self.log.write(event, json!({"since_ms": (now - last.at).round()}));
    }

    fn click(&self, p: Point, down: CGEventType, up: CGEventType, button: CGMouseButton, count: u32) -> Result<(), Rejection> {
        self.modifiers_up()?;
        move_to(p)?;
        sleep_ms(HOVER_MS);
        let mut events = Vec::new();
        for n in 1..=i64::from(count.clamp(1, 3)) {
            events.push(mouse(down, button, p, n)?);
            events.push(mouse(up, button, p, n)?);
        }
        post(&events);
        self.sent(false);
        self.is_out();
        Ok(())
    }

    fn text(&self, text: &str) -> Result<(), Rejection> {
        self.modifiers_up()?;
        self.settle();
        let seen = self.hooks.takeovers();
        let gap = type_gap_ms();
        for (i, piece) in pieces(text).iter().enumerate() {
            if i > 0 {
                sleep_ms(gap);
                if self.hooks.takeovers() != seen {
                    return Err(Rejection::PartialInput);
                }
            }
            let events = match piece {
                Piece::Text(units) => key_pair(0, CGEventFlags(0), Some(units))?,
                Piece::Key(code) => key_pair(*code, CGEventFlags(0), None)?,
            };
            post(&events);
            self.is_out();
        }
        Ok(())
    }
}

impl InputSink for MacInput {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        // SAFETY: query only.
        if unsafe { IsSecureEventInputEnabled() } != 0 && !matches!(action, InputAction::DragUp(_)) {
            return Err(Rejection::SecureField);
        }
        match action {
            InputAction::Click(p, count) => {
                // Whoever stops the app waits for this to end: the click must not go out after they did.
                let seen = self.hooks.takeovers();
                use_window_at(*p, &|| self.hand_over())?;
                if self.hooks.takeovers() != seen {
                    return Err(Rejection::Superseded);
                }
                self.click(*p, CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGMouseButton::Left, *count)
            }
            InputAction::RightClick(p) => {
                self.click(*p, CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGMouseButton::Right, 1)
            }
            InputAction::Move(p) => move_to(*p),
            // The window stays where it is: in front, it could cover the place where this is going to be dropped.
            InputAction::DragDown(p) => {
                self.modifiers_up()?;
                move_to(*p)?;
                sleep_ms(HOVER_MS);
                post(&[mouse(CGEventType::LeftMouseDown, CGMouseButton::Left, *p, 1)?]);
                Ok(())
            }
            InputAction::DragMove(p) => {
                post(&[mouse(CGEventType::LeftMouseDragged, CGMouseButton::Left, *p, 1)?]);
                Ok(())
            }
            InputAction::DragUp(p) => {
                post(&[mouse(CGEventType::LeftMouseUp, CGMouseButton::Left, *p, 1)?]);
                Ok(())
            }
            InputAction::Scroll(p, lines) => {
                if *lines == 0 || lines.abs() > 30 {
                    return Err(Rejection::Invalid);
                }
                move_to(*p)?;
                sleep_ms(HOVER_MS);
                let event = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 1, -lines, 0, 0)
                    .ok_or(Rejection::InputFailed)?;
                CGEvent::set_location(Some(&event), point(*p)?);
                CGEvent::set_flags(Some(&event), CGEventFlags(0));
                mark(&event);
                post(&[event]);
                Ok(())
            }
            InputAction::Key(c) => {
                let code = key_code(&c.key).ok_or(Rejection::BlockedKey)?;
                self.modifiers_up()?;
                self.settle();
                let flags = chord_flags(c);
                post(&key_pair(code, flags, None)?);
                self.is_out();
                if flags.contains(CGEventFlags::MaskCommand) {
                    self.sent(true);
                }
                Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_in_short_pieces_and_lines_are_return() {
        let p = pieces("hola mundo, ¿qué tal?\nadiós\t1");
        let shown: Vec<String> = p
            .iter()
            .map(|p| match p {
                Piece::Text(u) => String::from_utf16_lossy(u),
                Piece::Key(k) => format!("<{k}>"),
            })
            .collect();
        assert_eq!(shown, ["hola mun", "do, ¿qué", " tal?", "<36>", "adiós", "<48>", "1"]);
    }

    #[test]
    fn keys_wait_for_the_last_click_or_shortcut() {
        let late = |shortcut| Late { at: 1_000.0, shortcut };
        assert_eq!(late(false).left(1_010.0), CLICK_SETTLE_MS - 10.0);
        assert_eq!(late(true).left(1_010.0), SHORTCUT_SETTLE_MS - 10.0);
        assert_eq!(late(true).left(2_000.0), 0.0);
    }

    #[test]
    fn keys_carry_the_flags_of_a_real_keyboard() {
        let chord = |t: &str| crate::core::commands::parse_chord(t).unwrap();
        assert_eq!(key_code("backspace"), Some(51));
        assert_eq!(key_code("delete"), Some(117));
        assert!(chord_flags(&chord("delete")).contains(CGEventFlags::MaskSecondaryFn));
        assert!(chord_flags(&chord("plus")).contains(CGEventFlags::MaskShift));
        assert!(chord_flags(&chord("numpad1")).contains(CGEventFlags::MaskNumericPad));
        let cmd_a = chord_flags(&chord("cmd+a"));
        assert!(cmd_a.contains(CGEventFlags::MaskCommand) && !cmd_a.contains(CGEventFlags::MaskControl));
    }
}
