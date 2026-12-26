//! What was in a place when somebody pointed at it, and where that is in a later image of the same monitor: until they end the
//! sentence the page may move, and then there is another thing in that place.

use std::ops::Range;
use std::sync::Arc;

use super::print::{By, LEAST_STEP, Light, Print, SHRINK, Skips, Small, edges, whole};
use super::{ELSEWHERE, SAME, core_of, scales};
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{Cover, Seen};
use crate::core::screen::{Bgra, Frame};

/// This many pixels can be others and it is still the same thing: a letter is more than that.
const ODD_PIXELS: usize = 4;
/// The part of its smaller side that is border.
const BORDER: f64 = 0.15;
/// A brightness of the small image that changes less than this is the same.
const FAINT: i32 = 3;
/// This part of the lines.
const SOME: f64 = 0.1;
/// In points: what is around it, and what is next to it, at the most.
const AROUND: f64 = 130.0;
const NEXT: f64 = 100.0;
/// If it has gone, this much of what was around it has gone too. And with this much of it where it was, nothing has.
const WITH_IT: f64 = 0.3;
const STILL: f64 = 0.8;
/// If what is written in a place looks this much like what was, it is the same.
const WRITTEN: f64 = 0.7;
/// In points: less than this, in all of a row, can be a caret that blinks.
const CARET: f64 = 3.0;
/// The row of a list that is under the pointer, or that is chosen, is this much darker or brighter than the others, at the most.
const LIT: i32 = 40;
/// The points of the ground of something that are looked at to know how much brighter it is now, and the ones of what is written on
/// it to know that it is not there.
const GROUND: usize = 64;
const INK: usize = 16;

/// Where something that was seen in an image is in a later one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Whereabouts {
    /// Where it was, as far as anybody can tell.
    There,
    /// Something has changed there, and it may be another thing.
    Changed,
    /// This far from there, on the desktop.
    Moved(Point),
    Gone,
}

/// Something that was seen in a place.
pub struct Known {
    /// When, and in the images of which monitor.
    at: f64,
    display: Rect,
    size: (u32, u32),
    /// How many of its pixels a unit of the desktop has, and a point.
    scale: f64,
    point: f64,
    own: Own,
    /// All of the row that it is in, from one side of the screen to the other, if it does not say by itself which one it is.
    row: Option<Patch>,
    /// It was changing by itself, as a video does: what they point at is the place.
    is_alive: bool,
    /// The whole image, smaller. 0: the app itself had drawn there.
    all: Small,
}

/// An image of a monitor. `cover`: what the app itself had drawn there.
pub fn seen(frame: &Frame, cover: Option<Cover>) -> Seen {
    Seen { image: pixels(frame), at: frame.captured_at, display: frame.geometry.display, cover }
}

fn pixels(frame: &Frame) -> Arc<Bgra> {
    frame.original.clone().unwrap_or_else(|| Arc::new(frame.image.clone()))
}

impl Known {
    /// What is in `area`, on the desktop. `before`: the same monitor a bit earlier.
    pub fn of(area: Rect, seen: &Seen, before: Option<&Seen>) -> Known {
        let (display, size) = (seen.display, (seen.image.width, seen.image.height));
        let (scale, sharp) = scales(&seen.image, display);
        let before = before.filter(|b| b.at != seen.at && b.display == display && (b.image.width, b.image.height) == size);
        let is_drawn = |x: i32, y: i32| {
            let at = Point::new(display.x + f64::from(x) / scale, display.y + f64::from(y) / scale);
            [Some(seen), before].into_iter().flatten().filter_map(|s| s.cover.as_ref()).any(|c| c.seen(at) != Some(1.0))
        };
        let mut own = Own::of(&seen.image, core_of(area, display, scale), sharp, &is_drawn);
        own.print.iter_mut().zip(before).for_each(|(print, before)| print.was_seen(&before.image));
        // Some words do, and a picture. But a button can be the same in other rows, or only show in the one that is under the pointer.
        let is_small = !own.is_only || own.area.w.max(own.area.h) <= NEXT * sharp;
        let line = Rect::new(0.0, own.area.y, f64::from(size.0), own.area.h);
        let row = is_small.then(|| Patch::of(&*seen.image, line, &is_drawn));
        // A row only gets another ground when the pointer comes to it.
        let was = before.filter(|b| !own.inside.is_at(&*b.image, (0, 0))).zip(own.print.as_ref());
        let is_alive = was.and_then(|(before, print)| print.core_at(&before.image, &[], (0, 0))).is_some_and(|like| like < SAME);
        let mut all = Small::of(&seen.image);
        all.px.iter_mut().for_each(|p| *p = (*p).max(1));
        for area in [Some(seen), before].into_iter().flatten().filter_map(|s| s.cover.as_ref()).map(|c| c.area) {
            let area = Rect::new((area.x - display.x) * scale, (area.y - display.y) * scale, area.w * scale, area.h * scale);
            for (x, y) in cells(area).filter(|(x, y)| (0..all.w).contains(x) && (0..all.h).contains(y)) {
                let mut corners = [(0, 0), (2, 0), (0, 2), (2, 2)].into_iter();
                if corners.any(|(dx, dy)| is_drawn(x * SHRINK + dx, y * SHRINK + dy)) {
                    all.px[(y * all.w + x) as usize] = 0;
                }
            }
        }
        Known { at: seen.at, display, size, scale, point: sharp, own, row, is_alive, all }
    }

    /// Where it is in `frame`.
    pub fn place_in(&self, frame: &Frame) -> Whereabouts {
        self.place_at(&pixels(frame), frame.captured_at, frame.geometry.display)
    }

    /// What is in that place in another image is the same thing.
    pub fn is_still_in(&self, seen: &Seen) -> bool {
        self.place_at(&seen.image, seen.at, seen.display) == Whereabouts::There
    }

    fn place_at(&self, image: &Bgra, at: f64, display: Rect) -> Whereabouts {
        if at == self.at || display != self.display || (image.width, image.height) != self.size {
            return Whereabouts::There;
        }
        // The same around it, if this much brighter or darker is still the same.
        let is_around = |now: &Small, lit: i32| self.around(now, FAINT + lit, 0.0, AROUND * self.point).into_iter().all(|part| part < SOME);
        let print = self.own.print.as_ref();
        if self.own.inside.is_at(image, (0, 0)) {
            // The page may have gone as far as from one card to the next one.
            if print.is_some_and(|print| print.is_another_at(image, (0, 0))) {
                return Whereabouts::Changed;
            }
            let Some(row) = &self.row else { return Whereabouts::There };
            // Which one it is, the rest of its row says, and what is around it.
            let lit = self.own.inside.lit(image, (0, 0));
            let is_row = row.columns_changed(image, lit) as f64 <= CARET * self.point;
            return if is_row && is_around(&Small::of(image), lit) { Whereabouts::There } else { Whereabouts::Changed };
        }
        let now = Small::of(image);
        let rest = print.and_then(|print| print.rest_at(image, (0, 0)));
        if let Some((x, y)) = print.and_then(|print| self.find(print, image, &now, rest)) {
            return Whereabouts::Moved(Point::new(f64::from(x) / self.scale, f64::from(y) / self.scale));
        }
        let is_empty = || print.is_some_and(Print::has_core) && edges(image, &self.own.area, 1, 2, |_| true).is_empty();
        if self.is_alive {
            // Or it was only there for a while, or on its way, as what shows under the pointer and a page that slides.
            return if is_around(&now, 0) && !is_empty() { Whereabouts::There } else { Whereabouts::Changed };
        }
        // If the page has moved, that is another one. If only that place has changed, it may be the same one with another look.
        let next = NEXT * self.point;
        let [up, down, ..] = self.around(&now, FAINT, next, 3.0 * next);
        // Something may have come out at one side of it, or gone, and there it is, in other colours or underlined.
        let is_beside = || {
            let [above, below, ..] = self.around(&now, FAINT, 0.0, AROUND * self.point);
            above.min(below) < SOME && self.own.inside.written(image) >= WRITTEN
        };
        let has_moved = up.max(down) >= SOME && rest.is_none_or(|like| like < STILL) && !is_beside();
        if is_empty() || print.is_some() && has_moved { Whereabouts::Gone } else { Whereabouts::Changed }
    }

    /// Where it has gone. `rest`: how much of what was around it is still where it was.
    fn find(&self, print: &Print, image: &Bgra, now: &Small, rest: Option<f64>) -> Option<By> {
        let is_far = |by: By| f64::from(by.0.abs().max(by.1.abs())) > NEXT * self.point;
        let goes_too = |by: By, like: f64| like >= WITH_IT || !is_far(by) && rest.is_none_or(|rest| like >= rest);
        let is_with_the_rest = |by: By| print.rest_at(image, by).is_none_or(|like| goes_too(by, like));
        let is_there = |by: By| by != (0, 0) && self.own.inside.is_at(image, by);
        // What only shows in the row where the pointer is now is another one.
        let is_it = |by: &By| is_there(*by) && self.has_more_gone(now, *by) && is_with_the_rest(*by) && !print.is_another_at(image, *by);
        print.places(image).filter(|_| self.own.is_only).find(is_it)
    }

    /// Something else has changed than the row where it was and the one where that is now. If nothing has, it is the pointer that has
    /// gone from one to the other. The same with what is side by side.
    fn has_more_gone(&self, now: &Small, by: By) -> bool {
        let (c, next) = (&self.own.area, NEXT * self.point);
        // Its row can go this far beyond it, or it can have pieces of two of them. And as far as the screen goes to its sides.
        let beyond = |far: i32, other: i32| if 3 * far.abs() < other.abs() { f64::INFINITY } else { f64::from(far.abs()).min(next) };
        let (x, y) = (beyond(by.0, by.1), beyond(by.1, by.0));
        let there = Rect::new(c.x + f64::from(by.0), c.y + f64::from(by.1), c.w, c.h);
        let n = f64::from(SHRINK);
        let is_in = |of: &Rect, at: Point| at.x > of.x - x - n && at.x < of.max_x() + x && at.y > of.y - y - n && at.y < of.max_y() + y;
        let (mut known, mut more) = (0, 0);
        let screen = Rect::new(0.0, 0.0, f64::from(self.size.0), f64::from(self.size.1));
        let Some(near) = c.union(there).inset(-3.0 * next).intersection(&screen) else { return false };
        for (i, j) in cells(near).filter(|(i, j)| self.is_other(now, *i, *j, FAINT)) {
            let at = Point::new(f64::from(i) * n, f64::from(j) * n);
            *(if is_in(c, at) || is_in(&there, at) { &mut known } else { &mut more }) += 1;
        }
        more >= 2 && f64::from(more) >= SOME * f64::from(known)
    }

    fn is_other(&self, now: &Small, x: i32, y: i32, faint: i32) -> bool {
        if x < 0 || y < 0 || x >= now.w || y >= now.h {
            return false;
        }
        let was = self.all.at(x, y);
        was != 0 && (was - now.at(x, y)).abs() > faint
    }

    /// How much has changed up, down, left and right of it, from `gap` away and as far as `reach`. In parts of the lines there are.
    fn around(&self, now: &Small, faint: i32, gap: f64, reach: f64) -> [f64; 4] {
        let c = &self.own.area;
        let part = |area: Rect, is_down: bool| {
            let area = area.intersection(&Rect::new(0.0, 0.0, f64::from(self.size.0), f64::from(self.size.1)));
            let Some(a) = area else { return 0.0 };
            let of = |from: f64, to: f64| from as i32 / SHRINK..to as i32 / SHRINK;
            let (columns, lines) = (of(a.x, a.max_x()), of(a.y, a.max_y()));
            let (along, across) = if is_down { (lines, columns) } else { (columns, lines) };
            let is_other = |k: i32, i: i32| if is_down { self.is_other(now, i, k, faint) } else { self.is_other(now, k, i, faint) };
            let changed = along.clone().filter(|k| across.clone().any(|i| is_other(*k, i))).count();
            changed as f64 / along.len().max(1) as f64
        };
        let (gap_x, gap_y) = (gap.min(c.w), gap.min(c.h));
        [
            part(Rect::new(c.x, c.y - gap_y - reach, c.w, reach), true),
            part(Rect::new(c.x, c.max_y() + gap_y, c.w, reach), true),
            part(Rect::new(c.x - gap_x - reach, c.y, reach, c.h), false),
            part(Rect::new(c.max_x() + gap_x, c.y, reach, c.h), false),
        ]
    }
}

/// The pixels of the small image that have something of an area of the big one.
fn cells(area: Rect) -> impl Iterator<Item = (i32, i32)> {
    let of = |from: f64, to: f64| (from as i32).div_euclid(SHRINK)..=(to as i32).div_euclid(SHRINK);
    let columns = of(area.x, area.max_x());
    of(area.y, area.max_y()).flat_map(move |y| columns.clone().map(move |x| (x, y)))
}

/// What says which one something is.
struct Own {
    /// In pixels of the image: what they went round, or also what goes with it if there are others like it.
    area: Rect,
    /// None if there is nothing to know it by.
    print: Option<Print>,
    inside: Patch,
    /// There is no other one like it.
    is_only: bool,
}

impl Own {
    /// `core`: what they went round. `point`: how many pixels a point has.
    fn of(image: &Bgra, core: Rect, point: f64, skips: Skips) -> Own {
        let inside = |area: Rect| Patch::of(image, area.inset(area.w.min(area.h) * BORDER), skips);
        let bare = |x: i32, y: i32| (!skips(x, y)).then_some(1.0);
        let (what, print) = (inside(core), Print::take(image, core, point, &bare));
        // Nothing is nowhere else, or everywhere.
        let mut own = Own { area: core, print: print.filter(|_| !what.is_plain()), inside: what, is_only: true };
        let is_apart = |by: &By| f64::from(by.0.abs()) >= core.w || f64::from(by.1.abs()) >= core.h;
        // One of the rows can have another ground.
        let is_enough = |by: By, like: f64| like >= SAME || like >= ELSEWHERE && own.inside.is_at(image, by);
        let is_like = |by: &By| own.print.as_ref().and_then(|p| p.core_at(image, &[], *by)).is_some_and(|like| is_enough(*by, like));
        let twins: Vec<By> = own.print.iter().flat_map(|p| p.places(image)).filter(|by| is_apart(by) && is_like(by)).collect();
        if twins.is_empty() {
            return own;
        }
        // The same button in every row: which one it is, the rest of its row says. A bit more than what it takes, to be sure.
        own.is_only = false;
        for area in around(core, &twins, whole(image)) {
            let was_only = own.is_only;
            (own.area, own.inside) = (area, inside(area));
            own.is_only = !twins.iter().any(|by| own.inside.is_at(image, *by));
            if was_only {
                break;
            }
        }
        own.print = Print::take(image, own.area, point, &bare);
        own
    }
}

/// More and more of what is around `core`, but not further than halfway to the closest of its twins, on each side.
fn around(core: Rect, twins: &[By], whole: Rect) -> impl Iterator<Item = Rect> {
    let half = |long: f64, far: Option<i32>| far.map_or(f64::INFINITY, |far| (f64::from(far) - long) / 2.0);
    let beside = twins.iter().filter(|by| f64::from(by.1.abs()) < core.h).map(|by| by.0.abs()).min();
    let stacked = twins.iter().filter(|by| f64::from(by.0.abs()) < core.w).map(|by| by.1.abs()).min();
    let (most_x, most_y) = (half(core.w, beside), half(core.h, stacked));
    let of = move |i: i32| {
        let far = core.w.max(core.h) * 2f64.powi(i);
        let (x, y) = (far.min(most_x), far.min(most_y));
        Rect::new(core.x - x, core.y - y, core.w + 2.0 * x, core.h + 2.0 * y).intersection(&whole)
    };
    (0..).map_while(move |i| of(i).filter(|area| i == 0 || of(i - 1) != Some(*area)))
}

/// The brightness that most of them have, except where the app itself had drawn.
fn most_common(px: impl Iterator<Item = u8>) -> i32 {
    let mut count = [0_usize; 256];
    px.filter(|p| *p != 0).for_each(|p| count[usize::from(p)] += 1);
    (0..256).max_by_key(|i| count[*i]).unwrap_or(0) as i32
}

/// The brightness of what was inside, without its border: with it go pieces of its neighbours. 0: the app itself had drawn there.
pub(super) struct Patch {
    x: i32,
    y: i32,
    w: i32,
    px: Vec<u8>,
    /// Some of the ones that have nothing but what the rest is on.
    ground: Vec<usize>,
}

impl Patch {
    pub(super) fn of(image: &impl Light, area: Rect, skips: Skips) -> Patch {
        let (w, h) = image.size();
        let (x, y) = ((area.x as i32).clamp(0, w), (area.y as i32).clamp(0, h));
        let (right, bottom) = ((area.max_x() as i32).clamp(x, w), (area.max_y() as i32).clamp(y, h));
        let of = |x: i32, y: i32| if skips(x, y) { 0 } else { image.at(x, y).max(1) as u8 };
        let px: Vec<u8> = (y..bottom).flat_map(|y| (x..right).map(move |x| (x, y))).map(|(x, y)| of(x, y)).collect();
        let ground = most_common(px.iter().copied());
        let is_ground = |i: &usize| px[*i] != 0 && (i32::from(px[*i]) - ground).abs() <= 1;
        let every = (0..px.len()).filter(is_ground).count().div_ceil(GROUND).max(1);
        let ground = (0..px.len()).filter(is_ground).step_by(every).collect();
        Patch { x, y, w: right - x, px, ground }
    }

    /// Nothing in it says where it is, or almost nothing. Each of its lines is all of the same brightness, as where a row ends and the
    /// next one begins, or each of its columns.
    pub(super) fn is_plain(&self) -> bool {
        let across = (self.w as usize).max(1);
        let high = self.px.len() / across;
        // So many lines, this far one from the other, and in each one so many pixels, this far one from the other.
        let is_bare = |(lines, apart): (usize, usize), (long, step): (usize, usize)| {
            let line = |i: usize| self.px[i * apart..].iter().step_by(step).take(long).copied();
            let odd = (0..lines).flat_map(|i| {
                let ground = most_common(line(i));
                line(i).filter(move |p| *p != 0 && (i32::from(*p) - ground).abs() >= LEAST_STEP)
            });
            odd.take(5 * ODD_PIXELS).count() < 5 * ODD_PIXELS
        };
        is_bare((high, across), (across, 1)) || is_bare((across, 1), (high, across))
    }

    /// How much brighter or darker than it was what it is on would be, if it is `by` further. In almost all of it: in two rows, one
    /// can be lit.
    fn lit(&self, image: &impl Light, by: By) -> i32 {
        let change = |i: &usize| self.now(image, *i, by).map(|is| (is - i32::from(self.px[*i])).abs());
        let mut all: Vec<i32> = self.ground.iter().filter_map(change).collect();
        all.sort_unstable();
        all.get(all.len() * 9 / 10).copied().unwrap_or(0)
    }

    /// All that has changed in it is a bit brighter now, or a bit darker, as the gap between two buttons in a row that gets another ground.
    pub(super) fn is_only_lit(&self, image: &impl Light) -> bool {
        let step = |i: usize| self.now(image, i, (0, 0)).map_or(0, |is| is - i32::from(self.px[i]));
        let mut steps = self.changed(image, (0, 0), 0).map(step);
        steps.next().is_none_or(|first| first.abs() <= LIT && steps.all(|step| step * first > 0 && step.abs() <= LIT))
    }

    /// It is there, pixel by pixel, `by` further than it was. The row under the pointer has another ground, and then a pixel can change
    /// as much as the ground does: no more than what is written in it.
    pub(super) fn is_at(&self, image: &impl Light, by: By) -> bool {
        let lit = self.lit(image, by);
        if lit > LIT || self.changed(image, by, lit).nth(ODD_PIXELS).is_some() {
            return false;
        }
        let is_seen = |i: &usize| self.px[*i] != 0 && self.now(image, *i, by).is_some();
        2 * (0..self.px.len()).filter(is_seen).count() >= self.px.len()
    }

    /// How far up or down it is as well in an image, between those lines of it and no closer than `least`. Where it can be a line up or
    /// down too, that is only one place.
    pub(super) fn places<'a>(&'a self, image: &'a impl Light, lines: &Range<i32>, least: i32) -> impl Iterator<Item = i32> + 'a {
        let ground = self.ground.first().map_or(0, |i| i32::from(self.px[*i]));
        let ink = |least: i32| {
            let is_ink = |i: &usize| self.px[*i] != 0 && (i32::from(self.px[*i]) - ground).abs() >= least;
            (0..self.px.len()).filter(is_ink).collect::<Vec<usize>>()
        };
        // With some of what is written in it, it is soon known that it is not there.
        let strong = ink(2 * (LIT + LEAST_STEP));
        let ink = if strong.len() < INK { ink(LEAST_STEP) } else { strong };
        let some: Vec<usize> = ink.iter().step_by(ink.len().div_ceil(INK).max(1)).copied().collect();
        let is_like = |i: &usize, by: i32| {
            self.now(image, *i, (0, by)).is_some_and(|is| (is - i32::from(self.px[*i])).abs() < LIT + LEAST_STEP)
        };
        let may_be = move |by: &i32| 2 * some.iter().filter(|i| is_like(i, *by)).count() >= some.len();
        let high = self.px.len() as i32 / self.w.max(1);
        let all = lines.start - self.y..=lines.end - self.y - high;
        let mut last = None;
        let is_new = move |by: &i32| last.replace(*by) != Some(*by - 1);
        all.filter(move |by| by.abs() >= least).filter(may_be).filter(|by| self.is_at(image, (0, *by))).filter(is_new)
    }

    /// How much what is written there now looks like what was, from 0 to 1, whatever the colours are: light on dark is the same as dark on
    /// light.
    fn written(&self, image: &impl Light) -> f64 {
        let both = || {
            let seen = self.px.iter().enumerate().filter(|(_, was)| **was != 0);
            seen.filter_map(|(i, was)| Some((f64::from(*was), f64::from(self.now(image, i, (0, 0))?))))
        };
        let (n, a, b) = both().fold((0.0, 0.0, 0.0), |(n, a, b), (was, is)| (n + 1.0, a + was, b + is));
        let (a, b) = (a / f64::max(n, 1.0), b / f64::max(n, 1.0));
        let (all, of_was, of_is) = both()
            .map(|(was, is)| (was - a, is - b))
            .fold((0.0, 0.0, 0.0), |(all, x, y), (was, is)| (all + was * is, x + was * was, y + is * is));
        if of_was * of_is > 0.0 { (all / (of_was * of_is).sqrt()).abs() } else { 0.0 }
    }

    /// In how many of its columns something is not as it was.
    fn columns_changed(&self, image: &Bgra, lit: i32) -> usize {
        let mut columns: Vec<i32> = self.changed(image, (0, 0), lit).map(|i| i as i32 % self.w).collect();
        columns.sort_unstable();
        columns.dedup();
        columns.len()
    }

    /// The pixels that are not the same ones, `by` further than they were, if this much brighter or darker is still the same. Where
    /// the rows of a page are not a whole number of pixels high, each thing of a row goes to the closest one: a pixel can be the one
    /// above or below, if that is so in both images.
    fn changed(&self, image: &impl Light, by: By, lit: i32) -> impl Iterator<Item = usize> {
        let is_like = move |was: u8, is: i32| (is - i32::from(was)).abs() < lit + LEAST_STEP;
        // Of what is out of it, or under a drawing of the app, nobody knows.
        let was_like = move |i: usize, is: i32| self.px.get(i).is_none_or(|was| *was == 0 || is_like(*was, is));
        let across = self.w as usize;
        (0..self.px.len()).filter(move |i| {
            let Some(is) = self.now(image, *i, by).filter(|is| !was_like(*i, *is)) else { return false };
            let is_there = |up: i32| self.now(image, *i, (by.0, by.1 + up)).is_some_and(|is| is_like(self.px[*i], is));
            !(is_there(-1) || is_there(1)) || !(was_like(i.wrapping_sub(across), is) || was_like(i + across, is))
        })
    }

    /// What is now in the place of one of its pixels, `by` further. None out of the image.
    fn now(&self, image: &impl Light, i: usize, by: By) -> Option<i32> {
        let (w, h) = image.size();
        let (x, y) = (self.x + by.0 + i as i32 % self.w, self.y + by.1 + i as i32 / self.w);
        ((0..w).contains(&x) && (0..h).contains(&y)).then(|| image.at(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::super::print::tests::{blank, fill, page, paint};
    use super::super::turns::{APART, cards, last_button};
    use super::*;

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
    /// A line of the page, and what is in the image after it is gone round.
    const LINE: Rect = Rect::new(60.0, 292.0, 400.0, 28.0);

    fn at(image: Bgra, at: f64) -> Frame {
        Frame::from_capture(image, DISPLAY, at)
    }

    /// Where the line is in `now`, if it was gone round in `then`.
    fn goes(then: Bgra, now: Bgra) -> Whereabouts {
        Known::of(LINE, &seen(&at(then, 1.0), None), None).place_in(&at(now, 2.0))
    }

    #[test]
    fn it_is_found_wherever_the_page_goes() {
        let page = |from: i32| page(1280, 720, from, 1);
        assert_eq!(goes(page(0), page(0)), Whereabouts::There);
        for by in [-60, 24, 48, 230] {
            assert_eq!(goes(page(0), page(by)), Whereabouts::Moved(Point::new(0.0, f64::from(-by))), "{by}");
        }
        // Another page, and the same one so far down that it is not in view.
        assert_eq!(goes(page(0), self::page(1280, 720, 0, 2)), Whereabouts::Gone);
        assert_eq!(goes(page(0), page(2400)), Whereabouts::Gone);
    }

    #[test]
    fn a_window_that_is_moved_takes_it_along() {
        let desk = |x: f64, y: f64| {
            let mut image = Bgra::filled(1280, 720, 60, 90, 40);
            paint(&mut image, Rect::new(x, y, 700.0, 500.0), (x as i32, y as i32), 1);
            image
        };
        assert_eq!(goes(desk(40.0, 40.0), desk(310.0, 175.0)), Whereabouts::Moved(Point::new(270.0, 135.0)));
    }

    /// A list with its rows this high: some words, a number of four strokes and a button that is the same in every row. A stroke can
    /// have a gap, as small as the one that makes a 5 of a 6. `on`: the ones whose button is lit.
    fn list_of(high: f64, rows: &[(i32, u32)], on: &[u32]) -> Bgra {
        let mut image = Bgra::filled(1280, 720, 250, 250, 250);
        for (i, (words, number)) in rows.iter().enumerate() {
            // Each thing goes to the closest pixel.
            let y = |of: f64| (100.0 + high * i as f64 + of).round();
            paint(&mut image, Rect::new(0.0, y(0.0), 500.0, 24.0), (0, y(0.0) as i32 - 24 * words), 1);
            for bit in 0..4 {
                let x = 520.0 + 5.0 * f64::from(bit);
                image.fill_rect(Rect::new(x, y(6.3), 2.0, 10.0), 20, 20, 20);
                if number >> bit & 1 == 0 {
                    image.fill_rect(Rect::new(x, y(6.3) + 4.0, 2.0, 3.0), 250, 250, 250);
                }
            }
            let (b, g, r) = if on.contains(number) { (40, 160, 40) } else { (200, 90, 60) };
            image.fill_rect(Rect::new(1100.0, y(0.2), 80.0, 24.0), b, g, r);
            image.fill_rect(Rect::new(1116.0, y(0.2) + 8.0, 48.0, 8.0), 250, 250, 250);
        }
        image
    }

    fn list(rows: &[(i32, u32)], on: &[u32]) -> Bgra {
        list_of(48.0, rows, on)
    }

    /// In the third row: its words with their number, and its button.
    const IN_THE_THIRD: [Rect; 2] = [Rect::new(30.0, 188.0, 520.0, 40.0), Rect::new(1096.0, 192.0, 88.0, 32.0)];

    /// Another one comes in above the one they went round, or goes away, or it is that one that does. Its name can be almost the same as
    /// the ones of the others, and its button, just the same.
    #[test]
    fn the_one_that_takes_its_place_in_a_list_is_not_it() {
        let name = |place: Whereabouts| match place {
            // Up to a pixel less or more: the rows can be of any height.
            Whereabouts::Moved(by) if by.x == 0.0 => format!("{} rows", (by.y / 48.0 * 20.0).round() / 20.0),
            other => format!("{other:?}"),
        };
        let check = |area: Rect, high: f64, (words, gone): (fn(u32) -> i32, &str)| {
            let rows = |numbers: &[u32]| list_of(high, &numbers.iter().map(|n| (words(*n), *n)).collect::<Vec<_>>(), &[]);
            let known = Known::of(area, &seen(&at(rows(&[1, 2, 3, 4, 5, 6, 7, 8]), 1.0), None), None);
            let goes = |numbers: &[u32]| name(known.place_in(&at(rows(numbers), 2.0)));
            let all = [&[1, 2, 3, 4, 5, 6, 7, 8][..], &[9, 1, 2, 3, 4, 5, 6, 7, 8], &[1, 3, 4, 5, 6, 7, 8], &[1, 2, 4, 5, 6, 7, 8]];
            assert_eq!(all.map(goes), ["There", "1 rows", "-1 rows", gone], "{area:?} in rows of {high}");
            // Not much may change if all of them do at once, but it is not there.
            let others = goes(&[5, 6, 7, 8, 9, 10, 11, 12]);
            assert!(others == "Gone" || others == "Changed", "{area:?} in rows of {high}: {others}");
        };
        std::thread::scope(|all| {
            for (area, high) in IN_THE_THIRD.into_iter().flat_map(|area| [48.0, 47.6, 48.5].map(|high| (area, high))) {
                // If all of them say almost the same, it could also be the same one with another look.
                all.spawn(move || {
                    check(area, high, (|n| n as i32, "Gone"));
                    check(area, high, (|_| 2, "Changed"));
                });
            }
        });
    }

    /// The button changes, and there are others that are as it was.
    #[test]
    fn what_changes_is_not_another_one_that_is_as_it_was() {
        let rows: Vec<(i32, u32)> = (1..9).map(|n| (n as i32, n)).collect();
        let known = Known::of(IN_THE_THIRD[1], &seen(&at(list(&rows, &[5]), 1.0), None), None);
        for on in [&[3, 5][..], &[3]] {
            let place = known.place_in(&at(list(&rows, on), 2.0));
            assert!(matches!(place, Whereabouts::There | Whereabouts::Changed), "{on:?}: {place:?}");
        }
        // With the same words in all of them, nobody can tell once something moves.
        let twins = |n: usize| list(&vec![(2, 3); n], &[]);
        let known = Known::of(IN_THE_THIRD[1], &seen(&at(twins(6), 1.0), None), None);
        assert_eq!([6, 5].map(|n| known.place_in(&at(twins(n), 2.0))), [Whereabouts::There, Whereabouts::Changed]);
    }

    /// The row under the pointer has another ground, and a bin that the other ones do not show. They have just got there when they go
    /// round something, or they were there already.
    #[test]
    fn what_the_row_under_the_pointer_shows_is_of_that_row() {
        const NOW: [u32; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
        let with_pointer = |high: f64, ground: u8, numbers: &[u32], on: usize| {
            let mut image = list_of(high, &numbers.iter().map(|n| (*n as i32, *n)).collect::<Vec<_>>(), &[]);
            let y = 100.0 + high * on as f64;
            for p in (y as usize * 1280..(y + high) as usize * 1280).map(|i| i * 4) {
                image.data[p..p + 3].iter_mut().filter(|c| **c == 250).for_each(|c| *c = ground);
            }
            for (x, up, w, h) in [(0.0, 2.0, 16.0, 2.0), (5.0, 0.0, 6.0, 2.0), (2.0, 4.0, 2.0, 12.0), (12.0, 4.0, 2.0, 12.0), (2.0, 14.0, 12.0, 2.0)] {
                image.fill_rect(Rect::new(1010.0 + x, y + 4.0 + up, w, h), 95, 99, 104);
            }
            image
        };
        let check = |high: f64, ground: u8, from: usize| {
            let screen = |numbers: &[u32], on: usize| with_pointer(high, ground, numbers, on);
            let in_row = |row: f64, x: f64, w: f64| {
                let area = Rect::new(x, 100.0 + high * row, w, high.min(28.0));
                Known::of(area, &seen(&at(screen(&NOW, 2), 1_000.0), None), Some(&seen(&at(screen(&NOW, from), 400.0), None)))
            };
            let known = |x: f64, w: f64| in_row(2.0, x, w);
            let (words, bin, whole) = (known(30.0, 520.0), known(1000.0, 36.0), known(10.0, 1180.0));
            let goes = |known: &Known, numbers: &[u32], on: usize| known.place_in(&at(screen(numbers, on), 2_000.0));
            let what = format!("rows of {high}, on {ground}, from row {from}");
            // Also a piece of it and one of the row above or below.
            let bins = [1.4, 1.7, 2.3, 2.6].map(|row| in_row(row, 1000.0, 36.0));
            for on in [0, 1, 2, 3, 4] {
                assert_eq!(goes(&words, &NOW, on), Whereabouts::There, "{what} to {on}: nothing has moved");
                for bin in bins.iter().chain([&bin]).map(|bin| goes(bin, &NOW, on)) {
                    assert!(!matches!(bin, Whereabouts::Moved(_)), "{what} to {on}: that is the bin of that one: {bin:?}");
                }
            }
            assert_eq!(goes(&words, &[9, 1, 2, 3, 4, 5, 6, 7, 8], 2), Whereabouts::Moved(Point::new(0.0, high)), "{what}: one comes in");
            // Another one comes in, it goes away, and the wheel. The first one is not where it was, nor anything like it.
            for numbers in [&[9, 1, 2, 3, 4, 5, 6, 7, 8][..], &[1, 2, 4, 5, 6, 7, 8], &[11, 12, 13, 14, 15, 16, 17]] {
                for known in [&bin, &whole] {
                    let place = goes(known, numbers, 2);
                    assert!(matches!(place, Whereabouts::Changed | Whereabouts::Gone), "{what}, and then {numbers:?}: {place:?}");
                }
            }
        };
        std::thread::scope(|all| {
            for (high, ground) in [(24.0, 235), (40.0, 250), (40.0, 235), (56.0, 221)] {
                for from in [2, 5] {
                    all.spawn(move || check(high, ground, from));
                }
            }
        });
    }

    /// «Read more», at the end of every piece of a page.
    #[test]
    fn if_it_goes_out_of_view_it_is_not_another_one_that_comes_in() {
        let link = |x: f64, y: f64| Rect::new(x, y, 60.0, 14.0);
        let pieces = |from: i32| {
            let mut image = page(1280, 720, from, 1);
            for i in 0..12_i32 {
                let at = link(f64::from(120 + 97 * (i * i % 7)), f64::from(150 + 144 * i - from));
                if at.y > 0.0 && at.max_y() < 720.0 {
                    image.fill_rect(at.inset(-3.0), 250, 250, 250);
                    (0..8).for_each(|k| image.fill_rect(Rect::new(at.x + 7.0 * f64::from(k), at.y + f64::from(k % 3), 3.0, 10.0), 200, 60, 20));
                }
            }
            image
        };
        let known = Known::of(link(120.0, 150.0).inset(-6.0), &seen(&at(pieces(0), 1.0), None), None);
        assert_eq!(known.place_in(&at(pieces(72), 2.0)), Whereabouts::Moved(Point::new(0.0, -72.0)));
        for from in [240, 387, 600] {
            assert_eq!(known.place_in(&at(pieces(from), 2.0)), Whereabouts::Gone, "{from}");
        }
    }

    #[test]
    fn a_place_that_changes_where_it_is_is_still_that_place() {
        let still = page(1280, 720, 0, 1);
        // Its colours turn round when the pointer comes over it.
        let mut lit = still.clone();
        for y in 292..320_usize {
            for x in 60..460_usize {
                let i = (y * 1280 + x) * 4;
                lit.data[i..i + 3].iter_mut().for_each(|c| *c = 255 - *c);
            }
        }
        assert_eq!(goes(still.clone(), lit), Whereabouts::Changed);
        // If there is nothing there any more, it is gone.
        let mut empty = still.clone();
        empty.fill_rect(LINE.inset(-20.0), 250, 250, 250);
        assert_eq!(goes(still.clone(), empty), Whereabouts::Gone);
        // Moving pictures: there is nothing there of what there was. If it is more than what they go round, it can also be a page that
        // was still sliding.
        let film = |second: u32| page(1280, 720, 0, 10 + second);
        let small = |second: u32| {
            let mut image = still.clone();
            paint(&mut image, LINE, (0, 0), 10 + second);
            image
        };
        for (pictures, place) in [(&small as &dyn Fn(u32) -> Bgra, Whereabouts::There), (&film, Whereabouts::Changed)] {
            let (before, then) = (seen(&at(pictures(0), 1.0), None), seen(&at(pictures(1), 500.0), None));
            assert_eq!(Known::of(LINE, &then, Some(&before)).place_in(&at(pictures(2), 900.0)), place);
        }
        // In a page that was still, that is not a film.
        let before = seen(&at(still.clone(), 1.0), None);
        let known = Known::of(LINE, &seen(&at(still, 500.0), None), Some(&before));
        assert_eq!(known.place_in(&at(film(2), 900.0)), Whereabouts::Gone);
    }

    #[test]
    fn with_nothing_to_know_it_by_it_stays_where_it_was() {
        let blank = || Bgra::filled(1280, 720, 250, 250, 250);
        assert_eq!([blank(), page(1280, 720, 0, 1)].map(|now| goes(blank(), now)), [Whereabouts::There, Whereabouts::Changed]);
        // Next to something: the page goes, and there is as much of nothing in other places.
        let gap = |from: i32| {
            let mut image = page(1280, 720, from, 1);
            image.fill_rect(Rect::new(LINE.x, LINE.y - 30.0 - f64::from(from), LINE.w, LINE.h + 40.0), 250, 250, 250);
            image
        };
        assert_eq!([0, 90, 170].map(|from| goes(gap(0), gap(from))), [Whereabouts::There, Whereabouts::Changed, Whereabouts::Changed]);
        // Nor in an image of another size, or of another monitor.
        let known = Known::of(LINE, &seen(&at(page(1280, 720, 0, 1), 1.0), None), None);
        assert_eq!(known.place_in(&at(page(1920, 1080, 0, 2), 2.0)), Whereabouts::There);
        let other = Frame::from_capture(page(1280, 720, 0, 2), Rect::new(1280.0, 0.0, 1280.0, 720.0), 2.0);
        assert_eq!(known.place_in(&other), Whereabouts::There);
    }

    /// Where the marks come out in the captures, the ones that were there are not what they went round.
    #[test]
    fn what_the_app_had_drawn_there_is_not_part_of_it() {
        let ours = Rect::new(40.0, 280.0, 440.0, 52.0);
        let mut then = page(1280, 720, 0, 1);
        // A frame round it, two pixels wide.
        let edges = [
            Rect::new(ours.x, ours.y, ours.w, 2.0),
            Rect::new(ours.x, ours.max_y() - 2.0, ours.w, 2.0),
            Rect::new(ours.x, ours.y, 2.0, ours.h),
            Rect::new(ours.max_x() - 2.0, ours.y, 2.0, ours.h),
        ];
        edges.iter().for_each(|r| then.fill_rect(*r, 0, 140, 255));
        let (across, down) = (ours.w as usize, ours.h as usize);
        let is_ours = |i: usize| edges.iter().any(|r| r.contains(Point::new(ours.x + (i % across) as f64, ours.y + (i / across) as f64)));
        let px = (0..across * down).flat_map(|i| if is_ours(i) { [0, 140, 255, 255] } else { [0; 4] }).collect();
        let cover = Cover { area: ours, px, across };
        let known = Known::of(LINE, &seen(&at(then, 1.0), Some(cover)), None);
        assert_eq!(known.place_in(&at(page(1280, 720, 48, 1), 2.0)), Whereabouts::Moved(Point::new(0.0, -48.0)));
    }

    /// It is that far up, or a pixel from there: things go to the closest one.
    fn is_up(place: Whereabouts, up: f64) -> bool {
        matches!(place, Whereabouts::Moved(by) if by.x == 0.0 && (by.y + up).abs() <= 1.0)
    }

    /// The button of a card, that is the same in the next one, and the page goes, or a new card comes in above.
    #[test]
    fn the_same_button_of_another_card_is_not_it() {
        let mut wrong = Vec::new();
        for wide in [80.0, 160.0] {
            let goes = |then: Bgra, now: Bgra| {
                let area = last_button(wide).inset(-6.0);
                Known::of(area, &seen(&at(then, 1.0), None), None).place_in(&at(now, 2.0))
            };
            for up in [100.0, 300.0, 400.0, 460.0, 600.0, 700.0, APART] {
                let place = goes(cards(0.0, wide, 0), cards(up, wide, 0));
                if !is_up(place, up) && !matches!(place, Whereabouts::Gone | Whereabouts::Changed) {
                    wrong.push(format!("{wide} wide, {up} up: {place:?}"));
                }
            }
            let place = goes(cards(0.0, wide, 1), cards(0.0, wide, 0));
            if !matches!(place, Whereabouts::Gone | Whereabouts::Changed) {
                wrong.push(format!("{wide} wide, a new one comes in: {place:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A film beside it was already changing when they went round it: it is still that one, and so it is once the page goes.
    #[test]
    fn a_film_beside_it_does_not_say_that_it_is_another_one() {
        let area = last_button(160.0).inset(-6.0);
        let with = |up: f64, moment: u32| {
            let mut image = cards(up, 160.0, 0);
            paint(&mut image, Rect::new(1000.0, 200.0, 270.0, 420.0), (960, 200), 100 + moment);
            image
        };
        let [before, now] = [(1.0, 1), (500.0, 2)].map(|(when, moment)| seen(&at(with(0.0, moment), when), None));
        let known = Known::of(area, &now, Some(&before));
        assert_eq!(known.place_in(&at(with(0.0, 3), 900.0)), Whereabouts::There);
        assert!(is_up(known.place_in(&at(with(120.0, 3), 900.0)), 120.0));
    }

    /// They go round a paragraph under a video that is still, or under a slide, and that goes on to another one. The page stays, or goes.
    #[test]
    fn what_changes_over_it_does_not_say_that_it_is_another_one() {
        let display = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let screen = |slide: u32, up: i32, when: f64| {
            let (mut image, by) = (Bgra::filled(1920, 1080, 250, 250, 250), f64::from(up));
            paint(&mut image, Rect::new(60.0, (80.0 - by).max(0.0), 1280.0, 720.0 - (by - 80.0).max(0.0)), (30, 80 - up), 500 + slide);
            paint(&mut image, Rect::new(60.0, 860.0 - by, 1280.0, 220.0 + by), (30, 860 - up), 8);
            Frame::from_capture(image, display, when)
        };
        let known = Known::of(Rect::new(66.0, 864.0, 500.0, 74.0), &seen(&screen(1, 0, 600.0), None), Some(&seen(&screen(1, 0, 1.0), None)));
        assert_eq!(known.place_in(&screen(2, 0, 2_000.0)), Whereabouts::There);
        assert!(is_up(known.place_in(&screen(2, 120, 2_000.0)), 120.0));
    }

    /// Cards side by side, and the row goes on to the next ones. What is above it and what is below it stay.
    #[test]
    fn the_same_button_of_the_next_card_of_a_row_is_not_it() {
        let row = |first: u32| {
            let mut image = blank(1280, 720);
            paint(&mut image, Rect::new(40.0, 30.0, 1200.0, 130.0), (10, 30), 5);
            for i in 0..4 {
                let x = 40.0 + 300.0 * f64::from(i);
                paint(&mut image, Rect::new(x, 200.0, 260.0, 220.0), (x as i32 - 30, 200), 100 + first + i);
                fill(&mut image, Rect::new(x, 440.0, 120.0, 32.0), [60, 60, 210]);
                (0..6).for_each(|k| fill(&mut image, Rect::new(x + 20.0 + 14.0 * f64::from(k), 450.0, 5.0, 12.0), [250; 3]));
                paint(&mut image, Rect::new(x + 140.0, 440.0, 120.0, 32.0), (x as i32 + 130, 440), 200 + first + i);
            }
            paint(&mut image, Rect::new(40.0, 520.0, 1200.0, 200.0), (10, 520), 6);
            image
        };
        for i in 0..4 {
            let area = Rect::new(40.0 + 300.0 * f64::from(i), 440.0, 120.0, 32.0).inset(-6.0);
            let place = Known::of(area, &seen(&at(row(0), 1.0), None), None).place_in(&at(row(1), 2.0));
            let is_right = matches!(place, Whereabouts::Gone | Whereabouts::Changed) || i > 0 && place == Whereabouts::Moved(Point::new(-300.0, 0.0));
            assert!(is_right, "the card {i}: {place:?}");
        }
    }

    /// The card with what there is behind a link, or a menu, over the page.
    fn opens(image: &mut Bgra, at: Rect) {
        fill(image, at.inset(-1.0), [190; 3]);
        paint(image, at, (at.x as i32 - 30, at.y as i32), 40);
        fill(image, Rect { h: at.h / 3.0, ..at.inset(12.0) }, [120, 90, 60]);
    }

    /// A page with a link, that is underlined under the pointer, and a card comes out above it.
    fn link(is_open: bool) -> Bgra {
        let mut image = page(1280, 720, 0, 3);
        if is_open {
            fill(&mut image, Rect::new(302.0, 311.0, 256.0, 2.0), [160, 60, 20]);
            opens(&mut image, Rect::new(290.0, 24.0, 340.0, 260.0));
        }
        image
    }

    /// A page with a bar of menus at the top. The third one, if it is open, is in white on blue.
    fn bar(is_open: bool) -> Bgra {
        let mut image = page(1280, 720, 0, 3);
        fill(&mut image, Rect::new(0.0, 0.0, 1280.0, 60.0), [245; 3]);
        for i in 0..8 {
            let x = 60.0 + 130.0 * f64::from(i);
            let (ground, ink) = if is_open && i == 2 { ([200, 90, 20], [255; 3]) } else { ([245; 3], [40; 3]) };
            fill(&mut image, Rect::new(x, 14.0, 110.0, 32.0), ground);
            for k in 0..9 {
                let at = x + 16.0 + 8.0 * f64::from(k);
                fill(&mut image, Rect::new(at, 24.0, 2.0, 12.0), ink);
                fill(&mut image, Rect::new(at, 24.0 + f64::from((k * 5 + 3 * i) % 10), 5.0, 2.0), ink);
            }
        }
        if is_open {
            opens(&mut image, Rect::new(320.0, 62.0, 560.0, 330.0));
        }
        image
    }

    /// The pointer stays on a link that they have gone round, and a card comes out, or it goes from a menu that was open. It may be
    /// another one, but it has not gone.
    #[test]
    fn what_looks_another_way_under_the_pointer_has_not_gone() {
        let goes = |area: Rect, then: Bgra, now: Bgra| Known::of(area, &seen(&at(then, 1.0), None), None).place_in(&at(now, 2.0));
        let (on_link, on_bar) = (Rect::new(300.0, 292.0, 260.0, 22.0), Rect::new(318.0, 12.0, 114.0, 36.0));
        assert_eq!(goes(on_link, link(false), link(true)), Whereabouts::Changed);
        assert_eq!(goes(on_link, link(true), link(false)), Whereabouts::Changed);
        assert_eq!(goes(on_bar, bar(true), bar(false)), Whereabouts::Changed);
        assert_eq!(goes(on_bar, bar(false), bar(true)), Whereabouts::Changed);
        // With other words in its place, it has.
        assert_eq!(goes(on_link, link(false), page(1280, 720, 48, 3)), Whereabouts::Moved(Point::new(0.0, -48.0)));
        assert_eq!(goes(on_link, link(false), page(1280, 720, 1_200, 3)), Whereabouts::Gone);
    }
}
