//! How a piece of the screen is known again in another image: by its edges. An edge is two pixels close together and how much
//! brighter one is than the other. A few dozens of them, spread over the piece, are only together where the piece is, also if a
//! part of it is covered or the whole is darker, and to look at them somewhere costs less than a microsecond: the screen can be
//! searched between one image and the next.

use std::cell::Cell;

use super::window::{Window, agrees};
use crate::core::geometry::{Point, Rect};
use crate::core::screen::Bgra;

/// How far something is from where it was, in pixels.
pub type By = (i32, i32);

/// How much of a pixel is seen through what the app draws, from 0 to 1. None: nobody can say.
pub type Seen<'a> = &'a dyn Fn(i32, i32) -> Option<f64>;

/// What the app has painted in an image, as how much is seen of each pixel: one for each way in which it may be there, as nobody knows
/// which one it is. With none, there is nothing of the app.
pub type Coats = [Box<dyn Fn(i32, i32) -> Option<f64>>];

/// Which pixels are not of the screen, because of what the app draws.
pub type Skips<'a> = &'a dyn Fn(i32, i32) -> bool;

/// The image before another one, and how many more places can be looked at of the `LOOKS` that there are for all the marks.
#[derive(Clone, Copy)]
pub struct Before<'a> {
    pub image: &'a Bgra,
    pub looks: &'a Cell<usize>,
}

/// A brightness that changes less than this, of 255, may be noise.
pub const LEAST_STEP: i32 = 14;
/// The edges of what it is about, and the ones around it.
const CORE_EDGES: usize = 96;
const RING_EDGES: usize = 80;
/// With fewer, nobody can tell where it is, and with fewer than a few inside, there is nothing there.
pub const FEWEST_EDGES: usize = 20;
const A_FEW: usize = 8;
/// With fewer that are clear right beside it, that says nothing.
const A_COUPLE: usize = 4;
/// Pixels that are looked at for the edges of an area, about.
const SAMPLES: f64 = 60_000.0;
/// What is around it, in points: more if there is little to see. But with nothing up to here, a thing is known by itself: what is
/// further may stay when it goes, as the frame of a browser and the desktop do.
const RINGS: [f64; 5] = [60.0, 130.0, 280.0, 600.0, 20_000.0];
const NEAR: f64 = 130.0;
/// What is further, up to here, does not say where it is, but whether it can have gone so far: the rest of the page goes too.
const WIDE: f64 = 420.0;
const WIDE_EDGES: usize = 160;
/// How much of it there has to be there, less if the piece itself is as it was: the page can be a small list in a window that is
/// still. And how far is far, in points.
const AGREES: f64 = 0.30;
const AGREES_EXACT: f64 = 0.12;
const FAR: f64 = 60.0;
/// If this much of it is neither there nor where it was, that is another one like it: the same button of another card. In a page with a lot
/// of white, what says which one it is is little: many edges are looked at, and only the ones that are clear.
const LOST: f64 = 0.15;
const FURTHER_EDGES: usize = 480;
/// The same with the ones that are faint, if there is little that is clear.
const LOST_FAINT: f64 = 0.3;
/// A row that is under the pointer gets another ground, less different than this.
pub const CLEAR: i32 = 40;
/// If more than this was not there a moment before, it was the page that was going.
const STAYED: f64 = 0.5;
/// What is at its height, to both sides, says which row of a list it is, also far away. If this part of what is not there any more is at
/// the height of another one like it, that is all there, it has gone with it.
const ROW_EDGES: usize = 600;
const GOES: f64 = 0.75;
pub const WHOLE: f64 = 0.9;
/// The whole image is searched this many times smaller.
pub const SHRINK: i32 = 4;
/// The places of the small image that are looked at in the big one.
const PEAKS: usize = 48;
/// The rows that a list can have on the screen.
const MANY: usize = 80;
/// To know if something has gone with its window, it is looked at in all the places where there is one like it. Between two images there is
/// time for about this many places, for all the marks together: what is not looked at is not known.
pub const LOOKS: usize = 40;

/// How much of it there has to be in a place: where it was or where it was going, and anywhere else. In another page there is
/// almost always less than half, and where it really is, nine tenths, unless something covers it.
pub const ENOUGH: f64 = 0.40;
pub const SURE: f64 = 0.55;
/// With less, it is not even worth finishing to look, and nor is it to look at what the app may have painted over it.
const LEAST: f64 = 0.2;
const PERHAPS: f64 = 0.3;
/// Not a pixel of it has changed, or almost.
const AS_IT_WAS: f64 = 0.97;
/// Of what is behind something that lets less than this through, nothing is known.
pub const THROUGH: f64 = 0.25;

pub trait Light {
    fn size(&self) -> (i32, i32);
    /// The brightness of a pixel inside.
    fn at(&self, x: i32, y: i32) -> i32;
}

impl Light for Bgra {
    fn size(&self) -> (i32, i32) {
        (self.width as i32, self.height as i32)
    }

    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> i32 {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = &self.data[i..i + 3];
        (i32::from(p[0]) + 2 * i32::from(p[1]) + i32::from(p[2])) >> 2
    }
}

/// An image `SHRINK` times smaller, or a piece of it, only with its brightness.
pub struct Small {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u8>,
}

impl Small {
    pub fn of(image: &Bgra) -> Small {
        let (w, h) = (image.width as i32 / SHRINK, image.height as i32 / SHRINK);
        let (n, row) = (SHRINK as usize, image.width as usize * 4);
        let mut px = Vec::with_capacity((w * h) as usize);
        let mut sums = vec![0u32; w as usize];
        for y in 0..h as usize {
            sums.fill(0);
            for line in 0..n {
                let from = (y * n + line) * row;
                for (sum, block) in sums.iter_mut().zip(image.data[from..from + row].chunks_exact(4 * n)) {
                    *sum += block.chunks_exact(4).map(|p| u32::from(p[0]) + 2 * u32::from(p[1]) + u32::from(p[2])).sum::<u32>();
                }
            }
            px.extend(sums.iter().map(|s| (s / (4 * n * n) as u32) as u8));
        }
        Small { w, h, px }
    }
}

impl Light for Small {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> i32 {
        i32::from(self.px[(y * self.w + x) as usize])
    }
}

/// An edge that is as it was.
const ONE: i32 = 1 << 16;

#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub x: i32,
    pub y: i32,
    /// Where the other pixel is.
    dx: i32,
    dy: i32,
    /// How much brighter the other one is.
    step: i32,
    /// `ONE` divided by it, to go fast.
    part: i32,
    /// It is of what the mark is about, and not of what is around it.
    is_core: bool,
}

impl Edge {
    /// How much of it is seen where it is, if that is the same all over it. None: nobody can say, or it is too little. `n`: how many
    /// pixels of the image are in each one of its own.
    fn shade(&self, n: i32, seen: Seen) -> Option<f64> {
        let (here, there) = (seen(self.x * n, self.y * n)?, seen((self.x + self.dx) * n, (self.y + self.dy) * n)?);
        (here >= THROUGH && (here - there).abs() < 0.03).then_some(here)
    }

    /// The same one through something that lets this much through.
    fn through(self, seen: f64) -> Edge {
        if seen == 1.0 {
            return self;
        }
        let step = (f64::from(self.step) * seen).round() as i32;
        let step = if step == 0 { self.step.signum() } else { step };
        Edge { step, part: ONE / step.abs(), ..self }
    }

    /// It is there, more or less as it was.
    pub fn is_at(&self, image: &impl Light, by: By) -> bool {
        let ((w, h), (x, y)) = (image.size(), (self.x + by.0, self.y + by.1));
        let is_in = x >= 0 && y >= 0 && x + self.dx < w && y + self.dy < h;
        is_in && 2 * (image.at(x + self.dx, y + self.dy) - image.at(x, y) - self.step).abs() <= self.step.abs()
    }

    /// Not only it: each pixel from one of its two to the other one is in the other image as it is in this one. An edge that is not a
    /// thin line also looks like itself one pixel further.
    pub fn is_exactly_at(&self, image: &Bgra, other: &Bgra, by: By) -> bool {
        let (w, h) = Light::size(other);
        (0..=self.dx.max(self.dy)).all(|i| {
            let (x, y) = (self.x + i.min(self.dx), self.y + i.min(self.dy));
            let (tx, ty) = (x + by.0, y + by.1);
            tx >= 0 && ty >= 0 && tx < w && ty < h && (other.at(tx, ty) - image.at(x, y)).abs() < LEAST_STEP
        })
    }

    pub fn is_of_the_app(&self, skips: Skips) -> bool {
        skips(self.x, self.y) || skips(self.x + self.dx, self.y + self.dy)
    }

    /// Where it is.
    pub fn point(&self) -> Point {
        Point::new(f64::from(self.x), f64::from(self.y))
    }

    /// One of its pixels is at least this much brighter than the other one.
    pub fn is_clear(&self, least: i32) -> bool {
        self.step.abs() >= least
    }

    /// Its two pixels.
    pub fn sides(&self) -> [(i32, i32); 2] {
        [(self.x, self.y), (self.x + self.dx, self.y + self.dy)]
    }

    /// The same one in an image where all is `by` further back.
    pub fn back(self, by: By) -> Edge {
        Edge { x: self.x - by.0, y: self.y - by.1, ..self }
    }
}

/// The brightness of a pixel of the image.
#[inline(always)]
pub fn light(image: &Bgra, x: i32, y: i32) -> i32 {
    image.at(x, y)
}

pub fn whole(image: &Bgra) -> Rect {
    Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height))
}

/// How far apart the two pixels of an edge are.
pub fn reach(scale: f64) -> i32 {
    (2.0 * scale).round().max(2.0) as i32
}

/// The strongest edges of `area`, about `count`, spread over it, among the ones that count.
pub fn edges(image: &impl Light, area: &Rect, count: usize, reach: i32, counts: impl Fn(&Edge) -> bool) -> Vec<Edge> {
    let Some(cells) = Cells::of(image.size(), area, count, reach) else { return Vec::new() };
    let mut best = cells.empty();
    cells.each(|cell, x, y| best[cell].see(image, (x, y), reach, &counts));
    best.into_iter().flat_map(|cell| cell.0).flatten().collect()
}

/// The ones of the first image of each pair that are not where they were in the other one, among the ones that count. All the pairs are of
/// the same two, that are as big: otherwise, there are none.
pub fn changed<const N: usize>(
    pairs: [(&Bgra, &Bgra); N],
    area: &Rect,
    count: usize,
    reach: i32,
    counts: impl Fn(&Edge) -> bool,
) -> [Vec<Edge>; N] {
    let (a, b) = pairs[0];
    let cells = Cells::of(a.size(), area, count, reach).filter(|_| a.size() == b.size());
    let Some(cells) = cells else { return pairs.map(|_| Vec::new()) };
    let mut best = pairs.map(|_| cells.empty());
    let (row, reach_in) = (a.width as usize * 4, reach as usize);
    cells.each(|cell, x, y| {
        // Almost all of a screen is as it was, and this is all that is done with it.
        let from = y as usize * row + x as usize * 4;
        let is_the_same = |from: usize, pixels: usize| a.data[from..from + 4 * pixels] == b.data[from..from + 4 * pixels];
        if is_the_same(from, reach_in + 1) && (1..=reach_in).all(|down| is_the_same(from + down * row, 1)) {
            return;
        }
        for (best, (here, there)) in best.iter_mut().zip(pairs) {
            best[cell].see(here, (x, y), reach, &|e| !e.is_exactly_at(here, there, (0, 0)) && counts(e));
        }
    });
    best.map(|best| best.into_iter().flat_map(|cell| cell.0).flatten().collect())
}

/// The strongest edge of each kind.
#[derive(Clone, Default)]
struct Strongest([Option<Edge>; 2]);

impl Strongest {
    #[inline(always)]
    fn see(&mut self, image: &impl Light, (x, y): By, reach: i32, counts: &impl Fn(&Edge) -> bool) {
        let here = image.at(x, y);
        for (best, (dx, dy)) in self.0.iter_mut().zip([(reach, 0), (0, reach)]) {
            let step = image.at(x + dx, y + dy) - here;
            if step.abs() >= LEAST_STEP && best.is_none_or(|b| b.step.abs() < step.abs()) {
                let edge = Edge { x, y, dx, dy, step, part: ONE / step.abs(), is_core: false };
                if counts(&edge) {
                    *best = Some(edge);
                }
            }
        }
    }
}

/// The parts of an area where an edge of each kind is looked for.
struct Cells {
    from: By,
    to: By,
    /// How many there are, to each side.
    count: By,
}

impl Cells {
    /// `count`: how many edges, about. None: the area is nothing.
    fn of((w, h): By, area: &Rect, count: usize, reach: i32) -> Option<Cells> {
        let from = (area.x.floor().max(0.0) as i32, area.y.floor().max(0.0) as i32);
        let to = ((area.max_x().ceil() as i32).min(w - reach), (area.max_y().ceil() as i32).min(h - reach));
        if to.0 - from.0 < 2 || to.1 - from.1 < 2 {
            return None;
        }
        let (aw, ah, cells) = (f64::from(to.0 - from.0), f64::from(to.1 - from.1), (count as f64 / 2.0).max(1.0));
        let across = ((cells * aw / ah).sqrt().round().max(1.0)).min(cells);
        Some(Cells { from, to, count: (across as i32, (cells / across).ceil() as i32) })
    }

    fn empty(&self) -> Vec<Strongest> {
        vec![Strongest::default(); (self.count.0 * self.count.1) as usize]
    }

    /// Each pixel that is looked at, and in which one it is.
    #[inline(always)]
    fn each(&self, mut look: impl FnMut(usize, i32, i32)) {
        let ((x0, y0), (x1, y1), (nx, ny)) = (self.from, self.to, self.count);
        let every = ((f64::from(x1 - x0) * f64::from(y1 - y0) / SAMPLES).sqrt().ceil() as i32).max(1);
        // Not in rows nor in columns: a straight line, such as the border of a window, could be between two of them.
        let of_row = (x0..x1).step_by(every as usize).zip((0..every).cycle());
        let of_row: Vec<(i32, i32, i32)> = of_row.map(|(x, down)| (x, down, (x - x0) * nx / (x1 - x0))).collect();
        for (y, across) in (y0..y1).step_by(every as usize).zip((0..every).cycle()) {
            let row = (y - y0) * ny / (y1 - y0) * nx;
            for (x, down, column) in &of_row {
                if x + across < x1 && y + down < y1 {
                    look((row + column) as usize, x + across, y + down);
                }
            }
        }
    }
}

/// How much of it is in a place, from 0 to 1, among the edges that are inside the image. None: less than `least`, which is known
/// by looking at a few, or almost nothing would be inside.
#[inline(always)]
fn likeness(edges: &[Edge], image: &impl Light, by: By, least: f64) -> Option<f64> {
    let (w, h) = image.size();
    let least = (least * 256.0) as i32;
    let (mut sum, mut inside) = (0, 0);
    for (i, e) in edges.iter().enumerate() {
        let part = match i {
            8 => 2,
            20 => 3,
            44 => 4,
            _ => 0,
        };
        if part > 0 && sum * 5 < inside * least * part {
            return None;
        }
        let (x, y) = (e.x + by.0, e.y + by.1);
        if x < 0 || y < 0 || x + e.dx >= w || y + e.dy >= h {
            continue;
        }
        inside += 1;
        let step = image.at(x + e.dx, y + e.dy) - image.at(x, y);
        sum += (ONE - (step - e.step).abs() * e.part).max(0) >> 8;
    }
    (inside > 0 && inside as usize * 3 >= edges.len() && sum >= inside * least).then(|| f64::from(sum) / (256.0 * f64::from(inside)))
}

/// Somewhere it could be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub by: By,
    /// How much of it is there, from 0 to 1.
    pub like: f64,
}

/// The best places found so far, each one far from the rest.
struct Best {
    places: Vec<Place>,
    most: usize,
    apart: i32,
}

impl Best {
    fn new(most: usize, apart: i32) -> Best {
        Best { places: Vec::with_capacity(most + 1), most, apart }
    }

    fn add(&mut self, place: Place) {
        let near = |p: &Place| (p.by.0 - place.by.0).abs() <= self.apart && (p.by.1 - place.by.1).abs() <= self.apart;
        if self.places.len() == self.most && self.places.last().is_some_and(|p| p.like >= place.like) {
            return;
        }
        if self.places.iter().any(|p| near(p) && p.like >= place.like) {
            return;
        }
        self.places.retain(|p| !near(p));
        let at = self.places.partition_point(|p| p.like >= place.like);
        self.places.insert(at, place);
        self.places.truncate(self.most);
    }

    fn top(&self) -> f64 {
        self.places.first().map_or(0.0, |p| p.like)
    }

    /// What it takes to be among them.
    fn bar(&self) -> f64 {
        if self.places.len() < self.most { 0.0 } else { self.places.last().map_or(0.0, |p| p.like) }
    }

    /// The best one. Among several that are as good, the closest to `near`; but if they are not good, it is none of them.
    fn choice(&self, near: By) -> Option<Place> {
        let first = self.places.first()?;
        if first.like < SURE && self.places.get(1).is_some_and(|p| p.like >= 0.75 * first.like) {
            return None;
        }
        let far = |p: &Place| (p.by.0 - near.0).pow(2) + (p.by.1 - near.1).pow(2);
        self.places.iter().filter(|p| p.like >= 0.92 * first.like).min_by_key(|p| far(p)).copied()
    }
}

/// What a piece of an image is known by.
#[derive(Clone, Debug)]
pub struct Print {
    /// The edges of what it is about and of what is around it.
    own: Vec<Edge>,
    /// The same, in an image `SHRINK` times smaller.
    small: Vec<Edge>,
    /// The ones of what is further.
    wide: Vec<Edge>,
    /// The same, many more, to know if it is another one like it, and the ones of those that have been there each time that it was seen.
    further: Vec<Edge>,
    steady: Vec<Edge>,
    /// The ones of what is at its height.
    row: Vec<Edge>,
    /// What was right beside it when it was drawn. In a print that is taken on the way there can be what was behind its window.
    drawn: Vec<Edge>,
    /// It has gone out of view with its page since it was last seen.
    pub is_out: bool,
    /// What it is about, in the image it comes from.
    core: Rect,
    scale: f64,
}

/// Some edges as they are seen `by` further through what the app has painted there, without the ones that nobody can see.
fn through(edges: &[Edge], by: By, seen: Seen) -> Vec<Edge> {
    edges.iter().filter_map(|e| e.back((-by.0, -by.1)).shade(1, seen).map(|shade| e.through(shade))).collect()
}

/// The brightness of a few pixels, and how much of each one was seen. None: nobody can say.
pub struct Glimpse(Vec<Option<(f64, i32)>>);

impl Glimpse {
    /// There is something else in a good part of what is known in the two.
    pub fn is_another(&self, now: &Glimpse) -> bool {
        let both = || self.0.iter().zip(&now.0).filter_map(|(a, b)| (*a).zip(*b)).filter(|(a, b)| (a.0 - b.0).abs() < 0.03);
        let changed = both().filter(|(a, b)| (a.1 - b.1).abs() > 10).count();
        changed > 0 && changed * 10 >= both().count()
    }

    pub fn known(&self) -> usize {
        self.0.iter().flatten().count()
    }
}

impl Print {
    /// The one of what is in `core` and around it. `scale`: how many pixels a point has. `seen`: how much is seen of each pixel through
    /// what the app itself has painted, and will be once it paints the mark. None if there is nothing to know it by.
    pub fn take(image: &Bgra, core: Rect, scale: f64, seen: Seen) -> Option<Print> {
        let print = Print::of(image, core, scale, false, &|e| e.shade(1, seen).is_some(), &|e| e.shade(SHRINK, seen).is_some());
        print.map(|print| print.bare(seen)).map(|print| Print { drawn: print.beside(), ..print })
    }

    /// The same mark, with a print that has been taken on the way: it was drawn where it was.
    pub fn instead_of(self, first: Option<&Print>) -> Print {
        Print { drawn: first.map(|print| print.drawn.clone()).unwrap_or_default(), ..self }
    }

    /// What is clear right beside it.
    fn beside(&self) -> Vec<Edge> {
        self.own.iter().filter(|e| !e.is_core && e.is_clear(CLEAR)).copied().collect()
    }

    /// The one of a place that was `by` further in the image `before`, only of what is not where it was in the next one: what stays
    /// in the screen when a page goes away is not of the page.
    pub fn left(before: &Bgra, image: &Bgra, core: Rect, by: By, scale: f64, seen: Seen) -> Option<Print> {
        let small = Small::of(image);
        let is_small = |e: &Edge| e.shade(SHRINK, seen).is_some() && !e.is_at(&small, (0, 0));
        Print::further(before, core, by, scale, seen, &|e| e.shade(1, seen).is_some() && !e.is_at(image, (0, 0)), &is_small)
    }

    /// The one of all that there is around a place that is `by` further, whatever it is of.
    pub fn around(image: &Bgra, core: Rect, by: By, scale: f64, seen: Seen) -> Option<Print> {
        Print::further(image, core, by, scale, seen, &|e| e.shade(1, seen).is_some(), &|e| e.shade(SHRINK, seen).is_some())
    }

    fn further(
        image: &Bgra,
        core: Rect,
        by: By,
        scale: f64,
        seen: Seen,
        counts: &dyn Fn(&Edge) -> bool,
        small: &dyn Fn(&Edge) -> bool,
    ) -> Option<Print> {
        let place = Rect::new(core.x + f64::from(by.0), core.y + f64::from(by.1), core.w, core.h);
        let mut print = Print::of(image, place, scale, true, counts, small)?.bare(seen);
        let back = |edges: &mut Vec<Edge>, by: By| edges.iter_mut().for_each(|e| *e = e.back(by));
        back(&mut print.own, by);
        back(&mut print.small, (by.0 / SHRINK, by.1 / SHRINK));
        back(&mut print.wide, by);
        back(&mut print.further, by);
        back(&mut print.steady, by);
        back(&mut print.row, by);
        print.core = core;
        Some(print)
    }

    /// How much of it is `by` further in that image, from 0 to 1. None is there if the app hides almost all of it.
    pub fn like(&self, image: &Bgra, by: By, seen: Seen) -> f64 {
        let own = through(&self.own, by, seen);
        let like = (own.len() >= FEWEST_EDGES).then(|| likeness(&own, image, by, 0.0));
        like.flatten().unwrap_or_default()
    }

    /// Only of what is not `by` further in another image. None if it is almost nothing. What the app hides there may be.
    pub fn gone(&self, image: &Bgra, by: By, seen: Seen) -> Option<Print> {
        let small = Small::of(image);
        let far = |n: i32| (by.0 / n, by.1 / n);
        let is_gone = |e: &Edge, n: i32, is_at: &dyn Fn(&Edge) -> bool| {
            e.back((-far(n).0, -far(n).1)).shade(n, seen).is_some_and(|shade| !is_at(&e.through(shade)))
        };
        let mut print = self.clone();
        for edges in [&mut print.own, &mut print.wide, &mut print.further, &mut print.steady, &mut print.row] {
            edges.retain(|e| is_gone(e, 1, &|e| e.is_at(image, by)));
        }
        print.small.retain(|e| is_gone(e, SHRINK, &|e| e.is_at(&small, far(SHRINK))));
        (print.own.len() >= FEWEST_EDGES).then_some(print)
    }

    /// Only of the edges that count, in the image and in the small one. `all_go`: they are all known to go together.
    fn of(
        image: &Bgra,
        core: Rect,
        scale: f64,
        all_go: bool,
        counts: &dyn Fn(&Edge) -> bool,
        small: &dyn Fn(&Edge) -> bool,
    ) -> Option<Print> {
        let (whole, reach) = (whole(image), reach(scale));
        let core = core.intersection(&whole)?;
        let is_in = |r: &Rect, e: &Edge| r.contains(e.point());
        let mut own = edges(image, &core, CORE_EDGES, reach, counts);
        own.iter_mut().for_each(|e| e.is_core = true);
        let (mut around, mut is_alone) = (core, false);
        for far in RINGS {
            let Some(area) = core.inset(-far * scale).intersection(&whole) else { break };
            around = area;
            let ring = edges(image, &area, RING_EDGES, reach, |e| !is_in(&core, e) && counts(e));
            let is_enough = own.len() + ring.len() >= 2 * FEWEST_EDGES || area == whole;
            is_alone = !is_enough && !all_go && own.len() >= A_FEW && far >= NEAR;
            if is_enough || is_alone {
                own.extend(ring);
                break;
            }
        }
        if own.len() < FEWEST_EDGES {
            return None;
        }
        let n = f64::from(SHRINK);
        let area = Rect::new(around.x / n, around.y / n, around.w / n, around.h / n);
        let small = edges(&Small::of(image), &area, CORE_EDGES, 1, small);
        let far = core.inset(-WIDE * scale).intersection(&whole).unwrap_or(whole);
        let wide = edges(image, &far, WIDE_EDGES, reach, |e| !is_alone && !is_in(&around, e) && counts(e));
        let is_clear = |e: &Edge| e.is_clear(CLEAR) && !is_alone && !is_in(&around, e);
        let further = edges(image, &far, FURTHER_EDGES, reach, |e| is_clear(e) && counts(e));
        let row = edges(image, &Rect { x: 0.0, w: whole.w, ..core }, ROW_EDGES, reach, |e| !is_in(&core, e) && counts(e));
        Some(Print { own: mixed(own), small: mixed(small), wide, steady: further.clone(), further, row, drawn: Vec::new(), is_out: false, core, scale })
    }

    /// As it is with nothing over it, from how it was seen through what the app had painted.
    fn bare(mut self, seen: Seen) -> Print {
        let further = [&mut self.further, &mut self.steady, &mut self.row].map(|edges| (edges, 1));
        for (edges, n) in [(&mut self.own, 1), (&mut self.wide, 1), (&mut self.small, SHRINK)].into_iter().chain(further) {
            edges.iter_mut().for_each(|e| *e = e.through(1.0 / e.shade(n, seen).unwrap_or(1.0)));
        }
        self
    }

    /// The part of the image where what it is known by is, `by` further.
    pub fn area(&self, by: By) -> Option<Rect> {
        let point = |e: &Edge| Rect::new(f64::from(e.x + by.0), f64::from(e.y + by.1), 1.0, 1.0);
        self.own.iter().map(point).reduce(Rect::union)
    }

    /// There is something in the place itself, and not only around it.
    pub fn has_core(&self) -> bool {
        self.own.iter().filter(|e| e.is_core).count() >= A_FEW
    }

    /// The app itself covers so much of it `by` further that nobody can tell if it is there.
    pub fn is_blind(&self, coats: &Coats, by: By) -> bool {
        !coats.is_empty() && coats.iter().all(|seen| through(&self.own, by, seen).len() < FEWEST_EDGES)
    }

    /// How much of what it is about is at `by`, without what is around it. None if there is too little to say.
    pub fn core_at(&self, image: &Bgra, coats: &Coats, by: By) -> Option<f64> {
        let inside = |e: &&Edge| (0..image.width as i32).contains(&(e.x + by.0)) && (0..image.height as i32).contains(&(e.y + by.1));
        let of = |core: &[Edge]| {
            // What is out of the image is not seen.
            let part = core.iter().filter(inside).count() as f64 / core.len().max(1) as f64;
            (core.len() >= A_FEW).then(|| part * likeness(core, image, by, 0.0).unwrap_or(0.0))
        };
        let core: Vec<Edge> = self.own.iter().filter(|e| e.is_core).copied().collect();
        if coats.is_empty() {
            return of(&core);
        }
        best_of(coats, |like| *like, |seen| of(&through(&core, by, seen)))
    }

    /// The brightness of a few of its pixels, to know if what is there now keeps on changing.
    pub fn glimpse(&self, image: &Bgra, coats: &Coats, by: By) -> Glimpse {
        let (w, h) = Light::size(image);
        let of = |e: &Edge| {
            let (x, y) = (e.x + by.0, e.y + by.1);
            let is_in = (0..w).contains(&x) && (0..h).contains(&y);
            // Where what the app has painted is not the same in all of them, nobody knows what has changed.
            let seen = coats.iter().map(|seen| seen(x, y)).reduce(|a, b| if a == b { a } else { None }).unwrap_or(Some(1.0));
            seen.filter(|_| is_in).map(|seen| (seen, Light::at(image, x, y)))
        };
        Glimpse(self.own.iter().take(48).map(of).collect())
    }

    /// The best place at most `reach` away from `by`.
    pub fn close(&self, image: &Bgra, coats: &Coats, by: By, reach: i32) -> Option<Place> {
        if coats.is_empty() {
            return closest(&self.own, image, by, reach);
        }
        let own = |by: By, seen: Seen| Some(through(&self.own, by, seen)).filter(|own| own.len() >= FEWEST_EDGES);
        let with = |seen: Seen| {
            let place = closest(&own(by, seen)?, image, by, reach)?;
            // What the app has painted does not go with it.
            let is_there = place.by == by;
            if is_there { Some(place) } else { Some(Place { like: likeness(&own(place.by, seen)?, image, place.by, 0.0)?, ..place }) }
        };
        best_of(coats, |place| place.like, with)
    }

    /// How much the app lets see around there, each value that there is. And all of it, where there is nothing.
    fn shades(&self, coats: &Coats, by: By) -> Vec<f64> {
        const SIDE: i32 = 5;
        let mut out = vec![1.0];
        let area = self.core.inset(-NEAR * self.scale);
        let at = |i: i32, from: f64, long: f64, by: i32| (from + long * f64::from(i) / f64::from(SIDE - 1)) as i32 + by;
        for seen in coats {
            for i in 0..SIDE * SIDE {
                let shade = seen(at(i % SIDE, area.x, area.w, by.0), at(i / SIDE, area.y, area.h, by.1));
                if let Some(shade) = shade.filter(|shade| *shade >= THROUGH && out.iter().all(|other| (other - shade).abs() > 0.05)) {
                    out.push(shade);
                }
            }
        }
        out
    }

    /// Where it has gone. `before`: the image before that one, where it was at `last`.
    pub fn near(&self, image: &Bgra, before: Option<Before>, coats: &Coats, last: By, guess: By) -> Option<Place> {
        let places = self.shades(coats, last).into_iter().flat_map(|shade| {
            let own: Vec<Edge> = self.own.iter().map(|e| e.through(shade)).collect();
            around(&own, &self.core, image, last, guess, 8).places
        });
        self.choice(places, (image, coats), before, last, guess)
    }

    /// Where it is, among some places where it seems to be if it was all seen as well.
    fn choice(&self, places: impl Iterator<Item = Place>, seen: (&Bgra, &Coats), before: Option<Before>, last: By, guess: By) -> Option<Place> {
        let (image, coats) = seen;
        let mut best = Best::new(8, 3);
        if coats.is_empty() {
            places.for_each(|place| best.add(place));
        } else {
            // A part of it may be behind something of the app, or in its shade.
            let closely = |place: Place| self.close(image, coats, place.by, 1);
            places.filter(|place| place.like >= PERHAPS).filter_map(closely).for_each(|place| best.add(place));
        }
        let first = best.choice(guess)?;
        let is_beside = |p: &Place| self.is_beside_the_same(seen, before, last, p.by);
        if self.is_likely(image, coats, &first, last, guess) && is_beside(&first) {
            return Some(first);
        }
        if let Some(place) = before.and_then(|before| self.with_its_window(&best.places, seen, before, last)) {
            return Some(place);
        }
        // There can be another one like it that is closer than it.
        best.places.retain(|p| self.is_likely(image, coats, p, last, guess));
        best.choice(guess).filter(is_beside)
    }

    /// What is right beside it, that `further` does not have, is there too: the name and the price of a product are over its button, and with
    /// others there it is the button of another one. If some of it is missing, it has to have gone there from `last` with all the rest. Close to
    /// there more can be missing: letters that fall between two pixels are not as they were.
    fn is_beside_the_same(&self, seen: (&Bgra, &Coats), before: Option<Before>, last: By, by: By) -> bool {
        let (image, coats) = seen;
        let most = if self.is_far(by, last) { LOST } else { LOST_FAINT };
        let is_there = |edges: &[Edge]| {
            let all: Vec<&Edge> = edges.iter().filter(|e| is_in_view(e, image, by)).collect();
            let gone = all.iter().filter(|e| ![by, last, (0, 0)].iter().any(|at| is_near(e, image, *at))).count();
            all.len() < A_COUPLE || gone as f64 <= most * all.len() as f64
        };
        let is_all_there =
            |beside: &[Edge]| if coats.is_empty() { is_there(beside) } else { coats.iter().any(|seen| is_there(&through(beside, by, seen))) };
        let has_gone = |before: Before| {
            let core = Rect { x: self.core.x + f64::from(last.0), y: self.core.y + f64::from(last.1), ..self.core };
            let window = || Window::beside(before.image, image, coats, core, self.scale);
            self.core_at(before.image, &[], last).is_some_and(|like| like >= SURE) && window().went((by.0 - last.0, by.1 - last.1)).is_sure()
        };
        let is_as_drawn = || !self.drawn.is_empty() && is_all_there(&self.drawn);
        by == last || is_all_there(&self.beside()) || is_as_drawn() || before.is_some_and(has_gone)
    }

    /// What is further from it has gone there too, if it is far: the same line can be somewhere else in the page.
    fn is_likely(&self, image: &Bgra, coats: &Coats, place: &Place, last: By, guess: By) -> bool {
        if place.by == last {
            return self.can_be(image, coats, last);
        }
        let is_far = self.is_far(place.by, last) && self.is_far(place.by, guess);
        let least = if place.like >= 0.9 { AGREES_EXACT } else { AGREES };
        let is_there = |wide: &[Edge]| !is_far || likeness(wide, image, place.by, 0.0).is_none_or(|like| like >= least);
        let agrees = |wide: &[Edge]| wide.len() < FEWEST_EDGES || is_there(wide);
        let all_agrees =
            if coats.is_empty() { agrees(&self.wide) } else { coats.iter().any(|seen| agrees(&through(&self.wide, place.by, seen))) };
        let around = if is_far { &self.further } else { &self.steady };
        all_agrees && self.is_with_it(around, image, coats, place.by, &[last, (0, 0)])
    }

    /// Where it has gone with its window, from where it was at `last` in the image `before`: some of what was around it is under it now. Only if
    /// it is clearly that place, and no other one where there is one like it.
    fn with_its_window(&self, places: &[Place], seen: (&Bgra, &Coats), before: Before, last: By) -> Option<Place> {
        let (image, coats) = seen;
        let can_look = before.looks.get() > 0 && self.core_at(before.image, &[], last).is_some_and(|like| like >= SURE);
        let is_it = |p: &&Place| can_look && p.like >= SURE && agrees(&self.further, image, coats, &self.core, p.by);
        let mut alike = places.iter().filter(is_it).peekable();
        alike.peek()?;
        let core = Rect { x: self.core.x + f64::from(last.0), y: self.core.y + f64::from(last.1), ..self.core };
        let window = Window::of(before.image, image, coats, core, self.scale);
        let further = |p: &Place| (p.by.0 - last.0, p.by.1 - last.1);
        let (place, sure) = alike.map(|p| (p, window.went(further(p)))).find(|(_, went)| went.is_sure())?;
        let own: Vec<Edge> = self.own.iter().filter(|e| e.is_core).copied().collect();
        let along = around(&own, &self.core, image, place.by, place.by, MANY).places;
        let is_other = |p: &&Place| p.like >= SURE && (p.by.0 - place.by.0).abs().max((p.by.1 - place.by.1).abs()) > 3;
        let mut others: Vec<By> = along.iter().chain(places).filter(is_other).map(further).collect();
        others.sort_unstable();
        others.dedup();
        before.looks.set(before.looks.get().saturating_sub(1 + others.len()));
        let may_be_other = others.iter().any(|by| window.may_be(&sure, *by));
        (!may_be_other).then_some(*place)
    }

    /// What was around it is there too, or it has gone, or stayed, in one of the `other` places.
    pub fn can_go(&self, image: &Bgra, coats: &Coats, by: By, other: &[By]) -> bool {
        self.is_with_it(&self.steady, image, coats, by, other)
    }

    /// How much of what was around it, near and far, is there too, `by` further, from 0 to 1. Of what the app covers there, nobody knows.
    pub fn share(&self, image: &Bgra, coats: &Coats, by: By) -> f64 {
        let around = [&self.own, &self.wide, &self.further, &self.row].into_iter().flatten();
        let around = around.filter(|e| !e.is_core && is_in_view(e, image, by) && is_clean(e, coats, by));
        let (there, all) = around.fold((0, 0), |(there, all), e| (there + usize::from(is_near(e, image, by)), all + 1));
        if all == 0 { 0.0 } else { f64::from(there as u32) / f64::from(all as u32) }
    }

    /// The two places are not one close to the other.
    fn is_far(&self, a: By, b: By) -> bool {
        f64::from((a.0 - b.0).abs().max((a.1 - b.1).abs())) > FAR * self.scale
    }

    /// Of those edges of what is further, the ones that would be seen there, and whether they are there or in any of the `other` places.
    fn found(edges: &[Edge], image: &Bgra, coats: &Coats, by: By, other: &[By]) -> Option<Found> {
        // Something that is under the bar of a browser can look like what was there before. Without the other places, it is under the bar.
        let of = |edges: &[Edge]| fullest([found(edges, image, by, other)?, found(edges, image, by, &[])?]);
        if coats.is_empty() { of(edges) } else { fullest(coats.iter().filter_map(|seen| of(&through(edges, by, seen)))) }
    }

    /// There is not much of it that is neither there nor in any of the `other` places. If almost nothing of what was around it would be in
    /// view there, nothing says that it is that one.
    fn is_with_it(&self, of: &[Edge], image: &Bgra, coats: &Coats, by: By, other: &[By]) -> bool {
        Print::found(of, image, coats, by, other).map_or(self.further.len() < FEWEST_EDGES, |found| missing(&found) <= LOST)
    }

    /// The one that is `by` further is another one like it, from what is around it: that is neither there nor where it was.
    pub fn is_another_at(&self, image: &Bgra, by: By) -> bool {
        let close = || self.own.iter().filter(|e| !e.is_core).chain(&self.wide);
        let is_lost = || lost(close(), image, by, &[(0, 0)]).is_some_and(|lost| lost > LOST_FAINT);
        let has_gone = |found: Found| missing(&found) > LOST && !self.is_with_its_page(&found);
        Print::found(&self.steady, image, &[], by, &[(0, 0)]).map_or_else(is_lost, has_gone)
    }

    /// What is right above it, or right below it, is there. A page that goes takes both with it, and something that changes over it, as a video
    /// that comes to another scene, is only at one side. In a row of cards, it is what is beside it that has gone.
    fn is_with_its_page(&self, found: &[(Edge, bool)]) -> bool {
        let (columns, lines) = (self.core.x as i32..self.core.max_x() as i32, self.core.y as i32..self.core.max_y() as i32);
        // None if there is too little there to say.
        let has_gone = |is_in: &dyn Fn(&Edge) -> bool| {
            let part: Found = found.iter().filter(|(e, _)| is_in(e)).copied().collect();
            (part.len() >= FEWEST_EDGES).then(|| missing(&part) > LOST)
        };
        let above = has_gone(&|e| columns.contains(&e.x) && e.y < lines.start);
        let below = has_gone(&|e| columns.contains(&e.x) && e.y >= lines.end);
        let left = has_gone(&|e| lines.contains(&e.y) && e.x < columns.start);
        let right = has_gone(&|e| lines.contains(&e.y) && e.x >= columns.end);
        let is_row_gone = [left, right].contains(&Some(true)) && ![left, right].contains(&Some(false));
        [above, below].contains(&Some(false)) && !is_row_gone
    }

    /// What is around it has not gone anywhere.
    pub fn is_still(&self, image: &Bgra, coats: &Coats, by: By) -> bool {
        Print::found(&self.steady, image, coats, by, &[]).is_some_and(|found| missing(&found) <= LOST)
    }

    /// Once it has gone out of view with its page, another one like it can go by where it was last seen.
    pub fn can_be(&self, image: &Bgra, coats: &Coats, by: By) -> bool {
        !self.is_out || self.is_with_it(&self.further, image, coats, by, &[(0, 0)])
    }

    /// It is there. What is not there any more of what is around it, as what there was in a film, will not say where it goes.
    pub fn is_seen(&mut self, image: &Bgra, coats: &Coats, by: By) {
        self.is_out = false;
        let found = Print::found(&self.steady, image, coats, by, &[(0, 0)]).unwrap_or_default();
        let gone: Vec<[(i32, i32); 2]> = uncovered(&found).iter().filter(|(_, is_there)| !is_there).map(|(e, _)| e.sides()).collect();
        if !gone.is_empty() {
            self.steady.retain(|e| !gone.contains(&e.sides()));
        }
        self.row.retain(|e| !is_clean(e, coats, by) || is_near(e, image, by) || !is_in_view(e, image, by));
    }

    /// The same with an image from a moment before, unless most of it was not there: then, it was the page that was going.
    pub fn was_seen(&mut self, image: &Bgra) {
        if Print::found(&self.steady, image, &[], (0, 0), &[]).is_some_and(|found| missing(&found) <= STAYED) {
            self.is_seen(image, &[], (0, 0));
        }
    }

    /// The places where what it is about could be, whatever is around it: first along the page and to the sides of where it was, and
    /// then in the whole image, which is slower. In a list there are many.
    pub fn places<'a>(&'a self, image: &'a Bgra) -> impl Iterator<Item = By> + 'a {
        let core: Vec<Edge> = self.own.iter().filter(|e| e.is_core).copied().collect();
        let along = around(&core, &self.core, image, (0, 0), (0, 0), MANY).places;
        let far = std::iter::once_with(|| self.all_over(image, &Small::of(image), 1.0, PEAKS).places).flatten();
        along.into_iter().chain(far).map(|place| place.by)
    }

    /// How much of what is around it, also further away, is at `by`. None if there is too little to say.
    pub fn rest_at(&self, image: &Bgra, by: By) -> Option<f64> {
        let rest: Vec<Edge> = self.own.iter().filter(|e| !e.is_core).chain(&self.wide).copied().collect();
        (rest.len() >= FEWEST_EDGES).then(|| likeness(&rest, image, by, 0.0)).flatten()
    }

    /// The same button can be in every row of a list, and then it does not say by itself which one it is. If what was at its height is not
    /// there any more, and it is at the height of another one like it, that is the one. `before`: the image before that one. `has_gone`:
    /// something that was here went there.
    pub fn with_its_row(&self, seen: (&Bgra, &Coats), before: Option<&Bgra>, last: By, has_gone: &dyn Fn(By) -> bool) -> Option<By> {
        let (image, coats) = seen;
        let row = self.row.iter().filter(|e| is_clean(e, coats, last)).map(|e| (e, is_near(e, image, last)));
        let row: Vec<(&Edge, bool)> = row.collect();
        if row.iter().filter(|(_, is_here)| !is_here).count() < A_FEW {
            return None;
        }
        let is_its_row = |by: &By| {
            let known = row.iter().filter(|(e, _)| is_in_view(e, image, *by) && is_clean(e, coats, *by));
            let both: Vec<(&Edge, bool, bool)> = known.map(|(e, is_here)| (*e, *is_here, is_near(e, image, *by))).collect();
            let of = |here: bool, there: bool| both.iter().filter(move |both| (both.1, both.2) == (here, there));
            let (went, neither, stays) = (of(false, true).count(), of(false, false).count(), of(true, false).count());
            // What is beside the list stays, as a menu. But if nothing has gone there, it is its name that stays, and only its state has
            // changed. Nor does what all the rows say, such as «Pending», come there when it is no longer here: it was there before.
            let has_come = || of(false, true).filter(|both| before.is_none_or(|before| !is_near(both.0, before, *by))).count() >= A_FEW;
            went >= A_FEW && went as f64 >= GOES * (went + neither) as f64 && (has_gone(*by) || stays < A_FEW && has_come())
        };
        let core: Vec<Edge> = self.own.iter().filter(|e| e.is_core).copied().collect();
        let along = around(&core, &self.core, image, last, last, MANY).places.into_iter().map(|place| place.by);
        let is_all_in = |by: &By| self.core_at(image, coats, *by).is_some_and(|like| like >= WHOLE);
        along.filter(|by| *by != last && is_all_in(by) && self.can_go(image, coats, *by, &[last, (0, 0)])).find(is_its_row)
    }

    /// Where it is in the whole image: slower.
    pub fn anywhere(&self, image: &Bgra, before: Option<Before>, coats: &Coats, last: By, guess: By) -> Option<Place> {
        let small = Small::of(image);
        let places = self.shades(coats, last).into_iter().flat_map(|shade| self.all_over(image, &small, shade, 8).places);
        self.choice(places, (image, coats), before, last, guess)
    }

    /// The best places of the whole image, no more than `most`, if this much of it is seen everywhere. `small`: that image.
    fn all_over(&self, image: &Bgra, small: &Small, shade: f64, most: usize) -> Best {
        let of = |edges: &[Edge]| edges.iter().map(|e| e.through(shade)).collect::<Vec<_>>();
        let (edges, own, n) = (of(&self.small), of(&self.own), f64::from(SHRINK));
        let (left, top) = ((self.core.x / n) as i32, (self.core.y / n) as i32);
        let (right, bottom) = ((self.core.max_x() / n) as i32, (self.core.max_y() / n) as i32);
        let mut peaks = Best::new(PEAKS, 1);
        for y in -bottom..=small.h - top {
            for x in -right..=small.w - left {
                if let Some(like) = likeness(&edges, small, (x, y), peaks.bar().max(LEAST)) {
                    peaks.add(Place { by: (x, y), like });
                }
            }
        }
        let mut best = Best::new(most, 3);
        let there = |peak: &Place| closest(&own, image, (peak.by.0 * SHRINK, peak.by.1 * SHRINK), SHRINK + 1);
        peaks.places.iter().filter_map(there).for_each(|place| best.add(place));
        best
    }
}

pub fn is_in_view(e: &Edge, image: &Bgra, by: By) -> bool {
    let (w, h) = Light::size(image);
    (0..w).contains(&(e.x + by.0)) && (0..h).contains(&(e.y + by.1))
}

/// A pixel more or less is the same place: rows can have any height.
pub fn is_near(e: &Edge, image: &Bgra, by: By) -> bool {
    (-1..=1).any(|up| e.is_at(image, (by.0, by.1 + up)))
}

/// The app itself covers nothing of it there: of what it does, nothing is known.
pub fn is_clean(e: &Edge, coats: &Coats, by: By) -> bool {
    coats.iter().all(|seen| e.back((-by.0, -by.1)).shade(1, seen) == Some(1.0))
}

/// How many of those edges, of the ones that would be in view `by` further, are neither there nor in any of the `other` places where
/// they can have stayed, in parts of them.
fn lost<'a>(edges: impl Iterator<Item = &'a Edge>, image: &Bgra, by: By, other: &[By]) -> Option<f64> {
    let seen: Vec<&Edge> = edges.filter(|e| is_in_view(e, image, by)).collect();
    let gone = seen.iter().filter(|e| !std::iter::once(&by).chain(other).any(|at| is_near(e, image, *at))).count();
    (seen.len() >= FEWEST_EDGES).then(|| gone as f64 / seen.len() as f64)
}

/// Some edges, and whether each one is there.
type Found = Vec<(Edge, bool)>;

/// The edges that would be in view `by` further, from the top, and whether each one is there or in any of the `other` places.
fn found(edges: &[Edge], image: &Bgra, by: By, other: &[By]) -> Option<Found> {
    let is_there = |e: &Edge| std::iter::once(&by).chain(other).any(|at| is_near(e, image, *at));
    let mut seen: Found = edges.iter().filter(|e| is_in_view(e, image, by)).map(|e| (*e, is_there(e))).collect();
    seen.sort_unstable_by_key(|(e, is_there)| (e.y, *is_there));
    (seen.len() >= FEWEST_EDGES).then_some(seen)
}

/// The ones that are not under something that stays at the top of the screen or at the bottom, as the bar of a browser: all that goes there
/// is missing. If that is a lot, it is not that.
fn uncovered(found: &[(Edge, bool)]) -> &[(Edge, bool)] {
    let under = |edges: &mut dyn Iterator<Item = &(Edge, bool)>| {
        let (mut all, mut gone, mut under) = (0, 0, 0);
        for (_, is_there) in edges {
            (all, gone) = (all + 1, gone + usize::from(!is_there));
            if !is_there && 5 * gone >= 4 * all {
                under = all;
            }
        }
        under
    };
    let (top, bottom) = (under(&mut found.iter()), under(&mut found.iter().rev()));
    if 3 * (top + bottom) <= found.len() { &found[top..found.len() - bottom] } else { found }
}

/// The part of them that is not there.
fn missing(found: &[(Edge, bool)]) -> f64 {
    let found = uncovered(found);
    found.iter().filter(|(_, is_there)| !is_there).count() as f64 / found.len() as f64
}

/// The one with the least that is not there.
fn fullest(all: impl IntoIterator<Item = Found>) -> Option<Found> {
    all.into_iter().min_by(|a, b| missing(a).total_cmp(&missing(b)))
}

/// The best of what is found with each way in which the app may have painted. If one of them says that it is as it was, it is that one.
fn best_of<T>(coats: &Coats, like: impl Fn(&T) -> f64, find: impl Fn(Seen) -> Option<T>) -> Option<T> {
    let mut best: Option<T> = None;
    for found in coats.iter().filter_map(|seen| find(seen)) {
        if best.as_ref().is_none_or(|b| like(&found) > like(b)) {
            best = Some(found);
        }
        if best.as_ref().is_some_and(|b| like(b) >= AS_IT_WAS) {
            break;
        }
    }
    best
}

/// The best place of some edges at most `reach` away from `by`.
fn closest(edges: &[Edge], image: &Bgra, by: By, reach: i32) -> Option<Place> {
    let mut best: Option<Place> = None;
    for y in by.1 - reach..=by.1 + reach {
        for x in by.0 - reach..=by.0 + reach {
            if let Some(like) = likeness(edges, image, (x, y), best.map_or(LEAST, |b| b.like))
                && best.is_none_or(|b| like > b.like)
            {
                best = Some(Place { by: (x, y), like });
            }
        }
    }
    best
}

/// From `from` to both sides, as far as `least` and `most`.
fn outwards(from: i32, least: i32, most: i32) -> impl Iterator<Item = i32> {
    let far = (from - least).max(most - from).max(0);
    let sides = move |d: i32| [from - d, from + d].into_iter().take(if d == 0 { 1 } else { 2 });
    (0..=far).flat_map(sides).filter(move |v| (least..=most).contains(v))
}

/// Where the edges of a place have gone. If nobody can say it, the places where they may be, the best one first: some of them may have gone
/// to one of those, and some to another one.
pub fn near(own: &[Edge], core: &Rect, image: &Bgra, last: By, guess: By) -> Vec<Place> {
    let best = around(own, core, image, last, guess, 8);
    best.choice(guess).map_or(best.places, |place| vec![place])
}

/// Where they can have gone, no more than `most` places: along the page first, to the sides, and then as a window does, a bit in any
/// direction.
fn around(own: &[Edge], core: &Rect, image: &Bgra, last: By, guess: By, most: usize) -> Best {
    let (w, h) = Light::size(image);
    let mut best = Best::new(most, 3);
    let (left, top) = (core.x as i32, core.y as i32);
    let (right, bottom) = (core.max_x() as i32, core.max_y() as i32);
    let mut look = |by: By| {
        if let Some(like) = likeness(own, image, by, LEAST.max(0.7 * best.top())) {
            best.add(Place { by, like });
        }
    };
    // The closest ones first: among several that are the same, those stay.
    outwards(last.1, -bottom, h - top).for_each(|y| look((last.0, y)));
    outwards(last.0, -right, w - left).for_each(|x| look((x, last.1)));
    for center in std::iter::once(last).chain((guess != last).then_some(guess)) {
        for y in center.1 - 24..=center.1 + 24 {
            (center.0 - 24..=center.0 + 24).for_each(|x| look((x, y)));
        }
    }
    best
}

/// In an order in which the first ones are already from everywhere.
pub fn mixed(mut edges: Vec<Edge>) -> Vec<Edge> {
    edges.sort_by_key(|e| (e.x as u32).wrapping_mul(2_654_435_761).wrapping_add(e.y as u32).wrapping_mul(2_246_822_519) >> 7);
    edges
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Paper with nothing on it.
    pub(crate) fn blank(w: u32, h: u32) -> Bgra {
        let mut image = Bgra::new(w, h, vec![255; (w * h * 4) as usize]);
        let all = whole(&image);
        fill(&mut image, all, [250; 3]);
        image
    }

    /// As `fill_rect`, by rows: the tests make many pages, and they are not optimized.
    pub(crate) fn fill(image: &mut Bgra, area: Rect, [b, g, r]: [u8; 3]) {
        let Some(area) = area.intersection(&whole(image)) else { return };
        let (from, to, width) = (area.x as usize, area.max_x() as usize, image.width as usize);
        let row = [b, g, r, 255].repeat(to - from);
        for y in area.y as usize..area.max_y() as usize {
            image.data[4 * (y * width + from)..][..row.len()].copy_from_slice(&row);
        }
    }

    /// A page of lines of words, like any other but not the same as any other. `from`: how far it is scrolled.
    pub(crate) fn page(w: u32, h: u32, from: i32, seed: u32) -> Bgra {
        let mut image = blank(w, h);
        let all = whole(&image);
        paint(&mut image, all, (0, -from), seed);
        image
    }

    /// The same page in a part of an image: its corner is at `by`.
    pub(crate) fn paint(image: &mut Bgra, window: Rect, by: By, seed: u32) {
        let noise = |a: u32, b: u32| {
            let mut v = a.wrapping_mul(374_761_393).wrapping_add(b.wrapping_mul(668_265_263)).wrapping_add(seed.wrapping_mul(97));
            v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
            v ^ (v >> 16)
        };
        fill(image, window, [250; 3]);
        for line in 0..400u32 {
            let y = by.1 + 24 * line as i32 + 8;
            if f64::from(y + 13) < window.y || f64::from(y) > window.max_y() {
                continue;
            }
            let mut x = by.0 + 40;
            for word in 0..60u32 {
                let r = noise(line, word);
                let long = 12 + (r % 60) as i32;
                let dark = 20 + (r >> 8) as u8 % 70;
                // Letters: each one with some of the strokes of the numbers of a clock.
                let (mut at, mut i) = (0, 0);
                while at < long {
                    let (l, tall) = (noise(r, i), 9.0 + 4.0 * f64::from(noise(r, i + 90) % 2));
                    let wide = 4 + (l >> 8) as i32 % 5;
                    let (left, top) = (f64::from(x + at), f64::from(y + 13) - tall);
                    let (side, bar) = (f64::from(wide) - 1.0, tall / 2.0);
                    let strokes = [
                        Rect::new(left, top, 2.0, tall),
                        Rect::new(left + side, top, 2.0, bar),
                        Rect::new(left + side, top + bar, 2.0, bar),
                        Rect::new(left, top, side, 1.0),
                        Rect::new(left, top + bar, side, 1.0),
                        Rect::new(left, top + tall - 1.0, side, 1.0),
                    ];
                    for (_, stroke) in strokes.iter().enumerate().filter(|(k, _)| l >> k & 1 == 1) {
                        if let Some(r) = stroke.intersection(&window) {
                            image.fill_rect(r, dark, dark, dark);
                        }
                    }
                    (at, i) = (at + wide + 3, i + 1);
                }
                x += long + 7;
                if x > by.0 + 1500 {
                    break;
                }
            }
        }
    }

    /// Nothing of the app.
    const BARE: &Coats = &[];

    /// How much is seen of all of an image.
    fn all(seen: Option<f64>) -> impl Fn(i32, i32) -> Option<f64> {
        move |_, _| seen
    }

    fn print(image: &Bgra, core: Rect) -> Print {
        Print::take(image, core, 1.0, &all(Some(1.0))).unwrap()
    }

    /// How much of it is at `by` from where it was.
    fn like(print: &Print, image: &Bgra, by: By) -> f64 {
        likeness(&print.own, image, by, 0.0).unwrap_or(0.0)
    }

    #[test]
    fn it_is_known_again_after_scrolling_and_nowhere_else() {
        let before = page(1280, 720, 0, 1);
        let print = print(&before, Rect::new(400.0, 300.0, 120.0, 30.0));
        assert!(like(&print, &before, (0, 0)) > 0.99);
        for from in [1, 7, 40, 133, 290] {
            let after = page(1280, 720, from, 1);
            let place = print.near(&after, None, BARE, (0, 0), (0, 0)).unwrap();
            assert_eq!(place.by, (0, -from));
            assert!(place.like > 0.95, "{place:?}");
        }
        // What it is about, apart from what is around it.
        let mut gone = before.clone();
        gone.fill_rect(Rect::new(380.0, 280.0, 160.0, 70.0), 250, 250, 250);
        assert!(print.core_at(&before, BARE, (0, 0)) > Some(0.99) && print.core_at(&gone, BARE, (0, 0)) < Some(0.05));
        assert!(print.core_at(&before, BARE, (0, -315)) < Some(0.6), "half of it is out");
        // Another page, and an empty one.
        for other in [page(1280, 720, 0, 2), Bgra::filled(1280, 720, 250, 250, 250)] {
            let like = |place: Option<Place>| place.map_or(0.0, |p| p.like);
            assert!(like(print.near(&other, None, BARE, (0, 0), (0, 0))) < ENOUGH, "{:?}", print.near(&other, None, BARE, (0, 0), (0, 0)));
            assert!(like(print.anywhere(&other, None, BARE, (0, 0), (0, 0))) < SURE, "{:?}", print.anywhere(&other, None, BARE, (0, 0), (0, 0)));
        }
    }

    #[test]
    fn a_window_is_found_wherever_it_goes() {
        let desk = |x: f64, y: f64| {
            let mut image = page(1600, 900, 0, 9);
            let window = Rect::new(x, y, 700.0, 500.0);
            image.fill_rect(window.inset(-2.0), 40, 40, 40);
            paint(&mut image, window, (x as i32, y as i32), 3);
            image
        };
        let print = print(&desk(100.0, 80.0), Rect::new(300.0, 200.0, 80.0, 24.0));
        for (x, y) in [(117.0, 91.0), (100.0, 300.0), (640.0, 80.0)] {
            let place = print.near(&desk(x, y), None, BARE, (0, 0), (0, 0)).unwrap();
            assert_eq!((place.by, place.like > 0.95), ((x as i32 - 100, y as i32 - 80), true), "{x} {y}");
        }
        for (x, y) in [(803.0, 377.0), (0.0, 399.0), (555.0, 222.0)] {
            let place = print.anywhere(&desk(x, y), None, BARE, (0, 0), (0, 0)).unwrap();
            assert_eq!((place.by, place.like > 0.95), ((x as i32 - 100, y as i32 - 80), true), "{x} {y}");
        }
    }

    #[test]
    fn covered_in_part_or_darker_it_is_still_known() {
        let before = page(1280, 720, 0, 1);
        let print = print(&before, Rect::new(400.0, 300.0, 120.0, 30.0));
        // The marks of the app over it, and a pointer.
        let mut after = page(1280, 720, 55, 1);
        for r in [Rect::new(395.0, 240.0, 130.0, 6.0), Rect::new(395.0, 240.0, 6.0, 40.0), Rect::new(515.0, 240.0, 6.0, 40.0)] {
            after.fill_rect(r, 40, 40, 230);
        }
        after.fill_rect(Rect::new(440.0, 250.0, 20.0, 28.0), 0, 0, 0);
        let place = print.near(&after, None, BARE, (0, 0), (0, 0)).unwrap();
        assert_eq!(place.by, (0, -55));
        assert!(place.like > SURE && place.like < 0.9, "{place:?}");
        // If it is known what the app covers, the rest is as it was.
        let is_covered = |x: i32, y: i32| {
            (393..523).contains(&x) && (238..248).contains(&y) || [393, 513, 438].iter().any(|l| (*l..l + 24).contains(&x) && (235..285).contains(&y))
        };
        let coats: &Coats = &[Box::new(move |x, y| (!is_covered(x, y)).then_some(1.0))];
        let place = print.near(&after, None, coats, (0, 0), (0, 0)).unwrap();
        assert!(place.by == (0, -55) && place.like > 0.97, "{place:?}");
        // Behind a shade.
        let mut dark = page(1280, 720, 90, 1);
        dark.data.iter_mut().for_each(|v| *v = (f32::from(*v) * 0.4) as u8);
        assert!(like(&print, &dark, (0, -90)) < 0.5);
        // And if the shade is of the app, it is as if it was not there.
        let shade = |seen: f64| -> Box<dyn Fn(i32, i32) -> Option<f64>> { Box::new(move |_, _| Some(seen)) };
        for coats in [vec![shade(0.4)], vec![shade(1.0), shade(0.4), shade(0.7)]] {
            let place = print.near(&dark, None, &coats, (0, 0), (0, 0)).unwrap();
            assert!(place.by == (0, -90) && place.like > 0.95, "{place:?}");
            assert!(print.core_at(&dark, &coats, (0, -90)) > Some(0.95), "{:?}", print.core_at(&dark, &coats, (0, -90)));
            assert!(!print.is_blind(&coats, (0, -90)));
        }
        assert!(print.is_blind(&[shade(0.1)], (0, 0)) && !print.is_blind(BARE, (0, 0)));
        assert!(print.core_at(&dark, &[shade(0.1)], (0, -90)).is_none(), "nobody knows");
    }

    /// The mark that it has is still where it was, and the shade of a spotlight is at each side of its hole.
    #[test]
    fn out_of_what_covered_it_it_is_still_known() {
        let button = |up: i32| {
            let mut image = blank(1280, 720);
            let r = Rect::new(560.0, f64::from(380 - up), 160.0, 40.0);
            fill(&mut image, r, [200, 120, 40]);
            fill(&mut image, r.inset(6.0), [230, 160, 80]);
            fill(&mut image, Rect::new(r.x + 40.0, r.y + 14.0, 80.0, 12.0), [255; 3]);
            image
        };
        let is_in = |x: i32, y: i32| (560..720).contains(&x) && (380..420).contains(&y);
        for (inside, outside) in [(0.58, 1.0), (1.0, 0.38)] {
            let print = print(&button(0), Rect::new(560.0, 380.0, 160.0, 40.0));
            let seen = move |x: i32, y: i32| Some(if is_in(x, y) { inside } else { outside });
            for up in [3, 12, 27, 60, 200] {
                let mut now = button(up);
                for (i, px) in now.data.chunks_exact_mut(4).enumerate() {
                    let k = seen(i as i32 % 1280, i as i32 / 1280).unwrap_or_default();
                    px[..3].iter_mut().for_each(|v| *v = (f64::from(*v) * k).round() as u8);
                }
                let place = print.near(&now, None, &[Box::new(seen)], (0, 0), (0, 0)).unwrap();
                assert!(place.by == (0, -up) && place.like > 0.9, "{inside} {outside}, {up}: {place:?}");
            }
        }
    }

    /// The dark of a spotlight is all over it.
    #[test]
    fn what_is_known_of_it_in_the_shade_is_as_without_it() {
        let shaded = |image: &Bgra| {
            let mut image = image.clone();
            image.data.iter_mut().for_each(|v| *v = (f64::from(*v) * 0.38).round() as u8);
            image
        };
        let (now, next, core) = (page(1280, 720, 0, 1), page(1280, 720, 40, 1), Rect::new(400.0, 300.0, 120.0, 30.0));
        let taken = Print::take(&shaded(&now), core, 1.0, &all(Some(0.38)));
        let left = Print::left(&shaded(&now), &shaded(&next), core, (0, 0), 1.0, &all(Some(0.38)));
        for (how, print) in [("taken", taken), ("left", left)] {
            let print = print.unwrap_or_else(|| panic!("{how}: there is nothing to know it by"));
            assert!(print.core_at(&now, BARE, (0, 0)).is_some_and(|like| like > 0.9), "{how}");
            let place = print.near(&next, None, BARE, (0, 0), (0, 0)).unwrap();
            assert!(place.by == (0, -40) && place.like > 0.9, "{how}: {place:?}");
        }
    }

    #[test]
    fn among_lines_that_are_the_same_it_stays_with_the_closest() {
        // A table: the same row again and again.
        let table = |from: i32| {
            let mut image = Bgra::filled(900, 700, 255, 255, 255);
            for row in 0..60 {
                let y = f64::from(row * 30 - from);
                image.fill_rect(Rect::new(50.0, y, 800.0, 1.0), 180, 180, 180);
                for col in 0..8 {
                    image.fill_rect(Rect::new(60.0 + 100.0 * f64::from(col), y + 9.0, 40.0, 12.0), 60, 60, 60);
                }
            }
            image
        };
        let print = print(&table(0), Rect::new(260.0, 300.0, 60.0, 30.0));
        assert_eq!(print.near(&table(4), None, BARE, (0, 0), (0, 0)).map(|p| p.by), Some((0, -4)));
        // It was moving: it goes on.
        assert_eq!(print.near(&table(64), None, BARE, (0, -40), (0, -60)).map(|p| p.by), Some((0, -64)));
    }

    #[test]
    fn where_there_is_nothing_to_see_there_is_no_print() {
        let empty = Bgra::filled(1280, 720, 250, 250, 250);
        assert!(Print::take(&empty, Rect::new(400.0, 300.0, 120.0, 30.0), 1.0, &all(Some(1.0))).is_none());
        // What is there is of the app.
        let page = page(1280, 720, 0, 1);
        for hidden in [None, Some(0.1)] {
            assert!(Print::take(&page, Rect::new(400.0, 300.0, 120.0, 30.0), 1.0, &all(hidden)).is_none());
        }
        assert!(Print::take(&page, Rect::new(5000.0, 300.0, 120.0, 30.0), 1.0, &all(Some(1.0))).is_none());
        // On a blank part, what is a bit further says where it is.
        let mut blank = page.clone();
        blank.fill_rect(Rect::new(300.0, 200.0, 400.0, 300.0), 250, 250, 250);
        let print = print(&blank, Rect::new(480.0, 340.0, 40.0, 20.0));
        assert!(like(&print, &blank, (0, 0)) > 0.99 && print.core_at(&blank, BARE, (0, 0)).is_none());
    }

    /// `cargo test --release what_it_costs_to_find_it -- --ignored --nocapture`
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_it_costs_to_find_it() {
        for (w, h, scale) in [(1920u32, 1080u32, 1.0), (3840, 2160, 2.0)] {
            let before = page(w, h, 0, 1);
            let after = page(w, h, 120, 1);
            let other = page(w, h, 0, 2);
            let core = Rect::new(400.0, 500.0, 120.0 * scale, 40.0 * scale);
            let ms = |name: &str, run: &dyn Fn() -> bool| {
                let start = std::time::Instant::now();
                let n = 20;
                let ok = (0..n).all(|_| run());
                println!("{w}x{h} {name}: {:.3} ms {ok}", start.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
            };
            let print = Print::take(&before, core, scale, &all(Some(1.0))).unwrap();
            ms("to take it", &|| Print::take(&before, core, scale, &all(Some(1.0))).is_some());
            ms("still there", &|| like(&print, &before, (0, 0)) > 0.9);
            // As a thing in the dark of a spotlight that goes with it, image after image.
            let dark = |_: i32, _: i32| Some(1.0);
            let coats: Vec<Box<dyn Fn(i32, i32) -> Option<f64>>> = (0..5).map(|_| Box::new(dark) as _).collect();
            for (what, coats) in [("", BARE), (" through five coats", &coats[..])] {
                ms(&format!("close{what}"), &|| print.close(&after, coats, (0, -118), 3).is_some_and(|p| p.by == (0, -120)));
                ms(&format!("near{what}"), &|| print.near(&after, None, coats, (0, 0), (0, 0)).is_some_and(|p| p.by == (0, -120)));
                ms(&format!("anywhere{what}"), &|| print.anywhere(&after, None, coats, (0, 0), (0, 0)).is_some_and(|p| p.by == (0, -120)));
                ms(&format!("nowhere{what}"), &|| print.anywhere(&other, None, coats, (0, 0), (0, 0)).is_none_or(|p| p.like < SURE));
            }
        }
    }
}
