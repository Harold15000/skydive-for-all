//! What counts as an answer to the last thing that was sent, so that the user is told at once that it is done. What the app itself
//! draws does not, nor what the pointer does on its own, nor what comes of an earlier command.

use super::behind::{Screen, is_check, quiet};
use super::several::{over, turns};
use super::*;
use crate::core::geometry::Rect;
use crate::core::marks::{Cover, MarksView, Shown};
use crate::core::screen::Bgra;
use crate::core::testkit::{CALCULATOR, Several};
use crate::overlay::{Canvas, Fonts, Where, cover, mark_bounds, plan};

/// The nth request gets the nth reply, and after the last one, «done».
fn replying(replies: &[&[&str]]) -> ScriptedModel {
    let mut model = turns(replies);
    model.line_ms = 5.0;
    model
}

fn is_told(s: &Session) -> bool {
    s.kinds().contains(&EventKind::Told)
}

/// The marks come out in the captures, painted over the page, as on Linux. For the image of the model they step aside.
struct Painted {
    screen: Arc<Screen>,
    page: Mutex<Bgra>,
    marks: Mutex<Vec<Shown>>,
    fonts: Fonts,
    aside: AtomicUsize,
}

impl Painted {
    fn on(s: &Session, screen: &Arc<Screen>) -> Arc<Painted> {
        let page = Mutex::new(Screen::with(200).image.clone());
        let fonts = Fonts::load().expect("the fonts of the system");
        let view = Arc::new(Painted { screen: screen.clone(), page, marks: Mutex::default(), fonts, aside: AtomicUsize::new(0) });
        s.brain.inner.marks.set_view(view.clone());
        view
    }

    /// From now on the page is like this.
    fn go(&self, page: Bgra) {
        *self.page.lock().unwrap() = page;
        self.paint();
    }

    fn paint(&self) {
        // One at a time: an older one does not end up on top.
        let page = self.page.lock().unwrap();
        let mut image = page.clone();
        let marks = if self.aside.load(Ordering::SeqCst) == 0 { self.marks.lock().unwrap().clone() } else { vec![] };
        let mut canvas = Canvas::new(page.width as usize, page.height as usize);
        // Once they are wholly drawn.
        let plan = plan(&marks, &self.fonts, now_ms() + 2_000.0, |_| Where { monitor: DISPLAY, pt: 1.0 });
        plan.paint(&mut canvas, &self.fonts, Point::new(0.0, 0.0), 1.0);
        for (under, over) in image.data.chunks_exact_mut(4).zip(canvas.px.chunks_exact(4)) {
            let keep = 255 - u32::from(over[3]);
            (0..3).for_each(|i| under[i] = (u32::from(over[i]) + u32::from(under[i]) * keep / 255).min(255) as u8);
        }
        self.screen.show(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }
}

impl MarksView for Painted {
    fn show(&self, marks: Vec<Shown>) {
        *self.marks.lock().unwrap() = marks;
        self.paint();
    }

    fn in_captures(&self) -> bool {
        true
    }

    fn occupied(&self, marks: &[Shown], monitor: Rect) -> Vec<Rect> {
        mark_bounds(marks, &self.fonts, Where { monitor, pt: 1.0 })
    }

    fn cover(&self, marks: &[Shown], area: Rect, monitor: Rect, per: f64, now: f64) -> Option<Cover> {
        Some(cover(marks, &self.fonts, Where { monitor, pt: 1.0 }, area, per, now))
    }

    fn hidden(&self, take: &mut dyn FnMut(f64)) {
        self.aside.fetch_add(1, Ordering::SeqCst);
        // What the compositor takes to have them out of the way.
        sleep_ms(30.0);
        let since = now_ms();
        self.paint();
        take(since);
        self.aside.fetch_sub(1, Ordering::SeqCst);
        self.paint();
    }
}

const CIRCLE: Option<&str> = Some("circle 60 140 30");

/// It presses a button, `draws` something, and says that it is done. `found` is what it writes once it looks at what came of it.
fn pressing(draws: Option<&'static str>, found: &'static [&'static str]) -> ScriptedModel {
    let is_first = AtomicBool::new(true);
    let mut model = ScriptedModel::new(move |r| {
        let reply: Vec<&str> = if !is_check(r) {
            ["click 100 50"].into_iter().chain(draws).chain(["done"]).collect()
        } else if is_first.swap(false, Ordering::SeqCst) {
            sleep_ms(200.0);
            found.to_vec()
        } else {
            vec!["done"]
        };
        reply.iter().map(|line| line.to_string()).collect()
    });
    model.line_ms = 5.0;
    model
}

/// The page does nothing with the click. All that changes on the screen is what the app draws.
#[test]
fn what_the_app_draws_is_not_an_answer() {
    for draws in [None, CIRCLE] {
        let (s, screen) = quiet(pressing(draws, &["finish stuck the button does nothing"]));
        let _view = Painted::on(&s, &screen);
        s.brain.submit("pulsa el botón y rodéame el otro");
        let end = s.ending();
        assert!(!is_told(&s), "{draws:?}: {:?}, {:?}", s.kinds(), end.note);
        s.brain.shutdown();
    }
}

/// Nobody has touched anything, and the check finds that something is missing. What the app has drawn is not of the user.
#[test]
fn with_a_mark_what_is_missing_is_still_done() {
    for draws in [None, CIRCLE] {
        let (s, screen) = quiet(pressing(draws, &["key enter", "done"]));
        let view = Painted::on(&s, &screen);
        s.brain.submit("pulsa el botón, rodéame el otro y acepta");
        until("the click", || !s.sent().is_empty());
        view.go(Screen::with(60).image.clone());
        // Next to the mark, the page can answer.
        until("told", || is_told(&s));
        let end = s.ending();
        assert_eq!((end.kind, s.sent().len()), (EventKind::Finished, 2), "{draws:?}: {:?}", end.note);
        s.brain.shutdown();
    }
}

/// In the dark that a spotlight leaves, nobody can tell what the page does. The user is told once somebody has looked.
#[test]
fn a_spotlight_hides_whether_it_answered() {
    let (s, screen) = quiet(pressing(Some("spotlight 40 120 60 40"), &["done"]));
    let view = Painted::on(&s, &screen);
    s.brain.submit("pulsa el botón y enséñame el otro");
    until("the click", || !s.sent().is_empty());
    view.go(Screen::with(60).image.clone());
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert!(!is_told(&s), "{:?}", s.kinds());
    s.brain.shutdown();
}

/// Told that it is done, a window of the task comes up late and does not listen yet. The user takes the mouse meanwhile.
#[test]
fn a_late_window_is_let_go_when_the_user_takes_the_mouse() {
    let several = Several::three();
    for screen in several.all.lock().unwrap().iter() {
        screen.is_timed.store(true, Ordering::SeqCst);
    }
    let s = over(&several, replying(&[&["screen 3", "open_app Calculator"], &["click 30 60", "done"], &["wait 300"]]));
    let bridge = crate::run::bridge::Bridge::new(s.brain.gate.clone(), Arc::downgrade(&s.brain.inner));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 150.0));
    s.brain.submit("ábreme la calculadora en la pantalla de la derecha y púlsale el botón");
    until("the click", || !s.sent().is_empty());
    several.one("right").paint(0.5, 1.0, 60);
    until("told", || is_told(&s));
    s.desktop.deaf_for.store(1_000, Ordering::SeqCst);
    s.desktop.bring(31, CALCULATOR, "calculatorapp", Rect::new(0.0, 0.0, 200.0, 150.0));
    until("it is asked to move", || !s.desktop.moved.lock().unwrap().is_empty());
    bridge.stop(Rejection::TakeoverMove);
    // One that was already on its way.
    sleep_ms(100.0);
    let asked = s.desktop.moved.lock().unwrap().len();
    sleep_ms(600.0);
    assert_eq!(s.desktop.moved.lock().unwrap().len(), asked, "times it was asked to move after the user took the mouse");
    s.ending();
    s.brain.shutdown();
}

/// A form with a button as wide as itself, in this shade, and maybe the label that says what it is for.
fn form(shade: u8, has_label: bool) -> Arc<Frame> {
    let mut image = Bgra::filled(400, 200, 240, 240, 240);
    image.fill_rect(Rect::new(55.0, 45.0, 90.0, 10.0), shade, shade, shade);
    if has_label {
        image.fill_rect(Rect::new(80.0, 65.0, 40.0, 5.0), 60, 60, 60);
    }
    Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
}

/// The click brings nothing. All that shows is what the pointer does by being there: the whole button gets a bit darker, or its label
/// comes out.
#[test]
fn what_the_pointer_alone_does_is_no_answer() {
    for (what, shade, has_label) in [("a wide button gets darker", 103, false), ("its label comes out", 121, true)] {
        let (s, screen) = quiet(replying(&[&["click 100 50", "done"], &["finish unverified the form is still there"]]));
        screen.show(form(121, false));
        s.brain.submit("envía el formulario");
        until("the click", || !s.sent().is_empty());
        screen.show(form(shade, has_label));
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{what}: {:?}", s.kinds());
        assert!(!is_told(&s), "{what}: {:?}", s.kinds());
        assert!(!s.asked("because the click worked"), "{what}: the check is told that it did");
        s.brain.shutdown();
    }
}

/// It presses two buttons in one reply. What the first one brings comes up after both, and the second one does nothing.
#[test]
fn what_an_earlier_click_brings_is_no_answer_to_the_last_one() {
    let (s, screen) = quiet(replying(&[&["click 100 50", "click 300 150", "done"], &["finish unverified it is still open"]]));
    s.brain.submit("guarda y cierra");
    until("the clicks", || s.sent().len() == 2);
    let mut image = Screen::with(200).image.clone();
    image.fill_rect(Rect::new(40.0, 90.0, 120.0, 20.0), 20, 20, 20);
    screen.show(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(!is_told(&s), "{:?}", s.kinds());
    s.brain.shutdown();
}

/// It clicks on two monitors in one reply. What comes up on the second one is not of what was clicked on the first.
#[test]
fn what_is_clicked_on_another_monitor_shows_there() {
    let several = Several::three();
    for screen in several.all.lock().unwrap().iter() {
        screen.is_timed.store(true, Ordering::SeqCst);
    }
    let s = over(&several, replying(&[&["screen 1", "click 400 240", "screen 2", "click 100 50", "done"], &["done"]]));
    s.brain.submit("pulsa los dos botones");
    until("the clicks", || s.sent().len() == 2);
    several.one("main").paint(0.5, 1.0, 60);
    until("told", || is_told(&s));
    s.ending();
    s.brain.shutdown();
}

/// It goes to another monitor and comes back, in one reply. What was clicked there before had not shown anything yet.
#[test]
fn back_on_a_monitor_nobody_knows_which_click_it_is_of() {
    for there in [&["click 100 50"][..], &["click 100 50", "type hola"]] {
        let several = Several::three();
        for screen in several.all.lock().unwrap().iter() {
            screen.is_timed.store(true, Ordering::SeqCst);
        }
        let there_and_back = [&["screen 1", "click 400 240", "screen 2"], there, &["screen 1", "click 600 100", "done"]].concat();
        let s = over(&several, replying(&[&there_and_back, &["finish unverified it is still open"]]));
        s.brain.submit("guarda, mira y cierra");
        until("the clicks", || s.sent().len() == 2 + there.len());
        several.one("left").paint(0.0, 0.3, 60);
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{there:?}: {:?}", s.kinds());
        assert!(!is_told(&s), "{there:?}: {:?}", s.kinds());
        s.brain.shutdown();
    }
}
