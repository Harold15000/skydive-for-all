//! The user input watcher, without a system: it extracts talk key gestures and takeovers from every keyboard or mouse
//! event. Each system passes its events with its key code (on Windows, the virtual key; on Linux, the evdev code).
//! What carries the mark of the app is not from the user.

use std::collections::HashSet;

use crate::core::geometry::Point;
use crate::core::rejection::Rejection;
use crate::core::talk::{KeyInput, TakeoverWatch, TalkGesture, TalkKeyDetector, UserInput};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Raw {
    Key { code: u32, down: bool, own: bool },
    /// Only when a button is pressed.
    Button { own: bool },
    Wheel { own: bool },
    Move { at: Point, own: bool },
    /// The user did something with the keyboard, as far as it can be told (`linux::idle`). It only counts for a guide.
    #[cfg(target_os = "linux")]
    Worked,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reaction {
    Talk(TalkGesture),
    Stop(Rejection),
    /// The user did something that would stop a task if it were not for `only_esc_stops`: a guide may be waiting for it.
    Input(Rejection),
}

/// The talk key according to the hook that swallows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TalkHold {
    /// Up.
    #[default]
    Up,
    /// Down and swallowed: the system creates it up, and the app's click is a normal click.
    Swallowed,
    /// Down, and the system knows: another key arrived with it (a shortcut, and it got its down), it was already down
    /// when the hook was set, or it is not swallowed (`swallow_talk_key = no`). Its up passes.
    Shared,
    /// Down, but from another program: a lower hook swallowed its down. LAN Mouse does this while the mouse and
    /// keyboard control another machine, and that machine is the one listening. This one does not see the full press.
    Away,
}

impl TalkHold {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> TalkHold {
        match code {
            1 => TalkHold::Swallowed,
            2 => TalkHold::Shared,
            3 => TalkHold::Away,
            _ => TalkHold::Up,
        }
    }
}

/// What the keyboard hook does with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookAction {
    Pass,
    Swallow,
    /// It swallows it, and the system receives the talk key down and then this same event, both with the mark of the
    /// app: right Ctrl + C still copies.
    Replay,
    /// It is from another program: the watcher does not see it, and what the lower hooks decided stands.
    Elsewhere,
}

/// A keyboard event, for `hook_key`.
#[derive(Clone, Copy, Debug)]
pub struct HookKey {
    pub code: u32,
    pub down: bool,
    /// The app sent it.
    pub own: bool,
}

/// The talk key in the hook: its virtual key, whether it is swallowed, and whether it is a modifier (`replay`: with
/// it down, another key is a shortcut).
#[derive(Clone, Copy, Debug)]
pub struct TalkSetup {
    pub vk: u32,
    pub swallow: bool,
    pub replay: bool,
}

/// The keyboard hook decision. Only the user's or a test's talk key counts, never the app's.
/// - Its down passes through the lower hooks first. If one swallows it (`taken`), it is from another program (LAN
///   Mouse controlling another machine): the full press is theirs and it is not heard here.
/// - If not, it swallows it (`swallow`), and its up too, unless the system already had it down (`already_down`,
///   pressed when the hook was set): then it passes, as if not swallowed.
/// - If another key arrives while it is swallowed and is a modifier, it is a shortcut: the system receives its down
///   first.
pub fn hook_key(
    hold: TalkHold,
    key: HookKey,
    talk: Option<TalkSetup>,
    already_down: bool,
    taken: bool,
) -> (TalkHold, HookAction) {
    let Some(talk) = talk.filter(|_| !key.own) else { return (hold, HookAction::Pass) };
    match (key.code == talk.vk, key.down, hold) {
        (true, true, TalkHold::Up) if taken => (TalkHold::Away, HookAction::Elsewhere),
        (true, true, TalkHold::Up) if already_down || !talk.swallow => (TalkHold::Shared, HookAction::Pass),
        // The down, and the repeat of a swallowed one.
        (true, true, TalkHold::Up | TalkHold::Swallowed) => (TalkHold::Swallowed, HookAction::Swallow),
        (true, true, TalkHold::Shared) => (TalkHold::Shared, HookAction::Pass),
        (true, true, TalkHold::Away) => (TalkHold::Away, HookAction::Elsewhere),
        (true, false, TalkHold::Swallowed) => (TalkHold::Up, HookAction::Swallow),
        (true, false, TalkHold::Away) => (TalkHold::Up, HookAction::Elsewhere),
        (true, false, _) => (TalkHold::Up, HookAction::Pass),
        (false, true, TalkHold::Swallowed) if talk.replay => (TalkHold::Shared, HookAction::Replay),
        _ => (hold, HookAction::Pass),
    }
}

/// How long an input takes to get from the system to the hooks, at the very most.
const ON_ITS_WAY_MS: f64 = 300.0;

/// A finger on the screen and what is done in a window of an administrator do not pass through the hooks, and the system counts them
/// like the rest. So there has been something that they did not see if the last input of all, `input_ago`, is later than the last one
/// that they saw, `seen_ago`.
pub fn is_unseen(input_ago: f64, seen_ago: f64) -> bool {
    input_ago + ON_ITS_WAY_MS < seen_ago
}

pub struct Watch {
    /// None: there is no talk key, and the one it was is like any other.
    talk: Option<u32>,
    escape: u32,
    detector: TalkKeyDetector,
    takeover: TakeoverWatch,
    /// User key presses now, to check repeats and shortcuts with the talk key.
    down: HashSet<u32>,
}

impl Watch {
    pub fn new(talk: Option<u32>, escape: u32, only_escape: bool) -> Watch {
        Watch { talk, escape, detector: TalkKeyDetector::default(), takeover: TakeoverWatch::new(only_escape), down: HashSet::new() }
    }

    /// From now on the talk key is another one, or none. If the old one was down, its press is over.
    pub fn set_talk(&mut self, talk: Option<u32>) -> Option<Reaction> {
        if self.talk == talk {
            return None;
        }
        self.talk = talk;
        self.detector.interrupt().map(Reaction::Talk)
    }

    pub fn take(&mut self, raw: Raw, now: f64) -> Vec<Reaction> {
        let mut out = Vec::new();
        match raw {
            Raw::Key { own: true, .. } | Raw::Button { own: true } | Raw::Wheel { own: true } => {}
            Raw::Key { code, down: true, .. } => {
                let repeat = !self.down.insert(code);
                let talk = self.talk == Some(code);
                if !repeat {
                    let input = if talk { KeyInput::TalkDown { others: self.down.len() > 1 } } else { KeyInput::OtherKey };
                    out.extend(self.detector.take(input, now).map(Reaction::Talk));
                }
                let key = UserInput::Key { escape: code == self.escape, talk, repeat };
                out.extend(match self.takeover.take(key, now) {
                    Some(reason) => Some(Reaction::Stop(reason)),
                    None => (!talk && !repeat).then_some(Reaction::Input(Rejection::TakeoverKey)),
                });
            }
            Raw::Key { code, down: false, .. } => {
                self.down.remove(&code);
                if self.talk == Some(code) {
                    out.extend(self.detector.take(KeyInput::TalkUp, now).map(Reaction::Talk));
                }
            }
            Raw::Button { own: false } => {
                out.extend(self.detector.take(KeyInput::Button, now).map(Reaction::Talk));
                let stop = self.takeover.take(UserInput::Button, now).map(Reaction::Stop);
                out.push(stop.unwrap_or(Reaction::Input(Rejection::TakeoverClick)));
            }
            Raw::Wheel { own: false } => {
                let stop = self.takeover.take(UserInput::Wheel, now).map(Reaction::Stop);
                out.push(stop.unwrap_or(Reaction::Input(Rejection::TakeoverScroll)));
            }
            Raw::Move { own: true, .. } => {
                self.takeover.take(UserInput::OwnMove, now);
            }
            Raw::Move { at, own: false } => {
                let what = self.takeover.what(UserInput::Move(at), now);
                out.extend(what.map(if self.takeover.only_escape { Reaction::Input } else { Reaction::Stop }));
            }
            #[cfg(target_os = "linux")]
            Raw::Worked => out.push(Reaction::Input(Rejection::TakeoverKey)),
        }
        out
    }

    /// Every so often, with the real key state: a key released without the watcher seeing it (another
    /// higher-privilege window had the keyboard) stops counting, and the talk key is considered released.
    pub fn check(&mut self, is_down: &dyn Fn(u32) -> bool) -> Option<Reaction> {
        self.down.retain(|code| is_down(*code));
        self.detector.check(self.talk.is_some_and(is_down)).map(Reaction::Talk)
    }

    pub fn is_talking(&self) -> bool {
        self.detector.is_pressed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TALK: u32 = 0xA3;
    const ESC: u32 = 0x1B;

    fn key(code: u32, down: bool) -> Raw {
        Raw::Key { code, down, own: false }
    }

    #[test]
    fn the_hook_swallows_the_talk_key_and_only_it() {
        use HookAction::{Pass, Replay, Swallow};
        use TalkHold::{Shared, Swallowed, Up};
        let on = Some(TalkSetup { vk: TALK, swallow: true, replay: true });
        let ev = |code, down| HookKey { code, down, own: false };
        let hook = |hold, code, down| hook_key(hold, ev(code, down), on, false, false);
        // Talk key down, repeat, and up: the system sees none of them.
        assert_eq!(hook(Up, TALK, true), (Swallowed, Swallow));
        assert_eq!(hook(Swallowed, TALK, true), (Swallowed, Swallow));
        assert_eq!(hook(Swallowed, TALK, false), (Up, Swallow));
        // Left Ctrl and the rest follow their path while the talk key is not down.
        assert_eq!(hook(Up, 0xA2, true), (Up, Pass));
        assert_eq!(hook(Up, 0x43, false), (Up, Pass));
        // The app's keys pass; without the talk key, all of them.
        assert_eq!(hook_key(Up, HookKey { code: TALK, down: true, own: true }, on, false, false), (Up, Pass));
        assert_eq!(hook_key(Up, ev(TALK, true), None, false, false), (Up, Pass));
        assert_eq!(hook_key(Swallowed, HookKey { code: 0x43, down: true, own: true }, on, false, false), (Swallowed, Pass));
        // Right Ctrl + C: the system receives Right Ctrl and then C, and sees the key down until its release.
        assert_eq!(hook(Swallowed, 0x43, true), (Shared, Replay));
        assert_eq!(hook(Shared, 0x43, false), (Shared, Pass));
        assert_eq!(hook(Shared, TALK, true), (Shared, Pass));
        assert_eq!(hook(Shared, TALK, false), (Up, Pass));
        // With a non-modifier talk key, the others do not receive it first.
        let f13 = Some(TalkSetup { vk: 0x7C, swallow: true, replay: false });
        assert_eq!(hook_key(Swallowed, ev(0x43, true), f13, false, false), (Swallowed, Pass));
        // Pressed before the hook: the system has it down, so its repeats and release pass.
        assert_eq!(hook_key(Up, ev(TALK, true), on, true, false), (Shared, Pass));
        // Without swallowing (`swallow_talk_key = no`), the system sees it.
        let shared = Some(TalkSetup { vk: TALK, swallow: false, replay: true });
        assert_eq!(hook_key(Up, ev(TALK, true), shared, false, false), (Shared, Pass));
        assert_eq!(hook_key(Shared, ev(0x43, true), shared, false, false), (Shared, Pass));
        assert_eq!(hook_key(Shared, ev(TALK, false), shared, false, false), (Up, Pass));
        // A lone release (its press was not seen) passes.
        assert_eq!(hook(Up, TALK, false), (Up, Pass));
        for hold in [Up, Swallowed, Shared, TalkHold::Away] {
            assert_eq!(TalkHold::from_code(hold.code()), hold);
        }
    }

    #[test]
    fn what_the_hooks_do_not_see_is_known_by_the_system() {
        // A finger on the screen half a second ago, and the last thing that the hooks saw was the app, two seconds before.
        assert!(is_unseen(500.0, 2_500.0));
        // The same event, that one counts in ticks of 16 ms and the other sees a moment before.
        assert!(!is_unseen(500.0, 512.0));
        assert!(!is_unseen(512.0, 500.0));
        // The system is loaded, and it is still on its way through the hooks of other programs.
        assert!(!is_unseen(0.0, 250.0));
        // Nothing has been touched since the hooks were set.
        assert!(!is_unseen(60_000.0, 3_000.0));
    }

    #[test]
    fn a_talk_key_another_program_takes_is_not_heard_here() {
        use HookAction::{Elsewhere, Swallow};
        use TalkHold::{Away, Swallowed, Up};
        // LAN Mouse, with the mouse and keyboard on the laptop, swallows the press: the whole press belongs to the
        // laptop, swallow or not.
        for swallow in [true, false] {
            let talk = Some(TalkSetup { vk: TALK, swallow, replay: true });
            let ev = |down| HookKey { code: TALK, down, own: false };
            assert_eq!(hook_key(Up, ev(true), talk, false, true), (Away, Elsewhere));
            assert_eq!(hook_key(Away, ev(true), talk, false, true), (Away, Elsewhere), "the repetition");
            // The release, even if no one swallows it anymore (the pointer returned to the PC with the key down).
            assert_eq!(hook_key(Away, ev(false), talk, false, false), (Up, Elsewhere));
        }
        // A press that was already ours remains ours even if LAN Mouse starts swallowing its events.
        let talk = Some(TalkSetup { vk: TALK, swallow: true, replay: true });
        let ev = |down| HookKey { code: TALK, down, own: false };
        assert_eq!(hook_key(Swallowed, ev(true), talk, false, true), (Swallowed, Swallow));
        assert_eq!(hook_key(Swallowed, ev(false), talk, false, true), (Up, Swallow));
    }

    #[test]
    fn holding_the_talk_key_never_takes_over() {
        let mut w = Watch::new(Some(TALK), ESC, false);
        assert_eq!(w.take(key(TALK, true), 0.0), vec![Reaction::Talk(TalkGesture::Pressed)]);
        assert_eq!(w.take(key(TALK, true), 30.0), vec![], "the repetition does not count");
        assert_eq!(w.take(key(TALK, false), 600.0), vec![Reaction::Talk(TalkGesture::Released)]);
    }

    #[test]
    fn a_shortcut_with_the_talk_key_is_not_talking() {
        let mut w = Watch::new(Some(TALK), ESC, false);
        w.take(key(TALK, true), 0.0);
        let r = w.take(key(0x43, true), 50.0);
        assert_eq!(r, vec![Reaction::Talk(TalkGesture::Cancelled), Reaction::Stop(Rejection::TakeoverKey)]);
        assert_eq!(w.take(key(TALK, false), 90.0), vec![]);
        // Shift before the talk key: neither.
        w.take(key(0x43, false), 100.0);
        w.take(key(0xA0, true), 200.0);
        assert!(w.take(key(TALK, true), 210.0).is_empty());
    }

    #[test]
    fn own_input_is_not_the_user() {
        let mut w = Watch::new(Some(TALK), ESC, false);
        assert!(w.take(Raw::Key { code: 0x41, down: true, own: true }, 0.0).is_empty());
        assert!(w.take(Raw::Button { own: true }, 0.0).is_empty());
        assert!(w.take(Raw::Move { at: Point::new(0.0, 0.0), own: false }, 0.0).is_empty());
        assert!(w.take(Raw::Move { at: Point::new(500.0, 0.0), own: true }, 10.0).is_empty());
        assert!(w.take(Raw::Move { at: Point::new(505.0, 0.0), own: false }, 20.0).is_empty(), "our own does not add up");
        assert_eq!(w.take(Raw::Move { at: Point::new(540.0, 0.0), own: false }, 30.0), vec![Reaction::Stop(Rejection::TakeoverMove)]);
        assert_eq!(w.take(Raw::Wheel { own: false }, 40.0), vec![Reaction::Stop(Rejection::TakeoverScroll)]);
        assert_eq!(w.take(Raw::Button { own: false }, 50.0), vec![Reaction::Stop(Rejection::TakeoverClick)]);
    }

    #[test]
    fn only_escape_still_stops_with_escape() {
        let mut w = Watch::new(Some(TALK), ESC, true);
        // Nothing else stops a task, but a guide hears it: once for each key, and never the talk key.
        assert_eq!(w.take(key(0x41, true), 0.0), vec![Reaction::Input(Rejection::TakeoverKey)]);
        assert!(w.take(key(0x41, true), 0.0).is_empty());
        assert_eq!(w.take(Raw::Button { own: false }, 0.0), vec![Reaction::Input(Rejection::TakeoverClick)]);
        assert_eq!(w.take(Raw::Wheel { own: false }, 0.0), vec![Reaction::Input(Rejection::TakeoverScroll)]);
        assert!(w.take(Raw::Button { own: true }, 0.0).is_empty());
        w.take(key(0x41, false), 0.0);
        assert!(!w.take(key(TALK, true), 5.0).iter().any(|r| matches!(r, Reaction::Input(_))));
        w.take(key(TALK, false), 6.0);
        assert_eq!(w.take(key(ESC, true), 10.0), vec![Reaction::Stop(Rejection::TakeoverEscape)]);
    }

    /// Nor does it stop a task, but once the user has been told that one is done, the check gives way to their mouse.
    #[test]
    fn with_only_escape_the_mouse_that_moves_is_heard() {
        let mut w = Watch::new(Some(TALK), ESC, true);
        let mut to = |x: f64, own: bool, now: f64| w.take(Raw::Move { at: Point::new(x, 0.0), own }, now);
        assert!(to(0.0, false, 0.0).is_empty());
        assert!(to(500.0, true, 10.0).is_empty(), "the app moved it");
        assert!(to(505.0, false, 20.0).is_empty(), "our own does not add up");
        assert_eq!(to(540.0, false, 30.0), vec![Reaction::Input(Rejection::TakeoverMove)]);
    }

    /// Without a talk key (the app is on hold) the one it was is a normal key, and another one can take its place.
    #[test]
    fn the_talk_key_can_be_another_or_none() {
        let mut w = Watch::new(Some(TALK), ESC, false);
        w.take(key(TALK, true), 0.0);
        assert_eq!(w.set_talk(None), Some(Reaction::Talk(TalkGesture::Cancelled)), "it was down");
        assert_eq!(w.set_talk(None), None);
        assert!(w.take(key(TALK, false), 300.0).is_empty());
        // Like any other key: it does not talk, and it stops a task.
        assert_eq!(w.take(key(TALK, true), 400.0), vec![Reaction::Stop(Rejection::TakeoverKey)]);
        assert!(w.take(key(TALK, false), 900.0).is_empty());
        assert_eq!(w.check(&|_| false), None);
        const F13: u32 = 0x7C;
        w.set_talk(Some(F13));
        assert_eq!(w.take(key(F13, true), 1000.0), vec![Reaction::Talk(TalkGesture::Pressed)]);
        assert_eq!(w.take(key(F13, false), 1500.0), vec![Reaction::Talk(TalkGesture::Released)]);
        assert_eq!(w.take(key(TALK, true), 1600.0), vec![Reaction::Stop(Rejection::TakeoverKey)]);
    }

    #[test]
    fn a_lost_release_is_noticed() {
        let mut w = Watch::new(Some(TALK), ESC, false);
        w.take(key(TALK, true), 0.0);
        assert!(w.is_talking());
        assert_eq!(w.check(&|_| false), None, "once can be a delay");
        assert_eq!(w.check(&|_| false), Some(Reaction::Talk(TalkGesture::Cancelled)));
        // The key that was left «pulsada» no longer acts as a shortcut.
        w.take(key(0xA0, true), 100.0);
        w.check(&|_| false);
        assert_eq!(w.take(key(TALK, true), 200.0), vec![Reaction::Talk(TalkGesture::Pressed)]);
    }
}
