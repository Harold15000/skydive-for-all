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
/// If nothing at its height says which one it is, this far above and below is looked at, at the most: the name can be in another line, or
/// at the top of a card.
const ABOVE: f64 = 200.0;
/// In more places than these, it does not say in which row it is.
const MANY: usize = 3;
/// With this many pieces that have changed and do not say it, as those of a video, it is not worth looking further.
const UNKNOWN: usize = 6;
/// Left and right, or up and down.
const SIDES: [f64; 2] = [-1.0, 1.0];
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
    // From that line, the ones that touch each other above it and below, from one side of the window to the other.
    let all = |line: i32| Rect { y: y + OWN * point * f64::from(2 * line - 1), h: 2.0 * OWN * point, ..window }.intersection(&window);
    let column = |of: Rect| Rect { y: y - ABOVE * point, h: 2.0 * ABOVE * point, ..of }.intersection(&window);
    if column(window).is_none_or(|near| rows.is_still(near)) {
        return false;
    }
    let pieces = |line: i32, side: f64| {
        let all = all(line);
        (0..).map_while(move |i| {
            let [from, to] = [i, i + 1].map(|i| x + side * PIECE * point * f64::from(i));
            all.and_then(|all| Rect { x: from.min(to), w: PIECE * point, ..all }.intersection(&window))
        })
    };
    let pointer = LazyCell::new(|| pointer().map(|p| (p.y - display.y) * scale));
    // What only comes out in the row that is under the pointer stays where it is, whatever goes by there.
    let is_under = |piece: Rect| pointer.is_none_or(|p| (p - piece.middle().y).abs() < ROW * point);
    // What there is at one side of the place in a line, and how many pieces that nobody knows are looked at.
    let look = |line: i32, side: f64, unknown: &mut usize| {
        for (i, piece) in pieces(line, side).enumerate() {
            match rows.of(piece) {
                Row::Another => return Row::Another,
                // The closest thing that is only in that row, and it is still there. The menu beside a list says nothing of it: it is always
                // there, and so is all that there is above it and below.
                Row::Same if !is_under(piece) && rows.is_only(piece) => {
                    let is_beside = (line, i) != (0, 0) && column(piece).is_none_or(|column| rows.is_still(column));
                    return if is_beside { Row::Unknown } else { Row::Same };
                }
                Row::Unknown if *unknown == 0 => break,
                Row::Unknown => *unknown -= 1,
                Row::Same | Row::Any => {}
            }
        }
        Row::Any
    };
    let is_still = |line: i32| all(line).is_none_or(|line| rows.is_still(line));
    if !is_still(0) && SIDES.into_iter().any(|side| look(0, side, &mut { UNKNOWN }) == Row::Another) {
        return true;
    }
    // Its name can be in another line, but closer than the next button like that one. With no other like it, it is right beside it.
    let own: Vec<Rect> = SIDES.into_iter().filter_map(|side| pieces(0, side).next()).filter(|p| !patch(was, *p).is_plain()).collect();
    let next = own.iter().filter_map(|piece| rows.next_like(*piece)).min();
    let far = next.map_or(ROW, |next| (f64::from(next) / point - 2.0 * OWN).min(ABOVE));
    // A list moves above and below a row of its own. What has no other like it, neither then nor now, and is as it was on one of the two is what
    // goes under a chat or over a log: the box to write in and its button.
    let beyond = |way: f64| {
        let [from, to] = [OWN, ABOVE].map(|away| y + way * away * point);
        Rect { y: from.min(to), h: (ABOVE - OWN) * point, ..window }.intersection(&window)
    };
    let is_beside_it = || SIDES.into_iter().any(|way| beyond(way).is_none_or(|there| rows.is_still(there)));
    if next.is_none() && is_beside_it() && !own.iter().any(|piece| rows.has_come(*piece)) {
        return false;
    }
    let says = |line: i32| SIDES.map(|side| look(line, side, &mut { UNKNOWN }));
    let mut unknown = UNKNOWN;
    let is_another = SIDES.into_iter().any(|way| {
        let mut still = Vec::new();
        for line in (1..=(far / (2.0 * OWN)) as i32).map(|line| way as i32 * line) {
            if is_still(line) {
                still.push(line);
                continue;
            }
            let there = SIDES.map(|side| look(line, side, &mut unknown));
            if there.contains(&Row::Another) {
                // What is closer says more.
                return !still.iter().any(|line| says(*line).contains(&Row::Same));
            }
            if there.contains(&Row::Same) || unknown == 0 {
                break;
            }
        }
        false
    });
    is_another && !says(0).iter().any(|there| *there == Row::Same || *there == Row::Unknown && own.is_empty())
}

/// Which row a piece of one is of, as it is now.
#[derive(PartialEq)]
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
        if a.is_at(self.is, (0, 0)) || a.is_only_lit(self.is) {
            return Row::Same;
        }
        let [(was, piece), (is, _)] = [self.was, self.is].map(|image| column(image, piece));
        let gone = self.moved(&patch(&was, piece), &was, &is);
        let came = self.moved(&patch(&is, piece), &is, &was);
        // One of the two can be nowhere: it has just come, or it has gone away. Then the one after it, or the one before, has moved as far.
        let has_next = |by: &i32, from: &Small, to: &Small| {
            let (middle, away) = (piece.y + piece.h / 2.0, f64::from(by.abs()));
            let (near, all) = (away / 2.0 + self.line, away - 2.0 * self.line);
            // If each one is high, what says which one it is can be further.
            let ways = [all.min(self.next), all].into_iter().flat_map(|h| [(middle - near - h, h), (middle + near, h)]);
            ways.take(if all > self.next { 4 } else { 2 }).any(|(y, h)| {
                let next = patch(from, Rect { y, h, ..piece });
                (by - 1..=by + 2).any(|by| next.is_at(to, (0, by))) && !self.moved(&next, from, to).is_empty()
            })
        };
        let is_another = !gone.is_empty() && !came.is_empty()
            || gone.iter().any(|by| has_next(by, &was, &is))
            || came.iter().any(|by| has_next(by, &is, &was));
        if is_another { Row::Another } else { Row::Unknown }
    }

    /// Nothing at all has changed in that part of the image.
    fn is_still(&self, area: Rect) -> bool {
        let of = |image: &Bgra, y: usize| {
            let row = 4 * y * image.width as usize;
            row + 4 * area.x as usize..row + 4 * area.max_x() as usize
        };
        (area.y as usize..area.max_y() as usize).all(|y| self.was.data[of(self.was, y)] == self.is.data[of(self.is, y)])
    }

    /// No other row has that piece, and no other one has it now either: that could be the one that had it.
    fn is_only(&self, piece: Rect) -> bool {
        self.next_like(piece).is_none() && !self.has_come(piece)
    }

    /// There is one like that piece now in another place.
    fn has_come(&self, piece: Rect) -> bool {
        patch(self.was, piece).places(self.is, &self.lines, self.least).next().is_some()
    }

    /// How far the next row that has that piece is.
    fn next_like(&self, piece: Rect) -> Option<i32> {
        patch(self.was, piece).places(self.was, &self.lines, self.least).map(i32::abs).min()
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

    /// Something written, `w` wide: other letters for each number.
    fn letters(image: &mut Bgra, (x, y): (f64, f64), w: f64, what: i32) {
        for letter in 0..(w / 9.0) as u32 {
            let bits = (what as u32 * 977 + letter).wrapping_mul(0x9E37_79B1) >> 20;
            for part in (0..9).filter(|part| bits >> part & 1 == 1) {
                let (across, down) = (f64::from(part % 3), f64::from(part / 3));
                let at = (x + 9.0 * f64::from(letter) + 2.0 * across, y + 4.0 * down);
                image.fill_rect(Rect::new(at.0, at.1, 2.0, 4.0), 40, 45, 50);
            }
        }
    }

    /// The same in a row, `x` to the right.
    fn write(image: &mut Bgra, i: i32, (x, w): (f64, f64), what: i32) {
        letters(image, (x, row(i) + 18.0), w, what);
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

    /// Where the buttons are in each one of a list in which each one takes more than a line, and where its name is.
    #[derive(Clone, Copy, Debug)]
    struct Tall {
        high: f64,
        button: f64,
        name: f64,
    }

    const TALL: [Tall; 3] = [
        Tall { high: 96.0, button: 50.0, name: 14.0 },
        Tall { high: 96.0, button: 14.0, name: 60.0 },
        Tall { high: 230.0, button: 190.0, name: 14.0 },
    ];

    impl Tall {
        fn top(&self, i: i32) -> f64 {
            60.0 + self.high * f64::from(i)
        }

        /// One for each number, with the same two buttons in all of them. Over the list there is a title, and beside it the menu of the
        /// page, that stay where they are.
        fn list(&self, names: &[i32]) -> Bgra {
            let mut image = Bgra::filled(1280, 720, 250, 250, 250);
            letters(&mut image, (320.0, 30.0), 200.0, 700);
            for i in 0..40 {
                letters(&mut image, (20.0, 40.0 + 17.0 * f64::from(i)), 120.0, 800 + i);
            }
            for (i, name) in (0..).zip(names) {
                letters(&mut image, (320.0, self.top(i) + self.name), 300.0, *name);
                // What there is to see of each one, if there is room for it.
                for line in 3..(self.button / 16.0) as i32 {
                    letters(&mut image, (320.0, self.top(i) + 16.0 * f64::from(line)), 180.0, 5_000 + 20 * name + line);
                }
                for (x, w, color) in [(320.0, 90.0, [225; 3]), (430.0, 80.0, [60, 60, 210])] {
                    let button = Rect::new(x, self.top(i) + self.button, w, 28.0);
                    image.fill_rect(button, color[0], color[1], color[2]);
                    letters(&mut image, (x + 13.0, button.y + 8.0), w - 26.0, 900 + i32::from(color[0]));
                }
            }
            image
        }

        /// Whether another one has come to the second one, at its last button.
        fn has_moved(&self, then: &Bgra, now: &Bgra, pointer: Option<Point>) -> bool {
            self.has_moved_at((470.0, self.top(1) + self.button + 14.0), then, now, pointer)
        }

        fn has_moved_at(&self, (x, y): (f64, f64), then: &Bgra, now: &Bgra, pointer: Option<Point>) -> bool {
            let [then, now] = [then, now].map(|image| Frame::from_capture(image.clone(), DISPLAY, 1.0));
            let k = f64::from(then.image.width) / DISPLAY.w;
            have_moved(&then, &now, Point::new(x * k, y * k), None, || pointer)
        }
    }

    /// Its name is in the line above the buttons, or in the one below, or at the top of a card.
    #[test]
    fn a_row_with_its_name_in_another_line_is_known_too() {
        let ways: [(&str, &[i32]); 6] = [
            ("one comes in at the top", &[9, 1, 2, 3, 4, 5, 6]),
            ("one comes in at its place", &[1, 9, 2, 3, 4, 5, 6]),
            ("one above goes away", &[2, 3, 4, 5, 6, 7]),
            ("it is the one that goes away", &[1, 3, 4, 5, 6, 7]),
            ("it goes to the top", &[2, 1, 3, 4, 5, 6]),
            ("the wheel", &[3, 4, 5, 6, 7, 8]),
        ];
        let mut wrong = Vec::new();
        for tall in TALL {
            let then = tall.list(&[1, 2, 3, 4, 5, 6]);
            // The pointer can be there already, if it has just pressed the one before.
            let there = Some(Point::new(465.0, tall.top(1) + tall.button + 10.0));
            // Of the high ones, only three fit: the wheel leaves nothing that says where they are.
            for (way, names) in ways.into_iter().filter(|(way, _)| tall.high < 200.0 || *way != "the wheel") {
                let now = tall.list(names);
                wrong.extend([FAR, there].iter().filter(|p| !tall.has_moved(&then, &now, **p)).map(|p| format!("{way}, {p:?}: {tall:?}")));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The lines of a chat or of a log, `high` each, that go up when another one comes in. Under them, `gap` further down, a box with something
    /// written and its button, that stay where they are.
    fn chat(lines: std::ops::Range<i32>, high: f64, gap: f64) -> Bgra {
        let mut image = Bgra::filled(1280, 720, 250, 250, 250);
        for (i, line) in (0..).zip(lines.rev()).take(((UNDER - gap - 20.0) / high) as usize) {
            letters(&mut image, (340.0, UNDER - gap - 12.0 - high * f64::from(i)), 420.0, line);
        }
        letters(&mut image, (340.0, UNDER - 6.0), 180.0, 500);
        image.fill_rect(Rect::new(1120.0, UNDER - 12.0, 80.0, 24.0), 200, 90, 60);
        letters(&mut image, (1135.0, UNDER - 6.0), 50.0, 77);
        image
    }

    /// How far down the box is.
    const UNDER: f64 = 640.0;

    /// Somebody writes while the model thinks, and what it was going to press is still the button to send it.
    #[test]
    fn what_is_under_a_chat_is_not_one_of_its_lines() {
        let mut wrong = Vec::new();
        for (high, gap, more) in [18.0, 24.0, 44.0].into_iter().flat_map(|h| [16.0, 24.0, 34.0].map(|gap| (h, gap, 1)).into_iter().chain([(h, 20.0, 3)])) {
            let [then, now] = [0, more].map(|more| Frame::from_capture(chat(1..40 + more, high, gap), DISPLAY, 1.0));
            let k = f64::from(then.image.width) / DISPLAY.w;
            for (on, x) in [("the button", 1160.0), ("the box", 700.0), ("what is written", 420.0)] {
                for pointer in [FAR, Some(Point::new(500.0, UNDER)), Some(Point::new(x, UNDER)), None] {
                    if have_moved(&then, &now, Point::new(x * k, UNDER * k), None, || pointer) {
                        wrong.push(format!("{on}, {pointer:?}: lines of {high}, {gap} over it, {more} more"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Only the last message asks for something, and it has its two buttons. Then another one comes in that asks for something else.
    #[test]
    fn the_button_of_a_message_is_not_that_of_the_next_one() {
        let mut wrong = Vec::new();
        for high in [104.0, 120.0, 140.0] {
            let button = |x: f64, i: i32| Rect::new(x, UNDER - 82.0 - high * f64::from(i), 100.0, 32.0);
            let chat = |messages: std::ops::Range<i32>| {
                let mut image = Bgra::filled(1280, 720, 250, 250, 250);
                for (i, message) in (0..).zip(messages.rev()) {
                    let y = button(0.0, i).y;
                    letters(&mut image, (340.0, y - 48.0), 120.0, message);
                    letters(&mut image, (340.0, y - 24.0), 300.0, 100 + message);
                    for (x, says) in [(340.0, 77), (452.0, 78)].into_iter().filter(|_| message > 3) {
                        image.fill_rect(button(x, i), 225, 225, 225);
                        letters(&mut image, (x + 20.0, y + 10.0), 60.0, says);
                    }
                }
                letters(&mut image, (340.0, UNDER - 6.0), 180.0, 500);
                image
            };
            let [then, now] = [1..5, 1..6].map(|messages| Frame::from_capture(chat(messages), DISPLAY, 1.0));
            let k = f64::from(then.image.width) / DISPLAY.w;
            for on in [button(340.0, 0), button(452.0, 0)].map(|button| button.middle()) {
                for pointer in [None, Some(on), FAR] {
                    if !have_moved(&then, &now, Point::new(on.x * k, on.y * k), None, || pointer) {
                        wrong.push(format!("messages of {high}, {on:?}, {pointer:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Something changes close to its button, and it is where it was.
    #[test]
    fn what_changes_around_a_button_does_not_say_that_it_is_another_one() {
        let mut wrong = Vec::new();
        for tall in TALL {
            let (names, y) = ([1, 2, 3, 4, 5, 6], |i: i32| tall.top(i) + tall.name);
            let then = tall.list(&names);
            let with = |change: &dyn Fn(&mut Bgra)| {
                let mut image = then.clone();
                change(&mut image);
                image
            };
            let clock = |time: i32| with(&|image| (0..3).for_each(|i| letters(image, (640.0, y(i)), 45.0, 300 + time)));
            let count = |many: i32| with(&|image| letters(image, (320.0 + 310.0, y(1)), 27.0, 400 + many));
            let video = |moment: i32| {
                with(&|image| {
                    for i in 0..60 {
                        letters(image, (560.0, tall.top(0) + 5.0 * f64::from(i)), 200.0, 1_000 + 7 * i + moment);
                    }
                })
            };
            let lit = |on: i32| {
                with(&|image| {
                    let lines = tall.top(on).min(720.0) as usize * 1280 * 4..tall.top(on + 1).min(720.0) as usize * 1280 * 4;
                    image.data[lines].iter_mut().filter(|c| **c == 250).for_each(|c| *c = 230);
                    (0..5).for_each(|k| image.fill_rect(Rect::new(700.0 + 9.0 * f64::from(k), y(on), 4.0, 6.0 + f64::from(k)), 90, 95, 100));
                })
            };
            let renamed = |name: i32| tall.list(&[1, 2, name, 4, 5, 6]);
            let changes = [
                ("a clock", clock(1), clock(2)),
                ("a count", count(1), count(2)),
                ("a video", video(1), video(2)),
                ("the pointer goes to it", lit(3), lit(1)),
                ("the pointer goes from it", lit(1), lit(2)),
                ("the next one is renamed", renamed(3), renamed(8)),
                ("the same", then.clone(), then.clone()),
            ];
            for (what, then, now) in &changes {
                let there = Some(Point::new(465.0, tall.top(1) + tall.button + 10.0));
                wrong.extend([FAR, there].iter().filter(|p| tall.has_moved(then, now, **p)).map(|p| format!("{what}, {p:?}: {tall:?}")));
            }
            // A click on the title, or in the menu beside the list, whatever the list does.
            let now = tall.list(&[9, 1, 2, 3, 4, 5]);
            for (on, at) in [("the title", (400.0, 36.0)), ("the menu", (60.0, 40.0 + 17.0 * 8.0 + 6.0))] {
                if tall.has_moved_at(at, &then, &now, Some(Point::new(1_200.0, 700.0))) {
                    wrong.push(format!("{on}: {tall:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
