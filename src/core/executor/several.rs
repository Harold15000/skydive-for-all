//! The executor with several monitors: every guard looks at the screen where the command lands.

use super::*;
use crate::core::testkit::{FakeDesktop, Recorder, Several};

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
        let ctx = StepContext { run, turn: 1, frame, keys: None, windows, front: Some(7), focus: None };
        Bench { exec, sent, screens, desktop, ctx }
    }

    fn run(&mut self, line: &str) -> Outcome {
        self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
    }

    fn sent(&self) -> Vec<InputAction> {
        self.sent.0.lock().unwrap().clone()
    }

    /// Another app comes to the front on this screen, and the model knows.
    fn front_on(&mut self, id: &str) {
        self.desktop.bring(2, 8, "editor", self.screens.one(id).monitor.rect);
        self.ctx.front = Some(8);
        self.ctx.windows = Arc::new(self.desktop.windows());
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
    assert_eq!(b.run("type 4").code(), Some("stale"));
}

/// The model looks at one screen and the keyboard is on another one, whose image it also has.
#[test]
fn keys_are_checked_on_the_screen_where_they_land() {
    let mut b = Bench::on("main");
    b.front_on("right");
    b.ctx.keys = Some(b.screens.one("right").frame());
    b.screens.one("main").paint(0.0, 1.0, 0);
    let key = b.run("key k");
    assert!(key.ran(), "{key:?}");
    b.screens.one("right").paint(0.0, 1.0, 0);
    assert_eq!(b.run("key k").code(), Some("stale"));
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
