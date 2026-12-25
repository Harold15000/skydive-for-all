//! What happens to the marks one image after another, as their thread does it but with the clock of the test: it is the same in a slow
//! computer as in a quick one. The images do not have the marks, as on Windows and the Mac, or they have them as they were a bit
//! before, as on Linux.

use std::collections::VecDeque;

use super::print::tests::{page, paint};
use super::tests::Paper;
use super::*;
use crate::core::marks::{Extra, Seen, Shape, Shown, out_of_date};
use crate::core::screen::Frame;
use crate::core::style::Style;
use crate::overlay::Fonts;

const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
/// How long an image is on the screen, and how long after it comes it is looked at.
const EVERY_MS: f64 = 16.0;
const AFTER_MS: f64 = 5.0;
/// How many images late the marks come out in them.
const LAGS: [usize; 3] = [0, 1, 3];

/// The captures of the screen of a test.
#[derive(Default)]
struct Captures(Mutex<Option<(Arc<Bgra>, f64)>>);

impl FrameSource for Captures {
    fn latest(&self) -> Option<Arc<Frame>> {
        let (image, at) = self.0.lock().unwrap().clone()?;
        Some(Arc::new(Frame::from_capture(image, DISPLAY, at)))
    }

    fn checked_at(&self) -> f64 {
        f64::INFINITY
    }
}

struct Desk {
    board: Arc<Board>,
    glue: Arc<Glue>,
    followed: Followed,
    captures: Arc<Captures>,
    frames: Arc<dyn FrameSource>,
    /// What paints the marks in the images, and how many images late.
    paper: Option<(Arc<Paper>, usize)>,
    /// The marks as they were in each of the last images, and when.
    given: VecDeque<(f64, Vec<Shown>)>,
    /// The ones that the last image has.
    painted: Option<(f64, Vec<Shown>)>,
    /// What there is on the screen besides the marks.
    page: Bgra,
    is_new_page: bool,
    now: f64,
    woken: f64,
}

impl Desk {
    /// Where the marks do not come out in the captures.
    fn bare(page: Bgra) -> Desk {
        Desk::with(page, None)
    }

    /// Where they do, that many images late. None without letters to paint them with.
    fn painted(page: Bgra, lag: usize) -> Option<Desk> {
        Some(Desk::with(page, Some((Arc::new(Paper(Fonts::load().ok()?)), lag))))
    }

    fn with(page: Bgra, paper: Option<(Arc<Paper>, usize)>) -> Desk {
        let (board, captures) = (Board::new(), Arc::new(Captures::default()));
        if let Some((paper, _)) = &paper {
            board.set_view(paper.clone());
        }
        let mut desk = Desk {
            glue: follower(&board, &*captures),
            followed: Followed::default(),
            frames: captures.clone(),
            board,
            captures,
            paper,
            given: VecDeque::new(),
            painted: None,
            page,
            is_new_page: true,
            now: 10_000.0,
            woken: 0.0,
        };
        desk.tick();
        desk
    }

    /// The next image: it only comes if it is not the same as the last one.
    fn tick(&mut self) {
        self.now += EVERY_MS;
        let lag = self.paper.as_ref().map_or(0, |(_, lag)| *lag);
        self.given.push_back((self.now, self.board.snapshot(self.now)));
        while self.given.len() > lag + 1 {
            self.given.pop_front();
        }
        let (at, marks) = self.given[0].clone();
        let is_as_it_was = |(then, was): &(f64, Vec<Shown>)| *was == marks && out_of_date(was, *then) > at;
        let is_painted = self.paper.is_some() && !self.painted.as_ref().is_some_and(is_as_it_was);
        if std::mem::take(&mut self.is_new_page) || is_painted {
            let image = match &self.paper {
                Some((paper, _)) => paper.over(self.page.clone(), &marks, at),
                None => self.page.clone(),
            };
            self.painted = Some((at, marks));
            let mut last = self.captures.0.lock().unwrap();
            if last.as_ref().is_none_or(|(last, _)| **last != image) {
                let image = Arc::new(image);
                *last = Some((image.clone(), self.now));
                self.glue.see(&image, DISPLAY, self.now);
            }
        }
        let clock = self.now + AFTER_MS;
        let (news, is_changed) = self.glue.wait(Some(0.0));
        let is_time = self.followed.rests(&self.glue, self.woken).is_some_and(|ms| self.woken + ms <= clock);
        if !news.is_empty() || is_changed || is_time {
            self.followed.turn(&self.glue, &self.board, &self.frames, (news, is_changed), &|| clock);
            self.woken = clock;
        }
    }

    fn run(&mut self, ms: f64) {
        (0..(ms / EVERY_MS) as usize).for_each(|_| self.tick());
    }

    fn show(&mut self, page: Bgra) {
        (self.page, self.is_new_page) = (page, true);
        self.tick();
    }

    /// The model draws it, on the screen as it is: it sees it without marks.
    fn draw(&self, name: &str, shape: Shape, options: &str) -> u64 {
        let mut style = Style { stay: Some(600_000.0), ..Style::default() };
        options.split_whitespace().for_each(|w| style.read(w));
        let seen = Seen { image: Arc::new(self.page.clone()), at: self.now, display: DISPLAY, cover: None };
        self.board.draw(Some(name), shape, Extra { style, seen: Some(seen), ..Extra::default() }, self.now)
    }

    /// How far a mark is from where it was drawn. None if it is not seen.
    fn at(&self, id: u64) -> Option<(i32, i32)> {
        let mark = self.board.visible(self.now).into_iter().find(|m| m.id == id)?;
        (!mark.away).then_some((mark.moved.x.round() as i32, mark.moved.y.round() as i32))
    }
}

/// Lines above and below, and nothing in the middle.
fn lines() -> Bgra {
    let mut image = Bgra::filled(1280, 720, 250, 250, 250);
    paint(&mut image, Rect::new(80.0, 20.0, 1100.0, 120.0), (80, 20), 3);
    paint(&mut image, Rect::new(80.0, 600.0, 1100.0, 100.0), (80, 600), 4);
    image
}

const VIEW: Rect = Rect::new(80.0, 60.0, 1100.0, 600.0);

/// A page with a gap in the middle, scrolled that far, in a browser that is still.
fn gap(from: i32) -> Bgra {
    let mut image = page(1280, 720, 0, 9);
    image.fill_rect(VIEW.inset(-8.0), 90, 90, 95);
    paint(&mut image, VIEW, (80, 60 - from), 3);
    if let Some(gap) = Rect::new(VIEW.x, VIEW.y + 200.0 - f64::from(from), VIEW.w, 220.0).intersection(&VIEW) {
        image.fill_rect(gap, 250, 250, 250);
    }
    image
}

/// Places of that page: on its words, and on the gap.
const WORDS: Point = Point::new(545.0, 565.0);
const GAP: Point = Point::new(545.0, 365.0);

fn box_at(at: Point) -> Rect {
    Rect::new(at.x - 45.0, at.y - 25.0, 90.0, 50.0)
}

/// All of them at once: each one has a screen of its own.
fn each<T: Send>(cases: impl IntoIterator<Item = T>, check: impl Fn(T) -> Result<(), String> + Sync) {
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let check = &check;
        let all: Vec<_> = cases.into_iter().map(|case| scope.spawn(move || check(case))).collect();
        all.into_iter().filter_map(|t| t.join().unwrap().err()).collect()
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn is(what: String, at: Option<(i32, i32)>, expected: (i32, i32)) -> Result<(), String> {
    if at == Some(expected) { Ok(()) } else { Err(format!("{what}: {at:?} and not {expected:?}")) }
}

/// «A bit to the right»: the model draws it again with the same name, and the last image still has the old one.
#[test]
fn a_mark_that_takes_the_place_of_another_one_stays_where_it_is_drawn() {
    let cases = ["stick=page", "stick=object"].into_iter().flat_map(|stick| LAGS.map(|lag| (stick, lag)));
    each(cases, |(stick, lag)| {
        let Some(mut desk) = Desk::painted(lines(), lag) else { return Ok(()) };
        desk.draw("a", Shape::Box(Rect::new(560.0, 360.0, 160.0, 90.0)), stick);
        desk.run(2_500.0);
        let id = desk.draw("a", Shape::Box(Rect::new(580.0, 370.0, 160.0, 90.0)), stick);
        desk.run(1_500.0);
        is(format!("{stick}, {lag} images late"), desk.at(id), (0, 0))
    });
}

#[test]
fn every_figure_goes_with_the_page_as_far_as_the_page() {
    let figures = |at: Point| {
        [
            ("a circle", Shape::Circle { center: at, r: 40.0 }, ""),
            ("a box", Shape::Box(box_at(at)), ""),
            ("a box that beats", Shape::Box(box_at(at)), "anim=pulse"),
            ("a box whose line advances", Shape::Box(box_at(at)), "anim=march"),
            ("a solid box", Shape::Box(box_at(at)), "fill=yes"),
            ("a soft box", Shape::Box(box_at(at)), "fill=soft"),
            ("a highlight", Shape::Highlight(box_at(at)), ""),
            ("an arrow", Shape::Arrow { from: Point::new(at.x - 150.0, at.y), to: at }, ""),
            ("a point", Shape::Point { at, label: None }, ""),
            ("a callout", Shape::Callout { at, text: "Write here".into() }, ""),
            ("letters", Shape::Text { at, text: "Write here".into() }, "size=30"),
            ("a step", Shape::Step { at, n: 1, text: Some("Write here".into()) }, ""),
        ]
    };
    let on_both = [("words", WORDS), ("a gap", GAP)].into_iter().flat_map(|(on, at)| figures(at).map(|figure| (on, figure)));
    let cases = on_both.flat_map(|(on, figure)| {
        // One that is still and one that moves are enough for the rest.
        let lags = if ["a box", "a box that beats"].contains(&figure.0) { &LAGS[..] } else { &LAGS[1..2] };
        lags.iter().map(move |lag| (on, figure.clone(), *lag))
    });
    each(cases, |(on, (name, shape, options), lag)| {
        let Some(mut desk) = Desk::painted(gap(0), lag) else { return Ok(()) };
        let id = desk.draw("a", shape, options);
        desk.run(2_300.0);
        // At once, and little by little.
        desk.show(gap(30));
        desk.run(700.0);
        is(format!("{name} on {on}, {lag} images late, at once"), desk.at(id), (0, -30))?;
        for from in (30..=100).step_by(14) {
            desk.show(gap(from));
            is(format!("{name} on {on}, {lag} images late, scrolled {from}"), desk.at(id), (0, -from))?;
        }
        desk.run(700.0);
        is(format!("{name} on {on}, {lag} images late, little by little"), desk.at(id), (0, -100))
    });
}

#[test]
fn a_mark_on_a_gap_stays_when_the_one_around_it_is_erased() {
    let around = Rect::new(400.0, 250.0, 460.0, 330.0);
    let all = [
        ("a spotlight", Shape::Spotlight(around), ""),
        ("a soft box", Shape::Box(around), "color=red fill=soft"),
        ("a solid box", Shape::Box(around), "color=red fill=yes"),
    ];
    each(all.into_iter().flat_map(|of| LAGS.map(|lag| (of.clone(), lag))), |((name, shape, options), lag)| {
        let Some(mut desk) = Desk::painted(lines(), lag) else { return Ok(()) };
        desk.draw("around", shape, options);
        let id = desk.draw("inside", Shape::Circle { center: Point::new(620.0, 410.0), r: 40.0 }, "color=blue");
        desk.run(2_500.0);
        is(format!("{name}, {lag} images late, before"), desk.at(id), (0, 0))?;
        desk.board.erase("around", desk.now);
        desk.run(1_000.0);
        // Something else changes, far from it.
        let mut page = lines();
        page.fill_rect(Rect::new(1220.0, 660.0, 2.0, 20.0), 0, 0, 0);
        desk.show(page);
        desk.run(500.0);
        is(format!("{name}, {lag} images late"), desk.at(id), (0, 0))
    });
}

#[test]
fn a_figure_that_goes_by_does_not_take_what_it_goes_over() {
    let cases = [("words", WORDS), ("a gap", GAP)].into_iter().flat_map(|on| LAGS.map(|lag| (on, lag)));
    each(cases, |((on, at), lag)| {
        let Some(mut desk) = Desk::painted(gap(0), lag) else { return Ok(()) };
        // It is over the place when the mark is drawn, and goes and comes back.
        desk.draw("ball", Shape::Circle { center: at, r: 75.0 }, "fill=yes color=blue stick=screen");
        desk.board.glide("ball", &[at, Point::new(at.x + 320.0, at.y)], 500.0, true, desk.now);
        let id = desk.draw("a", Shape::Circle { center: at, r: 40.0 }, "color=red");
        for i in 0..200 {
            desk.tick();
            is(format!("on {on}, {lag} images late, image {i}"), desk.at(id), (0, 0))?;
        }
        // The page goes at the same time.
        for from in (1..=100).step_by(3) {
            desk.show(gap(from));
            is(format!("on {on}, {lag} images late, scrolled {from}"), desk.at(id), (0, -from))?;
        }
        desk.run(800.0);
        is(format!("on {on}, {lag} images late, the page goes"), desk.at(id), (0, -100))
    });
}

/// What the app itself hides when the mark is drawn is not nothing.
#[test]
fn a_mark_on_words_that_another_one_hides_goes_with_the_page() {
    each(LAGS, |lag| {
        let Some(mut desk) = Desk::painted(gap(0), lag) else { return Ok(()) };
        desk.draw("cover", Shape::Box(Rect::new(440.0, 515.0, 220.0, 110.0)), "fill=yes color=blue");
        let id = desk.draw("a", Shape::Circle { center: WORDS, r: 40.0 }, "color=red");
        desk.run(2_500.0);
        is(format!("{lag} images late, below it"), desk.at(id), (0, 0))?;
        desk.board.erase("cover", desk.now);
        desk.run(1_000.0);
        is(format!("{lag} images late, without it"), desk.at(id), (0, 0))?;
        desk.show(gap(30));
        desk.run(800.0);
        is(format!("{lag} images late, the page goes"), desk.at(id), (0, -30))
    });
}

/// The page is seen through the dark.
#[test]
fn a_spotlight_on_a_gap_goes_with_the_page() {
    each(LAGS, |lag| {
        let Some(mut desk) = Desk::painted(gap(0), lag) else { return Ok(()) };
        let id = desk.draw("a", Shape::Spotlight(box_at(GAP)), "");
        desk.run(2_500.0);
        desk.show(gap(30));
        desk.run(800.0);
        is(format!("{lag} images late"), desk.at(id), (0, -30))
    });
}
