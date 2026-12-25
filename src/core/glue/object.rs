//! How a thing that moves by itself is followed, such as somebody in a video. There is no model of anything here: from the image
//! where it is marked it learns how it looks, and in each new one it looks around for the place that looks most like it, and
//! learns a little of how it looks now. Two things are learnt, and each one covers for the other: where its edges are, as a
//! filter that gives a peak where the thing is (which is lost if it changes its shape), and which colours it has and what is
//! around it does not (which are lost if they are the same). What it costs does not depend on how big it is.
//!
//! The filter is the one of a discriminative scale space tracker, and the colours are used as in «Staple: Complementary Learners
//! for Real-Time Tracking» (Bertinetto and others, 2016).

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use crate::core::geometry::Rect;
use crate::core::screen::Bgra;

/// The side of the window that is looked at, in cells: a power of two.
const N: usize = 64;
const CELLS: usize = N * N;
/// And in samples: two in each cell.
const S: usize = 2 * N;
/// What is known of each cell: where its edges look, and its colour.
const WAYS: usize = 8;
const CHANNELS: usize = WAYS + 4;

/// What is looked at around the thing, in parts of the mean of its sides.
const AROUND: f64 = 1.5;
/// How wide the peak is, in parts of the thing.
const PEAK: f32 = 0.0625;
/// So that what is almost nothing in the thing does not count.
const LEAST: f32 = 0.003;
/// How much of what is known comes from an image, and how much of the answer comes from the colours.
const LEARNS: f32 = 0.015;
const LEARNS_COLOR: f32 = 0.04;
const COLORS_COUNT: f32 = 0.3;
/// Colours that are taken for the same: 16 of each one.
const TONES: usize = 16 * 16 * 16;
/// Its own are the ones of this part of it: its corners are usually what is behind it.
const INNER: f64 = 0.8;

/// How big it is, among these many sizes, each one this much bigger than the one before.
const SIZES: usize = 32;
const STEP: f64 = 1.02;
/// The side of what is looked at of each size, in samples and in cells.
const SIZE_SAMPLES: usize = 24;
const SIZE_CELLS: usize = 6;
const SIZE_KNOWN: usize = SIZE_CELLS * SIZE_CELLS * (WAYS + 1);
const LEARNS_SIZE: f32 = 0.025;

/// How much it looks like it did when it was marked, from 0 to 2: half of it is its edges, and the other half, all of it. With
/// less than this for a moment, it is not it any more. Somewhere else, it takes more to be it.
const IS_IT: f32 = 0.76;
const IS_IT_AGAIN: f32 = 0.85;
const AND_PEAKS: f32 = 1.25;
/// Neither with less than this part of what it has looked like lately: what goes away does it at once.
const DROPS: f32 = 0.65;
/// That moment, in milliseconds, and how long lately is.
const MOMENT: f32 = 150.0;
const LATELY: f32 = 1_000.0;
/// The images it learns from come this often.
const EACH_MS: f32 = 33.0;
/// What is known is kept from time to time, as it was before losing sight of the thing.
const KEEP_MS: f64 = 700.0;
/// While it is lost, this many windows are looked at each time this passes: where its colours are, the closest ones to where it was,
/// and others by turns.
const WINDOWS: usize = 10;
const SPOTS: usize = 3;
const HERE: usize = 3;
const LOOK_AGAIN_MS: f64 = 90.0;
/// To know where its colours are, the image is gone through with this many samples along the thing, or as many as these across it.
const SPOT: f64 = 12.0;
const MOST_ACROSS: f64 = 480.0;
/// The colours that only it has are at least this part of it, and a place with less than this part of them is not worth looking at.
const OWN_COLORS: f32 = 0.05;
const ENOUGH_COLORS: f32 = 0.35;
/// The colours of the thing itself, and not of what is behind it in its box, are the ones that are more in it than around it: from this
/// part of both on. If they are less than this part of what was marked, they do not say where it is.
const OWN_FROM: f32 = 0.75;
const OWN_PART: f32 = 0.05;
/// How much less like it the thing itself can look than all that was marked.
const OWN_LESS: f32 = 0.2;
/// How much the light changes from a sample to the next one at an edge that is seen, and fewer of those than these, of all the ones
/// of a thing, are nothing.
const EDGE: f32 = 0.05;
const FEW_EDGES: usize = 20;
/// It has never been smaller than this, in pixels, nor changed its size more than this.
const LEAST_SIDE: f64 = 8.0;
const MOST_CHANGE: f64 = 5.0;

/// Something that is followed, in pixels of the image.
#[cfg_attr(test, derive(Clone))]
pub struct Chase {
    middle: (f64, f64),
    size: (f64, f64),
    first: (f64, f64),
    knows: Known,
    /// What was known a moment ago, and before, with how big it was, and when that was.
    kept: [Option<(Known, (f64, f64))>; 2],
    kept_at: f64,
    /// How it looked when it was marked, by cells, how much each one was of the thing, and all of them.
    looked: Vec<f32>,
    own: Vec<f32>,
    stands_out: f32,
    /// How much it looks like that now and lately, and when it was last looked at.
    like: f32,
    usual: f32,
    at: f64,
    /// It is not in sight, and this is the next window where to look for it.
    lost: Option<usize>,
    looked_at: f64,
}

/// What is known of a thing.
#[derive(Clone)]
struct Known {
    /// The filter: what each channel says of each frequency, and how much there is of it.
    top: Planes,
    under: Vec<f32>,
    /// How often each colour is in the thing, and around it.
    inside: Vec<f32>,
    around: Vec<f32>,
    /// The filter of its sizes.
    size_top: Planes,
    size_under: Vec<f32>,
}

/// Complex numbers, the real parts and the imaginary ones apart.
#[derive(Clone, Default)]
struct Planes {
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Planes {
    fn new(len: usize) -> Planes {
        Planes { re: vec![0.0; len], im: vec![0.0; len] }
    }

    /// Learns a part `k` of `new`.
    fn learn(&mut self, new: &Planes, k: f32) {
        learn(&mut self.re, &new.re, k);
        learn(&mut self.im, &new.im, k);
    }
}

fn learn(old: &mut [f32], new: &[f32], k: f32) {
    old.iter_mut().zip(new).for_each(|(o, n)| *o += k * (n - *o));
}

/// What the app itself has drawn over the image, where that comes out in the captures. Without it, a thing would be followed by
/// the mark that follows it.
#[derive(Clone, Default)]
pub struct Veil {
    /// In the image.
    pub area: Rect,
    /// Rows of `across` pixels spread over it: blue, green, red and how opaque, the colours times that. What nobody knows how it
    /// is painted is opaque.
    pub px: Vec<u8>,
    pub across: usize,
}

/// More opaque than this, of 255, nothing is seen through it.
const OPAQUE: u8 = 170;

impl Veil {
    fn down(&self) -> usize {
        self.px.len().checked_div(self.across * 4).unwrap_or(0)
    }

    /// What there is over the places of a window, by rows. Nothing if there is nothing.
    fn over(&self, xs: &[f64], ys: &[f64]) -> Vec<[u8; 4]> {
        let (a, down) = (&self.area, self.down());
        let inside = |at: &[f64], from: f64, to: f64| at.partition_point(|v| *v < from)..at.partition_point(|v| *v < to);
        let (rows, columns) = (inside(ys, a.y, a.max_y()), inside(xs, a.x, a.max_x()));
        if down == 0 || rows.is_empty() || columns.is_empty() {
            return Vec::new();
        }
        let place = |v: f64, from: f64, long: f64, count: usize| (((v - from) / long * count as f64) as usize).min(count - 1);
        let mut out = vec![[0; 4]; xs.len() * ys.len()];
        for y in rows {
            let row = place(ys[y], a.y, a.h, down) * self.across;
            for x in columns.clone() {
                let at = (row + place(xs[x], a.x, a.w, self.across)) * 4;
                out[y * xs.len() + x] = [self.px[at], self.px[at + 1], self.px[at + 2], self.px[at + 3]];
            }
        }
        out
    }

    /// Which part of an area of the image is hidden, from 0 to 1.
    pub fn hides(&self, area: &Rect) -> f64 {
        const EACH: usize = 16;
        let places = |from: f64, long: f64| (0..EACH).map(|i| from + long * (i as f64 + 0.5) / EACH as f64).collect::<Vec<_>>();
        let over = self.over(&places(area.x, area.w), &places(area.y, area.h));
        over.iter().filter(|p| p[3] > OPAQUE).count() as f64 / (EACH * EACH) as f64
    }

    /// The colour of what there is below in a place where the image has this one. None if it is hidden.
    pub fn below(&self, color: [u8; 3], x: f64, y: f64) -> Option<[u8; 3]> {
        let over = self.over(&[x], &[y]);
        Some(untinted(color.map(u32::from), *over.first().unwrap_or(&[0; 4]))?.map(|c| c as u8))
    }
}

/// The colour of what is below something painted. None if it hides it.
fn untinted(color: [u32; 3], over: [u8; 4]) -> Option<[u32; 3]> {
    match over[3] {
        0 => Some(color),
        alpha if alpha > OPAQUE => None,
        alpha => {
            let k = 255.0 / f32::from(255 - alpha);
            let below = |i: usize| ((color[i] as f32 - f32::from(over[i])) * k).clamp(0.0, 255.0) as u32;
            Some([below(0), below(1), below(2)])
        }
    }
}

/// A window of an image, sampled.
struct Sampled {
    /// The brightness, and two differences of colour, from 0 to 1 or around 0.
    light: Vec<f32>,
    red: Vec<f32>,
    blue: Vec<f32>,
    tones: Vec<u16>,
}

impl Chase {
    /// What there is in `area` of an image that was on the screen at that time. None if it is too small, plain, or out of it.
    pub fn new(image: &Bgra, area: Rect, at: f64, veil: &Veil) -> Option<Chase> {
        let whole = Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height));
        let seen = area.intersection(&whole)?;
        if seen.w < LEAST_SIDE || seen.h < LEAST_SIDE {
            return None;
        }
        let mut chase = Chase {
            middle: (seen.x + seen.w / 2.0, seen.y + seen.h / 2.0),
            size: (seen.w, seen.h),
            first: (seen.w, seen.h),
            knows: Known {
                top: Planes::new(CHANNELS * CELLS),
                under: vec![0.0; CELLS],
                inside: vec![0.0; TONES],
                around: vec![0.0; TONES],
                size_top: Planes::new(SIZE_KNOWN * SIZES),
                size_under: vec![0.0; SIZES],
            },
            kept: [None, None],
            kept_at: at,
            looked: Vec::new(),
            own: Vec::new(),
            stands_out: 0.0,
            like: 2.0,
            usual: 2.0,
            at,
            lost: None,
            looked_at: f64::NEG_INFINITY,
        };
        let window = chase.window();
        let now = sample(image, veil, chase.middle, window, S);
        let new = cells(&now);
        chase.learn((image, veil), &now, &spectra(&new), window, None);
        chase.kept[0] = Some((chase.knows.clone(), chase.size));
        chase.looked = new;
        (chase.own, chase.stands_out) = chase.own(&now, window);
        // A plain area does not even look like itself: it has no edges to know it by.
        (chase.likeness(&chase.looked) > IS_IT + 1.0).then_some(chase)
    }

    pub fn area(&self) -> Rect {
        Rect::new(self.middle.0 - self.size.0 / 2.0, self.middle.1 - self.size.1 / 2.0, self.size.0, self.size.1)
    }

    /// How big it is, in times what it was.
    pub fn grown(&self) -> f64 {
        self.size.0 / self.first.0
    }

    /// How much of what was marked has colours that what is around it does not have, from 0 to 1.
    pub fn stands_out(&self) -> f32 {
        self.stands_out
    }

    /// It is still where it was the last time.
    pub fn is_in(&self, image: &Bgra, veil: &Veil) -> bool {
        self.lost.is_none() && self.likeness(&cells(&sample(image, veil, self.middle, self.window(), S))) >= IS_IT
    }

    pub fn is_lost(&self) -> bool {
        self.lost.is_some()
    }

    /// It has just been looked for in a part of the image.
    pub fn rests(&self, now: f64) -> bool {
        self.is_lost() && now - self.looked_at < LOOK_AGAIN_MS
    }

    /// How many times it has to be looked for in an image to have looked in all of it.
    pub fn turns(&self, image: &Bgra) -> usize {
        let by_turns = |is_between: bool| places(self.middle, self.window(), image, is_between).len().saturating_sub(HERE);
        (by_turns(false) + by_turns(true)).div_ceil(WINDOWS - HERE - SPOTS).max(1)
    }

    /// It is not known where it is: it has to be looked for.
    pub fn lose(&mut self) {
        self.lost = Some(0);
    }

    /// Somebody else knows where it is by now, more or less.
    pub fn jump(&mut self, area: &Rect) {
        self.middle = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        self.resize(area.w / self.size.0);
    }

    /// The window that is looked at.
    fn window(&self) -> (f64, f64) {
        let more = AROUND * (self.size.0 + self.size.1) / 2.0;
        (self.size.0 + more, self.size.1 + more)
    }

    /// Looks for it in the next image, that was on the screen at that time. False if it is not in sight.
    pub fn follow(&mut self, image: &Bgra, at: f64, veil: &Veil) -> bool {
        let ms = (at - self.at).clamp(1.0, 200.0) as f32;
        self.at = at;
        let Some(next) = self.lost else {
            let was = (self.middle, self.size);
            self.middle = self.look(image, veil, self.middle).0;
            self.resize(self.look_size(image, veil));
            let window = self.window();
            let seen = sample(image, veil, self.middle, window, S);
            let new = cells(&seen);
            let like = self.likeness(&new);
            self.like += (1.0 - (-ms / MOMENT).exp()) * (like - self.like);
            self.usual += (1.0 - (-ms / LATELY).exp()) * (like - self.usual);
            if self.like < IS_IT.max(self.usual * DROPS) {
                (self.middle, self.size) = was;
                self.lost = Some(0);
                // What it has learnt since may be of something else, and so may its size.
                if let Some(kept) = self.kept[1].take().or_else(|| self.kept[0].clone()) {
                    (self.knows, self.size) = kept;
                }
                return false;
            }
            if like >= IS_IT {
                self.learn((image, veil), &seen, &spectra(&new), window, Some(ms));
                if at - self.kept_at >= KEEP_MS {
                    self.kept = [Some((self.knows.clone(), self.size)), self.kept[0].take()];
                    self.kept_at = at;
                }
            }
            return true;
        };
        if self.rests(at) {
            return false;
        }
        self.looked_at = at;
        let window = self.window();
        // Where its colours are, and where it was, every time: it is where it usually comes back. Then, all the others by turns, and
        // after them, the ones between them: what stands still away from the middle of a window may not be known there.
        let mut froms = self.spots(image);
        let (near, between) = (places(self.middle, window, image, false), places(self.middle, window, image, true));
        froms.extend(near.iter().take(HERE));
        let others: Vec<_> = near.iter().skip(HERE).chain(between.iter().skip(HERE)).collect();
        let turn = WINDOWS - froms.len();
        froms.extend((0..turn.min(others.len())).map(|i| *others[(next + i) % others.len()]));
        for from in froms {
            let (to, peak) = self.look(image, veil, from);
            let like = self.likeness(&cells(&sample(image, veil, to, window, S)));
            if like >= IS_IT_AGAIN && like + peak >= AND_PEAKS {
                (self.middle, self.like, self.usual, self.lost, self.kept_at) = (to, like, like, None, at);
                return true;
            }
        }
        self.lost = Some((next + turn) % others.len().max(1));
        false
    }

    /// The places of the whole image that have most of its colours, the first one with the most. The ones that are all over the
    /// screen say little of where it is, and with nothing else there is no place.
    fn spots(&self, image: &Bgra) -> Vec<(f64, f64)> {
        let (w, h) = (image.width as usize, image.height as usize);
        let step = (self.size.0.min(self.size.1) / SPOT).max(w as f64 / MOST_ACROSS).max(1.0);
        let line = |most: usize| -> Vec<usize> {
            let count = ((most as f64 / step) as usize).max(1);
            (0..count).map(|i| (((i as f64 + 0.5) * step) as usize).min(most - 1)).collect()
        };
        let (xs, ys) = (line(w), line(h));
        let mut tones = Vec::with_capacity(xs.len() * ys.len());
        let mut count = vec![0.0f32; TONES];
        for y in &ys {
            for x in &xs {
                let p = &image.data[(y * w + x) * 4..][..3];
                let tone = tone(u32::from(p[0]), u32::from(p[1]), u32::from(p[2])) as usize;
                count[tone] += 1.0;
                tones.push(tone);
            }
        }
        // Its colours are known from this part of it: `learn_colors`.
        let half = |side: f64| (side * INNER / step / 2.0) as usize;
        let (dx, dy) = (half(self.size.0), half(self.size.1));
        let whole = ((2 * dx + 1) * (2 * dy + 1)) as f32;
        // How likely it is that a sample of each colour is of the thing: it has some of them, and there are these in the image.
        let own: Vec<f32> = self.knows.inside.iter().zip(&count).map(|(part, n)| (part * whole / n.max(1.0)).min(1.0)).collect();
        let usual: f32 = own.iter().zip(&self.knows.inside).map(|(k, part)| k * part).sum();
        if usual < OWN_COLORS {
            return Vec::new();
        }
        // The sum of what is above and to the left of each sample.
        let across = xs.len() + 1;
        let mut sums = vec![0.0f32; across * (ys.len() + 1)];
        for (j, line) in tones.chunks_exact(xs.len()).enumerate() {
            let mut row = 0.0;
            for (i, tone) in line.iter().enumerate() {
                row += own[*tone];
                sums[(j + 1) * across + i + 1] = sums[j * across + i + 1] + row;
            }
        }
        let score = |k: usize| {
            let (i, j) = (k % xs.len(), k / xs.len());
            let (x0, x1) = (i.saturating_sub(dx), (i + dx + 1).min(xs.len()));
            let (y0, y1) = (j.saturating_sub(dy), (j + dy + 1).min(ys.len()));
            (sums[y1 * across + x1] - sums[y0 * across + x1] - sums[y1 * across + x0] + sums[y0 * across + x0]) / whole
        };
        let place = |k: usize| (xs[k % xs.len()] as f64, ys[k / xs.len()] as f64);
        let mut left: Vec<(f32, usize)> = (0..tones.len()).map(|k| (score(k), k)).filter(|(s, _)| *s >= ENOUGH_COLORS * usual).collect();
        let mut out = Vec::new();
        while let Some(best) = left.iter().max_by(|a, b| a.0.total_cmp(&b.0)).filter(|_| out.len() < SPOTS) {
            let (x, y) = place(best.1);
            out.push((x, y));
            left.retain(|(_, k)| (place(*k).0 - x).abs() > self.size.0 / 2.0 || (place(*k).1 - y).abs() > self.size.1 / 2.0);
        }
        out
    }

    fn resize(&mut self, bigger: f64) {
        let k = (self.size.0 * bigger / self.first.0).clamp(1.0 / MOST_CHANGE, MOST_CHANGE);
        self.size = ((self.first.0 * k).max(LEAST_SIDE), (self.first.1 * k).max(LEAST_SIDE));
    }

    /// How much each cell of what was marked is of the thing itself, by its colours, and how much of all of it. The box of whoever marks
    /// it takes a good part of what is behind it, and that is around it as well.
    fn own(&self, seen: &Sampled, window: (f64, f64)) -> (Vec<f32>, f32) {
        let mut own = vec![0.0f32; CELLS];
        for (i, tone) in seen.tones.iter().enumerate() {
            let (a, b) = (self.knows.inside[*tone as usize], self.knows.around[*tone as usize]);
            let is_its = if a + b > 0.0 { a / (a + b) } else { 0.5 };
            own[i / S / 2 * N + i % S / 2] += (is_its - OWN_FROM).max(0.0) / (1.0 - OWN_FROM) / 4.0;
        }
        let own = blurred(&own, N, 1);
        let [xs, ys] = self.spans(window, 1.0).map(|s| s.start / 2..s.end.div_ceil(2));
        let (count, sum) = (xs.len() * ys.len(), ys.map(|y| own[y * N + xs.start..y * N + xs.end].iter().sum::<f32>()).sum::<f32>());
        let part = sum / count.max(1) as f32;
        (if part < OWN_PART { vec![1.0; CELLS] } else { own }, part)
    }

    /// How much it looks like when it was marked: its edges, and all of it. Only what was marked: what is around it can be the same with
    /// the thing gone. So can what is behind it in its box, and what is of the thing alone cannot look much less like it than all.
    fn likeness(&self, now: &[f32]) -> f32 {
        let [xs, ys] = self.spans(self.window(), 1.0).map(|s| s.start / 2..s.end.div_ceil(2));
        let dot = |a: &[f32], b: &[f32], channels: std::ops::Range<usize>| -> [f32; 2] {
            let mut sums = [0.0; 2];
            for (c, y) in channels.flat_map(|c| ys.clone().map(move |y| (c, y))) {
                let own = &self.own[y * N + xs.start..y * N + xs.end];
                let row = (c * N + y) * N + xs.start..(c * N + y) * N + xs.end;
                for ((a, b), k) in a[row.clone()].iter().zip(&b[row]).zip(own) {
                    sums[0] += a * b;
                    sums[1] += a * b * k;
                }
            }
            sums
        };
        let of = |a: &[f32], b: &[f32]| (dot(a, b, 0..WAYS), dot(a, b, WAYS..CHANNELS));
        let (both, old, now) = (of(&self.looked, now), of(&self.looked, &self.looked), of(now, now));
        // Neither is it if it is as faint as a wall, whatever it looks like.
        let like = |both: f32, a: f32, b: f32| 2.0 * both / (a + b).max(1e-9);
        let [all, own] = [0, 1].map(|i| {
            like(both.0[i], old.0[i], now.0[i]) + like(both.0[i] + both.1[i], old.0[i] + old.1[i], now.0[i] + now.1[i])
        });
        all.min(own + OWN_LESS)
    }

    /// Learns how it looks here. `ms`: since the image before, or all of it if it is the first one.
    fn learn(&mut self, (image, veil): (&Bgra, &Veil), seen: &Sampled, new: &Planes, window: (f64, f64), ms: Option<f32>) {
        let part = |each: f32| ms.map_or(1.0, |ms| 1.0 - (1.0 - each).powf(ms / EACH_MS));
        let goal = goal(self.size, window);
        let mut top = Planes::new(CHANNELS * CELLS);
        let mut under = vec![0.0; CELLS];
        for c in 0..CHANNELS {
            let part = c * CELLS..(c + 1) * CELLS;
            let (re, im) = (&new.re[part.clone()], &new.im[part.clone()]);
            let (tr, ti) = (&mut top.re[part.clone()], &mut top.im[part]);
            for i in 0..CELLS {
                // The goal is even, so what it is made of is real.
                (tr[i], ti[i]) = (goal[i] * re[i], goal[i] * im[i]);
                under[i] += re[i] * re[i] + im[i] * im[i];
            }
        }
        self.knows.top.learn(&top, part(LEARNS));
        learn(&mut self.knows.under, &under, part(LEARNS));
        self.learn_colors(seen, window, part(LEARNS_COLOR));
        self.learn_size(image, veil, part(LEARNS_SIZE));
    }

    /// Where the thing begins and ends in the samples of a window.
    fn spans(&self, window: (f64, f64), k: f64) -> [std::ops::Range<usize>; 2] {
        let span = |side: f64, whole: f64| {
            let half = side * k / whole * S as f64 / 2.0;
            let mid = S as f64 / 2.0;
            ((mid - half).round().max(0.0) as usize)..((mid + half).round().min(S as f64) as usize)
        };
        [span(self.size.0, window.0), span(self.size.1, window.1)]
    }

    fn learn_colors(&mut self, seen: &Sampled, window: (f64, f64), k: f32) {
        let ([xi, yi], [xo, yo]) = (self.spans(window, INNER), self.spans(window, 1.1));
        let (mut inside, mut around) = (vec![0.0f32; TONES], vec![0.0f32; TONES]);
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for (y, row) in seen.tones.chunks_exact(S).enumerate() {
            for (x, &tone) in row.iter().enumerate() {
                if xi.contains(&x) && yi.contains(&y) {
                    inside[tone as usize] += 1.0;
                    a += 1.0;
                } else if !(xo.contains(&x) && yo.contains(&y)) {
                    around[tone as usize] += 1.0;
                    b += 1.0;
                }
            }
        }
        inside.iter_mut().for_each(|v| *v /= a.max(1.0));
        around.iter_mut().for_each(|v| *v /= b.max(1.0));
        learn(&mut self.knows.inside, &inside, k);
        learn(&mut self.knows.around, &around, k);
    }

    /// Where it seems to be, looking around `from`, and how much it seems so.
    fn look(&self, image: &Bgra, veil: &Veil, from: (f64, f64)) -> ((f64, f64), f32) {
        let window = self.window();
        let seen = sample(image, veil, from, window, S);
        let new = spectra(&cells(&seen));
        let mut answer = Planes::new(CELLS);
        for c in 0..CHANNELS {
            let part = c * CELLS..(c + 1) * CELLS;
            let (zr, zi) = (&new.re[part.clone()], &new.im[part.clone()]);
            let (tr, ti) = (&self.knows.top.re[part.clone()], &self.knows.top.im[part]);
            for i in 0..CELLS {
                answer.re[i] += tr[i] * zr[i] + ti[i] * zi[i];
                answer.im[i] += tr[i] * zi[i] - ti[i] * zr[i];
            }
        }
        let least = LEAST * self.knows.under.iter().sum::<f32>() / CELLS as f32;
        for i in 0..CELLS {
            let k = 1.0 / (self.knows.under[i] + least);
            (answer.re[i], answer.im[i]) = (answer.re[i] * k, answer.im[i] * k);
        }
        fft(&mut answer.re, &mut answer.im, true);
        let mut map = answer.re;
        let colors = self.colors(&seen, window);
        map.iter_mut().zip(&colors).for_each(|(m, c)| *m = *m * (1.0 - COLORS_COUNT) + c * COLORS_COUNT);
        let best = (0..CELLS).max_by(|a, b| map[*a].total_cmp(&map[*b])).unwrap_or(0);
        let (x, y) = (best % N, best / N);
        // Between one cell and the next.
        let top = |a: f32, b: f32, c: f32| {
            let bend = a - 2.0 * b + c;
            if bend < 0.0 { ((a - c) / (2.0 * bend)).clamp(-0.5, 0.5) } else { 0.0 }
        };
        let at = |x: usize, y: usize| map[(y % N) * N + x % N];
        let dx = top(at(x + N - 1, y), at(x, y), at(x + 1, y));
        let dy = top(at(x, y + N - 1), at(x, y), at(x, y + 1));
        // The middle of the window is the first one, and it goes round.
        let far = |i: usize, d: f32| (if i >= N / 2 { i as f64 - N as f64 } else { i as f64 }) + f64::from(d);
        let cell = (window.0 / N as f64, window.1 / N as f64);
        ((from.0 + far(x, dx) * cell.0, from.1 + far(y, dy) * cell.1), map[best])
    }

    /// How much of what there would be inside, if it were in each place, is of its colours. As the filter: the middle is the first.
    fn colors(&self, seen: &Sampled, window: (f64, f64)) -> Vec<f32> {
        // The sum of what is above and to the left of each sample.
        const W: usize = S + 1;
        let mut sums = vec![0.0f32; W * W];
        for y in 0..S {
            let mut row = 0.0;
            for x in 0..S {
                let tone = seen.tones[y * S + x] as usize;
                let (a, b) = (self.knows.inside[tone], self.knows.around[tone]);
                row += if a + b > 0.0 { a / (a + b) } else { 0.5 };
                sums[(y + 1) * W + x + 1] = sums[y * W + x + 1] + row;
            }
        }
        let [xs, ys] = self.spans(window, 0.9);
        let (w, h) = (xs.len().max(1), ys.len().max(1));
        let mut map = vec![0.0; CELLS];
        for i in 0..N {
            // From the middle on, and what is before it, at the end.
            let place = |i: usize, start: usize| (start as i32 + 2 * if i >= N / 2 { i as i32 - N as i32 } else { i as i32 }).max(0) as usize;
            let y0 = place(i, ys.start).min(S);
            let y1 = (y0 + h).min(S);
            for j in 0..N {
                let x0 = place(j, xs.start).min(S);
                let x1 = (x0 + w).min(S);
                let sum = sums[y1 * W + x1] - sums[y0 * W + x1] - sums[y1 * W + x0] + sums[y0 * W + x0];
                map[i * N + j] = sum / (w * h) as f32;
            }
        }
        map
    }

    /// What it looks like in each size, around where it is: each thing that is known, along the sizes.
    fn sizes(&self, image: &Bgra, veil: &Veil) -> Planes {
        let mut known = Planes::new(SIZE_KNOWN * SIZES);
        for s in 0..SIZES {
            let k = STEP.powi(s as i32 - SIZES as i32 / 2);
            let seen = sample(image, veil, self.middle, (self.size.0 * k, self.size.1 * k), SIZE_SAMPLES);
            let hann = 0.5 - 0.5 * (TAU * (s as f32 + 0.5) / SIZES as f32).cos();
            for (i, v) in size_known(&seen).into_iter().enumerate() {
                known.re[i * SIZES + s] = v * hann;
            }
        }
        known.re.chunks_exact_mut(SIZES).zip(known.im.chunks_exact_mut(SIZES)).for_each(|(re, im)| line_fft(re, im, false));
        known
    }

    fn learn_size(&mut self, image: &Bgra, veil: &Veil, k: f32) {
        let new = self.sizes(image, veil);
        let goal = size_goal();
        let mut top = Planes::new(new.re.len());
        let mut under = vec![0.0; SIZES];
        for i in 0..new.re.len() {
            let f = i % SIZES;
            (top.re[i], top.im[i]) = (goal.re[f] * new.re[i] + goal.im[f] * new.im[i], goal.re[f] * new.im[i] - goal.im[f] * new.re[i]);
            under[f] += new.re[i] * new.re[i] + new.im[i] * new.im[i];
        }
        self.knows.size_top.learn(&top, k);
        learn(&mut self.knows.size_under, &under, k);
    }

    /// How many times bigger it is than the last time.
    fn look_size(&self, image: &Bgra, veil: &Veil) -> f64 {
        let new = self.sizes(image, veil);
        let (top, under) = (&self.knows.size_top, &self.knows.size_under);
        let mut answer = Planes::new(SIZES);
        for i in 0..new.re.len() {
            let f = i % SIZES;
            answer.re[f] += top.re[i] * new.re[i] + top.im[i] * new.im[i];
            answer.im[f] += top.re[i] * new.im[i] - top.im[i] * new.re[i];
        }
        let least = 0.01 * under.iter().sum::<f32>() / SIZES as f32;
        for (f, under) in under.iter().enumerate() {
            let k = 1.0 / (under + least);
            (answer.re[f], answer.im[f]) = (answer.re[f] * k, answer.im[f] * k);
        }
        line_fft(&mut answer.re, &mut answer.im, true);
        let best = (0..SIZES).max_by(|a, b| answer.re[*a].total_cmp(&answer.re[*b])).unwrap_or(SIZES / 2);
        STEP.powi(best as i32 - SIZES as i32 / 2)
    }
}

/// There is hardly anything to see in an area of an image: at most some noise, or what is left of a mark that is painted over it.
pub fn is_plain(image: &Bgra, area: Rect, veil: &Veil) -> bool {
    let light = sample(image, veil, (area.x + area.w / 2.0, area.y + area.h / 2.0), (area.w, area.h), N).light;
    let places = |from: f64, long: f64| (0..N).map(|i| from + long * (i as f64 + 0.5) / N as f64).collect::<Vec<_>>();
    let over = veil.over(&places(area.x, area.w), &places(area.y, area.h));
    // What is hidden says nothing. In the corners of a frame there is nothing around to take it for, and it has the colour of the mark.
    let is_seen = |i: usize| over.get(i).is_none_or(|p| p[3] <= OPAQUE);
    let is_other = |i: usize, next: usize| is_seen(i) && is_seen(next) && (light[next] - light[i]).abs() > EDGE;
    let is_edge = |i: &usize| (i % N + 1 < N && is_other(*i, i + 1)) || (i / N + 1 < N && is_other(*i, i + N));
    (0..CELLS).filter(is_edge).count() < FEW_EDGES
}

/// The colours that are taken for the same as this one.
fn tone(b: u32, g: u32, r: u32) -> u16 {
    ((r >> 4) << 8 | (g >> 4) << 4 | b >> 4) as u16
}

/// The windows of an image where a thing could be, from the closest to where it was to the furthest. `is_between`: the ones whose
/// middle is between four of the others.
fn places(from: (f64, f64), window: (f64, f64), image: &Bgra, is_between: bool) -> Vec<(f64, f64)> {
    let (w, h) = (f64::from(image.width), f64::from(image.height));
    // Half of one falls on the next: what is at its edge counts less.
    let (dx, dy) = ((window.0 / 2.0).max(w / 24.0), (window.1 / 2.0).max(h / 24.0));
    let from = if is_between { (from.0 + dx / 2.0, from.1 + dy / 2.0) } else { from };
    let line = |at: f64, step: f64, most: f64| {
        let (back, on) = ((at / step).floor() as i32, ((most - at) / step).floor() as i32);
        (-back..=on).map(move |i| at + f64::from(i) * step).collect::<Vec<_>>()
    };
    let (xs, ys) = (line(from.0.clamp(0.0, w), dx, w), line(from.1.clamp(0.0, h), dy, h));
    let mut out: Vec<(f64, f64)> = ys.iter().flat_map(|y| xs.iter().map(|x| (*x, *y))).collect();
    let far = |p: &(f64, f64)| (p.0 - from.0).powi(2) + (p.1 - from.1).powi(2);
    out.sort_by(|a, b| far(a).total_cmp(&far(b)));
    out
}

/// `side` × `side` samples of the window of that size around a place. What is out of the image is as its edge.
fn sample(image: &Bgra, veil: &Veil, middle: (f64, f64), window: (f64, f64), side: usize) -> Sampled {
    let (w, h) = (image.width as usize, image.height as usize);
    // A sample is the mean of these many pixels in each direction, spread over what it covers.
    let taps = |from: f64, long: f64, most: usize| -> (usize, Vec<usize>) {
        let step = long / side as f64;
        let each = (step.ceil() as usize).clamp(1, 3);
        let place = |i: usize| (from + step * (i as f64 + 0.5) / each as f64).floor().clamp(0.0, most as f64 - 1.0) as usize;
        (each, (0..side * each).map(place).collect())
    };
    let (nx, xs) = taps(middle.0 - window.0 / 2.0, window.0, w);
    let (ny, ys) = taps(middle.1 - window.1 / 2.0, window.1, h);
    let len = side * side;
    let mut out = Sampled { light: vec![0.0; len], red: vec![0.0; len], blue: vec![0.0; len], tones: vec![0; len] };
    let count = (nx * ny) as u32;
    let mut sums = vec![[0u32; 3]; side];
    let places = |from: f64, long: f64| (0..side).map(|i| from + long * (i as f64 + 0.5) / side as f64).collect::<Vec<_>>();
    let over = veil.over(&places(middle.0 - window.0 / 2.0, window.0), &places(middle.1 - window.1 / 2.0, window.1));
    let mut hidden = Vec::new();
    for y in 0..side {
        sums.fill([0; 3]);
        for &row in &ys[y * ny..(y + 1) * ny] {
            let line = &image.data[row * w * 4..(row + 1) * w * 4];
            for (sum, xs) in sums.iter_mut().zip(xs.chunks_exact(nx)) {
                for &x in xs {
                    let p = &line[x * 4..x * 4 + 3];
                    sum[0] += u32::from(p[0]);
                    sum[1] += u32::from(p[1]);
                    sum[2] += u32::from(p[2]);
                }
            }
        }
        for (x, sum) in sums.iter().enumerate() {
            let i = y * side + x;
            let color = sum.map(|c| c / count);
            let below = over.get(i).map_or(Some(color), |over| untinted(color, *over));
            if below.is_none() {
                hidden.push(i);
            }
            let [b, g, r] = below.unwrap_or(color);
            let light = (29 * b + 150 * g + 77 * r) as f32 / (256.0 * 255.0);
            out.light[i] = light;
            out.red[i] = r as f32 / 255.0 - light;
            out.blue[i] = b as f32 / 255.0 - light;
            out.tones[i] = tone(b, g, r);
        }
    }
    unveil(&mut out, &hidden, side);
    out
}

/// What is hidden is taken for what there is at each side of it, more of what is closer.
fn unveil(seen: &mut Sampled, hidden: &[usize], side: usize) {
    let mut is_hidden = vec![false; if hidden.is_empty() { 0 } else { side * side }];
    hidden.iter().for_each(|i| is_hidden[*i] = true);
    let mut found = Vec::with_capacity(hidden.len());
    for &i in hidden {
        let (x, y) = (i % side, i / side);
        let (mut sums, mut all, mut closest) = ([0.0f32; 3], 0.0f32, (usize::MAX, i));
        let mut look = |far: usize, j: usize| {
            let k = 1.0 / far as f32;
            for (sum, plane) in sums.iter_mut().zip([&seen.light, &seen.red, &seen.blue]) {
                *sum += k * plane[j];
            }
            all += k;
            closest = closest.min((far, j));
        };
        if let Some(d) = (1..=x).find(|d| !is_hidden[i - d]) {
            look(d, i - d);
        }
        if let Some(d) = (1..side - x).find(|d| !is_hidden[i + d]) {
            look(d, i + d);
        }
        if let Some(d) = (1..=y).find(|d| !is_hidden[i - d * side]) {
            look(d, i - d * side);
        }
        if let Some(d) = (1..side - y).find(|d| !is_hidden[i + d * side]) {
            look(d, i + d * side);
        }
        if all > 0.0 {
            found.push((i, sums.map(|s| s / all), seen.tones[closest.1]));
        }
    }
    for (i, [light, red, blue], tone) in found {
        (seen.light[i], seen.red[i], seen.blue[i], seen.tones[i]) = (light, red, blue, tone);
    }
}

/// Where the edges of each cell of `per` × `per` samples look, softly: each one counts for the ways that are close to it.
fn ways(light: &[f32], side: usize, per: usize) -> Vec<f32> {
    let cells = side / per;
    let mut out = vec![0.0f32; WAYS * cells * cells];
    let mut lobes = [(0.0f32, 0.0f32); WAYS];
    lobes.iter_mut().enumerate().for_each(|(k, l)| *l = ((TAU * k as f32 / WAYS as f32).cos(), (TAU * k as f32 / WAYS as f32).sin()));
    let (mut dx, mut dy, mut less) = (vec![0.0f32; side], vec![0.0f32; side], vec![0.0f32; side]);
    let mut line = vec![0.0f32; side];
    for y in 0..side {
        let row = &light[y * side..(y + 1) * side];
        let above = &light[y.saturating_sub(1) * side..][..side];
        let below = &light[(y + 1).min(side - 1) * side..][..side];
        for x in 0..side {
            dx[x] = row[(x + 1).min(side - 1)] - row[x.saturating_sub(1)];
        }
        for x in 0..side {
            dy[x] = below[x] - above[x];
            let much = dx[x] * dx[x] + dy[x] * dy[x];
            less[x] = 1.0 / (much * much.sqrt() + 1e-9);
        }
        for (k, (c, s)) in lobes.iter().enumerate() {
            for x in 0..side {
                let d = (dx[x] * c + dy[x] * s).max(0.0);
                line[x] = d * d * d * d * less[x];
            }
            let cell = &mut out[(k * cells + y / per) * cells..][..cells];
            for (sum, part) in cell.iter_mut().zip(line.chunks_exact(per)) {
                *sum += part.iter().sum::<f32>();
            }
        }
    }
    out
}

/// The mean of the values around each one, up to `by` away in each direction.
fn blurred(values: &[f32], side: usize, by: usize) -> Vec<f32> {
    let mean = |line: &dyn Fn(usize) -> f32, out: &mut dyn FnMut(usize, f32)| {
        let at = |i: i32| line(i.clamp(0, side as i32 - 1) as usize);
        let mut sum: f32 = (-(by as i32)..=by as i32).map(at).sum();
        for i in 0..side as i32 {
            out(i as usize, sum / (2 * by + 1) as f32);
            sum += at(i + by as i32 + 1) - at(i - by as i32);
        }
    };
    let mut across = vec![0.0; side * side];
    for y in 0..side {
        mean(&|x| values[y * side + x], &mut |x, v| across[y * side + x] = v);
    }
    let mut out = vec![0.0; side * side];
    for x in 0..side {
        mean(&|y| across[y * side + x], &mut |y, v| out[y * side + x] = v);
    }
    out
}

/// What is known of each cell of a window. What is far from the middle counts less.
fn cells(seen: &Sampled) -> Vec<f32> {
    let per = S / N;
    let mut planes = vec![0.0f32; CHANNELS * CELLS];
    let edges = ways(&seen.light, S, per);
    // Among what there is around, not by itself: the same thing in the shade has fainter edges.
    let mut much = vec![0.0f32; CELLS];
    edges.chunks_exact(CELLS).for_each(|c| much.iter_mut().zip(c).for_each(|(m, v)| *m += v * v));
    // Where there are none, what is left of adding and taking away can be a bit less than nothing.
    let around: Vec<f32> = blurred(&much, N, 2).into_iter().map(|v| v.max(0.0)).collect();
    let less: Vec<f32> = around.iter().map(|v| 1.0 / (v.sqrt() * 2.0 + 0.04)).collect();
    for (plane, c) in planes.chunks_exact_mut(CELLS).zip(edges.chunks_exact(CELLS)) {
        plane.iter_mut().zip(c).zip(&less).for_each(|((p, v), k)| *p = (v * k).min(0.5));
    }
    planes[(WAYS + 3) * CELLS..].iter_mut().zip(&around).for_each(|(p, v)| *p = (v.sqrt() * 0.5).min(0.5));
    let mean = seen.light.iter().sum::<f32>() / seen.light.len() as f32;
    for (c, (values, less, k)) in [(&seen.light, mean, 0.6), (&seen.red, 0.0, 1.5), (&seen.blue, 0.0, 1.5)].into_iter().enumerate() {
        let plane = &mut planes[(WAYS + c) * CELLS..(WAYS + c + 1) * CELLS];
        for (y, row) in plane.chunks_exact_mut(N).enumerate() {
            for (x, p) in row.iter_mut().enumerate() {
                let sum: f32 = (0..per).map(|j| values[(y * per + j) * S + x * per..][..per].iter().sum::<f32>()).sum();
                *p = (sum / (per * per) as f32 - less) * k;
            }
        }
    }
    let hann = &hann()[..];
    for plane in planes.chunks_exact_mut(CELLS) {
        for (row, a) in plane.chunks_exact_mut(N).zip(hann) {
            row.iter_mut().zip(hann).for_each(|(p, b)| *p *= a * b);
        }
    }
    planes
}

/// The same, by its frequencies.
fn spectra(planes: &[f32]) -> Planes {
    // Two real ones are done as a complex one.
    let mut out = Planes::new(CHANNELS * CELLS);
    let (mut re, mut im) = (vec![0.0; CELLS], vec![0.0; CELLS]);
    for c in (0..CHANNELS).step_by(2) {
        re.copy_from_slice(&planes[c * CELLS..(c + 1) * CELLS]);
        im.copy_from_slice(&planes[(c + 1) * CELLS..(c + 2) * CELLS]);
        fft(&mut re, &mut im, false);
        let (first, second) = out.re.split_at_mut((c + 1) * CELLS);
        let (ar, br) = (&mut first[c * CELLS..], &mut second[..CELLS]);
        let (first, second) = out.im.split_at_mut((c + 1) * CELLS);
        let (ai, bi) = (&mut first[c * CELLS..], &mut second[..CELLS]);
        for y in 0..N {
            for x in 0..N {
                let (i, j) = (y * N + x, (N - y) % N * N + (N - x) % N);
                (ar[i], ai[i]) = ((re[i] + re[j]) / 2.0, (im[i] - im[j]) / 2.0);
                (br[i], bi[i]) = ((im[i] + im[j]) / 2.0, (re[j] - re[i]) / 2.0);
            }
        }
    }
    out
}

/// What is known of the thing in one size.
fn size_known(seen: &Sampled) -> Vec<f32> {
    let mut out = ways(&seen.light, SIZE_SAMPLES, SIZE_SAMPLES / SIZE_CELLS);
    let much = (out.iter().map(|v| v * v).sum::<f32>() / out.len() as f32).sqrt();
    out.iter_mut().for_each(|v| *v = (*v / (much + 0.05)).min(3.0) * 0.1);
    let per = SIZE_SAMPLES / SIZE_CELLS;
    let mean = seen.light.iter().sum::<f32>() / seen.light.len() as f32;
    for y in 0..SIZE_CELLS {
        for x in 0..SIZE_CELLS {
            let sum: f32 = (0..per).map(|j| seen.light[(y * per + j) * SIZE_SAMPLES + x * per..][..per].iter().sum::<f32>()).sum();
            out.push((sum / (per * per) as f32 - mean) * 0.6);
        }
    }
    out
}

/// What the filter is asked to answer in each size: a peak in the middle one.
fn size_goal() -> &'static Planes {
    static GOAL: OnceLock<Planes> = OnceLock::new();
    GOAL.get_or_init(|| {
        let mut goal = Planes::new(SIZES);
        for (s, v) in goal.re.iter_mut().enumerate() {
            let d = s as f32 - (SIZES / 2) as f32;
            *v = (-d * d / (2.0 * 1.4 * 1.4)).exp();
        }
        line_fft(&mut goal.re, &mut goal.im, false);
        goal
    })
}

/// The frequencies of what the filter is asked to answer: a peak at the first cell, as wide as asks how big the thing is in its
/// window.
fn goal(size: (f64, f64), window: (f64, f64)) -> Vec<f32> {
    let cells = |side: f64, whole: f64| (side / whole * N as f64) as f32;
    let wide = (cells(size.0, window.0) * cells(size.1, window.1)).sqrt() * PEAK;
    let (mut re, mut im) = (vec![0.0f32; CELLS], vec![0.0f32; CELLS]);
    let far = |i: usize| if i >= N / 2 { i as f32 - N as f32 } else { i as f32 };
    for y in 0..N {
        for x in 0..N {
            re[y * N + x] = (-(far(x).powi(2) + far(y).powi(2)) / (2.0 * wide * wide)).exp();
        }
    }
    fft(&mut re, &mut im, false);
    re
}

fn hann() -> &'static [f32; N] {
    static HANN: OnceLock<[f32; N]> = OnceLock::new();
    HANN.get_or_init(|| std::array::from_fn(|i| 0.5 - 0.5 * (TAU * (i as f32 + 0.5) / N as f32).cos()))
}

/// The turns of a transform of `N`: each one of a shorter one is there too.
fn turns() -> &'static [(f32, f32); N / 2] {
    static TURNS: OnceLock<[(f32, f32); N / 2]> = OnceLock::new();
    TURNS.get_or_init(|| std::array::from_fn(|i| ((-2.0 * PI * i as f32 / N as f32).cos(), (-2.0 * PI * i as f32 / N as f32).sin())))
}

/// The Fourier transform of an image of `N` × `N`, or back.
fn fft(re: &mut [f32], im: &mut [f32], back: bool) {
    let (mut re2, mut im2) = (vec![0.0; CELLS], vec![0.0; CELLS]);
    rows_fft(re, im, back);
    turned(re, &mut re2);
    turned(im, &mut im2);
    rows_fft(&mut re2, &mut im2, back);
    turned(&re2, re);
    turned(&im2, im);
    if back {
        re.iter_mut().chain(im).for_each(|v| *v /= CELLS as f32);
    }
}

/// Rows for columns.
fn turned(from: &[f32], to: &mut [f32]) {
    const B: usize = 8;
    for y0 in (0..N).step_by(B) {
        for x0 in (0..N).step_by(B) {
            for y in y0..y0 + B {
                for x in x0..x0 + B {
                    to[x * N + y] = from[y * N + x];
                }
            }
        }
    }
}

/// All the columns at once: each step adds and takes whole rows.
fn rows_fft(re: &mut [f32], im: &mut [f32], back: bool) {
    let bits = N.trailing_zeros();
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            for x in 0..N {
                re.swap(i * N + x, j * N + x);
                im.swap(i * N + x, j * N + x);
            }
        }
    }
    let turns = turns();
    let mut half = 1;
    while half < N {
        for start in (0..N).step_by(2 * half) {
            for k in 0..half {
                let (c, s) = turns[k * (N / 2 / half)];
                let s = if back { -s } else { s };
                let (a, b) = ((start + k) * N, (start + k + half) * N);
                let (ra, rb) = re.split_at_mut(b);
                let (ia, ib) = im.split_at_mut(b);
                let (ra, rb, ia, ib) = (&mut ra[a..a + N], &mut rb[..N], &mut ia[a..a + N], &mut ib[..N]);
                for x in 0..N {
                    let (r, i) = (rb[x] * c - ib[x] * s, rb[x] * s + ib[x] * c);
                    (rb[x], ib[x]) = (ra[x] - r, ia[x] - i);
                    (ra[x], ia[x]) = (ra[x] + r, ia[x] + i);
                }
            }
        }
        half *= 2;
    }
}

/// The transform of a line of up to `N`, a power of two, or back.
fn line_fft(re: &mut [f32], im: &mut [f32], back: bool) {
    let len = re.len();
    let bits = len.trailing_zeros();
    for i in 0..len {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let turns = turns();
    let mut half = 1;
    while half < len {
        for start in (0..len).step_by(2 * half) {
            for k in 0..half {
                let (c, s) = turns[k * (N / 2 / half)];
                let s = if back { -s } else { s };
                let (a, b) = (start + k, start + k + half);
                let (r, i) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - r, im[a] - i);
                (re[a], im[a]) = (re[a] + r, im[a] + i);
            }
        }
        half *= 2;
    }
    if back {
        re.iter_mut().chain(im).for_each(|v| *v /= len as f32);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn noise(x: i64, y: i64, seed: u64) -> f64 {
        let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
        h = (h ^ (h >> 31)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((h ^ (h >> 29)) & 0xFFFF) as f64 / 65535.0
    }

    /// Soft spots of about `size`, from 0 to 1.
    fn spots(x: f64, y: f64, size: f64, seed: u64) -> f64 {
        let (x, y) = (x / size, y / size);
        let (i, j) = (x.floor(), y.floor());
        let ease = |t: f64| t * t * (3.0 - 2.0 * t);
        let (u, v) = (ease(x - i), ease(y - j));
        let at = |a: f64, b: f64| noise(a as i64, b as i64, seed);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        mix(mix(at(i, j), at(i + 1.0, j), u), mix(at(i, j + 1.0), at(i + 1.0, j + 1.0), u), v)
    }

    /// A picture of a place, with something round in it that has its own colours and marks: where, and how wide.
    pub fn scene(w: u32, h: u32, thing: Option<(f64, f64, f64)>) -> Bgra {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (a, b) = (spots(px, py, 23.0, 1), spots(px, py, 9.0, 2));
                let mut c = [60.0 + 90.0 * a, 80.0 + 70.0 * a + 40.0 * b, 70.0 + 60.0 * b];
                if let Some((cx, cy, wide)) = thing {
                    let (u, v) = ((px - cx) / wide, (py - cy) / wide);
                    if u * u + v * v < 0.25 {
                        let (s, t) = (spots(u * 60.0 + 500.0, v * 60.0 + 500.0, 9.0, 7), spots(u * 60.0 + 500.0, v * 60.0 + 500.0, 16.0, 8));
                        c = [30.0 + 60.0 * s, 60.0 + 130.0 * t, 120.0 + 130.0 * s];
                    }
                }
                data.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
            }
        }
        Bgra::new(w, h, data)
    }

    pub fn around(thing: (f64, f64, f64)) -> Rect {
        Rect::new(thing.0 - thing.2 / 2.0, thing.1 - thing.2 / 2.0, thing.2, thing.2)
    }

    /// Where it goes: along a curve, and closer.
    fn way(i: u32) -> (f64, f64, f64) {
        let t = f64::from(i) / 60.0;
        (160.0 + 240.0 * t, 130.0 + 60.0 * (t * 5.0).sin(), 48.0 + 26.0 * t)
    }

    fn off(chase: &Chase, thing: (f64, f64, f64)) -> f64 {
        (chase.middle.0 - thing.0).hypot(chase.middle.1 - thing.1)
    }

    #[test]
    fn the_transform_is_the_one_of_the_book() {
        let mut re: Vec<f32> = (0..CELLS).map(|i| noise(i as i64, 3, 5) as f32).collect();
        let mut im: Vec<f32> = (0..CELLS).map(|i| noise(i as i64, 4, 5) as f32).collect();
        let (re0, im0) = (re.clone(), im.clone());
        fft(&mut re, &mut im, false);
        for (u, v) in [(0, 0), (1, 0), (0, 1), (5, 9), (63, 40)] {
            let (mut r, mut i) = (0.0f64, 0.0f64);
            for y in 0..N {
                for x in 0..N {
                    let a = -std::f64::consts::TAU * ((u * x + v * y) % N) as f64 / N as f64;
                    let (p, q) = (f64::from(re0[y * N + x]), f64::from(im0[y * N + x]));
                    r += p * a.cos() - q * a.sin();
                    i += p * a.sin() + q * a.cos();
                }
            }
            let (p, q) = (f64::from(re[v * N + u]), f64::from(im[v * N + u]));
            assert!((p - r).abs() < 0.02 && (q - i).abs() < 0.02, "{u} {v}: {p} {q}, and not {r} {i}");
        }
        fft(&mut re, &mut im, true);
        assert!(re.iter().zip(&re0).chain(im.iter().zip(&im0)).all(|(a, b)| (a - b).abs() < 1e-4));
    }

    #[test]
    fn a_thing_is_followed_as_it_goes_and_comes_closer() {
        let mut chase = Chase::new(&scene(480, 270, Some(way(0))), around(way(0)), 0.0, &Veil::default()).unwrap();
        for i in 1..=60 {
            assert!(chase.follow(&scene(480, 270, Some(way(i))), f64::from(i) * 33.0, &Veil::default()), "image {i}");
            assert!(off(&chase, way(i)) < 4.0, "image {i}: {:?}, and not {:?}", chase.middle, way(i));
        }
        let grown = way(60).2 / way(0).2;
        assert!((chase.grown() / grown - 1.0).abs() < 0.12, "{} times bigger, and not {grown}", chase.grown());
    }

    #[test]
    fn when_it_goes_away_it_is_lost_and_where_it_comes_back_it_is_found() {
        let mut chase = Chase::new(&scene(480, 270, Some(way(0))), around(way(0)), 0.0, &Veil::default()).unwrap();
        let mut now = 0.0;
        let mut see = |chase: &mut Chase, thing: Option<(f64, f64, f64)>, images: u32| {
            let image = scene(480, 270, thing);
            (0..images).map(|_| { now += 33.0; chase.follow(&image, now, &Veil::default()) }).collect::<Vec<_>>()
        };
        assert!(see(&mut chase, Some(way(4)), 10).iter().all(|seen| *seen));
        let gone = see(&mut chase, None, 40);
        let lost = gone.iter().position(|seen| !seen).expect("it is gone");
        assert!(lost <= 12 && gone[lost..].iter().all(|seen| !seen), "{gone:?}");
        let back = (380.0, 190.0, 50.0);
        let found = see(&mut chase, Some(back), 60);
        assert!(found.last().unwrap() & (off(&chase, back) < 4.0), "{:?} {found:?}", chase.middle);
    }

    /// On a big screen there are hundreds of places to look at, and what moves is not in the same one for long.
    #[test]
    fn it_is_found_at_once_wherever_it_comes_back() {
        let (w, h, wide) = (960, 540, 40.0);
        let first = (200.0, 150.0, wide);
        let known = Chase::new(&scene(w, h, Some(first)), around(first), 0.0, &Veil::default()).unwrap();
        let without = scene(w, h, None);
        for back in [(713.0, 402.0, wide), (88.0, 466.0, wide), (871.0, 61.0, wide), (467.0, 287.0, wide)] {
            let mut chase = known.clone();
            let mut now = 0.0;
            let mut see = |chase: &mut Chase, image: &Bgra| {
                now += 100.0;
                chase.follow(image, now, &Veil::default())
            };
            let gone = (0..12).map(|_| see(&mut chase, &without)).collect::<Vec<_>>();
            assert!(!gone[11], "{gone:?}");
            // It goes on while it is looked for.
            let at = |i: u32| (back.0 + 30.0 * f64::from(i), back.1, back.2);
            let found = (0..3).find(|i| see(&mut chase, &scene(w, h, Some(at(*i)))));
            assert!(found.is_some_and(|i| off(&chase, at(i)) < 4.0), "{back:?}: {found:?} {:?}", chase.middle);
        }
    }

    /// While something goes over it, it seems smaller and of other colours. It comes back as it was.
    #[test]
    fn what_hides_it_is_not_learnt() {
        let (w, h, thing) = (480, 270, (240.0, 135.0, 60.0));
        let whole = scene(w, h, Some(thing));
        let mut chase = Chase::new(&whole, around(thing), 0.0, &Veil::default()).unwrap();
        let mut now = 0.0;
        for _ in 0..60 {
            now += 33.0;
            assert!(chase.follow(&whole, now, &Veil::default()));
        }
        let of_before = (chase.size, chase.knows.inside.clone());
        for i in 1.. {
            assert!(i < 40, "it is still seen");
            // A board that comes from the left.
            let mut image = whole.clone();
            image.fill_rect(Rect::new(0.0, 60.0, (210.0 + 6.0 * f64::from(i)).min(480.0), 150.0), 30, 60, 100);
            now += 33.0;
            if !chase.follow(&image, now, &Veil::default()) {
                break;
            }
        }
        let far: f32 = chase.knows.inside.iter().zip(&of_before.1).map(|(a, b)| (a - b).abs()).sum();
        assert!((chase.size.0 / of_before.0.0 - 1.0).abs() < 0.03 && far < 0.05, "{:?}, and not {:?}; {far} of its colours", chase.size, of_before.0);
    }

    /// The box of whoever marks it takes a good part of what is behind it. With the thing gone that is still there, and it is not it.
    #[test]
    fn what_is_behind_it_in_its_box_is_not_it() {
        let (w, h, thing) = (480, 270, (200.0, 150.0, 40.0));
        let (whole, without) = (scene(w, h, Some(thing)), scene(w, h, None));
        for (dx, dy, wide) in [(0.0, 0.0, 60.0), (0.0, 0.0, 80.0), (7.0, -5.0, 70.0)] {
            let mut chase = Chase::new(&whole, around((thing.0 + dx, thing.1 + dy, wide)), 0.0, &Veil::default()).unwrap();
            let mut now = 0.0;
            let mut see = |chase: &mut Chase, image: &Bgra| {
                now += 33.0;
                chase.follow(image, now, &Veil::default())
            };
            assert!((0..10).all(|_| see(&mut chase, &whole)), "{wide}");
            let gone: Vec<_> = (0..40).map(|_| see(&mut chase, &without)).collect();
            assert!(!gone[6..].contains(&true), "a box of {wide}: {gone:?}");
            let back = (390.0, 80.0, 40.0);
            let image = scene(w, h, Some(back));
            assert!((0..20).any(|_| see(&mut chase, &image)), "a box of {wide}: it has not been found");
            assert!(off(&chase, (back.0 + dx, back.1 + dy, 0.0)) < 5.0, "a box of {wide}: {:?}", chase.middle);
        }
    }

    #[test]
    fn the_mark_around_it_is_not_taken_for_it() {
        // The thing goes on, and what the app has drawn around it comes out in the image where the thing was one image ago.
        let ring = |image: &mut Bgra, at: (f64, f64), r: f64| {
            let area = Rect::new(at.0.floor() - r - 4.0, at.1.floor() - r - 4.0, 2.0 * r + 8.0, 2.0 * r + 8.0);
            let across = area.w as usize;
            let mut is_hidden = vec![false; across * area.h as usize];
            for (i, hidden) in is_hidden.iter_mut().enumerate() {
                let (x, y) = (area.x + (i % across) as f64, area.y + (i / across) as f64);
                let far = ((x + 0.5 - at.0).hypot(y + 0.5 - at.1) - r).abs();
                *hidden = far < 3.5;
                if far < 2.5 && x >= 0.0 && y >= 0.0 && x < f64::from(image.width) && y < f64::from(image.height) {
                    let p = (y as usize * image.width as usize + x as usize) * 4;
                    image.data[p..p + 3].copy_from_slice(&[20, 60, 250]);
                }
            }
            Veil { area, px: is_hidden.iter().flat_map(|h| [0, 0, 0, if *h { 255 } else { 0 }]).collect(), across }
        };
        let mut chase = Chase::new(&scene(480, 270, Some(way(0))), around(way(0)), 0.0, &Veil::default()).unwrap();
        for i in 1..=60 {
            let mut image = scene(480, 270, Some(way(i)));
            let veil = ring(&mut image, chase.middle, 34.0);
            assert!(chase.follow(&image, f64::from(i) * 33.0, &veil), "image {i}");
            assert!(off(&chase, way(i)) < 6.0, "image {i}: {:?}, and not {:?}", chase.middle, way(i));
        }
    }

    #[test]
    fn what_is_too_small_or_plain_or_outside_is_not_followed() {
        let plain = Bgra::new(480, 270, [90, 120, 150, 255].repeat(480 * 270));
        assert!(Chase::new(&plain, Rect::new(200.0, 100.0, 60.0, 50.0), 0.0, &Veil::default()).is_none());
        let image = scene(200, 100, None);
        for area in [Rect::new(10.0, 10.0, 6.0, 40.0), Rect::new(300.0, 10.0, 40.0, 40.0), Rect::new(195.0, 10.0, 40.0, 40.0)] {
            assert!(Chase::new(&image, area, 0.0, &Veil::default()).is_none(), "{area:?}");
        }
    }
}
