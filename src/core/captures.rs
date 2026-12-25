//! One capture per monitor. The system says which monitors there are and gives the capture of each one; here they are kept,
//! the changes are followed (one that is plugged in, moves or goes) and the ones the user does not let the app see are left out:
//! those are never opened.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use super::geometry::{Point, Rect};
use super::motion::Motion;
use super::screen::{Eye, Frame, FrameSource, Screen};
use super::screens::{Listed, Monitor, ReadRules, in_order, places};

/// The monitors of a system.
pub trait Displays: Send + Sync {
    /// The ones plugged in now. It is asked at each step, so it has to be quick.
    fn monitors(&self) -> Vec<Monitor>;
    /// `Monitor::id` of the one the user is on.
    fn user_on(&self) -> Option<String>;
    /// The capture of this one, closed until somebody wakes it. When nobody keeps it any more, it ends.
    fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource>;
    /// What went wrong last with the captures.
    fn last_error(&self) -> Option<String> {
        None
    }
}

/// The capture of the app. With one monitor, it is the one of that monitor.
pub struct Captures {
    displays: Box<dyn Displays>,
    rules: Mutex<ReadRules>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The capture of each monitor, exactly as it is now: one that moves or changes its size needs another one.
    kept: Vec<(Monitor, Arc<dyn FrameSource>)>,
    /// Where the user was the last time somebody asked for the screen.
    here: Option<String>,
    /// Whoever sees each image of all of them, also of the ones that are still to come.
    eye: Option<Weak<dyn Eye>>,
}

impl Captures {
    pub fn new(displays: Box<dyn Displays>) -> Captures {
        Captures { displays, rules: Mutex::new(Arc::new(Default::default)), state: Mutex::default() }
    }

    /// From now on, these say which monitors it may see.
    pub fn obey(&self, rules: ReadRules) {
        *self.rules.lock().unwrap_or_else(|e| e.into_inner()) = rules;
        self.now();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The monitors there are now, each with its capture if it may be seen. The captures of the rest end here.
    fn now(&self) -> Vec<Screen> {
        let rules = self.rules.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut state = self.lock();
        let monitors = in_order(self.displays.monitors());
        let seen = rules().seen.by_id(&monitors);
        let screens: Vec<Screen> = monitors
            .into_iter()
            .map(|monitor| {
                let kept = || state.kept.iter().find(|(m, _)| m.is_as(&monitor)).map(|(_, frames)| frames.clone());
                let new = || {
                    let frames = self.displays.capture(&monitor);
                    state.eye.iter().filter_map(Weak::upgrade).for_each(|eye| frames.follow(&eye));
                    frames
                };
                let frames = seen.allows(&monitor.id).then(|| kept().unwrap_or_else(new));
                Screen { monitor, frames }
            })
            .collect();
        state.kept = screens.iter().filter_map(|s| Some((s.monitor.clone(), s.frames.clone()?))).collect();
        screens
    }

    /// The monitor the user was on the last time somebody asked for the screen. With one, that one.
    fn here(&self) -> Option<Screen> {
        let mut screens = self.now();
        let find = |id: &Option<String>| screens.iter().position(|s| Some(&s.monitor.id) == id.as_ref());
        let at = if screens.len() < 2 {
            0
        } else {
            let here = self.lock().here.clone();
            find(&here).or_else(|| find(&self.look_for_user())).unwrap_or(0)
        };
        (at < screens.len()).then(|| screens.swap_remove(at))
    }

    fn look_for_user(&self) -> Option<String> {
        let here = self.user_on();
        self.lock().here = here.clone();
        here
    }

    /// The monitor the user was on the last time somebody asked for the screen.
    pub fn display(&self) -> Rect {
        self.here().map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |s| s.monitor.rect)
    }

    /// Where each one is on the desktop.
    pub fn places(&self) -> Vec<Rect> {
        self.now().iter().map(|s| s.monitor.rect).collect()
    }

    pub fn last_error(&self) -> Option<String> {
        self.displays.last_error()
    }
}

impl FrameSource for Captures {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.here()?.frames?.latest()
    }

    fn checked_at(&self) -> f64 {
        self.here().and_then(|s| s.frames).map_or(0.0, |f| f.checked_at())
    }

    fn wake(&self) {
        let screens = self.now();
        if screens.len() > 1 {
            self.look_for_user();
        }
        for frames in screens.into_iter().filter_map(|s| s.frames) {
            frames.wake();
        }
    }

    fn hold(&self, on: bool) {
        for (_, frames) in &self.lock().kept {
            frames.hold(on);
        }
    }

    fn follow(&self, eye: &Arc<dyn Eye>) {
        self.lock().eye = Some(Arc::downgrade(eye));
        for frames in self.now().into_iter().filter_map(|s| s.frames) {
            frames.follow(eye);
        }
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        self.here()?.frames?.motion()
    }

    fn screens(&self) -> Vec<Screen> {
        let screens = self.now();
        // The only one there is: this is its capture.
        if matches!(&screens[..], [Screen { frames: Some(_), .. }]) { Vec::new() } else { screens }
    }

    /// If that one shows what another one shows, the other one, which is the one that counts.
    fn user_on(&self) -> Option<String> {
        let id = self.displays.user_on()?;
        let all = self.displays.monitors();
        let Some(at) = all.iter().find(|m| m.id == id).map(|m| Point::new(m.rect.x, m.rect.y)) else { return Some(id) };
        in_order(all).into_iter().find(|m| m.rect.contains(at)).map(|m| m.id)
    }

    fn listed(&self) -> Vec<Listed> {
        let screens = self.now();
        let user = if screens.len() > 1 { self.user_on() } else { screens.first().map(|s| s.monitor.id.clone()) };
        let places = places(&screens.iter().map(|s| s.monitor.rect).collect::<Vec<_>>());
        screens
            .into_iter()
            .zip(places)
            .map(|(s, place)| {
                let mut monitor = s.monitor;
                if monitor.name.is_empty() {
                    monitor.name.clone_from(&monitor.id);
                }
                Listed { has_user: user.as_ref() == Some(&monitor.id), is_seen: s.frames.is_some(), monitor, place }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::core::screens::{OpenOn, Rules, Seen};
    use crate::core::testkit::OneScreen;

    /// The monitors of a computer that can be plugged in and out.
    #[derive(Default)]
    struct Desk {
        plugged: Mutex<Vec<Monitor>>,
        here: Mutex<Option<String>>,
        asked: AtomicUsize,
        /// The captures that were given, with the monitor they were for.
        given: Mutex<Vec<(Monitor, Weak<OneScreen>)>>,
    }

    impl Desk {
        fn with(monitors: Vec<Monitor>, here: &str) -> Arc<Desk> {
            Arc::new(Desk { plugged: Mutex::new(monitors), here: Mutex::new(Some(here.into())), ..Desk::default() })
        }

        /// `left` and `right`, listed in the order they were plugged in.
        fn two() -> Arc<Desk> {
            Desk::with(vec![monitor("right", 1920.0), monitor("left", 0.0)], "left")
        }

        fn ids(&self) -> Vec<String> {
            self.given.lock().unwrap().iter().map(|(m, _)| m.id.clone()).collect()
        }

        /// The last capture of that monitor, if somebody still has it.
        fn capture_of(&self, id: &str) -> Option<Arc<OneScreen>> {
            self.given.lock().unwrap().iter().rev().find(|(m, _)| m.id == id)?.1.upgrade()
        }

        fn is_awake(&self, id: &str) -> bool {
            self.capture_of(id).is_some_and(|c| c.checked_at() > crate::core::clock::now_ms())
        }
    }

    impl Displays for Arc<Desk> {
        fn monitors(&self) -> Vec<Monitor> {
            self.plugged.lock().unwrap().clone()
        }

        fn user_on(&self) -> Option<String> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.here.lock().unwrap().clone()
        }

        fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
            let screen = OneScreen::new(&monitor.id, monitor.rect, monitor.scale);
            screen.sleep();
            self.given.lock().unwrap().push((monitor.clone(), Arc::downgrade(&screen)));
            screen
        }
    }

    fn monitor(id: &str, x: f64) -> Monitor {
        Monitor { id: id.into(), name: format!("Monitor {id}"), rect: Rect::new(x, 0.0, 192.0, 108.0), width: 192, height: 108, scale: 1.0 }
    }

    fn captures(desk: &Arc<Desk>) -> Captures {
        Captures::new(Box::new(desk.clone()))
    }

    fn only(ids: &[&str]) -> ReadRules {
        let seen = Seen::Only(ids.iter().map(|i| i.to_string()).collect());
        Arc::new(move || Rules { seen: seen.clone(), open_on: OpenOn::Usual })
    }

    fn seen(screens: &[Screen]) -> Vec<(&str, bool)> {
        screens.iter().map(|s| (s.monitor.id.as_str(), s.frames.is_some())).collect()
    }

    /// The app shows both names of a monitor, and people write the one that they know.
    #[test]
    fn one_that_is_left_out_by_its_other_name_is_not_captured() {
        for written in ["all, -LG", "all, -lg_ultragear", "all, -HDMI-A-1", "all, -HDMI_A1", "all, -hdmia1."] {
            let lg = Monitor { name: "LG ULTRAGEAR".into(), ..monitor("HDMI-A-1", 192.0) };
            let desk = Desk::with(vec![monitor("DP-1", 0.0), lg], "DP-1");
            let captures = captures(&desk);
            captures.obey(Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() }));
            captures.wake();
            assert_eq!(seen(&captures.screens()), [("DP-1", true), ("HDMI-A-1", false)], "{written}");
            assert_eq!(desk.ids(), ["DP-1"], "{written}");
        }
    }

    /// The app calls the one of a laptop in its own language, that the user can change after leaving it out.
    #[test]
    fn the_one_of_a_laptop_that_is_left_out_stays_out_in_another_language() {
        for written in ["all, -built-in", "all, -Built-in-screen", "all, -integrada", "all, -pantalla_integrada"] {
            let own = Monitor { name: "Built-in screen".into(), ..monitor("eDP-1", 0.0) };
            let desk = Desk::with(vec![own, monitor("DP-1", 192.0)], "DP-1");
            let captures = captures(&desk);
            captures.obey(Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() }));
            for name in ["Built-in screen", "Pantalla integrada"] {
                desk.plugged.lock().unwrap()[0].name = name.into();
                captures.wake();
                assert_eq!(seen(&captures.screens()), [("eDP-1", false), ("DP-1", true)], "{written}: «{name}»");
            }
            assert_eq!(desk.ids(), ["DP-1"], "{written}");
        }
    }

    /// The system can take a moment to say what one that has just been plugged in is called. Until then it can be the one left out.
    #[test]
    fn one_whose_name_is_not_known_yet_is_not_captured_if_it_can_be_the_one_left_out() {
        for (written, came, is_seen) in [
            ("all, -LG", "LG UltraFine", false),
            ("all, -LG", "DELL U2720Q", true),
            // By the id of one that is not plugged in: on Windows, the new one has another id until the system tells its own.
            ("all, -GSM5B08-5-2c3a-UID4353", "DELL U2720Q", true),
        ] {
            let new = Monitor { name: String::new(), ..monitor("37D8832A-2D66", 192.0) };
            let desk = Desk::with(vec![monitor("DP-1", 0.0), new], "DP-1");
            let captures = captures(&desk);
            captures.obey(Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() }));
            captures.wake();
            assert_eq!(seen(&captures.screens()), [("DP-1", true), ("37D8832A-2D66", false)], "{written}");
            assert_eq!(desk.ids(), ["DP-1"], "{written}");
            // Nobody sees one without a name.
            assert_eq!(captures.listed()[1].monitor.name, "37D8832A-2D66");
            desk.plugged.lock().unwrap()[1].name = came.into();
            assert_eq!(seen(&captures.screens()), [("DP-1", true), ("37D8832A-2D66", is_seen)], "{written}: «{came}»");
            assert_eq!(captures.listed()[1].monitor.name, came);
        }
        // It bothers nobody who leaves out none, or only one that is there.
        for (written, is_first_seen) in [("all", true), ("all, -DP-1", false), ("DP-1, 37D8832A-2D66", true)] {
            let new = Monitor { name: String::new(), ..monitor("37D8832A-2D66", 192.0) };
            let desk = Desk::with(vec![monitor("DP-1", 0.0), new], "DP-1");
            let captures = captures(&desk);
            captures.obey(Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() }));
            assert_eq!(seen(&captures.screens()), [("DP-1", is_first_seen), ("37D8832A-2D66", true)], "{written}");
        }
    }

    /// The settings show each monitor by its place and `ctl screens` tells it too, and the app numbers them from left to right. Any
    /// of that can be another one when the next one is plugged in, so it does not say which one to leave out.
    #[test]
    fn one_that_is_left_out_by_its_place_or_its_number_is_not_captured() {
        for written in ["all, -right", "all, -Derecha", "-right", "all, -2"] {
            // The second one is DP-1, and 2 is a word of the other one.
            let desk = Desk::with(vec![monitor("DP-1", 192.0), monitor("DP-2", 0.0)], "DP-2");
            let captures = captures(&desk);
            assert_eq!((captures.listed()[1].place.as_str(), captures.listed()[1].monitor.id.as_str()), ("right", "DP-1"));
            captures.obey(Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() }));
            captures.wake();
            assert_eq!(seen(&captures.screens()), [("DP-2", false), ("DP-1", false)], "{written}");
            assert!(captures.latest().is_none(), "{written}");
        }
    }

    #[test]
    fn with_one_monitor_it_is_its_capture() {
        let desk = Desk::with(vec![monitor("only", 0.0)], "only");
        let captures = captures(&desk);
        assert!(captures.screens().is_empty());
        assert_eq!(captures.display(), monitor("only", 0.0).rect);
        assert_eq!(captures.places(), [monitor("only", 0.0).rect]);
        assert!(!desk.is_awake("only"));
        captures.wake();
        let own = desk.capture_of("only").unwrap();
        assert_eq!(captures.latest().unwrap().id, own.frame().id);
        assert!(captures.checked_at() > crate::core::clock::now_ms());
        assert!(Arc::ptr_eq(&captures.motion().unwrap(), &own.motion));
        // The same one all the time, and the system is not asked where the user is.
        assert_eq!(desk.ids(), ["only"]);
        assert_eq!(desk.asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn with_several_each_one_has_its_own() {
        let desk = Desk::two();
        let captures = captures(&desk);
        let screens = captures.screens();
        assert_eq!(seen(&screens), [("left", true), ("right", true)]);
        assert!(!desk.is_awake("left") && !desk.is_awake("right"), "nobody asked for them yet");
        captures.wake();
        assert!(desk.is_awake("left") && desk.is_awake("right"));
        assert_eq!(captures.user_on().as_deref(), Some("left"));
        assert_eq!(captures.places(), [monitor("left", 0.0).rect, monitor("right", 1920.0).rect]);
        // Asked as if there were only one, it is the one the user was on when somebody asked for the screen.
        *desk.here.lock().unwrap() = Some("right".into());
        assert_eq!(captures.display(), monitor("left", 0.0).rect);
        captures.wake();
        assert_eq!(captures.display(), monitor("right", 1920.0).rect);
        assert_eq!(captures.latest().unwrap().geometry.display, monitor("right", 1920.0).rect);
        assert_eq!(desk.ids().len(), 2);
    }

    #[test]
    fn one_that_is_off_limits_is_never_opened() {
        let desk = Desk::two();
        let captures = captures(&desk);
        captures.obey(only(&["RIGHT"]));
        captures.wake();
        assert_eq!(seen(&captures.screens()), [("left", false), ("right", true)]);
        // The user is on it: what is seen of the screen is nothing, not another one.
        assert!(captures.latest().is_none());
        assert_eq!(captures.checked_at(), 0.0);
        assert!(captures.motion().is_none());
        assert_eq!(captures.display(), monitor("left", 0.0).rect);
        assert_eq!(desk.ids(), ["right"]);
        // Now it is the other way round, with the app running.
        captures.obey(only(&["left"]));
        assert_eq!(seen(&captures.screens()), [("left", true), ("right", false)]);
        assert!(desk.capture_of("right").is_none(), "its capture has to end");
    }

    #[test]
    fn the_only_one_can_be_off_limits_too() {
        let desk = Desk::two();
        let captures = captures(&desk);
        captures.obey(only(&["right"]));
        desk.plugged.lock().unwrap().remove(0);
        captures.wake();
        assert_eq!(seen(&captures.screens()), [("left", false)]);
        assert!(captures.latest().is_none());
        assert_eq!(desk.ids(), ["right"]);
        assert!(desk.capture_of("right").is_none());
    }

    #[test]
    fn one_that_goes_takes_its_capture_with_it() {
        let desk = Desk::two();
        let captures = captures(&desk);
        *desk.here.lock().unwrap() = Some("right".into());
        captures.wake();
        desk.plugged.lock().unwrap().remove(0);
        assert!(captures.screens().is_empty());
        assert!(desk.capture_of("right").is_none());
        // The user was on it. The one that is left is the only one.
        assert_eq!(captures.display(), monitor("left", 0.0).rect);
        assert_eq!(captures.latest().unwrap().geometry.display, monitor("left", 0.0).rect);
        desk.plugged.lock().unwrap().push(monitor("right", 1920.0));
        assert_eq!(seen(&captures.screens()), [("left", true), ("right", true)]);
        assert_eq!(desk.ids().iter().filter(|id| *id == "left").count(), 1, "the other one stays as it was");
    }

    #[test]
    fn whoever_sees_the_images_sees_also_the_ones_of_a_monitor_that_comes_later() {
        struct Watcher;
        impl Eye for Watcher {
            fn see(&self, _: &Arc<crate::core::screen::Bgra>, _: Rect, _: f64) {}
        }
        let desk = Desk::two();
        let right = desk.plugged.lock().unwrap().remove(0);
        let captures = captures(&desk);
        captures.wake();
        let eye: Arc<dyn Eye> = Arc::new(Watcher);
        captures.follow(&eye);
        desk.plugged.lock().unwrap().push(right);
        captures.screens();
        for id in ["left", "right"] {
            assert!(desk.capture_of(id).unwrap().eye.lock().unwrap().is_some(), "{id}");
        }
        assert!(!desk.is_awake("right"), "to look at the images does not open anything");
    }

    #[test]
    fn one_that_changes_has_a_new_capture() {
        let desk = Desk::two();
        let captures = captures(&desk);
        captures.wake();
        let before = desk.capture_of("left").unwrap();
        desk.plugged.lock().unwrap()[0] = monitor("right", 192.0);
        let screens = captures.screens();
        assert_eq!(screens[1].monitor.rect, monitor("right", 192.0).rect);
        let frame = screens[1].frames.as_ref().unwrap().latest().unwrap();
        assert_eq!(frame.geometry.display, screens[1].monitor.rect);
        assert!(Arc::ptr_eq(&before, &desk.capture_of("left").unwrap()));
    }

    #[test]
    fn one_that_gets_its_name_later_keeps_its_capture() {
        let desk = Desk::two();
        let captures = captures(&desk);
        captures.wake();
        let before = desk.capture_of("right").unwrap();
        desk.plugged.lock().unwrap()[0].name = "The big one".into();
        assert_eq!(captures.screens()[1].monitor.name, "The big one");
        assert_eq!(captures.listed()[1].monitor.name, "The big one");
        assert!(Arc::ptr_eq(&before, &desk.capture_of("right").unwrap()));
        assert_eq!(desk.ids().len(), 2);
    }

    #[test]
    fn it_tells_the_ones_there_are() {
        let desk = Desk::two();
        let captures = captures(&desk);
        captures.obey(only(&["right"]));
        let told = |l: &Listed| (l.monitor.id.clone(), l.place.clone(), l.has_user, l.is_seen);
        let listed = captures.listed();
        assert_eq!(
            listed.iter().map(told).collect::<Vec<_>>(),
            [("left".to_string(), "left".to_string(), true, false), ("right".into(), "right".into(), false, true)]
        );
        // With one, the user is on it, and there is nothing to ask.
        let asked = desk.asked.load(Ordering::SeqCst);
        desk.plugged.lock().unwrap().remove(1);
        assert_eq!(captures.listed().iter().map(told).collect::<Vec<_>>(), [("right".to_string(), String::new(), true, true)]);
        assert_eq!(desk.asked.load(Ordering::SeqCst), asked);
        assert!(desk.ids().iter().all(|id| !desk.is_awake(id)), "looking at the list opens nothing");
    }

    #[test]
    fn one_that_shows_what_another_one_shows_counts_as_that_one() {
        let copy = Monitor { id: "projector".into(), ..monitor("right", 1920.0) };
        let desk = Desk::with(vec![monitor("right", 1920.0), monitor("left", 0.0), copy], "projector");
        let captures = captures(&desk);
        captures.wake();
        assert_eq!(seen(&captures.screens()), [("left", true), ("right", true)]);
        assert_eq!(captures.user_on().as_deref(), Some("right"));
        assert_eq!(captures.display(), monitor("right", 1920.0).rect);
        assert!(captures.listed()[1].has_user);
    }

    #[test]
    fn without_monitors_there_is_nothing_to_see() {
        let desk = Desk::with(vec![], "left");
        let captures = captures(&desk);
        captures.wake();
        assert!(captures.screens().is_empty() && captures.latest().is_none() && captures.listed().is_empty());
    }
}
