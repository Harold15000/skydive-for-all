//! The executor with several monitors: every guard looks at the screen where the command lands.

use super::*;
use std::sync::atomic::Ordering;

use crate::core::testkit::{CALCULATOR, CALCULATOR_WINDOW, FakeDesktop, Recorder, Several};

struct Bench {
    exec: Executor,
    sent: Arc<Recorder>,
    screens: Arc<Several>,
    desktop: Arc<FakeDesktop>,
    ctx: StepContext,
}

impl Bench {
    /// The model works on this screen, with the notepad (pid 7) filling it.
    fn on(id: &str) -> Bench {
        let screens = Several::three();
        let desktop = Arc::new(FakeDesktop::notepad(7));
        let frame = screens.one(id).frame();
        desktop.bring(1, 7, "notepad", frame.geometry.display);
        let sent = Arc::new(Recorder::default());
        let gate = Arc::new(Gate::new());
        let run = gate.advance(false, false);
        gate.accept(run);
        let exec = Executor::new(sent.clone(), gate, desktop.clone(), screens.clone(), Os::Windows);
        let windows = Arc::new(desktop.windows());
        // As after the first request, which shows all of them.
        let shown = ["left", "main", "right"].map(|id| (screens.one(id).frame(), 1_000.0)).into();
        let around = Around { in_front: desktop.front_window(), shown, ..Around::default() };
        let ctx = StepContext { run, turn: 1, frame, windows, front: Some(7), focus: None, around };
        Bench { exec, sent, screens, desktop, ctx }
    }

    fn run(&mut self, line: &str) -> Outcome {
        self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
    }

    fn sent(&self) -> Vec<InputAction> {
        self.sent.0.lock().unwrap().clone()
    }

    fn display(&self, id: &str) -> Rect {
        self.screens.one(id).monitor.rect
    }

    /// The calculator opens at the top left of this screen.
    fn opens_on(&self, id: &str) {
        let display = self.display(id);
        *self.desktop.opens_at.lock().unwrap() = Some(Rect::new(display.x, display.y, 150.0, 100.0));
    }

    /// What opens now has to be on this screen, because the user said so or because of `open_on`.
    fn opening_on(id: &str, is_asked: bool) -> Bench {
        let mut b = Bench::on("main");
        b.ctx.around.open_at = Some(OpenAt { display: b.display(id), is_asked });
        b
    }

    /// Where the calculator is in the end, by window.
    fn calculators(&self) -> Vec<(u64, &'static str)> {
        let windows = self.desktop.windows();
        let mut all: Vec<_> = windows
            .iter()
            .filter(|w| w.pid == CALCULATOR)
            .map(|w| {
                let at = Point::new(w.bounds.x, w.bounds.y);
                (w.id, ["left", "main", "right"].into_iter().find(|id| self.display(id).contains(at)).unwrap_or("nowhere"))
            })
            .collect();
        all.sort();
        all
    }

    /// Another app comes to the front on this screen, and the model knows.
    fn front_on(&mut self, id: &str) {
        self.desktop.bring(2, 8, "editor", self.screens.one(id).monitor.rect);
        self.ctx.front = Some(8);
        self.looks();
    }

    /// The model knows which windows there are now, and which one is in front.
    fn looks(&mut self) {
        self.ctx.around.in_front = self.desktop.front_window();
        self.ctx.windows = Arc::new(self.desktop.windows());
    }

    /// This window closes: the next one of its app gets the keyboard.
    fn close(&self, id: u64) {
        self.desktop.windows.lock().unwrap().retain(|w| w.id != id);
    }
}

#[test]
fn a_point_goes_to_its_screen_with_its_scale_and_its_origin() {
    let mut left = Bench::on("left");
    assert!(left.run("click 100 50").ran());
    assert_eq!(left.sent(), [InputAction::Click(Point::new(-350.0, -15.0), 1)]);
    // What it looked like before the click, for what the click changed, is of that screen too.
    assert_eq!(left.exec.before_click.as_ref().map(|f| f.geometry), Some(left.ctx.frame.geometry));
    let mut right = Bench::on("right");
    assert!(right.run("click 150 75").ran());
    assert_eq!(right.sent(), [InputAction::Click(Point::new(500.0, 50.0), 1)]);
}

#[test]
fn what_changes_on_another_screen_stops_nothing() {
    let mut b = Bench::on("right");
    b.screens.one("main").paint(0.0, 1.0, 0);
    let (click, key) = (b.run("click 150 75"), b.run("key k"));
    assert!(click.ran() && key.ran(), "{click:?} {key:?}");
}

#[test]
fn what_changes_on_its_own_screen_does() {
    let mut b = Bench::on("right");
    b.screens.one("right").paint(0.0, 1.0, 0);
    assert_eq!(b.run("click 150 75").code(), Some("stale"));
    assert_eq!(b.run("key k").code(), Some("stale"));
    assert!(b.sent().is_empty());
}

/// The model goes back to a screen with the image it got of it some requests ago. A window that came up there since then, as blank
/// as what it covers, is not in that image.
#[test]
fn a_window_that_came_up_after_the_image_of_a_screen_stops_a_click_there() {
    let mut b = Bench::on("main");
    assert!(b.run("click 100 50").ran());
    b.desktop.show(77, 12, b.display("left"));
    // The request that goes out now only shows the main one: it is sent again, with the windows there are now.
    b.ctx.turn = 2;
    b.ctx.around.shown[1].1 = 2_000.0;
    b.looks();
    assert!(b.run("click 100 50").ran());
    // «screen 1»
    b.ctx.frame = b.screens.one("left").frame();
    b.ctx.around.is_chosen = true;
    assert_eq!(b.run("click 100 50").code(), Some("window_changed"));
    // Once the model has seen it, it is one more window, also if the image is the same one.
    b.ctx.turn = 3;
    b.ctx.around.shown[0].1 = 3_000.0;
    b.looks();
    let click = b.run("click 100 50");
    assert!(click.ran(), "{click:?}");
}

/// Nor does it get the keys, although it is too small to change much of that screen.
#[test]
fn a_window_that_came_up_after_the_image_of_a_screen_does_not_get_the_keys() {
    let mut b = Bench::on("main");
    assert!(b.run("click 100 50").ran());
    // The same app asks something there.
    let left = b.display("left");
    b.desktop.bring(77, 7, "notepad", Rect::new(left.x, left.y, 150.0, 100.0));
    b.ctx.turn = 2;
    b.ctx.around.shown[1].1 = 2_000.0;
    b.looks();
    // Without saying where, the next image is of that screen.
    assert_eq!(b.run("key return").code(), Some("keyboard_elsewhere"));
    // «screen 1», also after doing something on this one.
    assert!(b.run("click 100 50").ran());
    b.ctx.frame = b.screens.one("left").frame();
    b.ctx.around.is_chosen = true;
    assert_eq!(b.run("key return").code(), Some("window_changed"));
    assert_eq!(b.sent().len(), 2);
    b.ctx.turn = 3;
    b.ctx.around.shown[0].1 = 3_000.0;
    b.looks();
    let key = b.run("key return");
    assert!(key.ran(), "{key:?}");
}

#[test]
fn a_video_only_counts_as_one_on_its_own_screen() {
    let mut b = Bench::on("right");
    let right = b.screens.one("right");
    let start = now_ms() - 4_000.0;
    for n in 0..40 {
        let shade = if n % 2 == 0 { 40 } else { 160 };
        let mut image = right.frame().image.clone();
        image.fill_rect(crate::core::geometry::Rect::new(0.0, 0.0, 150.0, 450.0), shade, shade, shade);
        right.motion.observe(&Frame::from_image(image, right.monitor.rect, start + n as f64 * 100.0));
    }
    // The video goes on, over half of the screen: the page is the same.
    right.paint(0.0, 0.5, 40);
    let key = b.run("key k");
    assert!(key.ran(), "{key:?}");
    // The other half changes: another page.
    right.paint(0.5, 1.0, 0);
    assert_eq!(b.run("key k").code(), Some("stale"));
}

#[test]
fn a_monitor_that_is_gone_takes_nothing() {
    let mut b = Bench::on("right");
    b.screens.unplug("right");
    assert_eq!(b.run("click 150 75").code(), Some("display_changed"));
    assert_eq!(b.run("key k").code(), Some("display_changed"));
    // Not even when only one is left.
    b.screens.unplug("left");
    assert_eq!(b.run("click 150 75").code(), Some("display_changed"));
    assert!(b.sent().is_empty());
}

#[test]
fn a_wait_looks_at_its_own_screen() {
    let mut b = Bench::on("right");
    b.screens.one("main").paint(0.0, 1.0, 0);
    let start = now_ms();
    assert!(b.run("wait 200").ran());
    assert!(!b.exec.woke_early && now_ms() - start >= 200.0);
    b.screens.one("right").paint(0.0, 1.0, 0);
    assert!(b.run("wait 2000").ran());
    assert!(b.exec.woke_early);
}

#[test]
fn a_wait_ends_when_an_app_comes_up_on_another_screen() {
    let mut b = Bench::on("main");
    let (desktop, right) = (b.desktop.clone(), b.screens.one("right").monitor.rect);
    let late = std::thread::spawn(move || {
        sleep_ms(200.0);
        desktop.bring(20, 11, "whatsapp", right);
    });
    let start = now_ms();
    assert!(b.run("wait 4000").ran());
    assert!(b.exec.woke_early && now_ms() - start < 1_000.0, "{} ms", now_ms() - start);
    late.join().unwrap();
    // It came up between the click and the wait: the model does not know either.
    let start = now_ms();
    assert!(b.run("wait 4000").ran());
    assert!(b.exec.woke_early && now_ms() - start < 1_000.0, "{} ms", now_ms() - start);
}

/// The window in front is on another screen than what was clicked: it changes a moment later, or never.
#[test]
fn a_wait_after_a_click_looks_where_the_click_was() {
    let mut b = Bench::on("right");
    b.front_on("main");
    assert!(b.run("click 150 75").ran());
    let (desktop, right) = (b.desktop.clone(), b.display("right"));
    let late = std::thread::spawn(move || {
        sleep_ms(100.0);
        desktop.bring(1, 7, "notepad", right);
    });
    assert!(b.run("wait 300").ran());
    late.join().unwrap();
    assert!(!b.exec.woke_early, "the window that was clicked is not news");
    let mut b = Bench::on("right");
    b.front_on("main");
    assert!(b.run("click 150 75").ran());
    b.screens.one("right").paint(0.0, 1.0, 0);
    let start = now_ms();
    assert!(b.run("wait 2000").ran());
    assert!(b.exec.woke_early && now_ms() - start < 1_000.0, "{} ms", now_ms() - start);
}

#[test]
fn a_window_that_was_already_in_front_on_another_screen_ends_no_wait() {
    let mut b = Bench::on("right");
    b.front_on("main");
    let start = now_ms();
    assert!(b.run("wait 300").ran());
    assert!(!b.exec.woke_early && now_ms() - start >= 300.0);
}

#[test]
fn keys_for_a_screen_it_chose_do_not_go_to_another() {
    let mut b = Bench::on("right");
    b.ctx.around.is_chosen = true;
    assert!(b.run("key k").ran());
    b.front_on("main");
    let refused = b.run("type hola");
    assert_eq!(refused.code(), Some("keyboard_elsewhere"), "{refused:?}");
    assert_eq!(b.sent().len(), 1);
    // A click there takes the keyboard there, a moment later.
    let (desktop, right) = (b.desktop.clone(), b.screens.one("right").monitor.rect);
    let late = std::thread::spawn(move || {
        sleep_ms(400.0);
        desktop.bring(1, 7, "notepad", right);
    });
    b.ctx.turn = 2;
    assert!(b.run("click 150 75").ran());
    let typed = b.run("type hola");
    late.join().unwrap();
    assert!(typed.ran(), "{typed:?}");
}

#[test]
fn keys_after_opening_an_app_are_for_it_wherever_it_is() {
    let mut b = Bench::on("main");
    *b.desktop.opens_at.lock().unwrap() = Some(b.screens.one("right").monitor.rect);
    assert!(b.run("open_app calculator").ran());
    let typed = b.run("type 2");
    assert!(typed.ran(), "{typed:?}");
    // Unless it chose another one after that.
    b.ctx.around.is_chosen = true;
    let typed = b.run("type 3");
    assert_eq!(typed.code(), Some("keyboard_elsewhere"), "{typed:?}");
}

/// The app has not painted anything yet when the first key goes to it: the image of its screen is still the one that the model got.
#[test]
fn every_key_after_opening_an_app_is_for_it() {
    for id in ["main", "right"] {
        let mut b = Bench::on("main");
        b.opens_on(id);
        assert!(b.run("open_app calculator").ran());
        for line in ["type 2", "key enter", "type 3"] {
            let key = b.run(line);
            assert!(key.ran(), "{line} on {id}: {key:?}");
        }
    }
}

#[test]
fn a_double_click_opens_on_its_own_screen() {
    let mut b = Bench::on("right");
    assert!(b.run("click 150 75 double").ran());
    b.screens.one("right").paint(0.4, 0.6, 0);
    assert!(b.run("key ctrl+v").ran());
    assert_eq!(b.exec.open_wait.map(|w| w.0), Some(true));
}

/// WhatsApp opens on another monitor: what follows in the same response is about that one.
#[test]
fn after_opening_an_app_it_looks_where_it_opened() {
    let mut b = Bench::on("main");
    let right = b.screens.one("right");
    *b.desktop.opens_at.lock().unwrap() = Some(right.monitor.rect);
    assert!(b.run("open_app calculator").ran());
    // Its window shows up there: the wait ends, and the text goes.
    right.paint(0.0, 1.0, 120);
    assert!(b.run("wait 600").ran());
    assert!(b.exec.woke_early);
    assert!(b.run("type 2").ran());
    // From there, that is the screen that has to stay the same.
    b.screens.one("main").paint(0.0, 1.0, 0);
    let more = b.run("type 3");
    assert!(more.ran(), "{more:?}");
    right.paint(0.0, 1.0, 0);
    let held = b.run("type 4");
    assert!(matches!(&held, Outcome::Refused { reason: Rejection::StaleTarget, .. }), "{held:?}");
}

/// The model looks at one screen and the keyboard is on another one, whose image it also has.
#[test]
fn keys_are_checked_on_the_screen_where_they_land() {
    let mut b = Bench::on("main");
    b.front_on("right");
    b.screens.one("main").paint(0.0, 1.0, 0);
    let key = b.run("key k");
    assert!(key.ran(), "{key:?}");
    b.screens.one("right").paint(0.0, 1.0, 0);
    let held = b.run("key k");
    // The code says that it is about another screen, and the reason is the one of always.
    assert_eq!(held.code(), Some("keyboard_elsewhere"));
    assert!(matches!(&held, Outcome::Refused { reason: Rejection::StaleTarget, .. }), "{held:?}");
    assert_eq!((b.sent().len(), b.exec.held_back), (1, 1));
}

#[test]
fn keys_do_not_go_to_a_screen_the_model_has_no_image_of() {
    let mut b = Bench::on("main");
    b.front_on("right");
    b.ctx.around.shown.retain(|(f, _)| f.geometry.display != b.screens.one("right").monitor.rect);
    let blind = b.run("type hola");
    assert_eq!(blind.code(), Some("keyboard_elsewhere"), "{blind:?}");
    assert!(blind.for_model().contains("on screen 3, and you have no image of it"), "{}", blind.for_model());
    assert!(b.sent().is_empty());
}

/// Two documents of the same app, one on each screen. A key closes the one in front, and the system gives the keyboard to the
/// other one. The model has an image of it, but what it wrote next was not for it.
#[test]
fn what_follows_a_key_that_closes_a_window_does_not_go_to_another_screen() {
    let mut b = Bench::on("main");
    b.desktop.show(2, 7, b.display("right"));
    b.looks();
    assert!(b.run("key ctrl+w").ran());
    b.close(1);
    for line in ["type hola", "key return"] {
        assert_eq!(b.run(line).code(), Some("keyboard_elsewhere"), "{line}");
    }
    assert_eq!(b.sent().len(), 1);
    // Once the model has seen where they go, they do.
    b.ctx.turn = 2;
    b.looks();
    assert!(b.run("type hola").ran());
}

/// The same, with the one that closes on another screen than the one it works on, where the other document is.
#[test]
fn nor_does_it_go_to_the_screen_it_works_on() {
    let mut b = Bench::on("right");
    b.desktop.bring(2, 7, "notepad", b.display("main"));
    b.looks();
    assert!(b.run("key ctrl+w").ran());
    b.close(2);
    assert_eq!(b.run("type hola").code(), Some("keyboard_elsewhere"));
}

/// And the same with the app that the response has just opened.
#[test]
fn nor_when_it_closes_the_app_that_it_opened() {
    let mut b = Bench::on("main");
    b.desktop.show(30, CALCULATOR, b.display("main"));
    b.desktop.show(31, CALCULATOR, b.display("right"));
    b.looks();
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(30));
    assert!(b.run("key ctrl+w").ran());
    b.close(30);
    assert_eq!(b.run("type 2").code(), Some("keyboard_elsewhere"));
}

#[test]
fn keys_go_with_their_window_and_with_the_pointer() {
    // A shortcut takes the window itself to another screen.
    let mut b = Bench::on("main");
    assert!(b.run("key super+shift+right").ran());
    b.desktop.bring(1, 7, "notepad", b.display("right"));
    let typed = b.run("type hola");
    assert!(typed.ran(), "{typed:?}");
    // The window under the pointer gets the keyboard, as some desktops do.
    let mut b = Bench::on("right");
    b.desktop.bring(2, 7, "notepad", b.display("main"));
    b.looks();
    assert!(b.run("scroll 150 75 down 3").ran());
    b.desktop.bring(1, 7, "notepad", b.display("right"));
    let key = b.run("key end");
    assert!(key.ran(), "{key:?}");
}

/// A click on the taskbar of a screen brings up a window that was already open on another one.
#[test]
fn keys_after_a_click_are_for_the_screen_that_was_clicked() {
    let mut b = Bench::on("main");
    assert!(b.run("click 10 190").ran());
    b.desktop.bring(2, 8, "editor", b.screens.one("right").monitor.rect);
    let typed = b.run("type hola");
    assert_eq!(typed.code(), Some("keyboard_elsewhere"), "{typed:?}");
}

/// Nobody was looking at that screen: its last image can be from long ago.
#[test]
fn a_screen_that_nobody_was_watching_is_looked_at_before_acting_there() {
    let mut b = Bench::on("right");
    let right = b.screens.one("right");
    right.sleep();
    right.paint(0.0, 1.0, 0);
    assert_eq!(b.run("click 150 75").code(), Some("stale"));
    // One that does not wake up lets nothing go.
    right.sleep();
    right.is_stuck.store(true, std::sync::atomic::Ordering::SeqCst);
    let start = now_ms();
    assert_eq!(b.run("click 150 75").code(), Some("streamStalled"));
    assert!(now_ms() - start < 1_500.0);
    assert!(b.sent().is_empty());
}

#[test]
fn nothing_is_typed_on_a_screen_it_may_not_see() {
    let mut b = Bench::on("main");
    b.screens.hide("right");
    b.front_on("right");
    assert_eq!(b.run("type hola").code(), Some("hidden_screen"));
    assert_eq!(b.run("key return").code(), Some("hidden_screen"));
    assert!(b.sent().is_empty());
    // On the ones it sees, as always.
    b.front_on("left");
    assert!(b.run("type hola").ran());
}

/// The browser is open on the screen it may not see, and nobody asked for that window.
#[test]
fn an_app_that_is_on_a_screen_it_may_not_see_opens_another_window() {
    let mut b = Bench::on("main");
    b.screens.hide("right");
    b.desktop.show(CALCULATOR_WINDOW, CALCULATOR, b.display("right"));
    b.opens_on("main");
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right"), (CALCULATOR_WINDOW + 1, "main")]);
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(CALCULATOR_WINDOW + 1));
}

#[test]
fn the_only_window_of_an_app_there_is_left_alone() {
    let mut b = Bench::on("main");
    b.screens.hide("right");
    b.desktop.show(CALCULATOR_WINDOW, CALCULATOR, b.display("right"));
    b.desktop.says_single.store(true, Ordering::SeqCst);
    let (start, front) = (now_ms(), b.desktop.front_window());
    assert_eq!(b.run("open_app calculator").code(), Some("hidden_screen"));
    assert!(now_ms() - start < 250.0, "{} ms", now_ms() - start);
    assert_eq!(b.desktop.front_window(), front);
    // Unless the user names one that it does see.
    b.ctx.around.open_at = Some(OpenAt { display: b.display("main"), is_asked: true });
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "main")]);
}

/// Opening it is all it can do there, also when it has a single window and does not say so.
#[test]
fn an_app_that_comes_up_on_a_screen_it_may_not_see_stays_there() {
    for is_open in [false, true] {
        let mut b = Bench::on("main");
        b.screens.hide("right");
        b.opens_on("right");
        if is_open {
            b.desktop.show(CALCULATOR_WINDOW, CALCULATOR, b.display("right"));
            b.desktop.is_single.store(true, Ordering::SeqCst);
        }
        assert_eq!(b.run("open_app calculator").code(), Some("hidden_screen"), "it was open: {is_open}");
        assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    }
}

/// Discord, that asks for attention where it is: it can also be that another window is on its way.
#[test]
fn if_nothing_comes_up_the_model_knows_where_the_app_is_open() {
    for (id, is_told) in [("right", true), ("left", false)] {
        let mut b = Bench::on("main");
        b.screens.hide("right");
        b.desktop.show(CALCULATOR_WINDOW, CALCULATOR, b.display(id));
        b.desktop.is_slow.store(true, Ordering::SeqCst);
        let opened = b.run("open_app calculator");
        assert_eq!(opened.code(), Some("not_in_front"));
        assert_eq!(opened.for_model().contains("it has open is on a screen you may not see"), is_told, "{opened:?}");
    }
}

#[test]
fn with_the_user_on_a_screen_it_may_not_see_apps_open_where_it_works() {
    for (here, asked) in [("right", vec!["main"]), ("left", vec![])] {
        let mut b = Bench::on("main");
        b.screens.hide("right");
        *b.screens.here.lock().unwrap() = here.into();
        b.opens_on("main");
        assert!(b.run("open_app calculator").ran());
        let asked: Vec<Rect> = asked.into_iter().map(|id| b.display(id)).collect();
        assert_eq!(*b.desktop.launched_on.lock().unwrap(), asked, "the user is on {here}");
        // A rule of the user can still send it to another one.
        b.desktop.windows.lock().unwrap().retain(|w| w.pid != CALCULATOR);
        b.opens_on("left");
        assert!(b.run("open_app calculator").ran());
        assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "left")]);
    }
}

#[test]
fn an_app_goes_to_the_screen_the_user_named() {
    let mut b = Bench::opening_on("right", true);
    b.opens_on("main");
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    assert_eq!(b.exec.placed, Some(Placed::Moved));
    // What follows in the same reply is for it, there.
    let typed = b.run("type 2");
    assert!(typed.ran(), "{typed:?}");
}

#[test]
fn one_that_opens_there_by_itself_is_left_alone() {
    let mut b = Bench::opening_on("right", true);
    b.opens_on("right");
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    assert!(b.desktop.moved.lock().unwrap().is_empty());
    assert_eq!(b.exec.placed, Some(Placed::There));
}

/// The browser is open on the left and something is asked for on the right.
#[test]
fn the_window_the_user_has_elsewhere_stays_and_another_one_opens() {
    for is_in_front in [false, true] {
        let mut b = Bench::opening_on("right", true);
        b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
        if is_in_front {
            b.ctx.front = Some(CALCULATOR);
        } else {
            b.desktop.bring(1, 7, "notepad", b.display("main"));
        }
        b.ctx.windows = Arc::new(b.desktop.windows());
        b.opens_on("left");
        assert!(b.run("open_app calculator").ran());
        assert_eq!(b.calculators(), [(5, "left"), (CALCULATOR_WINDOW + 1, "right")]);
        // Also when it was the one in front, the keys that follow are for the new one.
        let typed = b.run("type 2");
        assert!(typed.ran(), "in front: {is_in_front}, {typed:?}");
    }
}

/// WhatsApp only has one window: if the user wants it on the right, it has to be that one.
#[test]
fn an_app_with_a_single_window_brings_that_one() {
    for is_in_front in [false, true] {
        let mut b = Bench::opening_on("right", true);
        b.desktop.is_single.store(true, Ordering::SeqCst);
        b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
        if !is_in_front {
            b.desktop.bring(1, 7, "notepad", b.display("main"));
        }
        let opened = b.run("open_app calculator");
        assert!(opened.ran(), "{opened:?}");
        assert_eq!(b.calculators(), [(5, "right")]);
    }
}

/// «Open Word on the right», with «WordPress - Chrome» in front: by its title it could be Word, which is still starting.
#[test]
fn a_window_that_was_in_front_and_may_not_be_of_the_app_stays_where_it_is() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.bring(1, 7, "calculatorapp", b.display("main"));
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    let opened = b.run("open_app calculator");
    assert_eq!(opened.code(), Some("not_in_front"), "what comes next would be for the other one: {opened:?}");
    assert!(b.desktop.moved.lock().unwrap().is_empty());
    // The one of the app goes there when it comes up.
    b.desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", b.display("main"));
    assert_eq!(b.exec.place_opened(), Some(Placed::Moved));
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
}

/// The same with Discord, that has its window on the left, and a web page about Discord in front.
#[test]
fn the_only_window_of_an_app_goes_although_another_one_in_front_has_its_name() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
    b.desktop.bring(1, 7, "calculatorapp", b.display("main"));
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!(b.desktop.moved.lock().unwrap().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [5]);
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(5));
}

/// The page about Discord is on the right and nobody was using it: on Linux, going there to open Discord brings the page to the front.
fn with_a_page_about_the_app_on_the_right(b: &Bench) {
    let page = WindowStamp { id: 3, pid: 8, bounds: b.display("right"), is_own: false, layer: 0 };
    b.desktop.show(page.id, page.pid, page.bounds);
    *b.desktop.page_there.lock().unwrap() = Some(page);
    b.desktop.is_slow.store(true, Ordering::SeqCst);
}

#[test]
fn a_page_with_the_name_of_the_app_does_not_get_what_is_for_the_app() {
    for is_asked in [true, false] {
        let mut b = Bench::opening_on("right", is_asked);
        with_a_page_about_the_app_on_the_right(&b);
        let opened = b.run("open_app calculator");
        assert_eq!(opened.code(), Some("not_in_front"), "asked for there: {is_asked}, {opened:?}");
        // The app counts when it comes up.
        b.desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", b.display("right"));
        assert_eq!(b.exec.place_opened(), Some(Placed::There));
    }
}

/// Nobody named a screen, but the user is on one that it may not see: the app is opened where it works, and there is the page.
#[test]
fn nor_does_it_when_apps_open_where_it_works() {
    let mut b = Bench::on("right");
    b.screens.hide("left");
    *b.screens.here.lock().unwrap() = "left".into();
    b.front_on("right");
    with_a_page_about_the_app_on_the_right(&b);
    let opened = b.run("open_app calculator");
    assert_eq!(opened.code(), Some("not_in_front"), "{opened:?}");
}

#[test]
fn the_only_window_of_an_app_goes_although_there_is_a_page_with_its_name_there() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.show(5, CALCULATOR, b.display("left"));
    with_a_page_about_the_app_on_the_right(&b);
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!((b.calculators(), b.desktop.front_window().map(|w| w.id)), (vec![(5, "right")], Some(5)));
}

/// Another window of its process does count: the dialog that its window has open.
#[test]
fn a_dialog_of_the_app_that_was_already_there_is_the_app() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.show(5, CALCULATOR, b.display("right"));
    b.desktop.show(6, CALCULATOR, b.display("right"));
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    let (desktop, right) = (b.desktop.clone(), b.display("right"));
    let dialog = std::thread::spawn(move || {
        sleep_ms(100.0);
        desktop.bring(6, CALCULATOR, "calculatorapp", right);
    });
    let opened = b.run("open_app calculator");
    dialog.join().unwrap();
    assert!(opened.ran(), "{opened:?}");
}

/// Discord only has one window too, and does not say so: opened again, it asks for attention where it is and nothing comes up.
#[test]
fn an_app_that_opens_nothing_brings_the_window_it_has() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
    b.desktop.bring(1, 7, "notepad", b.display("main"));
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!(b.calculators(), [(5, "right")]);
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(5));
    assert_eq!(b.exec.placed, Some(Placed::Moved));
}

/// The same one, on Windows: it does not get the keyboard while the window that has it does not answer.
#[test]
fn a_window_that_gets_there_without_the_keyboard_is_not_in_front() {
    let opens = |behind_for: usize| {
        let mut b = Bench::opening_on("right", true);
        b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
        b.desktop.bring(1, 7, "notepad", b.display("main"));
        b.desktop.is_slow.store(true, Ordering::SeqCst);
        b.desktop.behind_for.store(behind_for, Ordering::SeqCst);
        let opened = b.run("open_app calculator");
        (b, opened)
    };
    let (b, opened) = opens(1);
    assert!(opened.ran(), "it is asked again: {opened:?}");
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(5));

    let (mut b, opened) = opens(usize::MAX);
    assert_eq!(opened.code(), Some("not_in_front"), "what comes next would be for the notepad: {opened:?}");
    assert_eq!(b.calculators(), [(5, "right")]);
    // Not all the time.
    let asked = b.desktop.moved.lock().unwrap().len();
    assert!(asked < 15, "{asked}");
    // If it comes up later, it is the one.
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("right"));
    assert_eq!(b.exec.place_opened(), Some(Placed::There));
}

#[test]
fn a_window_it_already_has_on_that_screen_is_the_one() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.bring(6, CALCULATOR, "calculatorapp", b.display("right"));
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
    b.opens_on("main");
    let start = now_ms();
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(5, "left"), (6, "right")]);
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(6));
    // Nothing else is going to open: it does not wait for it.
    assert!(now_ms() - start < 250.0, "{} ms", now_ms() - start);
}

/// `open_on` says where apps open, not where the ones that are open have to go.
#[test]
fn by_default_only_a_window_that_opens_now_is_moved() {
    let mut b = Bench::opening_on("right", false);
    b.opens_on("main");
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    let mut b = Bench::opening_on("right", false);
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("left"));
    b.desktop.bring(1, 7, "notepad", b.display("main"));
    let start = now_ms();
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(5, "left")]);
    assert_eq!(b.exec.placed, None);
    assert!(now_ms() - start < 250.0, "{} ms", now_ms() - start);
}

/// It was minimized, or on a workspace that was not showing: the app brings it instead of opening another.
#[test]
fn by_default_a_window_that_was_out_of_view_stays() {
    let mut b = Bench::opening_on("right", false);
    b.desktop.out_of_view.lock().unwrap().push(5);
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    let display = b.display("left");
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    b.desktop.bring(5, CALCULATOR, "calculatorapp", display);
    let placed = std::iter::repeat_with(|| b.exec.place_opened().inspect(|_| ()).or_else(|| { sleep_ms(20.0); None }));
    assert_eq!(placed.take(100).flatten().next(), Some(Placed::Left));
    assert!(b.desktop.moved.lock().unwrap().is_empty());
}

/// A browser that starts from nothing takes several seconds.
#[test]
fn a_window_that_comes_up_late_goes_there_too() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    let (desktop, main) = (b.desktop.clone(), b.display("main"));
    let late = std::thread::spawn(move || {
        sleep_ms(200.0);
        desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", main);
    });
    assert!(b.run("wait 1000").ran());
    late.join().unwrap();
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
}

/// Once the user has been told that it is done, the computer can be theirs.
#[test]
fn a_window_that_comes_up_after_the_end_was_told_stays_where_it_is() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    b.exec.gate.finish(b.ctx.run);
    b.desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", b.display("main"));
    assert!(b.run("wait 200").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "main")]);
}

/// A rule of the window manager can send an app to another monitor, where sway opens it without the keyboard.
#[test]
fn a_window_that_opens_without_the_keyboard_gets_it() {
    for (asked, ends) in [(None, "left"), (Some("right"), "right")] {
        let mut b = asked.map_or_else(|| Bench::on("main"), |id| Bench::opening_on(id, true));
        b.desktop.is_shy.store(true, Ordering::SeqCst);
        b.opens_on("left");
        let opened = b.run("open_app calculator");
        assert!(opened.ran(), "{opened:?}");
        assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, ends)]);
        assert_eq!(b.desktop.front_window().map(|w| w.id), Some(CALCULATOR_WINDOW));
    }
}

/// Two web apps are two windows of the same browser, and here each one is on its screen.
#[test]
fn an_app_of_the_same_process_on_another_screen_is_another_app() {
    let mut b = Bench::on("main");
    b.desktop.bring(5, CALCULATOR, "calculatorapp", b.display("main"));
    b.desktop.is_secretive.store(true, Ordering::SeqCst);
    (b.ctx.front, b.ctx.windows) = (Some(CALCULATOR), Arc::new(b.desktop.windows()));
    b.opens_on("left");
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(5, "main"), (CALCULATOR_WINDOW + 1, "left")]);
    let typed = b.run("type 2");
    assert!(typed.ran(), "{typed:?}");
}

#[test]
fn it_gets_it_too_when_it_comes_up_late() {
    let mut b = Bench::on("main");
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    let (desktop, left) = (b.desktop.clone(), b.display("left"));
    let late = std::thread::spawn(move || {
        sleep_ms(200.0);
        desktop.show(CALCULATOR_WINDOW, CALCULATOR, left);
    });
    assert!(b.run("wait 1000").ran());
    late.join().unwrap();
    assert!(b.exec.woke_early, "what it waits for is there");
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(CALCULATOR_WINDOW));
    // Another one that comes up later on its own does not take the keyboard from the one in use.
    b.desktop.show(31, CALCULATOR, b.display("right"));
    assert_eq!(b.exec.place_opened(), None);
    assert_eq!(b.desktop.front_window().map(|w| w.id), Some(CALCULATOR_WINDOW));
}

/// On Windows, each look at a window that is busy with something else takes a while.
#[test]
fn one_that_does_not_answer_is_not_waited_for_any_longer() {
    let mut b = Bench::on("main");
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    b.desktop.busy_ms.store(20, Ordering::SeqCst);
    let start = now_ms();
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    assert!(now_ms() - start < 3_000.0, "{} ms", now_ms() - start);
}

#[test]
fn an_app_that_is_asked_for_again_while_it_opens_still_goes_there() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.is_slow.store(true, Ordering::SeqCst);
    assert_eq!(b.run("open_app calculator").code(), Some("not_in_front"));
    // The model does not see it, and asks for it without naming the screen again.
    b.ctx.around.open_at = None;
    b.desktop.is_slow.store(false, Ordering::SeqCst);
    b.opens_on("main");
    assert!(b.run("open_app Calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    // Now it is open: another time, it is wherever it is.
    b.desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", b.display("left"));
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "left")]);
}

/// First a splash, or the window that asks which profile to use, and then the real one.
#[test]
fn the_window_after_the_first_one_goes_there_too() {
    let mut b = Bench::opening_on("right", true);
    b.opens_on("main");
    assert!(b.run("open_app calculator").ran());
    b.desktop.bring(31, CALCULATOR, "calculatorapp", b.display("main"));
    assert_eq!(b.exec.place_opened(), Some(Placed::Moved));
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right"), (31, "right")]);
    // The user takes it somewhere else: that is where they want it.
    b.desktop.bring(31, CALCULATOR, "calculatorapp", b.display("left"));
    b.exec.place_opened();
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right"), (31, "left")]);
    // A new task has nothing to do with it.
    b.exec.forget_click();
    b.desktop.bring(32, CALCULATOR, "calculatorapp", b.display("main"));
    assert_eq!(b.exec.place_opened(), None);
}

#[test]
fn if_the_system_does_not_move_it_the_model_knows() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.is_fixed.store(true, Ordering::SeqCst);
    b.opens_on("main");
    let opened = b.run("open_app calculator");
    assert_eq!(opened.code(), Some("not_moved"), "{opened:?}");
    assert_eq!(b.exec.placed, Some(Placed::Stuck));
    // Trying again for ever changes nothing.
    let asked = b.desktop.moved.lock().unwrap().len();
    b.exec.place_opened();
    assert_eq!(b.desktop.moved.lock().unwrap().len(), asked);
}

/// `open_app` does not end well, and the model sees the app in the next image and types: the keys are not for what it clicked before.
#[test]
fn a_click_before_an_app_that_does_not_end_where_asked_does_not_hold_its_keys_back() {
    let mut b = Bench::opening_on("right", true);
    assert!(b.run("click 100 50").ran());
    b.desktop.is_fixed.store(true, Ordering::SeqCst);
    b.opens_on("main");
    assert_eq!(b.run("open_app calculator").code(), Some("not_moved"));
    b.ctx.turn = 2;
    b.ctx.around.open_at = None;
    b.ctx.around.shown[1].1 = 2_000.0;
    b.ctx.front = Some(CALCULATOR);
    b.looks();
    let typed = b.run("type 2");
    assert!(typed.ran(), "{typed:?}");
}

/// On macOS an app that is starting shows its window before it listens to anybody.
#[test]
fn a_window_that_does_not_move_yet_is_asked_again() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.deaf_for.store(3, Ordering::SeqCst);
    b.opens_on("main");
    let opened = b.run("open_app calculator");
    assert!(opened.ran(), "{opened:?}");
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")]);
    assert_eq!(b.exec.placed, Some(Placed::Moved));
}

#[test]
fn the_user_can_stop_it_while_it_insists() {
    let mut b = Bench::opening_on("right", true);
    b.desktop.is_fixed.store(true, Ordering::SeqCst);
    b.opens_on("main");
    let (gate, run) = (b.exec.gate.clone(), b.ctx.run);
    b.exec.check_user = Box::new(move || match gate.was_stopped_since(run) {
        true => Err(Rejection::TakeoverMove.into()),
        false => Ok(()),
    });
    let (desktop, gate) = (b.desktop.clone(), b.exec.gate.clone());
    let user = std::thread::spawn(move || {
        while desktop.moved.lock().unwrap().len() < 2 {
            sleep_ms(5.0);
        }
        gate.advance(false, true);
    });
    let start = now_ms();
    assert_eq!(b.run("open_app calculator").code(), Some("takeoverMove"));
    assert!(now_ms() - start < 500.0, "{} ms", now_ms() - start);
    user.join().unwrap();
}

/// «Ábreme la calculadora a la derecha» and, with the window on its way, «y suma dos y dos»: the order goes on, and it has to get
/// there. The same with a window that opens now and with the only one that the app had.
#[test]
fn new_words_do_not_leave_a_window_halfway() {
    for has_one in [false, true] {
        let mut b = Bench::opening_on("right", true);
        b.opens_on("main");
        if has_one {
            b.desktop.bring(CALCULATOR_WINDOW, CALCULATOR, "calculatorapp", b.display("left"));
            b.desktop.bring(1, 7, "notepad", b.display("main"));
            b.desktop.is_slow.store(true, Ordering::SeqCst);
        }
        b.desktop.deaf_for.store(3, Ordering::SeqCst);
        let desktop = b.desktop.clone();
        b.exec.check_user = Box::new(move || match desktop.moved.lock().unwrap().len() {
            0 | 1 => Ok(()),
            _ => Err(Rejection::Superseded.into()),
        });
        b.run("open_app calculator");
        assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "right")], "{has_one}");
    }
}

#[test]
fn with_nowhere_to_go_an_app_opens_as_always() {
    let mut b = Bench::on("main");
    b.opens_on("left");
    assert!(b.run("open_app calculator").ran());
    assert_eq!(b.calculators(), [(CALCULATOR_WINDOW, "left")]);
    assert_eq!((b.exec.placed, b.exec.place_opened()), (None, None));
}
