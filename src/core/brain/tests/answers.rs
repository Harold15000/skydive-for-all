//! What counts as an answer to the last thing that was sent, so that the user is told at once that it is done. What the app itself
//! draws does not, nor what the pointer does on its own, nor what comes of an earlier command.

use super::behind::{Screen, is_check, quiet};
use super::*;
use crate::core::geometry::Rect;
use crate::core::marks::{Cover, MarksView, Shown};
use crate::core::screen::Bgra;
use crate::overlay::{Canvas, Fonts, Where, cover, mark_bounds, plan};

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
