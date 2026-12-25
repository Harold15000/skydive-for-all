//! A click is only checked against a small piece of the screen, the one round it. In a list that piece can be the same in every row:
//! if a message comes in above while the model thinks, each row goes where the next one was, and the button that it saw is there, but
//! it is the one of another message. Which row it is, only the rest of it says.

use std::cell::LazyCell;
use std::ops::Range;
use std::sync::Arc;

use super::known::Patch;
use super::print::{Light, Small};
use super::scales;
use crate::core::geometry::{Point, Rect};
use crate::core::screen::{Bgra, Frame};

/// In points: how much of what is beside the place is looked at each time.
const PIECE: f64 = 80.0;
/// This far from its middle, it is still the same row, and another one is at least this far. Between two of them there can be a line,
/// no wider than this, and no more than this is looked at of the next one. If the pointer is in that row, it is no further than this.
const OWN: f64 = 7.0;
const LEAST: f64 = 12.0;
const LINE: f64 = 2.0;
const NEXT: f64 = 60.0;
const ROW: f64 = 40.0;
/// In more places than these, it does not say in which row it is.
const MANY: usize = 3;
/// With this many pieces that have changed and do not say it, as those of a video, it is not worth looking further.
const UNKNOWN: usize = 6;
/// For this long, the model is not told again that there is another row in a place.
const AGAIN_MS: f64 = 30_000.0;

/// Says only once that a click would be for another row. Beside a list that does not stop there can be something that is not of it: if
/// the model has looked again and still wants that place, that is what it wants.
#[derive(Default)]
pub struct Guard {
    /// Where that has been said, on the desktop, and when, until they press somewhere else.
    told: Option<(Point, f64)>,
}

impl Guard {
    /// See `have_moved`. `now`: the newest image, if there is one.
    pub fn refuses(
        &mut self,
        then: &Frame,
        now: impl Into<Option<Arc<Frame>>>,
        at: Point,
        window: Option<Rect>,
        pointer: impl FnOnce() -> Option<Point>,
    ) -> bool {
        let Some((now, place)) = now.into().zip(then.geometry.point(at.x, at.y)) else { return false };
        let is_there = |p: Point| (p.x - place.x).abs() < PIECE / 2.0 && (p.y - place.y).abs() < LEAST;
        let is_told = self.told.take().is_some_and(|(p, when)| is_there(p) && now.captured_at - when < AGAIN_MS);
        let is_another = !is_told && have_moved(then, &now, at, window, pointer);
        if is_told || is_another {
            self.told = Some((place, now.captured_at));
        }
        is_another
    }
}

/// Between two images, another row of a list has come to that place. `at`: in the image that the model gets. `window`: the one that
/// is there, and `pointer`: where that is, on the desktop.
fn have_moved(then: &Frame, now: &Frame, at: Point, window: Option<Rect>, pointer: impl FnOnce() -> Option<Point>) -> bool {
    let [was, is] = [then, now].map(|frame| frame.original.as_deref().unwrap_or(&frame.image));
    if then.id == now.id || then.geometry != now.geometry || (was.width, was.height) != (is.width, is.height) {
        return false;
    }
    let display = then.geometry.display;
    let (scale, point) = scales(was, display);
    let sharp = f64::from(was.width) / f64::from(then.image.width.max(1));
    let (x, y) = (at.x * sharp, at.y * sharp);
    let whole = Rect::new(0.0, 0.0, f64::from(was.width), f64::from(was.height));
    let window = window.map(|r| Rect::new((r.x - display.x) * scale, (r.y - display.y) * scale, r.w * scale, r.h * scale));
    let Some(window) = window.map_or(Some(whole), |window| window.intersection(&whole)) else { return false };
    let lines = window.y as i32..window.max_y() as i32;
    let rows = Rows { was, is, lines, least: (LEAST * point) as i32, line: LINE * point, next: NEXT * point };
    // What only comes out in the row that is under the pointer stays where it is, whatever goes by there.
    let is_under = LazyCell::new(|| pointer().is_none_or(|p| ((p.y - display.y) * scale - y).abs() < ROW * point));
    [-1.0, 1.0].into_iter().any(|side| {
        let mut unknown = 0;
        for i in 0.. {
            let [from, to] = [i, i + 1].map(|i| x + side * PIECE * point * f64::from(i));
            let piece = Rect::new(from.min(to), y - OWN * point, PIECE * point, 2.0 * OWN * point);
            let Some(piece) = piece.intersection(&window) else { break };
            match rows.of(piece) {
                Row::Another => return true,
                // The closest thing that is only in that row, and it is still there.
                Row::Same if !*is_under && rows.is_only(piece) => break,
                Row::Unknown if unknown == UNKNOWN => break,
                Row::Unknown => unknown += 1,
                Row::Same | Row::Any => {}
            }
        }
        false
    })
}

/// Which row a piece of one is of, as it is now.
enum Row {
    /// There is nothing there that says it.
    Any,
    Same,
    Another,
    /// It is not what it was, and nobody knows where that is.
    Unknown,
}

struct Rows<'a> {
    was: &'a Bgra,
    is: &'a Bgra,
    /// Where it can be, how high a row is at least, what can be between two of them, and how much of the next one is looked at.
    lines: Range<i32>,
    least: i32,
    line: f64,
    next: f64,
}

impl Rows<'_> {
    fn of(&self, piece: Rect) -> Row {
        let [a, b] = [self.was, self.is].map(|image| patch(image, piece));
        if a.is_plain() || b.is_plain() {
            return Row::Any;
        }
        if a.is_at(self.is, (0, 0)) {
            return Row::Same;
        }
        let [(was, piece), (is, _)] = [self.was, self.is].map(|image| column(image, piece));
        let gone = self.moved(&patch(&was, piece), &was, &is);
        let came = self.moved(&patch(&is, piece), &is, &was);
        // One of the two can be nowhere: it has just come, or it has gone away. Then the one after it, or the one before, has moved as far.
        let has_next = |by: &i32, from: &Small, to: &Small| {
            let (middle, away) = (piece.y + piece.h / 2.0, f64::from(by.abs()));
            let (near, h) = (away / 2.0 + self.line, (away - 2.0 * self.line).min(self.next));
            [middle - near - h, middle + near].into_iter().any(|y| {
                let next = patch(from, Rect { y, h, ..piece });
                (by - 1..=by + 2).any(|by| next.is_at(to, (0, by))) && !self.moved(&next, from, to).is_empty()
            })
        };
        let is_another = !gone.is_empty() && !came.is_empty()
            || gone.iter().any(|by| has_next(by, &was, &is))
            || came.iter().any(|by| has_next(by, &is, &was));
        if is_another { Row::Another } else { Row::Unknown }
    }

    /// No other row has that piece.
    fn is_only(&self, piece: Rect) -> bool {
        patch(self.was, piece).places(self.was, &self.lines, self.least).next().is_none()
    }

    /// How far it is from there in the other image. Nothing if many rows have it, or if one of them has it in both images.
    fn moved(&self, piece: &Patch, from: &Small, to: &Small) -> Vec<i32> {
        let mut there = Vec::new();
        for by in piece.places(to, &self.lines, self.least) {
            if there.len() == MANY || piece.is_at(from, (0, by)) {
                return Vec::new();
            }
            there.push(by);
        }
        there
    }
}

fn patch(image: &impl Light, area: Rect) -> Patch {
    Patch::of(image, area, &|_, _| false)
}

/// What is above that piece of an image and below it, from one side to the other, and where the piece is in that. To look for something
/// in all of it goes much faster like this.
fn column(image: &Bgra, piece: Rect) -> (Small, Rect) {
    let (from, to) = (piece.x as usize, piece.max_x() as usize);
    let mut px = Vec::with_capacity((to - from) * image.height as usize);
    for line in image.data.chunks_exact(4 * image.width as usize) {
        px.extend(line[4 * from..4 * to].chunks_exact(4).map(|p| ((u32::from(p[0]) + 2 * u32::from(p[1]) + u32::from(p[2])) >> 2) as u8));
    }
    let w = (to - from) as i32;
    (Small { w, h: image.height as i32, px }, Rect { x: 0.0, w: f64::from(w), ..piece })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
    const HIGH: f64 = 48.0;
    const ROWS: [i32; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    const FAR: Option<Point> = Some(Point::new(30.0, 20.0));

    fn row(i: i32) -> f64 {
        100.0 + HIGH * f64::from(i)
    }

    /// Something written in a row, `x` to the right and `w` wide: other letters for each number.
    fn write(image: &mut Bgra, i: i32, (x, w): (f64, f64), what: i32) {
        for letter in 0..(w / 9.0) as u32 {
            let bits = (what as u32 * 977 + letter).wrapping_mul(0x9E37_79B1) >> 20;
            for part in (0..9).filter(|part| bits >> part & 1 == 1) {
                let (across, down) = (f64::from(part % 3), f64::from(part / 3));
                let at = (x + 9.0 * f64::from(letter) + 2.0 * across, row(i) + 18.0 + 4.0 * down);
                image.fill_rect(Rect::new(at.0, at.1, 2.0, 4.0), 40, 45, 50);
            }
        }
    }

    /// A list with a row for each number: its words, and a button that is the same in all of them.
    fn list(rows: &[i32]) -> Bgra {
        let mut image = Bgra::filled(1280, 720, 250, 250, 250);
        for (i, words) in (0..).zip(rows) {
            write(&mut image, i, (0.0, 500.0), *words);
            image.fill_rect(Rect::new(1100.0, row(i) + 12.0, 80.0, 24.0), 200, 90, 60);
            image.fill_rect(Rect::new(1116.0, row(i) + 20.0, 48.0, 8.0), 250, 250, 250);
        }
        image
    }

    /// The same one with the pointer on a row: its ground, and some icons that only come out there. `dates`: the others have a date in
    /// that place, which is the same in many.
    fn under(rows: &[i32], on: i32, dates: bool) -> Bgra {
        let mut image = list(rows);
        for i in (0..rows.len() as i32).filter(|i| dates && *i != on) {
            write(&mut image, i, (960.0, 80.0), 50);
        }
        for p in (row(on) as usize * 1280..row(on + 1) as usize * 1280).map(|p| p * 4) {
            image.data[p..p + 3].iter_mut().filter(|c| **c == 250).for_each(|c| *c = 230);
        }
        let icon = |k: i32| Rect::new(960.0 + 9.0 * f64::from(k), row(on) + 14.0 + f64::from(k * k % 7), 4.0, 12.0);
        (0..9).for_each(|k| image.fill_rect(icon(k), 90, 95, 100));
        image
    }

    /// Whether another one has come to the third row, looking from there to the right.
    fn at(x: f64, [then, now]: [&Bgra; 2], window: Option<Rect>, pointer: Option<Point>) -> bool {
        let [then, now] = [then, now].map(|image| Frame::from_capture(image.clone(), DISPLAY, 1.0));
        let k = f64::from(then.image.width) / DISPLAY.w;
        have_moved(&then, &now, Point::new(x * k, (row(2) + HIGH / 2.0) * k), window, || pointer)
    }

    /// At its button and between that and its words, with the pointer in another place and in that row.
    fn moved(then: &Bgra, now: &Bgra) -> [[bool; 2]; 2] {
        [FAR, Some(Point::new(1140.0, row(2) + 30.0))].map(|pointer| [1140.0, 800.0].map(|x| at(x, [then, now], None, pointer)))
    }

    #[test]
    fn a_row_that_comes_to_the_place_of_another_is_known() {
        let then = list(&ROWS);
        assert_eq!(moved(&then, &then), [[false; 2]; 2]);
        let ways: [(&str, &[i32]); 8] = [
            ("one comes in at the top", &[9, 1, 2, 3, 4, 5, 6, 7, 8]),
            ("one comes in at its place", &[1, 2, 9, 3, 4, 5, 6, 7, 8]),
            ("one above goes away", &[1, 3, 4, 5, 6, 7, 8]),
            ("it is the one that goes away", &[1, 2, 4, 5, 6, 7, 8]),
            ("one below goes to the top", &[6, 1, 2, 3, 4, 5, 7, 8]),
            ("it goes to the top", &[3, 1, 2, 4, 5, 6, 7, 8]),
            ("it changes places with the next one", &[1, 2, 4, 3, 5, 6, 7, 8]),
            ("the wheel", &[4, 5, 6, 7, 8, 9, 10, 11]),
        ];
        for (way, rows) in ways {
            assert_eq!(moved(&then, &list(rows)), [[true; 2]; 2], "{way}");
        }
        // In the window beside it, that is nothing to it.
        let now = list(&[9, 1, 2, 3, 4, 5, 6, 7, 8]);
        for (window, is_it) in [(DISPLAY, true), (Rect::new(700.0, 0.0, 580.0, 720.0), false)] {
            assert_eq!(at(1140.0, [&then, &now], Some(window), FAR), is_it, "{window:?}");
        }
    }

    /// Something changes at its height, and the rows are where they were.
    #[test]
    fn a_row_that_changes_is_still_the_same_one() {
        let then = list(&ROWS);
        let mut written = then.clone();
        write(&mut written, 2, (520.0, 200.0), 60);
        // Something of each row that others have too.
        let states = |all: [i32; 8]| {
            let mut image = then.clone();
            (0..).zip(all).for_each(|(i, state)| write(&mut image, i, (520.0, 90.0), 40 + state));
            image
        };
        let changes = [
            ("written", then.clone(), written.clone()),
            ("rubbed out", written, then.clone()),
            ("done", states([0, 0, 0, 0, 1, 0, 0, 0]), states([0, 0, 1, 0, 1, 0, 0, 0])),
            ("done, the first one", states([0; 8]), states([0, 0, 1, 0, 0, 0, 0, 0])),
            ("done, and there are more of each", states([2, 2, 0, 2, 0, 1, 1, 2]), states([2, 2, 1, 2, 0, 1, 1, 2])),
            ("another one is chosen", states([0, 0, 1, 0, 0, 0, 0, 0]), states([0, 0, 0, 0, 1, 0, 0, 0])),
            ("two marks go to other rows", states([0, 0, 1, 3, 0, 0, 0, 0]), states([0, 0, 0, 1, 0, 3, 0, 0])),
            ("the pointer goes to another row", under(&ROWS, 2, false), under(&ROWS, 4, false)),
            ("the pointer comes to it", under(&ROWS, 4, false), under(&ROWS, 2, false)),
            ("the pointer goes past it", under(&ROWS, 1, false), under(&ROWS, 3, false)),
            ("the pointer goes to the next row, with dates", under(&ROWS, 2, true), under(&ROWS, 3, true)),
            ("the pointer goes further, with dates", under(&ROWS, 2, true), under(&ROWS, 5, true)),
            ("the pointer comes to it, with dates", under(&ROWS, 3, true), under(&ROWS, 2, true)),
        ];
        let all = changes.iter().map(|(what, then, now)| (what, moved(then, now)));
        let wrong: Vec<_> = all.filter(|(_, is_another)| *is_another != [[false; 2]; 2]).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The pointer stays where it is, and so does what comes out under it: in one row, and then in another.
    #[test]
    fn what_comes_out_under_the_pointer_does_not_say_which_row_it_is() {
        let there = Some(Point::new(1000.0, row(2) + 10.0));
        for rows in [&[9, 1, 2, 3, 4, 5, 6, 7, 8][..], &[1, 2, 4, 5, 6, 7, 8], &[1, 3, 4, 5, 6, 7, 8]] {
            for (dates, pointer) in [(false, there), (true, there), (true, None)] {
                let (then, now) = (under(&ROWS, 2, dates), under(rows, 2, dates));
                assert!(at(1000.0, [&then, &now], None, pointer), "{rows:?} {dates} {pointer:?}");
            }
        }
    }

    /// A log that does not stop, with something beside it that is not of it: if the model has looked again and still wants that place,
    /// that is what it wants. It is said again if something else has been pressed since then, or after a while.
    #[test]
    fn it_is_only_said_once_for_each_place() {
        let image = |i: i32, at: f64| Frame::from_capture(list(&ROWS.map(|row| row + i)), DISPLAY, at);
        let mut guard = Guard::default();
        // In that second a click comes, when the list has gone by so many rows since the image that the model saw.
        let mut refuses = |second: i32, rows: i32, (x, line): (f64, i32)| {
            let ms = f64::from(second) * 1000.0;
            let (then, now) = (image(second, ms - 1000.0), image(second + rows, ms));
            let k = f64::from(then.image.width) / DISPLAY.w;
            guard.refuses(&then, Arc::new(now), Point::new(x * k, (row(line) + HIGH / 2.0) * k), None, || FAR)
        };
        let (button, words, next) = ((1140.0, 2), (800.0, 2), (1140.0, 3));
        assert_eq!([1, 2, 3].map(|second| refuses(second, 1, button)), [true, false, false]);
        assert_eq!([refuses(4, 0, next), refuses(5, 1, button)], [false, true]);
        assert_eq!([refuses(6, 1, words), refuses(7, 1, next), refuses(8, 1, next)], [true, true, false]);
        assert!(refuses(9 + (AGAIN_MS / 1000.0) as i32, 1, next));
    }

    /// A button that is only there is still the same one, whatever goes by beside it.
    #[test]
    fn what_is_not_of_the_list_does_not_move_with_it() {
        let with = |rows: &[i32]| {
            let mut image = list(rows);
            image.fill_rect(Rect::new(1080.0, 0.0, 200.0, 720.0), 250, 250, 250);
            image.fill_rect(Rect::new(1100.0, row(2) + 12.0, 80.0, 24.0), 90, 200, 60);
            write(&mut image, 2, (1112.0, 56.0), 70);
            image
        };
        let (then, now) = (with(&ROWS), with(&[9, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!([1140.0, 800.0].map(|x| at(x, [&then, &now], None, FAR)), [false, true]);
    }
}
