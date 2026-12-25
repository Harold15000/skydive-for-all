//! A mark on a thing that moves by itself: where the thing is in each image, past what the app has drawn over it, and first of
//! all, where it has gone while the model was thinking. For that, the last images of the screen are remembered, small, from the
//! moment the model is given one.

use std::collections::VecDeque;
use std::sync::Arc;

use super::object::{Chase, Veil, is_plain};
use super::plain::Step;
use super::print::whole;
use super::{ARRIVES_MS, Look, Monitor};
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{Cover, Stuck, Went};
use crate::core::screen::Bgra;

/// The images that are remembered: this wide, one each time this passes, and this long.
const WIDE: u32 = 512;
const EACH_MS: f64 = 60.0;
const LONG_MS: f64 = 4_000.0;
/// The size of a thing that is only pointed at, in parts of the height of the screen.
const THING: f64 = 0.08;
/// What the app draws takes this many images to be where it was asked to, at most.
const LATE: usize = 3;
/// The pixels of the longest side of what is asked of the marks: the thing is looked at with fewer.
const FINE: f64 = 320.0;
/// With more than this part of the thing hidden by the app itself, nobody knows where it is.
const BLIND: f64 = 0.6;
/// How much of a small change is taken at once: the hand of whoever draws the mark does not tremble. A change this big, in points,
/// is taken whole.
const CALM: f64 = 0.35;
const WHOLE: f64 = 4.0;
const CALM_SIZE: f64 = 0.2;
/// By less than this, in points, it does not move: where the marks come out in the captures, each move is one more image to look at,
/// for all of them.
const STILL: f64 = 0.5;
/// Whoever asks for a mark may do it before what it is for is on the screen: this long after it is drawn, in milliseconds, what comes
/// out where there was nothing is what it is about.
const COMES_OUT_MS: f64 = 2_000.0;
/// Places that are compared to know whether an image brings something new, in each direction, and how much each one has to change.
const PLACES: usize = 24;
const CHANGE: u8 = 6;

/// The last images of the screen, small.
#[derive(Default)]
pub struct Memory(VecDeque<(Rect, f64, Bgra)>);

impl Memory {
    pub fn keep(&mut self, look: &Look) {
        self.0.retain(|(_, at, _)| look.at - at <= LONG_MS);
        let last = self.0.iter().rev().find(|(display, ..)| *display == look.display);
        if last.is_none_or(|(_, at, _)| look.at - at >= EACH_MS) {
            self.0.push_back((look.display, look.at, small(&look.image)));
        }
    }

    pub fn forget(&mut self) {
        self.0 = VecDeque::new();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn after(&self, display: Rect, from: f64) -> impl Iterator<Item = (f64, &Bgra)> {
        self.0.iter().filter(move |(d, at, _)| *d == display && *at > from).map(|(_, at, image)| (*at, image))
    }
}

fn small(image: &Arc<Bgra>) -> Bgra {
    let wide = WIDE.min(image.width);
    let high = (u64::from(image.height) * u64::from(wide) / u64::from(image.width.max(1))).max(1) as u32;
    image.scaled(wide, high)
}

/// What the marks cover of a piece of a monitor, with these many pixels in its longest side at most, where they come out in the
/// captures.
pub type Covers<'a> = &'a dyn Fn(Rect, f64) -> Option<Cover>;

pub struct Hunt {
    id: u64,
    drawn_at: f64,
    /// The screen when another program asked for it, while the one that it counted with may not have come.
    first: Option<Arc<Bgra>>,
    pub display: Rect,
    /// How many pixels the images of its monitor have.
    pixels: (u32, u32),
    /// Pixels of the image in a unit of the desktop.
    scale: f64,
    /// Where the mark was drawn, and what it was drawn around.
    anchor: Point,
    thing: Rect,
    chase: Option<Chase>,
    /// What the marks covered in the last images.
    covers: VecDeque<Cover>,
    /// What there was in some places around it in the last image that was looked at: which byte, and its colour.
    glance: Vec<(usize, [u8; 3])>,
    /// How many times the last image can still be looked at again.
    again: usize,
    /// Where the mark is, and how much it has grown.
    middle: Point,
    grown: f64,
}

impl Hunt {
    pub fn new(mark: Stuck, look: &Look, memory: &Memory, covers: Covers) -> Hunt {
        let counts_on_screen = mark.is_outside || mark.seen.is_none();
        let mut hunt = Hunt::on(mark, look, memory, covers);
        hunt.first = (counts_on_screen && look.at < hunt.drawn_at + ARRIVES_MS).then(|| look.image.clone());
        hunt
    }

    /// On the image where the thing was chosen, if there is one, and on this one.
    fn on(mark: Stuck, look: &Look, memory: &Memory, covers: Covers) -> Hunt {
        let display = look.display;
        let scale = f64::from(look.image.width) / display.w.max(1.0);
        let least = display.h * THING;
        let s = mark.subject;
        let (dx, dy) = if s.w.max(s.h) < 8.0 { (least / 2.0, least / 2.0) } else { (0.0, 0.0) };
        let thing = Rect::new(s.x - dx, s.y - dy, s.w + 2.0 * dx, s.h + 2.0 * dy);
        // Only what is on the screen of it can be known.
        let thing = thing.intersection(&display).unwrap_or(thing);
        let pixels = look.monitor().1;
        let mut hunt = Hunt {
            id: mark.id,
            drawn_at: mark.drawn_at,
            first: None,
            display,
            pixels,
            scale,
            anchor: mark.anchor,
            thing,
            chase: None,
            covers: VecDeque::new(),
            glance: Vec::new(),
            again: 0,
            middle: thing.middle(),
            grown: 1.0,
        };
        let seen = mark.seen.filter(|s| s.display == display && (s.image.width, s.image.height) == pixels);
        let Some(seen) = seen else {
            hunt.start(look, covers);
            return hunt;
        };
        // How it looks, from the image that the model had. Where it is by now, from the small ones, one after another.
        let drawn: VecDeque<Cover> = seen.cover.into_iter().collect();
        hunt.chase = Chase::new(&seen.image, in_image(&thing, display, scale), seen.at, &veil(&drawn, display, scale));
        let Some(chase) = &mut hunt.chase else {
            // There was nothing there yet.
            hunt.look(look, covers);
            return hunt;
        };
        let mut way = memory.after(display, seen.at).filter(|(at, _)| *at < look.at).peekable();
        if way.peek().is_some() {
            let image = small(&seen.image);
            let k = f64::from(image.width) / display.w.max(1.0);
            let mut guide = Chase::new(&image, in_image(&thing, display, k), seen.at, &veil(&drawn, display, k));
            if let Some(guide) = &mut guide {
                way.for_each(|(at, image)| {
                    guide.follow(image, at, &Veil::default());
                });
            }
            match guide.filter(|g| !g.is_lost()) {
                Some(guide) => chase.jump(&in_image(&on_desktop(&guide.area(), display, k), display, scale)),
                // It is not in sight, or it is too small to say: wherever it is.
                None => chase.lose(),
            }
        }
        hunt.look(look, covers);
        // Where it is, at once.
        if let Some(chase) = hunt.chase.as_ref().filter(|c| !c.is_lost()) {
            (hunt.middle, hunt.grown) = (on_desktop(&chase.area(), display, scale).middle(), chase.grown());
        }
        hunt
    }

    /// With nothing but the screen as it is now.
    fn start(&mut self, look: &Look, covers: Covers) {
        let veil = self.veil(covers);
        self.chase = Chase::new(&look.image, in_image(&self.thing, self.display, self.scale), look.at, &veil);
    }

    /// `last` was on the screen until then. If by then all that whoever asked for the mark counted with had come, it is about what
    /// there is in its place, unless it is known where the thing that there was has gone, or that it comes back.
    pub fn rest(&mut self, last: &Look, until: f64, covers: Covers) {
        let Some(first) = self.first.take_if(|_| until >= self.drawn_at + ARRIVES_MS) else { return };
        let veil = self.veil(covers);
        let Some(chase) = &self.chase else { return };
        let place = in_image(&self.thing, self.display, self.scale);
        let is_in = chase.is_in(&last.image, &veil);
        let (to, from) = (chase.area().middle(), place.middle());
        if is_in && (to.x - from.x).hypot(to.y - from.y) > WHOLE * self.scale {
            return;
        }
        let now = Chase::new(&last.image, place, last.at, &veil);
        // What has left there only what is around it is behind something else, or out of the screen.
        let is_bare = now.as_ref().map_or(0.0, Chase::stands_out) < chase.stands_out() / 2.0;
        if is_bare && (is_in || !self.is_another(&first, last, &veil)) {
            return;
        }
        (self.chase, self.middle, self.grown, self.again) = (now, self.thing.middle(), 1.0, 0);
        self.glance.clear();
    }

    /// All that there is around its place is another thing since that image, and not only what there is in it.
    fn is_another(&self, first: &Bgra, last: &Look, veil: &Veil) -> bool {
        let seen = |x: i32, y: i32| {
            const SOME: [u8; 3] = [128; 3];
            (veil.below(SOME, f64::from(x) + 0.5, f64::from(y) + 0.5) == Some(SOME)).then_some(1.0)
        };
        let place = in_image(&self.thing, self.display, self.scale);
        let around = place.inset(-place.w.max(place.h) / 2.0).intersection(&whole(&last.image));
        match Step::between(first, &last.image, (0, 0), self.scale.max(1.0), &seen) {
            Step::Other { area, .. } => around.is_some_and(|around| area.intersection(&around) == Some(around)),
            _ => false,
        }
    }

    /// What the marks cover now around the thing, and what they covered in the last images.
    fn veil(&mut self, covers: Covers) -> Veil {
        let place = self.place();
        self.covers.extend(covers(place.inset(-place.w.max(place.h)), FINE));
        while self.covers.len() > LATE {
            self.covers.pop_front();
        }
        veil(&self.covers, self.display, self.scale)
    }

    pub fn is_of(&self, mark: &Stuck) -> bool {
        (self.id, self.drawn_at) == (mark.id, mark.drawn_at)
    }

    pub fn monitor(&self) -> Monitor {
        (self.display, self.pixels)
    }

    /// Where the thing is, on the desktop.
    pub fn place(&self) -> Rect {
        self.chase.as_ref().map_or(self.thing, |c| on_desktop(&c.area(), self.display, self.scale))
    }

    /// A new image of its monitor.
    pub fn look(&mut self, look: &Look, covers: Covers) {
        // Nobody may have said what there was in between.
        self.first.take_if(|_| look.at >= self.drawn_at + ARRIVES_MS);
        self.again = self.see(look, covers);
    }

    /// There is something to follow, or there may be soon: what is too small or too plain is not followed.
    pub fn is_on(&self, now: f64) -> bool {
        self.chase.is_some() || self.is_coming(now)
    }

    /// There is nothing where it was drawn, but it was not long ago.
    fn is_coming(&self, now: f64) -> bool {
        self.chase.is_none() && now - self.drawn_at < COMES_OUT_MS
    }

    /// The last image did not say where the thing is, and there may be no other one: it is looked at again.
    pub fn is_unsure(&self) -> bool {
        self.again > 0
    }

    /// Something has to be decided soon, with a new image or without it.
    pub fn is_in_doubt(&self, now: f64) -> bool {
        self.first.is_some() && now - self.drawn_at < COMES_OUT_MS || self.is_unsure()
    }

    /// The last image is still on the screen, with what the marks cover now: they have had time to be where they were asked to, and
    /// there may be parts of it where the thing has not been looked for.
    pub fn look_again(&mut self, last: Option<&Look>, now: f64, covers: Covers) {
        let Some(last) = last else {
            self.again = 0;
            return;
        };
        if self.chase.as_ref().is_some_and(|c| c.rests(now)) {
            return;
        }
        self.again -= 1;
        if self.see(&Look { display: last.display, image: last.image.clone(), at: now }, covers) == 0 {
            self.again = 0;
        }
    }

    /// How many more times this image can say something.
    fn see(&mut self, look: &Look, covers: Covers) -> usize {
        let veil = self.veil(covers);
        if self.is_coming(look.at) {
            let area = in_image(&self.thing, self.display, self.scale);
            if !is_plain(&look.image, area, &veil) {
                self.chase = Chase::new(&look.image, area, look.at, &veil);
            }
            return 0;
        }
        let Some(chase) = &mut self.chase else { return 0 };
        let was_lost = chase.is_lost();
        if !was_lost {
            if veil.hides(&chase.area()) > BLIND {
                return LATE;
            }
            // Only the mark has moved, after what it follows. Two in a row are looked at, in case what is new is too faint. It is
            // not looked at again without another image: each look moves the mark a little, and that is one more image.
            let is_echo = |(at, was): &(usize, [u8; 3])| {
                let now = below(&look.image, *at, &veil);
                now.is_none_or(|now| now.iter().zip(was).all(|(a, b)| a.abs_diff(*b) <= CHANGE))
            };
            if !self.glance.is_empty() && self.glance.iter().all(is_echo) {
                self.glance.clear();
                return 0;
            }
        }
        let is_seen = chase.follow(&look.image, look.at, &veil);
        if !veil.px.is_empty() {
            let area = chase.area();
            self.glance = glance(&look.image, &area.inset(-area.w.max(area.h) / 2.0), &veil);
        }
        if !is_seen {
            return chase.turns(&look.image);
        }
        let (to, grown) = (on_desktop(&chase.area(), self.display, self.scale).middle(), chase.grown());
        if was_lost {
            (self.middle, self.grown) = (to, grown);
            return 0;
        }
        let far = (to.x - self.middle.x).hypot(to.y - self.middle.y);
        if far > STILL {
            let k = (far / WHOLE).clamp(CALM, 1.0);
            self.middle = Point::new(self.middle.x + (to.x - self.middle.x) * k, self.middle.y + (to.y - self.middle.y) * k);
        }
        if (grown - self.grown).abs() * self.thing.w.max(self.thing.h) / 2.0 > STILL {
            self.grown += (grown - self.grown) * CALM_SIZE;
        }
        0
    }

    pub fn news(&self) -> Went {
        let c = self.thing.middle();
        // What it was drawn around has gone from one place to the other and has grown: so has the mark, from its own place.
        let to = |c: f64, now: f64, a: f64| now + (a - c) * self.grown - a;
        Went {
            id: self.id,
            drawn_at: self.drawn_at,
            moved: Point::new(to(c.x, self.middle.x, self.anchor.x), to(c.y, self.middle.y, self.anchor.y)),
            grown: self.grown,
            // Something so small or so plain that nobody can follow it stays where it was drawn.
            is_away: self.first.is_none() && self.chase.as_ref().is_some_and(Chase::is_lost),
        }
    }
}

fn in_image(r: &Rect, display: Rect, k: f64) -> Rect {
    Rect::new((r.x - display.x) * k, (r.y - display.y) * k, r.w * k, r.h * k)
}

fn on_desktop(r: &Rect, display: Rect, k: f64) -> Rect {
    Rect::new(display.x + r.x / k, display.y + r.y / k, r.w / k, r.h / k)
}

/// What there is in some places of an area of an image that the marks do not hide.
fn glance(image: &Bgra, area: &Rect, veil: &Veil) -> Vec<(usize, [u8; 3])> {
    let places = |from: f64, long: f64, most: u32| {
        (0..PLACES).map(move |i| from + long * (i as f64 + 0.5) / PLACES as f64).filter(move |v| *v >= 0.0 && *v < f64::from(most))
    };
    let mut out = Vec::with_capacity(PLACES * PLACES);
    for y in places(area.y, area.h, image.height) {
        for x in places(area.x, area.w, image.width) {
            let at = (y as usize * image.width as usize + x as usize) * 4;
            out.extend(below(image, at, veil).map(|color| (at, color)));
        }
    }
    out
}

/// What there is in a pixel of an image, by its first byte, below the marks. None if they hide it.
fn below(image: &Bgra, at: usize, veil: &Veil) -> Option<[u8; 3]> {
    let (x, y) = ((at / 4) % image.width as usize, (at / 4) / image.width as usize);
    veil.below([image.data[at], image.data[at + 1], image.data[at + 2]], x as f64 + 0.5, y as f64 + 0.5)
}

/// What the marks cover of an image that has `k` pixels in each unit of the desktop. It has them as they were in one of the last
/// ones, and nobody knows in which: what is not the same in all of them is not known, and neither is a border, which falls between
/// two pixels.
fn veil(covers: &VecDeque<Cover>, display: Rect, k: f64) -> Veil {
    const UNKNOWN: [u8; 4] = [0, 0, 0, 255];
    let Some(last) = covers.back().filter(|c| c.across > 0 && !c.px.is_empty()) else { return Veil::default() };
    if covers.iter().all(|c| c.px.iter().all(|v| *v == 0)) {
        return Veil::default();
    }
    let (across, row_len) = (last.across, last.across * 4);
    let down = last.px.len() / row_len;
    let mut px = last.px.clone();
    for other in covers.iter().take(covers.len() - 1).filter(|c| c.across > 0) {
        let other_down = other.px.len() / (other.across * 4);
        // The pixel of the other one in the same place of the desktop.
        let places = |count: usize, from: f64, long: f64, other_from: f64, other_long: f64, other_count: usize| -> Vec<Option<usize>> {
            let place = |i: usize| (from + long * (i as f64 + 0.5) / count as f64 - other_from) / other_long * other_count as f64;
            (0..count).map(|i| Some(place(i)).filter(|p| *p >= 0.0 && *p < other_count as f64).map(|p| p as usize)).collect()
        };
        let (a, b) = (&last.area, &other.area);
        let (xs, ys) = (places(across, a.x, a.w, b.x, b.w, other.across), places(down, a.y, a.h, b.y, b.h, other_down));
        for (row, y) in px.chunks_exact_mut(row_len).zip(ys) {
            let theirs = y.map_or(&[][..], |y| &other.px[y * other.across * 4..][..other.across * 4]);
            if row.iter().all(|v| *v == 0) && theirs.iter().all(|v| *v == 0) {
                continue;
            }
            for (p, x) in row.chunks_exact_mut(4).zip(&xs) {
                let its = x.and_then(|x| theirs.get(x * 4..x * 4 + 4)).unwrap_or(&[0; 4]);
                if p.iter().zip(its).any(|(a, b)| a.abs_diff(*b) > 8) {
                    p.copy_from_slice(&UNKNOWN);
                }
            }
        }
    }
    let mut out = px.clone();
    for i in 0..across * down {
        let alpha = |i: usize| px[i * 4 + 3];
        for next in [(i % across + 1 < across).then_some(i + 1), (i + across < across * down).then_some(i + across)].into_iter().flatten() {
            if alpha(i).abs_diff(alpha(next)) > 16 {
                out[i * 4..i * 4 + 4].copy_from_slice(&UNKNOWN);
                out[next * 4..next * 4 + 4].copy_from_slice(&UNKNOWN);
            }
        }
    }
    Veil { area: in_image(&last.area, display, k), px: out, across }
}
