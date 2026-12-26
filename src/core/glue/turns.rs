//! What happens to the marks one image after another, as their thread does it but with the clock of the test: it is the same in a slow
//! computer as in a quick one. The images do not have the marks, as on Windows and the Mac, or they have them as they were a bit
//! before, as on Linux.

mod after;

use std::collections::VecDeque;

use super::object::tests::{around, scene};
use super::print::tests::{blank, fill, page, paint};
use super::tests::{Paper, is_around};
use super::window::Window;
use super::*;
use crate::core::marks::{COPIED_MS, Extra, Progress, Seen, Shape, Shown, UserStep, out_of_date};
use crate::core::screen::Frame;
use crate::core::style::Style;
use crate::overlay::{Canvas, Fonts};

const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
/// How long an image is on the screen, how soon there may be another one, and how long after it comes it is looked at.
const EVERY_MS: f64 = 16.0;
const AT_ONCE_MS: f64 = 1.0;
const AFTER_MS: f64 = 5.0;
/// How often there is an image when only what the app draws moves.
const SELDOM_MS: f64 = 500.0;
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
    looked_at: f64,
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
            looked_at: 0.0,
            woken: 0.0,
        };
        desk.tick();
        desk
    }

    /// The next image: it only comes if it is not the same as the last one.
    fn tick(&mut self) {
        self.next(true);
    }

    /// Time goes by. While only what the app draws moves, there is hardly an image, as in the captures when nobody looks.
    fn run(&mut self, ms: f64) {
        for _ in 0..(ms / EVERY_MS) as usize {
            let is_glanced = self.glue.pause(DISPLAY, self.now) > 0.0;
            self.next(!is_glanced || self.now - self.looked_at >= SELDOM_MS);
        }
    }

    /// `is_looked_at`: something is made of what there is on the screen.
    fn next(&mut self, is_looked_at: bool) {
        let lag = self.paper.as_ref().map_or(0, |(_, lag)| *lag);
        // What is painted when nothing else moves does not wait for anything.
        let is_at_once = lag == 0 && self.glue.lock().is_poked;
        self.now += if is_at_once { AT_ONCE_MS } else { EVERY_MS };
        self.given.push_back((self.now, self.board.snapshot(self.now)));
        while self.given.len() > lag + 1 {
            self.given.pop_front();
        }
        let (at, marks) = self.given[0].clone();
        let is_as_it_was = |(then, was): &(f64, Vec<Shown>)| *was == marks && out_of_date(was, *then) > at;
        let is_painted = self.paper.is_some() && !self.painted.as_ref().is_some_and(is_as_it_was);
        if is_looked_at && (std::mem::take(&mut self.is_new_page) || is_painted) {
            self.looked_at = self.now;
            let image = match &self.paper {
                Some((paper, _)) => paper.over(self.page.clone(), &marks, at),
                None => self.page.clone(),
            };
            self.painted = Some((at, marks));
            let mut last = self.captures.0.lock().unwrap();
            if last.as_ref().is_none_or(|(last, _)| **last != image) {
                let (image, composed) = (Arc::new(image), self.now - COPIED_MS);
                *last = Some((image.clone(), composed));
                self.glue.see(&image, DISPLAY, composed);
            }
        }
        let clock = self.now + AFTER_MS;
        let (news, is_changed) = self.glue.wait(Some(0.0));
        let is_time = self.followed.rests(&self.glue, self.woken).is_some_and(|ms| self.woken + ms <= clock);
        if !news.is_empty() || is_changed || is_time {
            self.followed.turn(&self.glue, &self.board, &self.frames, news, &|| clock);
            self.woken = clock;
        }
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

    /// Somebody has to look if what the step waits for a click on is still in its place.
    fn has_to_look(&self) -> bool {
        self.board.worked_instead(self.now) || self.board.target(self.now).is_some()
    }

    /// How far a mark is from where it was drawn. None if it is not seen.
    fn at(&self, id: u64) -> Option<(i32, i32)> {
        let mark = self.board.visible(self.now).into_iter().find(|m| m.id == id)?;
        (!mark.away).then_some((mark.moved.x.round() as i32, mark.moved.y.round() as i32))
    }
}

/// Lines above and below, and nothing in the middle.
fn lines() -> Bgra {
    let mut image = blank(1280, 720);
    paint(&mut image, Rect::new(80.0, 20.0, 1100.0, 120.0), (80, 20), 3);
    paint(&mut image, Rect::new(80.0, 600.0, 1100.0, 100.0), (80, 600), 4);
    image
}

const VIEW: Rect = Rect::new(80.0, 60.0, 1100.0, 600.0);

/// A page with a gap in the middle, scrolled that far, in a browser that is still.
fn gap(from: i32) -> Bgra {
    let mut image = page(1280, 720, 0, 9);
    fill(&mut image, VIEW.inset(-8.0), [90, 90, 95]);
    paint(&mut image, VIEW, (80, 60 - from), 3);
    if let Some(gap) = Rect::new(VIEW.x, VIEW.y + 200.0 - f64::from(from), VIEW.w, 220.0).intersection(&VIEW) {
        fill(&mut image, gap, [250; 3]);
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

/// One that beats, and another one that goes by, so big that it hides the same words.
#[test]
fn what_beats_or_goes_along_a_path_is_not_the_page() {
    each(LAGS, |lag| {
        let Some(mut desk) = Desk::painted(page(1280, 720, 1000, 1), lag) else { return Ok(()) };
        assert_eq!(desk.glue.pause(DISPLAY, desk.now), 0.0, "nothing is drawn");
        let (at, from) = (Point::new(460.0, 315.0), Point::new(300.0, 315.0));
        let id = desk.draw("beats", Shape::Circle { center: at, r: 40.0 }, "anim=pulse fill=soft time=0.4 width=8");
        desk.draw("dot", Shape::Circle { center: from, r: 75.0 }, "fill=solid stick=screen");
        desk.board.glide("dot", &[from, Point::new(620.0, 315.0)], 500.0, true, desk.now);
        for i in 0..100 {
            desk.tick();
            is(format!("{lag} images late, image {i}"), desk.at(id), (0, 0))?;
        }
        assert!(desk.glue.pause(DISPLAY, desk.now) > 0.0, "only what the app draws moves");
        assert!(desk.glue.own(DISPLAY, desk.now).iter().any(|r| r.contains(at)));
        for i in 1..12 {
            desk.show(page(1280, 720, 1000 + 9 * i, 1));
            is(format!("{lag} images late, the page {i}"), desk.at(id), (0, -9 * i))?;
        }
        assert_eq!(desk.glue.pause(DISPLAY, desk.now), 0.0, "the page moves");
        Ok(())
    });
}

/// Light and with a thick border, it comes out in each image where the thing was a bit before.
#[test]
fn what_is_drawn_over_a_thing_does_not_hide_where_it_goes() {
    let way = |i: u32| (150.0 + 4.0 * f64::from(i), 135.0, 50.0);
    let on = |thing: (f64, f64, f64)| {
        // The images are three times smaller than the desktop.
        let (r, k) = (around(thing), DISPLAY.w / 480.0);
        Shape::Box(Rect::new(r.x * k, r.y * k, r.w * k, r.h * k))
    };
    each(LAGS, |lag| {
        let Some(mut desk) = Desk::painted(scene(480, 270, Some(way(0))), lag) else { return Ok(()) };
        let id = desk.draw("a", on(way(0)), "stick=object fill=soft width=8 color=blue");
        for i in 0..=40 {
            desk.show(scene(480, 270, Some(way(i))));
            desk.run(2.0 * EVERY_MS);
            desk.at(id).ok_or(format!("{lag} images late, it blinks: {i}"))?;
        }
        let mark = desk.board.visible(desk.now).remove(0);
        if !is_around(&mark, way(40)) {
            return Err(format!("{lag} images late: {:?} and not {:?}", mark.placed(desk.now).subject(), on(way(40))));
        }
        // One that hides it all does not know where it goes: it stays.
        desk.board.clear(desk.now);
        let id = desk.draw("b", on(way(40)), "stick=object fill=yes");
        for i in 0..60 {
            desk.tick();
            desk.at(id).ok_or(format!("{lag} images late, all of it hidden, it blinks: {i}"))?;
        }
        Ok(())
    });
}

/// Each move of a mark is one more image, and in it another one can move: with nothing that moves below, all of them stop.
#[test]
fn several_marks_on_still_things_stop_moving() {
    each(LAGS, |lag| {
        let Some(mut desk) = Desk::painted(page(1280, 720, 1000, 1), lag) else { return Ok(()) };
        for (name, x) in [("a", 150.0), ("b", 400.0), ("c", 650.0)] {
            desk.draw(name, Shape::Box(Rect::new(x, 240.0, 120.0, 60.0)), "stick=object");
        }
        desk.run(2_000.0);
        let last = |desk: &Desk| desk.captures.0.lock().unwrap().as_ref().map(|(_, at)| *at);
        let before = last(&desk);
        desk.run(2_000.0);
        if last(&desk) == before { Ok(()) } else { Err(format!("{lag} images late, the last one was at {before:?} and then {:?}", last(&desk))) }
    });
}

#[test]
fn with_nothing_to_follow_no_image_is_kept() {
    let mut desk = Desk::bare(page(1280, 720, 1000, 1));
    let id = desk.draw("a", Shape::Circle { center: Point::new(460.0, 315.0), r: 40.0 }, "");
    desk.show(page(1280, 720, 1010, 1));
    is("the page".into(), desk.at(id), (0, -10)).unwrap();
    let is_kept = |desk: &Desk| {
        let image = Arc::new(page(1280, 720, 1020, 1));
        desk.glue.see(&image, DISPLAY, desk.now);
        Arc::strong_count(&image) > 1
    };
    assert!(is_kept(&desk));
    desk.board.clear(desk.now);
    desk.tick();
    assert!(!is_kept(&desk));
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
        for i in 0..130 {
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

/// A blank page with text in some parts of it: where each one is, where the corner of its text is, and what it says.
fn text(parts: &[(Rect, By, u32)]) -> Bgra {
    let mut image = blank(1280, 720);
    parts.iter().for_each(|(part, corner, what)| paint(&mut image, *part, *corner, *what));
    image
}

/// Its things go to the left, between two texts that are still.
fn carousel(x: i32) -> Bgra {
    let strip = (Rect::new(80.0, 260.0, 1100.0, 90.0), (80 - x, 260), 5);
    text(&[(Rect::new(80.0, 40.0, 1100.0, 180.0), (80, 40), 3), strip, (Rect::new(80.0, 560.0, 1100.0, 140.0), (80, 560), 4)])
}

/// What is below goes further down, as when a section opens or a line is added.
fn opened(down: i32) -> Bgra {
    let from = 360 + down;
    let below = (Rect::new(80.0, f64::from(from), 1100.0, f64::from(720 - from)), (80, from), 4);
    text(&[(Rect::new(80.0, 40.0, 1100.0, 160.0), (80, 40), 3), below])
}

/// A list that goes up, beside a column that is still.
fn list(up: i32) -> Bgra {
    text(&[(Rect::new(20.0, 40.0, 260.0, 200.0), (0, 40), 3), (Rect::new(420.0, 20.0, 840.0, 680.0), (400, 20 - up), 6)])
}

/// Two parts with something else each time, one at each side.
fn panels(what: i32) -> Bgra {
    let part = |x: i32, seed: i32| (Rect::new(f64::from(x), 200.0, 300.0, 300.0), (x - 30, 200), (seed + what) as u32);
    let still = |y: i32, seed: u32| (Rect::new(80.0, f64::from(y), 1100.0, 120.0), (80, y), seed);
    text(&[still(40, 3), part(60, 10), part(900, 50), still(560, 4)])
}

/// A page that goes by behind a panel that is still.
fn panel(up: i32) -> Bgra {
    let mut image = page(1280, 720, up, 9);
    let area = Rect::new(800.0, 300.0, 400.0, 300.0);
    fill(&mut image, area.inset(-2.0), [90, 90, 95]);
    paint(&mut image, area, (780, 300), 3);
    fill(&mut image, Rect::new(800.0, 400.0, 400.0, 200.0), [250; 3]);
    image
}

/// A page with nothing in its first lines, below a title that is always there: nothing says where one ends and the other begins.
fn titled(up: i32) -> Bgra {
    text(&[(Rect::new(80.0, 50.0, 1100.0, 670.0), (80, 200 - up), 4), (Rect::new(80.0, 10.0, 1100.0, 30.0), (80, 10), 3)])
}

/// A page with a gap below more lines that are always there. It goes back, and what was above the gap comes out.
fn goes_back(down: i32) -> Bgra {
    let view = Rect::new(80.0, 100.0, 1100.0, 620.0);
    let mut image = text(&[(view, (80, down - 200), 4)]);
    if let Some(gap) = Rect::new(80.0, 100.0 + f64::from(down), 1100.0, 220.0).intersection(&view) {
        fill(&mut image, gap, [250; 3]);
    }
    paint(&mut image, Rect::new(80.0, 10.0, 1100.0, 80.0), (80, 10), 3);
    image
}

/// A column of text in the middle of a page, and a name in its corner that is always there.
fn column(up: i32) -> Bgra {
    text(&[(Rect::new(400.0, 60.0, 500.0, 660.0), (380, 60 - up), 4), (Rect::new(20.0, 10.0, 130.0, 30.0), (0, 10), 3)])
}

/// The end of a page, beside a column that is always there.
fn end(up: i32) -> Bgra {
    let last = (Rect::new(420.0, 20.0, 840.0, f64::from(380 - up)), (400, 20 - up), 6);
    text(&[(Rect::new(20.0, 20.0, 260.0, 680.0), (0, 20), 3), last])
}

/// Below some lines that are always there, a part of a page goes to the left, and after six steps the page goes up.
fn strip(step: i32) -> Bgra {
    let (left, up) = (12 * step.min(6), 20 * (step - 6).max(0));
    let of = |x: i32, y: i32, w: f64, seed: u32| (Rect::new(80.0, f64::from(y - up), w, 80.0), (x, y - up), seed);
    text(&[(Rect::new(80.0, 10.0, 1100.0, 130.0), (80, 10), 3), of(80 - left, 240, 400.0, 5), of(80, 620, 1100.0, 4)])
}

/// Two columns of a wide page that goes to the left, below a title that is always there.
fn wide(left: i32) -> Bgra {
    let first = (Rect::new(80.0, 100.0, f64::from(400 - left), 600.0), (80 - left, 100), 4);
    let second = (Rect::new(f64::from(800 - left), 100.0, f64::from(380 + left), 600.0), (760 - left, 100), 5);
    text(&[(Rect::new(80.0, 10.0, 1100.0, 60.0), (80, 10), 3), first, second])
}

/// Nothing is in the place itself, and there are things that go and things that do not: it is with the ones that it is among.
#[test]
fn a_mark_on_a_blank_goes_only_with_what_it_is_on() {
    type Case = (&'static str, (f64, f64), fn(i32) -> Bgra, &'static [i32], (i32, i32));
    let cases: [Case; 19] = [
        ("a carousel above it", (500.0, 430.0), carousel, &[12, 24, 36, 48, 60, 72, 84, 96], (0, 0)),
        ("a strip above it, that is the nearest", (200.0, 400.0), strip, &[1, 2, 3, 4, 5, 6], (0, 0)),
        ("a strip beside it", (700.0, 255.0), strip, &[1, 2, 3, 4, 5, 6], (0, 0)),
        ("a strip above it, and then the page", (200.0, 400.0), strip, &[1, 2, 3, 4, 5, 6, 7, 8], (0, -40)),
        ("a strip beside it, and then the page", (700.0, 255.0), strip, &[1, 2, 3, 4, 5, 6, 7, 8], (0, -40)),
        ("a page that goes to the side", (600.0, 380.0), wide, &[30, 60, 90], (-90, 0)),
        ("what opens below it", (500.0, 230.0), opened, &[24], (0, 0)),
        ("what opens below it little by little", (500.0, 230.0), opened, &[12, 30, 60, 90, 120], (0, 0)),
        ("what opens below it and closes", (500.0, 230.0), opened, &[12, 60, 120, 60, 0], (0, 0)),
        ("a list beside it", (60.0, 420.0), list, &[24, 48, 72, 96, 120, 144], (0, 0)),
        ("two panels that change", (560.0, 320.0), panels, &[1, 2, 3], (0, 0)),
        ("the page behind its panel", (950.0, 480.0), panel, &[20, 40, 60, 80], (0, 0)),
        ("the page below a title", (500.0, 90.0), titled, &[10, 20, 30, 38], (0, -38)),
        ("the page goes back below some lines", (500.0, 130.0), goes_back, &[15, 30, 45, 60, 75, 90, 105, 120], (0, 120)),
        ("the page goes back, and only its margin is there", (42.0, 120.0), goes_back, &[15, 30, 45, 60, 75, 90, 105, 120], (0, 120)),
        ("the page at once below some lines", (500.0, 130.0), goes_back, &[120], (0, 120)),
        ("the margin of a page", (100.0, 400.0), column, &[25, 50, 75, 100], (0, -100)),
        ("the end of a page", (600.0, 470.0), end, &[30, 60, 90], (0, -90)),
        ("the end of a page at once", (600.0, 470.0), end, &[90], (0, -90)),
    ];
    each(cases.iter().flat_map(|case| [None, Some(1)].map(|lag| (case, lag))), |((name, at, page, steps, expected), lag)| {
        let desk = lag.map_or_else(|| Some(Desk::bare(page(0))), |lag| Desk::painted(page(0), lag));
        let Some(mut desk) = desk else { return Ok(()) };
        let id = desk.draw("a", Shape::Box(Rect::new(at.0, at.1, 90.0, 50.0)), "");
        desk.run(2_500.0);
        is(format!("{name}, before, painted {lag:?}"), desk.at(id), (0, 0))?;
        for step in *steps {
            desk.show(page(*step));
            desk.run(50.0);
        }
        desk.run(800.0);
        is(format!("{name}, painted {lag:?}"), desk.at(id), *expected)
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

/// A button in a wide gap, with lines of words that far above it and below it. `up`: how far the page has gone.
fn button(far: i32, up: i32) -> Bgra {
    let mut image = blank(1280, 720);
    let at = Rect::new(560.0, f64::from(340 - up), 160.0, 40.0);
    for (top, seed) in [(at.y as i32 - far - 100, 3), (at.max_y() as i32 + far, 4)] {
        paint(&mut image, Rect::new(80.0, f64::from(top), 1100.0, 100.0), (80, top), seed);
    }
    fill(&mut image, at, [200, 110, 30]);
    // Its letters.
    for i in 0..8 {
        fill(&mut image, Rect::new(590.0 + 12.0 * f64::from(i), at.y + 13.0, 6.0, f64::from(6 + i % 3 * 4)), [250; 3]);
    }
    image
}

const ON_BUTTON: Rect = Rect::new(552.0, 332.0, 176.0, 56.0);

/// Marks that let it be seen, but not as it is.
fn over_the_button() -> [(&'static str, Shape, &'static str); 4] {
    [
        ("a highlight", Shape::Highlight(ON_BUTTON), ""),
        ("a soft box", Shape::Box(ON_BUTTON), "fill=soft"),
        ("a soft circle that beats", Shape::Circle { center: ON_BUTTON.middle(), r: 50.0 }, "fill=soft anim=pulse"),
        ("a spotlight", Shape::Spotlight(ON_BUTTON), ""),
    ]
}

/// There is little else near the button to know it by.
#[test]
fn a_mark_goes_with_the_button_that_it_covers() {
    let cases = over_the_button().into_iter().flat_map(|figure| [20, 90].map(|far| (figure.clone(), far)));
    each(cases, |((name, shape, options), far)| {
        let Some(mut desk) = Desk::painted(button(far, 0), 1) else { return Ok(()) };
        let id = desk.draw("a", shape, options);
        desk.run(2_300.0);
        // As a browser goes with the wheel: less in each image.
        for up in [40, 75, 105, 130, 150, 166, 178, 186, 191, 194, 196, 196] {
            desk.show(button(far, up));
            let off = desk.at(id).map(|(_, y)| y + up);
            if off.is_none_or(|off| off.abs() > 4) {
                return Err(format!("{name}, words at {far}: {off:?} from it when the page is at {up}"));
            }
        }
        desk.run(700.0);
        is(format!("{name}, words at {far}"), desk.at(id), (0, -196))
    });
}

/// A guide waits for a click on something, and they go further down to read: it is still there, out of view. Only when there is another
/// page in its place does somebody have to look if they have done it some other way, and it was not the wheel: that does nothing else.
#[test]
fn what_goes_out_of_view_with_its_page_has_not_gone() {
    let alone = |up: i32| button(90, up);
    let by_a_log = |up: i32| {
        let mut image = gap(up);
        fill(&mut image, Rect::new(740.0, 0.0, 10.0, 720.0), [90, 90, 95]);
        paint(&mut image, Rect::new(750.0, 0.0, 530.0, 720.0), (740, -up / 2), 5);
        image
    };
    let cases: [(&str, fn(i32) -> Bgra, Shape, &[i32]); 6] = [
        ("a button, little by little", alone, Shape::Box(ON_BUTTON), &[60, 140, 230, 310, 370, 410, 430, 440]),
        ("a button, at once", alone, Shape::Box(ON_BUTTON), &[400]),
        ("words, at once, while a log beside them goes too", by_a_log, Shape::Box(box_at(Point::new(545.0, 205.0))), &[330]),
        ("a button that its mark covers", alone, Shape::Highlight(ON_BUTTON), &[60, 140, 230, 310, 370, 410, 430, 440]),
        ("words that go below the bar of a browser", gap, Shape::Box(box_at(WORDS)), &[90, 200, 310, 410, 490, 540, 560]),
        ("words that go below it at once", gap, Shape::Box(box_at(Point::new(545.0, 205.0))), &[200]),
    ];
    let ways = [(None, true), (None, false), (Some(1), true), (Some(1), false)];
    each(cases.iter().flat_map(|case| ways.map(|way| (case, way))), |((name, view, shape, ups), (lag, keys))| {
        let Some(mut desk) = awaits_a_click(view(0), shape, lag, keys) else { return Ok(()) };
        let what = |when: &str| format!("{name}, painted {lag:?}, with the keys {keys}, {when}");
        let has_to_look = |desk: &Desk, expected: bool, when: &str| {
            let is_so = desk.has_to_look();
            if is_so == expected { Ok(()) } else { Err(format!("{}: {is_so}, its mark at {:?}", what(when), desk.at(1))) }
        };
        ups.iter().for_each(|up| desk.show(view(*up)));
        desk.run(2_000.0);
        has_to_look(&desk, false, "out of view")?;
        desk.show(view(0));
        desk.run(300.0);
        is(what("back"), desk.at(1), (0, 0))?;
        has_to_look(&desk, true, "back")?;
        desk.show(page(1280, 720, 0, 7));
        desk.run(1_000.0);
        has_to_look(&desk, keys, "on another page")
    });
}

/// They press Return instead: there are some words where the button was, and what was below it goes up a bit. Or they press Delete on a
/// row of a list, and the ones that were below it take its room.
#[test]
fn what_is_missing_from_its_page_has_gone() {
    let sent = || {
        let mut image = button(90, 0);
        fill(&mut image, Rect::new(0.0, 330.0, 1280.0, 390.0), [250; 3]);
        paint(&mut image, Rect::new(560.0, 340.0, 160.0, 24.0), (520, 340), 5);
        paint(&mut image, Rect::new(80.0, 450.0, 1100.0, 100.0), (80, 450), 4);
        image
    };
    let list = |without: Option<i32>| {
        let mut image = blank(1280, 720);
        for (i, row) in (0..11).filter(|row| Some(*row) != without).enumerate() {
            let top = 100 + 50 * i as i32;
            paint(&mut image, Rect::new(80.0, f64::from(top), 1100.0, 24.0), (80, top), 11 + row as u32);
        }
        image
    };
    let row = Shape::Box(Rect::new(70.0, 245.0, 1120.0, 34.0));
    let cases = [("a button", Shape::Box(ON_BUTTON), button(90, 0), sent()), ("a row", row, list(None), list(Some(3)))];
    each(cases.iter().flat_map(|case| [None, Some(1)].map(|lag| (case, lag))), |((name, mark, before, after), lag)| {
        let Some(mut desk) = awaits_a_click(before.clone(), mark, lag, true) else { return Ok(()) };
        desk.show(after.clone());
        desk.run(2_000.0);
        if desk.has_to_look() { Ok(()) } else { Err(format!("{name}, painted {lag:?}: nobody looks, its mark at {:?}", desk.at(1))) }
    });
}

/// A guide marks a place and waits for a click on it, and they use the keys instead, or the wheel. `lag`: how many images late its mark
/// comes out in the captures, if it does.
fn awaits_a_click(page: Bgra, mark: &Shape, lag: Option<usize>, keys: bool) -> Option<Desk> {
    let mut desk = lag.map_or_else(|| Some(Desk::bare(page.clone())), |lag| Desk::painted(page.clone(), lag))?;
    desk.draw("step", mark.clone(), "");
    desk.board.ask_from(&Arc::new(Frame::from_capture(page, DISPLAY, desk.now)));
    desk.board.await_user(UserStep::Click(Some(mark.subject())), desk.now, desk.now);
    desk.run(1_000.0);
    desk.board.user_worked(keys, desk.now);
    Some(desk)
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

/// Whoever asks for a mark may do it a bit before what it is for is on the screen, whatever that is: it is not over it.
#[test]
fn what_comes_out_soon_after_a_mark_does_not_hide_it() {
    let with = |all: Rect, hole: f64| {
        let mut image = lines();
        fill(&mut image, all, [60; 3]);
        fill(&mut image, all.inset(hole), [250; 3]);
        image
    };
    let icon = with(Rect::new(630.0, 370.0, 20.0, 20.0), 5.0);
    let mut dialog = with(Rect::new(440.0, 230.0, 400.0, 300.0), 1.0);
    paint(&mut dialog, Rect::new(460.0, 250.0, 360.0, 50.0), (460, 250), 5);
    let cases = [("an icon", icon), ("a dialog", dialog)];
    each(cases.iter().flat_map(|case| [None, Some(1)].map(|lag| (case, lag))), |((name, image), lag)| {
        let desk = lag.map_or_else(|| Some(Desk::bare(lines())), |lag| Desk::painted(lines(), lag));
        let Some(mut desk) = desk else { return Ok(()) };
        let id = desk.draw("a", Shape::Circle { center: Point::new(640.0, 380.0), r: 20.0 }, "");
        desk.run(1_000.0);
        desk.show(image.clone());
        desk.run(200.0);
        is(format!("{name}, painted {lag:?}"), desk.at(id), (0, 0))?;
        desk.run(2_300.0);
        is(format!("{name}, painted {lag:?}, later"), desk.at(id), (0, 0))?;
        desk.show(lines());
        desk.run(1_500.0);
        desk.at(id).map_or(Ok(()), |at| Err(format!("{name}, painted {lag:?}, once it goes away: {at:?}")))
    });
}

/// Something as little as an icon does not say where it goes, as there is too little of it, but it says if it is still there.
#[test]
fn a_mark_on_something_little_goes_away_with_it() {
    // A square of that size on an image, and with a hole.
    let with = |mut image: Bgra, at: Point, (w, h): (f64, f64)| {
        fill(&mut image, Rect::new(at.x - w / 2.0, at.y - h / 2.0, w, h), [60; 3]);
        image
    };
    let hole = |mut image: Bgra, size: f64| {
        fill(&mut image, Rect::new(640.0 - size / 2.0, 380.0 - size / 2.0, size, size), [250; 3]);
        image
    };
    let (middle, there, dot) = (Point::new(640.0, 380.0), Some((0, 0)), (6.0, 6.0));
    let around = |center: Point, r: f64| Shape::Circle { center, r };
    let (icon, none) = (with(lines(), middle, (16.0, 16.0)), lines());
    let (empty, point) = (hole(icon.clone(), 12.0), with(lines(), middle, dot));
    let (page, further, without) = (with(gap(0), GAP, dot), with(gap(40), Point::new(GAP.x, GAP.y - 40.0), dot), gap(40));
    // Something else changes while it is off.
    let off = with(lines(), Point::new(900.0, 380.0), dot);
    let cursor = with(lines(), middle, (2.0, 24.0));
    // What is at the border of the place may be of something else.
    let beside = with(lines(), Point::new(622.0, 380.0), (8.0, 8.0));
    // What there is, for how long, and where the mark is by then. It is drawn at the beginning.
    type Scene<'a> = (&'a str, Shape, Vec<(&'a Bgra, f64, Option<(i32, i32)>)>);
    let scenes: [Scene; 11] = [
        ("it goes away, and comes back", around(middle, 20.0), vec![(&icon, 2_500.0, there), (&none, 1_500.0, None), (&icon, 200.0, there)]),
        ("it comes out later", around(middle, 20.0), vec![(&none, 1_000.0, there), (&icon, 2_500.0, there), (&none, 1_500.0, None)]),
        ("it is only there for a moment", around(middle, 20.0), vec![(&none, 500.0, there), (&icon, 500.0, there), (&none, 1_500.0, there)]),
        ("a page takes it", around(GAP, 20.0), vec![(&page, 2_500.0, there), (&further, 500.0, Some((0, -40))), (&without, 1_500.0, None)]),
        ("another one comes instead", around(middle, 20.0), vec![(&empty, 2_500.0, there), (&point, 1_500.0, there)]),
        ("a light that goes on and off", around(middle, 20.0), vec![
            (&icon, 2_500.0, there),
            (&none, 400.0, there),
            (&off, 200.0, there),
            (&icon, 600.0, there),
        ]),
        ("what is around it is below its mark", around(middle, 13.0), vec![(&icon, 2_500.0, there), (&icon, 1_500.0, there)]),
        ("almost all of it is below its mark", around(middle, 10.0), vec![(&empty, 2_500.0, there), (&empty, 1_500.0, there)]),
        ("the cursor of a text", around(middle, 20.0), vec![(&cursor, 2_500.0, there), (&none, 1_500.0, there)]),
        ("one of the things of a big place", Shape::Box(VIEW.inset(100.0)), vec![(&icon, 2_500.0, there), (&none, 1_500.0, there)]),
        ("beside something else", around(middle, 20.0), vec![(&beside, 2_500.0, there), (&none, 1_500.0, there)]),
    ];
    each(scenes.iter().flat_map(|scene| [None, Some(1)].map(|lag| (scene, lag))), |((name, mark, steps), lag)| {
        let first = steps[0].0.clone();
        let desk = lag.map_or_else(|| Some(Desk::bare(first.clone())), |lag| Desk::painted(first.clone(), lag));
        let Some(mut desk) = desk else { return Ok(()) };
        let id = desk.draw("a", mark.clone(), "");
        for (step, (image, ms, expected)) in steps.iter().enumerate() {
            desk.show((*image).clone());
            desk.run(*ms);
            let at = desk.at(id);
            if at != *expected {
                return Err(format!("{name}, painted {lag:?}, step {step}: {at:?} and not {expected:?}"));
            }
        }
        Ok(())
    });
}

/// It is there, or a pixel from there: the side of something flat looks the same one pixel further.
fn is_about(what: String, at: Option<(i32, i32)>, (x, y): (i32, i32)) -> Result<(), String> {
    let is_near = |at: (i32, i32)| (at.0 - x).abs() <= 1 && (at.1 - y).abs() <= 1;
    is(what, if at.is_some_and(is_near) { Some((x, y)) } else { at }, (x, y))
}

/// The step was a click on that place, and they have clicked there.
fn is_step_done(desk: &Desk, at: Point) -> bool {
    desk.board.user_clicked(Some(at), desk.now);
    desk.board.user_done(desk.now) == Some(Progress::Clicked)
}

/// Some letters, 9 pixels each one, other ones for each number.
fn written(image: &mut Bgra, (x, y): (f64, f64), letters: u32, what: u32, ink: u8) {
    for letter in 0..letters {
        let bits = (what * 977 + letter).wrapping_mul(0x9E37_79B1) >> 20;
        for part in (0..9).filter(|part| bits >> part & 1 == 1) {
            let (across, down) = (f64::from(part % 3), f64::from(part / 3));
            fill(image, Rect::new(x + 9.0 * f64::from(letter) + 2.0 * across, y + 4.0 * down, 2.0, 4.0), [ink; 3]);
        }
    }
}

/// How far each card of a page is from the next one: two of them do not fit on the screen.
pub(super) const APART: f64 = 560.0;

/// A page of cards, as those of a shop or a wall of posts, that far up. Each one has its own name and text, and the same buttons as the
/// others. `wide`: how wide the last one is. `first`: which card is at the top.
pub(super) fn cards(up: f64, wide: f64, first: u32) -> Bgra {
    let mut image = Bgra::filled(1280, 720, 236, 236, 236);
    let text = |image: &mut Bgra, r: Rect, seed: u32| {
        if let Some(seen) = r.intersection(&DISPLAY) {
            paint(image, seen, (290, r.y as i32), seed);
        }
    };
    for card in 0..4 {
        let y = 30.0 + APART * f64::from(card) - up;
        fill(&mut image, Rect::new(300.0, y, 680.0, 520.0), [250; 3]);
        text(&mut image, Rect::new(320.0, y + 16.0, 640.0, 380.0), 10 + first + card);
        text(&mut image, Rect::new(320.0, y + 400.0, 220.0, 48.0), 3);
        for (x, w, ground, ink) in [(320.0, 90.0, [225; 3], 40), (460.0, 110.0, [225; 3], 40), (600.0, wide, [60, 60, 210], 255)] {
            fill(&mut image, Rect::new(x, y + 466.0, w, 32.0), ground);
            written(&mut image, (x + 14.0, y + 476.0), (w as u32 - 28) / 9, x as u32, ink);
        }
    }
    image
}

/// The last button of the first card, if the page is not up.
pub(super) fn last_button(wide: f64) -> Rect {
    Rect::new(600.0, 496.0, wide, 32.0)
}

/// The bar of the browser, that is always over the page.
fn browser(mut image: Bgra) -> Bgra {
    fill(&mut image, Rect::new(0.0, 0.0, 1280.0, 57.0), [255; 3]);
    written(&mut image, (16.0, 22.0), 118, 5, 40);
    image
}

/// The same with almost all of it white, as in many pages: a title and two lines at the top of each card, a smooth picture, and the
/// buttons, far from what says which one it is.
fn airy_cards(up: f64) -> Bgra {
    let mut image = Bgra::filled(1280, 720, 236, 236, 236);
    for card in 0..4 {
        let y = 86.0 + APART * f64::from(card) - up;
        fill(&mut image, Rect::new(293.0, y, 680.0, 520.0), [255; 3]);
        for (line, letters) in [(22, 20), (55, 68), (79, 46)] {
            written(&mut image, (313.0, y + f64::from(line)), letters, 10 * card + line, 30);
        }
        for i in 0..160 {
            let light = (50 + 25 * (card % 3) + 3 * i / 4) as u8;
            fill(&mut image, Rect::new(313.0 + 4.0 * f64::from(i), y + 180.0, 4.0, 210.0), [light; 3]);
        }
        written(&mut image, (313.0, y + 404.0), 25, 3, 120);
        for (x, w, ground, ink) in [(313.0, 73.0, [243; 3], 30), (400.0, 89.0, [243; 3], 30), (503.0, 88.0, [40, 40, 198], 255)] {
            fill(&mut image, Rect::new(x, y + 436.0, w, 33.0), [180; 3]);
            fill(&mut image, Rect::new(x + 1.0, y + 437.0, w - 2.0, 31.0), ground);
            written(&mut image, (x + 14.0, y + 447.0), (w as u32 - 28) / 9, x as u32, ink);
        }
    }
    browser(image)
}

/// Where a mark is from where the model drew it, if the screen was as `then` in the image that it saw, and by the time that it draws it is
/// as `now`.
fn late(then: Bgra, now: Bgra, on: Rect) -> Option<(i32, i32)> {
    let mut desk = Desk::bare(then.clone());
    desk.run(200.0);
    let seen = Seen { image: Arc::new(then), at: desk.now, display: DISPLAY, cover: None };
    desk.run(500.0);
    desk.show(now);
    desk.run(1_500.0);
    let style = Style { stay: Some(600_000.0), ..Style::default() };
    let id = desk.board.draw(Some("a"), Shape::Box(on.inset(-6.0)), Extra { style, seen: Some(seen), ..Extra::default() }, desk.now);
    desk.run(1_500.0);
    desk.at(id)
}

/// «Press here», and they turn the wheel: the button goes out of view, and the one of the next card comes in. A click on that one is not
/// the step done.
#[test]
fn a_mark_does_not_go_to_the_same_button_of_another_card() {
    type Page = fn(f64) -> Bgra;
    let pages: [(&str, Page, Rect); 3] = [
        ("a little button", |up| cards(up, 80.0, 0), last_button(80.0)),
        ("a big button", |up| cards(up, 160.0, 0), last_button(160.0)),
        ("a lot of white", airy_cards, Rect::new(503.0, 522.0, 88.0, 33.0)),
    ];
    // At once, the next one can come very close to where this one was.
    let at_once = [494.0, 520.0, 545.0, 580.0, 600.0].map(|all| ("at once", all, all));
    let ways = [("the wheel, softly", 24.0, 600.0), ("notches of the wheel", 60.0, 600.0)].into_iter().chain(at_once);
    each(ways.flat_map(|way| pages.iter().map(move |page| (page, way))), |((name, page, on), (way, notch, all))| {
        let mut desk = Desk::bare(page(0.0));
        let id = desk.draw("a", Shape::Box(on.inset(-6.0)), "");
        desk.run(1_500.0);
        desk.board.await_user(UserStep::Click(Some(*on)), desk.now, desk.now);
        for i in 1..=(all / notch) as i32 {
            desk.show(page(notch * f64::from(i)));
            desk.run(32.0);
        }
        desk.run(1_500.0);
        let name = format!("{name}, {all} {way}");
        // Some of it can still be in view, at the top.
        desk.at(id).map_or(Ok(()), |at| is_about(name.clone(), Some(at), (0, -all as i32)))?;
        let another = Point::new(on.middle().x, on.middle().y + APART - all);
        let is_done = !on.inset(-6.0).contains(another) && is_step_done(&desk, another);
        if is_done { Err(format!("{name}: a click on the one of another card is the step done")) } else { Ok(()) }
    });
}

/// With the notches of a real wheel, what says which card it is has already gone out of view in the last image with its button, and the one
/// of the next card comes in at once.
#[test]
fn a_mark_does_not_go_to_the_next_card_when_the_title_of_its_own_has_gone() {
    let on = Rect::new(503.0, 522.0, 88.0, 33.0);
    each([(100.0, 5), (120.0, 5), (170.0, 3)], |(notch, all)| {
        let mut desk = Desk::bare(airy_cards(0.0));
        let id = desk.draw("a", Shape::Box(on.inset(-6.0)), "");
        desk.run(1_500.0);
        desk.board.await_user(UserStep::Click(Some(on)), desk.now, desk.now);
        for i in 1..=all {
            desk.show(airy_cards(notch * f64::from(i)));
            desk.run(32.0);
        }
        desk.run(1_500.0);
        let next = Point::new(on.middle().x, on.middle().y + APART - notch * f64::from(all));
        match desk.at(id) {
            Some(at) => Err(format!("{all} notches of {notch}: it is still seen, at {at:?}")),
            None if is_step_done(&desk, next) => Err(format!("{all} notches of {notch}: a click on the next one is the step done")),
            None => Ok(()),
        }
    });
}

/// «Press here» in a shop, with the screen at 175 %: the wheel takes the button of a product under the bar of the browser, and the one of the
/// product below, with another name and another price, is not that one.
#[test]
fn a_mark_does_not_go_to_the_next_product_when_its_own_goes_under_the_bar() {
    const PER: f64 = 1.75;
    const NAMES: [&str; 16] = [
        "Garden plan", "Summer bill", "Letter notes", "Music Lisbon", "Rent form", "List recipe", "Bank photo", "Car report", "Trip year",
        "School plan", "Bread bill", "Tax notes", "Garden Lisbon", "Summer form", "Letter recipe", "Music photo",
    ];
    let Ok(fonts) = Fonts::load() else { return };
    let px = |r: Rect| Rect::new((r.x * PER).round(), (r.y * PER).round(), (r.w * PER).round(), (r.h * PER).round());
    let button = |i: usize| Rect::new(34.0 + 310.0 * (i % 4) as f64, 277.0 + 260.0 * (i / 4) as f64, 98.0, 32.0);
    let shop = |up: f64| {
        let mut image = Bgra::filled(2240, 1260, 24, 24, 24);
        let say = |image: &mut Bgra, x: f64, y: f64, em: f64, text: &str, ink: u8| {
            let mut canvas = Canvas::over(2240, 1260, &mut image.data[..]);
            fonts.say(&mut canvas, em * PER, Point::new((x * PER).round(), (y * PER).round()), text, [ink; 3]);
        };
        for (i, name) in NAMES.iter().enumerate() {
            let (x, y) = (button(i).x, button(i).y - up);
            fill(&mut image, px(Rect::new(x - 14.0, y - 200.0, 296.0, 246.0)), [36; 3]);
            say(&mut image, x, y - 44.0, 14.0, name, 225);
            say(&mut image, x, y - 18.0, 13.0, &format!("{}.95", 9 + (i * 7 + 9) % 80), 130);
            fill(&mut image, px(Rect::new(x, y, 98.0, 32.0)), [190, 90, 30]);
            say(&mut image, x + 15.0, y + 20.0, 13.0, "Download", 255);
        }
        fill(&mut image, px(Rect::new(0.0, 0.0, 1280.0, 57.0)), [48; 3]);
        say(&mut image, 20.0, 34.0, 14.0, "https://shop.example/list?page=1        Home   Offers   Help", 225);
        image
    };
    let mut desk = Desk::bare(shop(0.0));
    let ids = [4, 5].map(|i| desk.draw(&format!("m{i}"), Shape::Box(button(i).inset(-6.0)), ""));
    desk.run(1_000.0);
    desk.board.await_user(UserStep::Click(Some(button(4))), desk.now, desk.now);
    for i in 1..=5 {
        desk.show(shop(100.0 * f64::from(i)));
        desk.run(32.0);
    }
    desk.run(1_000.0);
    let next = Point::new(button(8).middle().x, button(8).middle().y - 500.0);
    assert_eq!(ids.map(|id| desk.at(id)), [None; 2], "a click on the next one is the step done: {}", is_step_done(&desk, next));
}

/// The page goes while the model thinks, and the button that it means is still in view, further up.
#[test]
fn a_mark_that_comes_late_is_not_for_the_same_button_of_another_card() {
    let cases = [
        ("a little button", cards(0.0, 80.0, 0), cards(400.0, 80.0, 0), last_button(80.0)),
        ("a big button", cards(0.0, 160.0, 0), cards(400.0, 160.0, 0), last_button(160.0)),
        ("a lot of white", airy_cards(0.0), airy_cards(400.0), Rect::new(503.0, 522.0, 88.0, 33.0)),
    ];
    each(cases, |(name, then, now, on)| is_about(name.into(), late(then, now, on), (0, -400)));
}

/// A list where each one has its name at the left and, far from it, a button that is the same in all of them.
fn table(numbers: std::ops::Range<u32>) -> Bgra {
    let mut image = blank(1280, 720);
    for (i, number) in (0..).zip(numbers) {
        let y = 40.0 + 48.0 * f64::from(i);
        paint(&mut image, Rect::new(300.0, y, 420.0, 40.0), (290, y as i32 + 12), number);
        fill(&mut image, Rect::new(860.0, y + 8.0, 80.0, 28.0), [60, 60, 210]);
        fill(&mut image, Rect::new(876.0, y + 18.0, 48.0, 8.0), [250; 3]);
    }
    image
}

/// The same in all the width of a page: from the name to the button there are 750 pixels.
fn airy_table(numbers: std::ops::Range<u32>) -> Bgra {
    let mut image = Bgra::filled(1280, 720, 255, 255, 255);
    for (i, number) in (0..).zip(numbers) {
        let y = 56.0 + 53.0 * f64::from(i);
        written(&mut image, (60.0, y + 20.0), 12 + number % 5, number, 30);
        fill(&mut image, Rect::new(0.0, y + 52.0, 1280.0, 1.0), [225; 3]);
        fill(&mut image, Rect::new(974.0, y + 12.0, 86.0, 29.0), [40, 40, 198]);
        written(&mut image, (986.0, y + 20.0), 7, 52, 255);
    }
    browser(image)
}

/// Each one is high: its name is at the top of it, and the button is further down.
fn tall_table(numbers: std::ops::Range<u32>) -> Bgra {
    let mut image = Bgra::filled(1280, 720, 255, 255, 255);
    for (i, number) in (0..7).zip(numbers) {
        let y = 56.0 + 96.0 * f64::from(i);
        written(&mut image, (60.0, y + 14.0), 12 + number % 5, number, 30);
        fill(&mut image, Rect::new(0.0, y + 95.0, 1280.0, 1.0), [225; 3]);
        fill(&mut image, Rect::new(974.0, y + 56.0, 86.0, 29.0), [40, 40, 198]);
        written(&mut image, (986.0, y + 64.0), 7, 52, 255);
    }
    browser(image)
}

/// «Press here» on the button of the fourth one. Another one comes in at the top, or the first one goes, and in its place there is the
/// button of another one.
#[test]
fn a_mark_on_a_button_goes_with_its_row_when_another_one_comes_in_above() {
    type List = fn(std::ops::Range<u32>) -> Bgra;
    let lists: [(&str, List, Rect, i32); 2] = [
        ("its name is close", table, Rect::new(860.0, 192.0, 80.0, 28.0), 48),
        ("its name is at the other side", airy_table, Rect::new(974.0, 227.0, 86.0, 29.0), 53),
    ];
    let ways = [("one comes in", 1..13, 1), ("the first one goes", 3..15, -1)];
    each(lists.iter().flat_map(|list| ways.iter().map(move |way| (list, way))), |((name, list, on, high), (way, now, down))| {
        let (name, its) = (format!("{name}, {way}"), (0, high * down));
        let mut desk = Desk::bare(list(2..14));
        let id = desk.draw("a", Shape::Box(on.inset(-6.0)), "");
        desk.run(1_500.0);
        desk.board.await_user(UserStep::Click(Some(*on)), desk.now, desk.now);
        desk.show(list(now.clone()));
        desk.run(1_500.0);
        is_about(name.clone(), desk.at(id), its)?;
        if is_step_done(&desk, on.middle()) {
            return Err(format!("{name}: a click on the one of another row is the step done"));
        }
        is_about(format!("{name}, while the model thinks"), late(list(2..14), list(now.clone()), *on), its)
    });
}

/// The same button is in all the rows, and what changes at its side is not that another row has come: the mark stays on it.
#[test]
fn a_mark_on_a_button_stays_in_its_row_whatever_changes_at_its_height() {
    let lit = |image: &mut Bgra, at: Rect, is_chosen: bool| {
        for y in at.y as usize..at.max_y() as usize {
            for p in image.data[4 * 1280 * y..][..4 * 1080].chunks_exact_mut(4) {
                if is_chosen {
                    p[..3].iter_mut().for_each(|c| *c = 255 - *c);
                } else if p[0].min(p[1]).min(p[2]) > 235 {
                    p[..3].copy_from_slice(&[250, 238, 226]);
                }
            }
        }
    };
    let film = |image: &mut Bgra, step: i32| paint(image, Rect::new(1090.0, 100.0, 180.0, 260.0), (900 - 7 * step, 100), 100 + step as u32);
    type Change<'a> = (&'a str, &'a (dyn Fn(&mut Bgra, Rect, i32) + Sync));
    let changes: [Change; 6] = [
        ("a film", &|image, _, step| film(image, step)),
        ("a film that begins later", &|image, _, step| {
            if step > 9 {
                film(image, step);
            }
        }),
        ("its row is lit", &|image, row, step| {
            if (10..60).contains(&step) {
                lit(image, row, false);
            }
        }),
        ("its row is chosen", &|image, row, step| {
            if (10..60).contains(&step) {
                lit(image, row, true);
            }
        }),
        ("each row is lit in its turn", &|image, row, step| {
            lit(image, Rect { y: row.y + row.h * f64::from(step / 6 % 5 - 2), ..row }, false);
        }),
        // It was as in the other ones, and now it is another one.
        ("its state changes", &|image, row, step| {
            let line = if row.h > 90.0 { 64.0 } else { 18.0 };
            for (i, y) in (0..12).map(|i| (i, row.y + row.h * f64::from(i - 3) + line)).filter(|(_, y)| *y < 700.0) {
                let is_done = i == 3 && step > 9;
                written(image, (760.0, y), 8, 3 + u32::from(is_done), 30);
            }
        }),
    ];
    type List = fn(std::ops::Range<u32>) -> Bgra;
    let lists: [(&str, List, Rect, Rect); 3] = [
        ("its name is close", table, Rect::new(860.0, 192.0, 80.0, 28.0), Rect::new(0.0, 182.0, 1080.0, 48.0)),
        ("its name is at the other side", airy_table, Rect::new(974.0, 227.0, 86.0, 29.0), Rect::new(0.0, 215.0, 1080.0, 53.0)),
        ("its name is in another line", tall_table, Rect::new(974.0, 400.0, 86.0, 29.0), Rect::new(0.0, 344.0, 1080.0, 96.0)),
    ];
    each(lists.iter().flat_map(|list| changes.iter().map(move |change| (list, change))), |((name, list, on, row), (what, change))| {
        let at = |step: i32| {
            let mut image = list(2..14);
            change(&mut image, *row, step);
            // Something always changes.
            written(&mut image, (1_180.0, 690.0), 5, step as u32, 30);
            image
        };
        let mut desk = Desk::bare(at(0));
        let id = desk.draw("a", Shape::Box(on.inset(-6.0)), "");
        for step in 1..=90 {
            desk.show(at(step));
            desk.run(32.0);
            // If the button itself looks another way, it may not be known.
            let is_away = desk.at(id).is_none() && *what == "its row is chosen";
            if !is_away {
                is_about(format!("{name}, {what}, image {step}"), desk.at(id), (0, 0))?;
            }
        }
        Ok(())
    });
}

/// A window with a list over the desktop, with the screen at 150 %. `at`: where it is, in points. `name`: what is written in each row.
fn window_with_a_list(fonts: &Fonts, per: f64, at: Point, name: &dyn Fn(usize) -> String) -> Bgra {
    let (w, h) = ((1280.0 * per) as u32, (720.0 * per) as u32);
    let mut image = page(w, h, 0, 77);
    let on = |image: &mut Bgra, r: Rect, color: [u8; 3]| {
        fill(image, Rect::new((at.x + r.x) * per, (at.y + r.y) * per, r.w * per, r.h * per), color);
    };
    let say = |image: &mut Bgra, (x, y): (f64, f64), em: f64, text: &str, ink: u8| {
        let mut canvas = Canvas::over(w as usize, h as usize, &mut image.data[..]);
        fonts.say(&mut canvas, em * per, Point::new((at.x + x) * per, (at.y + y) * per), text, [ink; 3]);
    };
    on(&mut image, Rect::new(0.0, 0.0, 760.0, 560.0), [255; 3]);
    on(&mut image, Rect::new(0.0, 0.0, 760.0, 44.0), [225; 3]);
    say(&mut image, (16.0, 28.0), 14.0, "Files", 40);
    for i in 0..10 {
        let line = 50.0 + ROW * i as f64;
        say(&mut image, (30.0, line + 29.0), 15.0, &name(i), 30);
        on(&mut image, button_of(i), [200, 100, 20]);
        say(&mut image, (619.0, line + 29.0), 14.0, "Download", 255);
    }
    image
}

const ROW: f64 = 48.0;

/// Where the button of a row is in that window, in points.
fn button_of(row: usize) -> Rect {
    Rect::new(600.0, 59.0 + ROW * row as f64, 104.0, 30.0)
}

/// What was beside a window is under it when it is dragged: what is missing for that does not say that a button is the one of another row.
#[test]
fn the_marks_on_a_list_go_with_its_window_when_it_is_dragged() {
    const NAMES: [&str; 7] = [
        "Sales report.docx",
        "Budget for next year.xlsx",
        "Photo of the beach.jpg",
        "Rent contract.pdf",
        "Notes of the meeting.txt",
        "Electricity bill.pdf",
        "Shopping list.txt",
    ];
    let Ok(fonts) = Fonts::load() else { return };
    // The scale of the screen, how far from one image to the next one, in points, how many times, and how long each image stays.
    let ways = [
        // The letters are not what they were.
        ("between two pixels every other time", 1.5, (14.0, 5.0), 12, 16.0),
        ("by whole pixels", 1.5, (14.0, 16.0 / 3.0), 12, 16.0),
        ("by whole pixels, to the left and up", 1.5, (-26.0 / 3.0, -4.0), 12, 16.0),
        ("in bunches", 1.5, (16.0, 38.0 / 3.0), 6, 60.0),
        ("at once", 1.5, (220.0, 152.0 / 3.0), 1, 16.0),
        ("a little, between two pixels almost every time", 1.25, (5.0, 3.0), 12, 16.0),
    ];
    each(ways, |(way, per, (x, y), steps, every)| {
        let at = |step: i32| Point::new(200.0 + x * f64::from(step), 60.0 + y * f64::from(step));
        let window = |step: i32| window_with_a_list(&fonts, per, at(step), &|i| format!("{} {i}", NAMES[i * 5 % 7]));
        let mut desk = Desk::bare(window(0));
        let on = |i: usize| Rect { x: at(0).x + button_of(i).x, y: at(0).y + button_of(i).y, ..button_of(i) };
        let ids = [4, 6, 8].map(|i| (i, desk.draw(&format!("m{i}"), Shape::Box(on(i).inset(-6.0)), "")));
        desk.run(1_000.0);
        for step in 1..=steps {
            desk.show(window(step));
            desk.run(every);
        }
        desk.run(800.0);
        let to = ((x * f64::from(steps)).round() as i32, (y * f64::from(steps)).round() as i32);
        ids.iter().try_for_each(|(i, id)| is_about(format!("{way}, row {i}"), desk.at(*id), to))
    });
}

/// Where the marks on those rows are once their window, which has gone down by those steps and out of view, is there again, `back` from where it was.
/// None: there are no fonts here.
fn once_it_is_back(per: f64, at: Point, rows: &[usize], steps: &[f64], back: (i32, i32)) -> Option<Vec<Option<(i32, i32)>>> {
    const NAMES: [&str; 10] = [
        "Sales report.docx",
        "Budget for next year.xlsx",
        "Photo of the beach.jpg",
        "Rent contract.pdf",
        "Notes of the meeting.txt",
        "Electricity bill.pdf",
        "Shopping list.txt",
        "Holiday plan.docx",
        "Recipe of the cake.pdf",
        "Insurance of the car.pdf",
    ];
    let fonts = Fonts::load().ok()?;
    let window = |x: f64, y: f64| window_with_a_list(&fonts, per, Point::new(at.x + x, at.y + y), &|row| NAMES[row].into());
    let on = |row: usize| Rect { x: at.x + button_of(row).x, y: at.y + button_of(row).y, ..button_of(row) };
    let mut desk = Desk::bare(window(0.0, 0.0));
    desk.run(200.0);
    let ids: Vec<u64> = rows.iter().map(|row| desk.draw(&format!("row{row}"), Shape::Box(on(*row).inset(-6.0)), "")).collect();
    desk.run(900.0);
    steps.iter().for_each(|down| desk.show(window(0.0, *down)));
    desk.show(page((1280.0 * per) as u32, (720.0 * per) as u32, 0, 77));
    desk.run(400.0);
    desk.show(window(f64::from(back.0), f64::from(back.1)));
    desk.run(1_200.0);
    Some(ids.iter().map(|id| desk.at(*id)).collect())
}

/// By the edge of a window, what is beside it on the way out can be what was behind: the mark still knows what there was when it was drawn.
#[test]
fn the_marks_on_a_window_come_back_with_it() {
    let Some(marks) = once_it_is_back(1.5, Point::new(180.0, 60.0), &[0, 2, 4], &[180.0, 360.0, 540.0], (0, 0)) else { return };
    assert_eq!(marks, [Some((0, 0)); 3], "all is as when they were drawn");
    // As a dialog that is closed and opened again.
    let marks = once_it_is_back(1.0, Point::new(250.0, 90.0), &[0], &[], (-40, 30)).unwrap();
    assert_eq!(marks, [Some((-40, 30))]);
}

/// A list as wide as the page, `up` pixels further up: each row has its title at the top left and its button at the bottom right.
fn with_the_title_above(fonts: &Fonts, up: i32) -> Bgra {
    let mut image = Bgra::filled(1280, 720, 255, 255, 255);
    let say = |image: &mut Bgra, at: Point, em: f64, text: &str, ink: u8| {
        fonts.say(&mut Canvas::over(1280, 720, &mut image.data[..]), em, at, text, [ink; 3]);
    };
    const TITLES: [&str; 12] = [
        "Sales report",
        "Budget for next year",
        "Photo of the beach",
        "Rent contract",
        "Notes of the meeting",
        "Electricity bill",
        "Shopping list",
        "Holiday plan",
        "Recipe of the cake",
        "Insurance of the car",
        "Letter to the bank",
        "Guests of the wedding",
    ];
    for (row, title) in TITLES.iter().enumerate() {
        let line = 90.0 + 84.0 * row as f64 - f64::from(up);
        fill(&mut image, Rect::new(60.0, line, 1160.0, 1.0), [225; 3]);
        say(&mut image, Point::new(70.0, line + 26.0), 17.0, title, 30);
        say(&mut image, Point::new(70.0, line + 50.0), 13.0, "Shared with you", 110);
        fill(&mut image, Rect::new(1090.0, line + 42.0, 110.0, 30.0), [60, 60, 200]);
        say(&mut image, Point::new(1121.0, line + 62.0), 14.0, "Delete", 255);
    }
    fill(&mut image, Rect::new(0.0, 0.0, 1280.0, 64.0), [40, 44, 52]);
    image
}

/// With a step of more than half a row, the button of the next one is closer to where this one was than itself, and nothing close by tells one from the
/// other. The page does: it has gone the other way.
#[test]
fn a_mark_does_not_go_to_the_button_of_the_next_row_while_its_own_is_in_view() {
    let Ok(fonts) = Fonts::load() else { return };
    each([50, 60, 100, 126], |up| {
        [("all at once", vec![up]), ("and back", vec![up, 0])].into_iter().try_for_each(|(name, steps)| {
            let mut desk = Desk::bare(with_the_title_above(&fonts, 0));
            desk.run(200.0);
            let id = desk.draw("delete", Shape::Box(Rect::new(1084.0, 90.0 + 84.0 * 4.0 + 36.0, 122.0, 42.0)), "");
            desk.run(900.0);
            for step in &steps {
                desk.show(with_the_title_above(&fonts, *step));
                desk.run(1_200.0);
            }
            is(format!("{up} pixels {name}"), desk.at(id), (0, -steps[steps.len() - 1]))
        })
    });
}

/// Between two images of a list with all its rows as far apart, the page can also look as if it had gone to the next row.
#[test]
fn a_page_that_goes_down_and_comes_back_leaves_each_mark_on_the_button_of_its_row() {
    let Ok(fonts) = Fonts::load() else { return };
    each([36, 78, 120, 156, 162, 198, 240, 246, 318, 402], |up| {
        let mut desk = Desk::bare(with_the_title_above(&fonts, 0));
        desk.run(200.0);
        let on = |row: f64| Shape::Box(Rect::new(1084.0, 90.0 + 84.0 * row + 36.0, 122.0, 42.0));
        let ids = [1.0, 4.0, 6.0].map(|row| (row, desk.draw(&format!("row {row}"), on(row), "")));
        desk.run(700.0);
        for step in [up, 0] {
            desk.show(with_the_title_above(&fonts, step));
            desk.run(200.0);
        }
        desk.run(800.0);
        ids.into_iter().try_for_each(|(row, id)| is(format!("{up} pixels, row {row}"), desk.at(id), (0, 0)))
    });
}

/// Where nothing in the rows says which one is which, no other one can be clearly the one that has gone with its window.
#[test]
fn with_the_same_words_in_every_row_a_window_has_not_gone_to_another_one() {
    let Ok(fonts) = Fonts::load() else { return };
    let window = |at: Point| window_with_a_list(&fonts, 1.5, at, &|_| "To be reviewed".into());
    let from = Point::new(200.0, 60.0);
    let before = window(from);
    // In pixels.
    each([(21, 8), (-13, -6), (40, 13), (47, 25), (60, -30), (330, 76)], |by| {
        let after = window(Point::new(from.x + f64::from(by.0) / 1.5, from.y + f64::from(by.1) / 1.5));
        [2, 4, 6].iter().try_for_each(|i| {
            let on = button_of(*i);
            let on = Rect::new((from.x + on.x) * 1.5, (from.y + on.y) * 1.5, on.w * 1.5, on.h * 1.5);
            let window = Window::of(&before, &after, &[], on, 1.5);
            let its_own = window.went(by);
            let others = (0..10).filter(|k| k != i).map(|k| (by.0, by.1 + 72 * (k as i32 - *i as i32)));
            let is_clear = |to: &By| {
                let went = window.went(*to);
                went.is_sure() && !went.may_be(&its_own)
            };
            let wrong: Vec<By> = others.filter(is_clear).collect();
            let is_right = its_own.is_sure() && wrong.is_empty();
            if is_right { Ok(()) } else { Err(format!("row {i}, {by:?}: {its_own:?}, and clearly {wrong:?}")) }
        })
    });
}

/// Where all the rows say the same, the button of another one can seem to have gone with the window as well: then, nobody knows.
#[test]
fn a_mark_does_not_go_with_a_window_if_it_can_be_on_another_row() {
    let Ok(fonts) = Fonts::load() else { return };
    let window = |x: f64| window_with_a_list(&fonts, 1.5, Point::new(x, 60.0), &|_| "To be reviewed".into());
    let (before, after) = (window(200.0), window(400.0));
    let went = [2, 4, 5, 6, 8].map(|row| {
        let on = button_of(row);
        let core = Rect::new((200.0 + on.x) * 1.5, (60.0 + on.y) * 1.5, on.w * 1.5, on.h * 1.5);
        let print = Print::take(&before, core, 1.5, &|_, _| Some(1.0)).unwrap();
        let looks = Cell::new(print::LOOKS);
        print.anywhere(&after, Some(Before { image: &before, looks: &looks }), &[], (0, 0), (0, 0)).map(|place| place.by)
    });
    assert_eq!(went, [None; 5]);
}

/// With many marks on a list, there is no time between two images to look for each one in all the places where it could have gone: on one of
/// ten rows there is for four of them, and of the next ones nothing is known by itself. They go where the first ones have gone.
#[test]
fn it_is_looked_only_in_so_many_places_for_what_has_gone_with_its_window() {
    let Ok(fonts) = Fonts::load() else { return };
    let words = |row: usize| "The quick brown fox jumps over the lazy dog ".chars().cycle().skip(7 * row).take(24).collect();
    let window = |x: f64, y: f64| window_with_a_list(&fonts, 1.5, Point::new(x / 1.5, y / 1.5), &words);
    let (before, after) = (window(300.0, 90.0), window(630.0, 166.0));
    let on = |row: usize| Rect { x: 200.0 + button_of(row).x, y: 60.0 + button_of(row).y, ..button_of(row) };
    let core = Rect::new(on(4).x * 1.5, on(4).y * 1.5, on(4).w * 1.5, on(4).h * 1.5);
    let print = Print::take(&before, core, 1.5, &|_, _| Some(1.0)).unwrap();
    let looks = Cell::new(print::LOOKS);
    let ask = |_| print.anywhere(&after, Some(Before { image: &before, looks: &looks }), &[], (0, 0), (0, 0)).map(|place| place.by);
    let went: Vec<Option<By>> = (0..8).map(ask).collect();
    assert_eq!(went, [[Some((330, 76)); 4], [None; 4]].concat());

    let mut desk = Desk::bare(before);
    let ids = [1, 2, 3, 4, 5, 6, 7, 8].map(|row| (row, desk.draw(&format!("m{row}"), Shape::Box(on(row).inset(-6.0)), "")));
    desk.run(1_000.0);
    desk.show(after);
    desk.run(800.0);
    for (row, id) in ids {
        assert_eq!(is_about(format!("row {row}"), desk.at(id), (220, 51)), Ok(()));
    }
}

/// The card of a mark is taken away while its page goes, and the one over it comes with the same button to where a window could have gone.
#[test]
fn a_mark_does_not_go_to_another_card_when_its_own_is_taken_away() {
    const CARD: f64 = 130.0;
    let cards = |up: f64, gone: Option<u32>| {
        let mut image = Bgra::filled(1280, 720, 236, 236, 236);
        for (i, number) in (0..).zip((0..12).filter(|number| Some(*number) != gone)) {
            let y = 80.0 + CARD * f64::from(i) - up;
            fill(&mut image, Rect::new(293.0, y, 480.0, 118.0), [255; 3]);
            written(&mut image, (313.0, y + 16.0), 14 + number % 3, 3 * number, 30);
            written(&mut image, (313.0, y + 36.0), 14 + number % 7, 3 * number + 1, 60);
            fill(&mut image, Rect::new(313.0, y + 46.0, 90.0, 30.0), [40, 40, 198]);
            written(&mut image, (327.0, y + 56.0), 7, 52, 255);
        }
        browser(image)
    };
    let on = Rect::new(313.0, 80.0 + 2.0 * CARD + 46.0, 90.0, 30.0);
    each([12.0, 72.0], |up| {
        let mut desk = Desk::bare(cards(0.0, None));
        let id = desk.draw("a", Shape::Box(on.inset(-6.0)), "");
        desk.run(1_000.0);
        desk.show(cards(up, Some(2)));
        desk.run(1_200.0);
        desk.at(id).map_or(Ok(()), |at| Err(format!("{up} up: {at:?}")))
    });
}

/// What there is around a button changes, and it is still that one: the mark on it goes with its page.
#[test]
fn a_mark_goes_with_the_button_of_its_card_whatever_changes_around_it() {
    // Another picture in each image, that big.
    let film = |image: &mut Bgra, at: Rect, step: i32| {
        if let Some(seen) = at.intersection(&DISPLAY) {
            paint(image, seen, (at.x as i32 - 40 - 7 * step, at.y as i32), 100 + step as u32);
        }
    };
    let menu = |image: &mut Bgra, at: Rect| {
        fill(image, at.inset(-1.0), [190; 3]);
        paint(image, at, (at.x as i32 - 30, at.y as i32), 40);
    };
    let up = |step: i32| f64::from(20 * (step - 4).clamp(0, 10));
    type Change<'a> = (&'a str, &'a (dyn Fn(&mut Bgra, i32) + Sync));
    let changes: [Change; 9] = [
        ("nothing", &|_, _| {}),
        ("a film beside the page", &|image, step| film(image, Rect::new(1000.0, 60.0, 270.0, 600.0), step)),
        ("a film in the card", &|image, step| film(image, Rect::new(320.0, 46.0 - up(step), 640.0, 380.0), step)),
        ("a film that begins as the page goes", &|image, step| {
            if step > 4 {
                film(image, Rect::new(320.0, 46.0 - up(step), 640.0, 380.0), step);
            }
        }),
        ("the page stops between two pixels", &|image, step| {
            if step > 4 {
                let next = cards(up(step) + 1.0, 160.0, 0);
                image.data.iter_mut().zip(&next.data).for_each(|(a, b)| *a = u8::midpoint(*a, *b));
            }
        }),
        ("another card comes in later", &|image, step| {
            if step > 20 {
                fill(image, Rect::new(0.0, 0.0, 290.0, 720.0), [200; 3]);
            }
        }),
        ("a menu opens beside it", &|image, step| {
            if step > 16 {
                menu(image, Rect::new(700.0, 200.0, 260.0, 300.0));
            }
        }),
        ("what is under the pointer is lit", &|image, step| {
            let y = 496.0 - up(step);
            if step > 6 {
                fill(image, Rect::new(460.0, y, 110.0, 3.0), [200, 120, 40]);
            }
        }),
        ("a notice comes out", &|image, step| {
            if step > 7 {
                menu(image, Rect::new(960.0, 560.0, 300.0, 120.0));
            }
        }),
    ];
    let looks = [("light", false), ("dark", true)];
    each(changes.iter().flat_map(|change| looks.iter().map(move |look| (change, look))), |((name, change), (look, is_dark))| {
        let at = |step: i32| {
            let mut image = cards(up(step), 160.0, 0);
            change(&mut image, step);
            if *is_dark {
                image.data.chunks_exact_mut(4).for_each(|p| p[..3].iter_mut().for_each(|c| *c = 255 - *c));
            }
            image
        };
        let mut desk = Desk::bare(at(0));
        let id = desk.draw("a", Shape::Box(last_button(160.0).inset(-6.0)), "");
        for step in 1..=30 {
            desk.show(at(step));
            desk.run(32.0);
        }
        desk.run(500.0);
        is_about(format!("{name}, {look}"), desk.at(id), (0, -200))
    });
}
