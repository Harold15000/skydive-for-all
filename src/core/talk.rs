//! The talk key and takeover, as seen by the input watcher. Port of `TalkKeyDetector` and `TakeoverDetector` from OVC
//! (MIT, commit f343f64), with no system-specific code: each system's watcher translates its events to `KeyInput` and
//! `UserInput`.

use super::geometry::Point;
use super::rejection::Rejection;

/// Held long enough to have said something. Less is a tap.
pub const HOLD_AFTER: f64 = 200.0;
/// Two taps this close together are a double tap (hands-free).
pub const DOUBLE_WITHIN: f64 = 300.0;
/// A mouse movement smaller than this is a touch, not the user taking control.
pub const MOVE_TAKEOVER: f64 = 24.0;
/// A movement that starts after this pause measures from where it starts.
const MOVE_RESET: f64 = 500.0;

/// The talk key (`talk_key`): right Ctrl by default, or a non-modifier key, for those who want to keep right Ctrl. On a Mac,
/// one of the modifiers of the right side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TalkKey {
    RightCmd,
    RightOption,
    RightCtrl,
    Pause,
    /// From F13 to F24.
    F(u8),
}

impl TalkKey {
    pub const DEFAULT: TalkKey = if cfg!(target_os = "macos") { TalkKey::RightCmd } else { TalkKey::RightCtrl };

    pub fn parse(value: &str) -> Option<TalkKey> {
        Self::parse_on(value, cfg!(target_os = "macos"))
    }

    fn parse_on(value: &str, mac: bool) -> Option<TalkKey> {
        let v = value.trim().to_lowercase().replace([' ', '-'], "_");
        if mac {
            return match v.as_str() {
                "right_cmd" | "right_command" => Some(TalkKey::RightCmd),
                "right_option" | "right_alt" => Some(TalkKey::RightOption),
                "right_ctrl" | "right_control" => Some(TalkKey::RightCtrl),
                _ => None,
            };
        }
        match v.as_str() {
            "right_ctrl" | "right_control" | "ctrl_r" | "control_r" | "rctrl" => Some(TalkKey::RightCtrl),
            "pause" => Some(TalkKey::Pause),
            _ => v.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).filter(|n| (13..=24).contains(n)).map(TalkKey::F),
        }
    }

    /// Its name in the capsule («Hold … to talk»), before it is translated.
    pub fn label(self) -> &'static str {
        const F: [&str; 12] = ["F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24"];
        match self {
            TalkKey::RightCmd => "Right Cmd",
            TalkKey::RightOption => "Right Option",
            TalkKey::RightCtrl => "Right Ctrl",
            TalkKey::Pause => "Pause",
            TalkKey::F(n) => F[usize::from(n.clamp(13, 24) - 13)],
        }
    }

    /// The ones that can be chosen on this system, the usual one first.
    pub fn choices() -> Vec<TalkKey> {
        if cfg!(target_os = "macos") {
            return vec![TalkKey::RightCmd, TalkKey::RightOption, TalkKey::RightCtrl];
        }
        [TalkKey::RightCtrl, TalkKey::Pause].into_iter().chain((13..=24).map(TalkKey::F)).collect()
    }

    /// Its name in the settings file.
    pub fn word(self) -> String {
        self.label().to_lowercase().replace(' ', "_")
    }

    /// Its key code on a Mac, where the others are not offered.
    pub fn mac_code(self) -> u32 {
        match self {
            TalkKey::RightOption => 61,
            TalkKey::RightCtrl => 62,
            _ => 54,
        }
    }

    /// Its virtual key on Windows.
    pub fn vk(self) -> u32 {
        match self {
            TalkKey::RightCmd | TalkKey::RightOption | TalkKey::RightCtrl => 0xA3,
            TalkKey::Pause => 0x13,
            TalkKey::F(n) => 0x7C + u32::from(n.clamp(13, 24) - 13),
        }
    }

    /// Its evdev code on Linux.
    pub fn evdev(self) -> u32 {
        match self {
            TalkKey::RightCmd | TalkKey::RightOption | TalkKey::RightCtrl => 97,
            TalkKey::Pause => 119,
            TalkKey::F(n) => 183 + u32::from(n.clamp(13, 24) - 13),
        }
    }

    /// Its XKB code, which is the one of evdev and 8 more, as the shortcuts of Hyprland write it.
    pub fn xkb_code(self) -> String {
        format!("code:{}", self.evdev() + 8)
    }

    /// What XKB can call it. From F13 on, most keyboards say another name, or none: a shortcut by name would never be heard.
    pub fn keysyms(self) -> &'static [&'static str] {
        const F: [&[&str]; 12] = [
            &["F13", "XF86Tools"],
            &["F14", "XF86Launch5"],
            &["F15", "XF86Launch6"],
            &["F16", "XF86Launch7"],
            &["F17", "XF86Launch8"],
            &["F18", "XF86Launch9"],
            &["F19"],
            &["F20", "XF86AudioMicMute"],
            &["F21", "XF86TouchpadToggle"],
            &["F22", "XF86TouchpadOn"],
            &["F23", "XF86TouchpadOff"],
            &["F24"],
        ];
        match self {
            TalkKey::RightCmd | TalkKey::RightOption | TalkKey::RightCtrl => &["Control_R"],
            TalkKey::Pause => &["Pause"],
            TalkKey::F(n) => F[usize::from(n.clamp(13, 24) - 13)],
        }
    }

    /// When pressed, it changes what a click does (Ctrl+click): while the system sees it, the input sender waits.
    pub fn is_modifier(self) -> bool {
        matches!(self, TalkKey::RightCmd | TalkKey::RightOption | TalkKey::RightCtrl)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TalkGesture {
    Pressed,
    /// Held long enough to have said something.
    Released,
    /// Released too soon. The next tap in sequence is `DoubleTapped`.
    Tapped,
    DoubleTapped,
    /// The key acted as a normal modifier, or its release never arrived.
    Cancelled,
}

/// What the detector needs to know about the keyboard and mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyInput {
    /// Pressed the talk key. `others`: another modifier was already down (it is a shortcut).
    TalkDown { others: bool },
    TalkUp,
    /// Pressed any other key, including modifiers.
    OtherKey,
    /// Pressed a mouse button.
    Button,
}

/// Distinguishes holding and tapping the key from using it in a shortcut. Runs on the watcher thread, which sees
/// events in order and in real time. `now` in ms.
#[derive(Debug, Default)]
pub struct TalkKeyDetector {
    pressed_at: Option<f64>,
    last_tap: Option<f64>,
    /// Consecutive checks that found the key up without its release arriving.
    misses: u32,
}

impl TalkKeyDetector {
    pub fn take(&mut self, input: KeyInput, now: f64) -> Option<TalkGesture> {
        match input {
            KeyInput::TalkDown { others } => self.press(others, now),
            KeyInput::TalkUp => self.release(now),
            KeyInput::OtherKey | KeyInput::Button => self.interrupt(),
        }
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed_at.is_some()
    }

    /// A release can be lost (when locking the screen) and the microphone must not stay open. Checking twice allows a
    /// release already in transit to arrive.
    pub fn check(&mut self, is_down: bool) -> Option<TalkGesture> {
        if self.pressed_at.is_none() || is_down {
            self.misses = 0;
            return None;
        }
        self.misses += 1;
        if self.misses > 1 { self.interrupt() } else { None }
    }

    fn press(&mut self, others: bool, now: f64) -> Option<TalkGesture> {
        // The repeat of a held key.
        if self.pressed_at.is_some() {
            return None;
        }
        // With another modifier down, it is the start of a shortcut.
        if others {
            return self.interrupt();
        }
        (self.pressed_at, self.misses) = (Some(now), 0);
        Some(TalkGesture::Pressed)
    }

    fn release(&mut self, now: f64) -> Option<TalkGesture> {
        let start = self.pressed_at.take()?;
        let previous = self.last_tap.take();
        if now - start >= HOLD_AFTER {
            return Some(TalkGesture::Released);
        }
        if previous.is_some_and(|p| start - p <= DOUBLE_WITHIN) {
            return Some(TalkGesture::DoubleTapped);
        }
        self.last_tap = Some(now);
        Some(TalkGesture::Tapped)
    }

    pub fn interrupt(&mut self) -> Option<TalkGesture> {
        self.last_tap = None;
        self.pressed_at.take().map(|_| TalkGesture::Cancelled)
    }
}

/// User input (never the input of the app, which is marked).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UserInput {
    /// `repeat`: the key was already down. `talk`: it is the talk key.
    Key { escape: bool, talk: bool, repeat: bool },
    Button,
    Wheel,
    Move(Point),
    /// The app moved the pointer: the next user movement measures from there.
    OwnMove,
}

/// Decides if a user input stops the task. With `only_escape`, as on Mac: only Esc.
#[derive(Debug, Default)]
pub struct TakeoverWatch {
    pub only_escape: bool,
    anchor: Option<Point>,
    moved_at: f64,
}

impl TakeoverWatch {
    pub fn new(only_escape: bool) -> TakeoverWatch {
        TakeoverWatch { only_escape, anchor: None, moved_at: 0.0 }
    }

    /// Why the task stops, or None if it continues. Only states the input type: neither the key nor the location.
    pub fn take(&mut self, input: UserInput, now: f64) -> Option<Rejection> {
        self.what(input, now).filter(|what| !self.only_escape || *what == Rejection::TakeoverEscape)
    }

    /// What the user does, also if only Esc stops the task.
    pub fn what(&mut self, input: UserInput, now: f64) -> Option<Rejection> {
        match input {
            UserInput::Key { repeat: true, .. } => None,
            UserInput::Key { escape: true, .. } => Some(Rejection::TakeoverEscape),
            // The talk key never takes control.
            UserInput::Key { talk: true, .. } => None,
            UserInput::Key { .. } => Some(Rejection::TakeoverKey),
            UserInput::Button => Some(Rejection::TakeoverClick),
            UserInput::Wheel => Some(Rejection::TakeoverScroll),
            UserInput::OwnMove => {
                self.anchor = None;
                None
            }
            UserInput::Move(p) => {
                let quiet = now - self.moved_at >= MOVE_RESET;
                self.moved_at = now;
                let anchor = match self.anchor {
                    Some(a) if !quiet => a,
                    _ => {
                        self.anchor = Some(p);
                        return None;
                    }
                };
                if (p.x - anchor.x).hypot(p.y - anchor.y) > MOVE_TAKEOVER {
                    self.anchor = Some(p);
                    return Some(Rejection::TakeoverMove);
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_talk_key_is_right_ctrl_or_one_that_is_not_a_modifier() {
        let parse = |v: &str| TalkKey::parse_on(v, false);
        assert_eq!(parse("right_ctrl"), Some(TalkKey::RightCtrl));
        assert_eq!(parse("Right Ctrl"), Some(TalkKey::RightCtrl));
        assert_eq!(parse("pause"), Some(TalkKey::Pause));
        assert_eq!(parse("F13"), Some(TalkKey::F(13)));
        assert_eq!(parse("f24"), Some(TalkKey::F(24)));
        // F1 to F12 belong to apps, and left Ctrl to the user.
        assert_eq!(parse("f5"), None);
        assert_eq!(parse("left_ctrl"), None);
        assert_eq!(parse("f25"), None);
        let codes = |k: TalkKey| (k.vk(), k.evdev(), k.xkb_code(), k.keysyms()[0], k.label());
        let f13 = TalkKey::F(13);
        assert_eq!(codes(f13), (0x7C, 183, "code:191".into(), "F13", "F13"));
        assert_eq!(codes(TalkKey::F(24)), (0x87, 194, "code:202".into(), "F24", "F24"));
        let ctrl = TalkKey::RightCtrl;
        assert_eq!(codes(ctrl), (0xA3, 97, "code:105".into(), "Control_R", "Right Ctrl"));
        assert_eq!(codes(TalkKey::Pause), (0x13, 119, "code:127".into(), "Pause", "Pause"));
        assert!(ctrl.is_modifier() && !TalkKey::Pause.is_modifier() && !f13.is_modifier());
        // On a Mac, the modifiers of the right side.
        let on_mac = |v: &str| TalkKey::parse_on(v, true).map(|k| (k.label(), k.mac_code()));
        assert_eq!(on_mac("right_cmd"), Some(("Right Cmd", 54)));
        assert_eq!(on_mac("Right Option"), Some(("Right Option", 61)));
        assert_eq!(on_mac("right_ctrl"), Some(("Right Ctrl", 62)));
        assert_eq!((on_mac("f13"), on_mac("left_option"), parse("right_option")), (None, None, None));
    }

    #[test]
    fn the_keys_that_are_offered_are_the_ones_that_are_understood() {
        assert_eq!(TalkKey::choices()[0], TalkKey::DEFAULT);
        for key in TalkKey::choices() {
            assert_eq!(TalkKey::parse(&key.word()), Some(key), "{}", key.word());
        }
        for key in [TalkKey::RightCmd, TalkKey::RightOption, TalkKey::RightCtrl] {
            assert_eq!(TalkKey::parse_on(&key.word(), true), Some(key), "{}", key.word());
        }
    }

    #[test]
    fn hold_tap_and_double_tap() {
        let mut d = TalkKeyDetector::default();
        assert_eq!(d.take(KeyInput::TalkDown { others: false }, 0.0), Some(TalkGesture::Pressed));
        assert_eq!(d.take(KeyInput::TalkDown { others: false }, 50.0), None);
        assert_eq!(d.take(KeyInput::TalkUp, 450.0), Some(TalkGesture::Released));
        assert_eq!(d.take(KeyInput::TalkDown { others: false }, 1000.0), Some(TalkGesture::Pressed));
        assert_eq!(d.take(KeyInput::TalkUp, 1080.0), Some(TalkGesture::Tapped));
        assert_eq!(d.take(KeyInput::TalkDown { others: false }, 1250.0), Some(TalkGesture::Pressed));
        assert_eq!(d.take(KeyInput::TalkUp, 1300.0), Some(TalkGesture::DoubleTapped));
        // A third tap starts over.
        d.take(KeyInput::TalkDown { others: false }, 1400.0);
        assert_eq!(d.take(KeyInput::TalkUp, 1450.0), Some(TalkGesture::Tapped));
    }

    #[test]
    fn shortcuts_cancel() {
        let mut d = TalkKeyDetector::default();
        assert_eq!(d.take(KeyInput::TalkDown { others: true }, 0.0), None);
        assert_eq!(d.take(KeyInput::TalkUp, 100.0), None);
        d.take(KeyInput::TalkDown { others: false }, 200.0);
        assert_eq!(d.take(KeyInput::OtherKey, 260.0), Some(TalkGesture::Cancelled));
        assert_eq!(d.take(KeyInput::TalkUp, 300.0), None);
        // A tap followed by a shortcut does not count toward the double tap.
        d.take(KeyInput::TalkDown { others: false }, 1000.0);
        d.take(KeyInput::TalkUp, 1050.0);
        d.take(KeyInput::Button, 1100.0);
        d.take(KeyInput::TalkDown { others: false }, 1150.0);
        assert_eq!(d.take(KeyInput::TalkUp, 1200.0), Some(TalkGesture::Tapped));
    }

    #[test]
    fn a_lost_release_cancels_after_two_looks() {
        let mut d = TalkKeyDetector::default();
        d.take(KeyInput::TalkDown { others: false }, 0.0);
        assert_eq!(d.check(true), None);
        assert_eq!(d.check(false), None);
        assert_eq!(d.check(false), Some(TalkGesture::Cancelled));
        assert!(!d.is_pressed());
    }

    #[test]
    fn takeover_by_kind() {
        let mut w = TakeoverWatch::new(false);
        assert_eq!(w.take(UserInput::Key { escape: true, talk: false, repeat: false }, 0.0), Some(Rejection::TakeoverEscape));
        assert_eq!(w.take(UserInput::Key { escape: false, talk: true, repeat: false }, 0.0), None);
        assert_eq!(w.take(UserInput::Key { escape: false, talk: false, repeat: true }, 0.0), None);
        assert_eq!(w.take(UserInput::Key { escape: false, talk: false, repeat: false }, 0.0), Some(Rejection::TakeoverKey));
        assert_eq!(w.take(UserInput::Button, 0.0), Some(Rejection::TakeoverClick));
        assert_eq!(w.take(UserInput::Wheel, 0.0), Some(Rejection::TakeoverScroll));
        let mut mac = TakeoverWatch::new(true);
        assert_eq!(mac.take(UserInput::Button, 0.0), None);
        assert_eq!(mac.take(UserInput::Key { escape: true, talk: false, repeat: false }, 0.0), Some(Rejection::TakeoverEscape));
    }

    #[test]
    fn small_moves_are_not_a_takeover() {
        let mut w = TakeoverWatch::new(false);
        assert_eq!(w.take(UserInput::Move(Point::new(100.0, 100.0)), 0.0), None);
        assert_eq!(w.take(UserInput::Move(Point::new(110.0, 105.0)), 20.0), None);
        // After a pause, the next touch measures from where it starts.
        assert_eq!(w.take(UserInput::Move(Point::new(125.0, 110.0)), 900.0), None);
        assert_eq!(w.take(UserInput::Move(Point::new(140.0, 112.0)), 920.0), None);
        assert_eq!(w.take(UserInput::Move(Point::new(151.0, 112.0)), 940.0), Some(Rejection::TakeoverMove));
        // The app moved the pointer: measures from the new position.
        w.take(UserInput::OwnMove, 950.0);
        assert_eq!(w.take(UserInput::Move(Point::new(500.0, 500.0)), 960.0), None);
        assert_eq!(w.take(UserInput::Move(Point::new(510.0, 500.0)), 970.0), None);
    }
}
