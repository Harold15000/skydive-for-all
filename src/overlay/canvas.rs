//! The paper: premultiplied BGRA pixels, and how a ring, a stroke, a filled area or a text get on them. Each figure says, row by
//! row, which stretches of it can be covered, so a line costs what it measures and not the rectangle around it: a 4K frame has
//! 16.7 ms for everything.

use std::collections::HashMap;
use std::sync::Mutex;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};

use super::prim::Hole;
use crate::companion::Pointer;
use crate::core::geometry::{Point, Rect};
use crate::core::screen::Bgra;

pub type Rgb = [u8; 3];

/// How many lines each row of a filled area is looked at.
const SUBROWS: usize = 4;
/// Pixels of the shapes of letters that are kept, at most: with more, it starts over. The usual ones have some hundreds each; one
/// as tall as the screen, more than a million, and if it beats, another one in each frame.
const MOST_KEPT: usize = 4_000_000;

/// Premultiplied BGRA pixels, top to bottom: what `UpdateLayeredWindow` and `wl_shm` (ARGB8888) want.
pub struct Canvas<P = Vec<u8>> {
    pub w: usize,
    pub h: usize,
    pub px: P,
    /// The pixels that can be painted: x0, y0, x1, y1. All of them, until `clip_to`.
    clip: (usize, usize, usize, usize),
    /// How covered each pixel of a row is, while it is being worked out. Always zero between one row and the next.
    row: Vec<f32>,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas::over(w, h, vec![0; w * h * 4])
    }
}

impl<P: AsRef<[u8]> + AsMut<[u8]>> Canvas<P> {
    /// Over pixels that are already somewhere, such as the memory shared with the compositor.
    pub fn over(w: usize, h: usize, px: P) -> Canvas<P> {
        assert!(px.as_ref().len() >= w * h * 4, "the pixels of a canvas are missing");
        Canvas { w, h, px, clip: (0, 0, w, h), row: Vec::new() }
    }

    /// From here on, only what is inside `r` (whole pixels) is painted or cleared.
    pub fn clip_to(&mut self, (x, y, w, h): (usize, usize, usize, usize)) {
        self.clip = (x.min(self.w), y.min(self.h), (x + w).min(self.w), (y + h).min(self.h));
    }

    /// Transparent again, all that can be painted.
    pub fn clear(&mut self) {
        let (x0, y0, x1, y1) = self.clip;
        let w = self.w;
        let px = self.px.as_mut();
        for y in y0..y1 {
            px[(y * w + x0) * 4..(y * w + x1) * 4].fill(0);
        }
    }

    /// Nothing of `r` can be painted.
    pub fn is_out(&self, r: Rect) -> bool {
        self.span(r).is_none()
    }

    /// The whole pixels that `r` touches, clipped.
    fn span(&self, r: Rect) -> Option<(usize, usize, usize, usize)> {
        let (cx0, cy0, cx1, cy1) = self.clip;
        let x0 = (r.x.floor().max(0.0) as usize).max(cx0);
        let y0 = (r.y.floor().max(0.0) as usize).max(cy0);
        let x1 = (r.max_x().ceil().max(0.0) as usize).min(cx1);
        let y1 = (r.max_y().ceil().max(0.0) as usize).min(cy1);
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
    }

    /// The whole pixels of a row from `from` to `to`, clipped. Empty if there are none.
    fn stretch(&self, from: f64, to: f64) -> std::ops::Range<usize> {
        let (left, right) = (self.clip.0, self.clip.2.max(self.clip.0));
        let x0 = (from.floor().max(0.0) as usize).clamp(left, right);
        let x1 = (to.ceil().max(0.0) as usize).clamp(x0, right);
        x0..x1
    }

    /// `a`: how much it covers, from 0 to 1.
    fn blend(&mut self, x: usize, y: usize, color: Rgb, a: f32) {
        let a = (a.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
        if a == 0 {
            return;
        }
        let i = (y * self.w + x) * 4;
        mix(&mut self.px.as_mut()[i..i + 4], color, a);
    }

    /// The same colour, just as covered, all along a stretch of a row.
    fn solid(&mut self, y: usize, xs: std::ops::Range<usize>, color: Rgb, a: f64) {
        let a = (a.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
        if a == 0 || xs.start >= xs.end {
            return;
        }
        let w = self.w;
        let row = &mut self.px.as_mut()[(y * w + xs.start) * 4..(y * w + xs.end) * 4];
        let mut alone = [0u8; 4];
        mix(&mut alone, color, a);
        // Covering everything, or with nothing below, it is always the same pixel.
        if a == 65535 || row.iter().all(|v| *v == 0) {
            for px in row.chunks_exact_mut(4) {
                px.copy_from_slice(&alone);
            }
            return;
        }
        let (keep, own) = (65535 - a, [u32::from(color[2]) * a, u32::from(color[1]) * a, u32::from(color[0]) * a, 255 * a]);
        for px in row.chunks_exact_mut(4) {
            for (v, own) in px.iter_mut().zip(own) {
                *v = ((own + u32::from(*v) * keep + 32768) >> 16) as u8;
            }
        }
    }

    /// Paints `cover(x)` (from 0 to 1, at the centre of each pixel) along a stretch of a row.
    fn along(&mut self, y: usize, xs: std::ops::Range<usize>, color: Rgb, alpha: f64, cover: impl Fn(f64) -> f64) {
        for x in xs {
            let c = cover(x as f64 + 0.5);
            if c > 0.0 {
                self.blend(x, y, color, (c.min(1.0) * alpha) as f32);
            }
        }
    }

    /// Paints `cover(x, y)` (from 0 to 1, at the centre of each pixel) inside `r`. For small things.
    fn fill(&mut self, r: Rect, color: Rgb, alpha: f64, cover: impl Fn(f64, f64) -> f64) {
        if alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.span(r) else { return };
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            self.along(y, x0..x1, color, alpha, |x| cover(x, py));
        }
    }

    pub fn ring(&mut self, c: Point, r: f64, w: f64, color: Rgb, alpha: f64) {
        let (out, inside) = (r + w / 2.0 + 1.0, r - w / 2.0 - 1.0);
        let Some((_, y0, _, y1)) = self.span(around(c, out)).filter(|_| alpha > 0.0) else { return };
        for y in y0..y1 {
            let dy = y as f64 + 0.5 - c.y;
            let far = (out * out - dy * dy).max(0.0).sqrt();
            let near = if inside > 0.0 { (inside * inside - dy * dy).max(0.0).sqrt() } else { 0.0 };
            let cover = |x: f64| (w / 2.0 + 0.5 - ((x - c.x).hypot(dy) - r).abs()).clamp(0.0, 1.0);
            if near > 1.0 {
                let left = self.stretch(c.x - far, c.x - near);
                let from = left.end;
                self.along(y, left, color, alpha, cover);
                let right = self.stretch(c.x + near, c.x + far);
                self.along(y, right.start.max(from)..right.end, color, alpha, cover);
            } else {
                let whole = self.stretch(c.x - far, c.x + far);
                self.along(y, whole, color, alpha, cover);
            }
        }
    }

    pub fn disc(&mut self, c: Point, r: f64, color: Rgb, alpha: f64) {
        let Some((_, y0, _, y1)) = self.span(around(c, r + 1.0)).filter(|_| alpha > 0.0) else { return };
        for y in y0..y1 {
            let dy = y as f64 + 0.5 - c.y;
            let far = ((r + 1.0) * (r + 1.0) - dy * dy).max(0.0).sqrt();
            let full = ((r - 1.0).max(0.0).powi(2) - dy * dy).max(0.0).sqrt();
            self.edges(y, (c.x - far, c.x - full), (c.x + full, c.x + far), color, alpha, 1.0, |x| {
                (r + 0.5 - (x - c.x).hypot(dy)).clamp(0.0, 1.0)
            });
        }
    }

    /// The drop, with its corner at `tip` and its body to one side and the other of it, as `towards` says: 1 or -1.
    pub fn pointer(&mut self, drop: &Pointer, tip: Point, towards: Point, r: Rect, alpha: f64) {
        let Some((x0, y0, x1, y1)) = self.span(r).filter(|_| alpha > 0.0) else { return };
        for y in y0..y1 {
            for x in x0..x1 {
                let [r, g, b, a] = drop.at((x as f64 + 0.5 - tip.x) * towards.x, (y as f64 + 0.5 - tip.y) * towards.y);
                if a > 0.0 {
                    self.blend(x, y, [r, g, b].map(|c| (c / a * 255.0 + 0.5) as u8), a * alpha as f32);
                }
            }
        }
    }

    /// A row with a soft edge on each side and, between them, a stretch that is `middle` covered.
    #[allow(clippy::too_many_arguments)]
    fn edges(&mut self, y: usize, left: (f64, f64), right: (f64, f64), color: Rgb, alpha: f64, middle: f64, cover: impl Fn(f64) -> f64) {
        let (a, b) = (self.stretch(left.0, left.1), self.stretch(right.0, right.1));
        if b.start <= a.end {
            self.along(y, a.start.min(b.start)..a.end.max(b.end), color, alpha, cover);
            return;
        }
        let (from, to) = (a.end, b.start);
        self.along(y, a, color, alpha, &cover);
        self.solid(y, from..to, color, alpha * middle);
        self.along(y, b, color, alpha, cover);
    }

    /// A continuous stroke with round ends: each pixel, once, with whatever covers it most.
    pub fn stroke(&mut self, pts: &[Point], w: f64, color: Rgb, alpha: f64) {
        let reach = w / 2.0 + 0.5;
        if pts.is_empty() || alpha <= 0.0 {
            return;
        }
        let Some((_, y0, _, y1)) = self.span(points_bounds(pts, reach)) else { return };
        // Which pieces go through each row: how many, then where each row starts, then which ones.
        let dot = [pts[0], pts[0]];
        let pieces = || if pts.len() > 1 { pts.windows(2) } else { dot.windows(2) };
        let rows = |s: &[Point]| {
            let (top, bottom) = (s[0].y.min(s[1].y) - reach, s[0].y.max(s[1].y) + reach);
            let from = (top.floor().max(0.0) as usize).max(y0);
            from..(bottom.ceil().max(0.0) as usize).min(y1).max(from)
        };
        let mut start = vec![0u32; y1 - y0 + 1];
        for s in pieces() {
            for y in rows(s) {
                start[y - y0 + 1] += 1;
            }
        }
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        let mut next = start.clone();
        let mut list = vec![0u32; start.last().map_or(0, |n| *n as usize)];
        for (i, s) in pieces().enumerate() {
            for y in rows(s) {
                let at = &mut next[y - y0];
                list[*at as usize] = i as u32;
                *at += 1;
            }
        }
        let mut row = self.take_row();
        let mut touched: Vec<std::ops::Range<usize>> = Vec::new();
        for y in y0..y1 {
            touched.clear();
            let py = y as f64 + 0.5;
            for i in &list[start[y - y0] as usize..start[y - y0 + 1] as usize] {
                let (a, b) = if pts.len() > 1 { (pts[*i as usize], pts[*i as usize + 1]) } else { (pts[0], pts[0]) };
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                // The part of the piece that this row can be within reach of.
                let (t0, t1) = if dy.abs() < 1e-9 {
                    (0.0, 1.0)
                } else {
                    let (p, q) = ((py - reach - a.y) / dy, (py + reach - a.y) / dy);
                    (p.min(q).clamp(0.0, 1.0), p.max(q).clamp(0.0, 1.0))
                };
                let (p, q) = (a.x + t0 * dx, a.x + t1 * dx);
                let xs = self.stretch(p.min(q) - reach, p.max(q) + reach);
                if xs.is_empty() {
                    continue;
                }
                let part = 1.0 / (dx * dx + dy * dy).max(1e-9);
                let (away, inside) = (reach * reach, (reach - 1.0).max(0.0).powi(2));
                for x in xs.clone() {
                    let px = x as f64 + 0.5;
                    let t = (((px - a.x) * dx + (py - a.y) * dy) * part).clamp(0.0, 1.0);
                    let (ex, ey) = (px - (a.x + t * dx), py - (a.y + t * dy));
                    let far = ex * ex + ey * ey;
                    // Most of them are wholly inside or outside.
                    let c = match () {
                        () if far >= away => continue,
                        () if far <= inside && reach >= 1.0 => 1.0,
                        () => (reach - far.sqrt()).min(1.0) as f32,
                    };
                    if c > row[x] {
                        row[x] = c;
                    }
                }
                touched.push(xs);
            }
            touched.sort_unstable_by_key(|r| r.start);
            for xs in &touched {
                for x in xs.clone() {
                    let c = std::mem::take(&mut row[x]);
                    if c > 0.0 {
                        self.blend(x, y, color, c * alpha as f32);
                    }
                }
            }
        }
        self.row = row;
    }

    /// The row to work in, of zeros.
    fn take_row(&mut self) -> Vec<f32> {
        let mut row = std::mem::take(&mut self.row);
        if row.len() < self.w + 2 {
            row.resize(self.w + 2, 0.0);
        }
        row
    }

    /// Everything inside an outline, whatever its shape: what it goes around twice counts too.
    pub fn area(&mut self, pts: &[Point], color: Rgb, alpha: f64) {
        if pts.len() < 3 || alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.span(points_bounds(pts, 0.0)) else { return };
        // The crossings of each line that is looked at: where, and in which direction.
        let lines = (y1 - y0) * SUBROWS;
        let mut crossings: Vec<Vec<(f64, i32)>> = vec![Vec::new(); lines];
        for i in 0..pts.len() {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            if p.y == q.y {
                continue;
            }
            let (top, bottom, way) = if p.y < q.y { (p, q, 1) } else { (q, p, -1) };
            let line_of = |y: f64| ((y - y0 as f64) * SUBROWS as f64 - 0.5).ceil().max(0.0) as usize;
            for (line, crossed) in crossings.iter_mut().enumerate().take(line_of(bottom.y)).skip(line_of(top.y)) {
                let y = y0 as f64 + (line as f64 + 0.5) / SUBROWS as f64;
                crossed.push((top.x + (bottom.x - top.x) * (y - top.y) / (bottom.y - top.y), way));
            }
        }
        // What each stretch adds to its pixels, as the change from each one to the next.
        let mut row = self.take_row();
        let part = 1.0 / SUBROWS as f32;
        let (left, right) = (x0 as f64, x1 as f64);
        for y in y0..y1 {
            let mut is_empty = true;
            for line in &mut crossings[(y - y0) * SUBROWS..(y - y0 + 1) * SUBROWS] {
                line.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let (mut turns, mut from) = (0, 0.0);
                for (x, way) in line.iter() {
                    let before = turns;
                    turns += way;
                    if before == 0 {
                        from = *x;
                    } else if turns == 0 {
                        let (a, b) = (from.clamp(left, right), x.clamp(left, right));
                        if b > a {
                            for (at, sign) in [(a, part), (b, -part)] {
                                let whole = at.floor();
                                let over = (at - whole) as f32;
                                row[whole as usize] += sign * (1.0 - over);
                                row[whole as usize + 1] += sign * over;
                            }
                            is_empty = false;
                        }
                    }
                }
            }
            if is_empty {
                continue;
            }
            let (mut covered, mut x) = (0.0f32, x0);
            while x < x1 {
                covered += std::mem::take(&mut row[x]);
                // Stretches where nothing changes go in one go.
                let mut to = x + 1;
                while to < x1 && row[to] == 0.0 {
                    to += 1;
                }
                if covered > 0.001 {
                    let c = if covered > 0.999 { 1.0 } else { f64::from(covered) };
                    self.solid(y, x..to, color, c * alpha);
                }
                x = to;
            }
            row[x1] = 0.0;
            row[x1 + 1] = 0.0;
        }
        self.row = row;
    }

    /// A small convex polygon, in any direction.
    pub fn poly(&mut self, pts: &[Point], color: Rgb, alpha: f64) {
        if pts.len() < 3 {
            return;
        }
        let area: f64 = (0..pts.len())
            .map(|i| {
                let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
                p.x * q.y - q.x * p.y
            })
            .sum();
        let sign = if area >= 0.0 { 1.0 } else { -1.0 };
        self.fill(points_bounds(pts, 1.0), color, alpha, |x, y| {
            let mut outside = f64::NEG_INFINITY;
            for i in 0..pts.len() {
                let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
                let (ex, ey) = (q.x - p.x, q.y - p.y);
                let len = ex.hypot(ey).max(1e-9);
                // Positive outside: to the right of the edge if the polygon goes counter-clockwise.
                let d = -sign * (ex * (y - p.y) - ey * (x - p.x)) / len;
                outside = outside.max(d);
            }
            (0.5 - outside).clamp(0.0, 1.0)
        });
    }

    /// A rounded rectangle: filled, or with `stroke` only its edge of that thickness.
    pub fn panel(&mut self, r: Rect, radius: f64, stroke: Option<f64>, color: Rgb, alpha: f64) {
        let pad = stroke.map_or(1.0, |w| w / 2.0 + 1.0);
        let Some((_, y0, _, y1)) = self.span(r.inset(-pad)).filter(|_| alpha > 0.0) else { return };
        let cy = r.y + r.h / 2.0;
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            let across = (py - cy).abs() - r.h / 2.0;
            let is_corner = py < r.y + radius + 1.0 || py > r.max_y() - radius - 1.0;
            let reach = if is_corner { radius + 1.0 } else { 0.0 } + pad;
            let far = |x: f64| from_edge(r, radius, x, py);
            match stroke {
                Some(w) => {
                    let middle = (w / 2.0 + 0.5 - across.abs()).clamp(0.0, 1.0);
                    self.edges(y, (r.x - pad, r.x + reach), (r.max_x() - reach, r.max_x() + pad), color, alpha, middle, |x| {
                        (w / 2.0 + 0.5 - far(x).abs()).clamp(0.0, 1.0)
                    });
                }
                None => {
                    let middle = (0.5 - across).clamp(0.0, 1.0);
                    self.edges(y, (r.x - pad, r.x + reach), (r.max_x() - reach, r.max_x() + pad), color, alpha, middle, |x| {
                        (0.5 - far(x)).clamp(0.0, 1.0)
                    });
                }
            }
        }
    }

    /// Everything `within` but some rounded holes, which start little by little along `soft`.
    pub fn shade(&mut self, within: Rect, holes: &[Hole], soft: f64, color: Rgb, alpha: f64) {
        let Some((x0, y0, x1, y1)) = self.span(within).filter(|_| alpha > 0.0) else { return };
        let soft = soft.max(1.0);
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            let here: Vec<&Hole> = holes.iter().filter(|h| py >= h.r.y - soft && py <= h.r.max_y() + soft).collect();
            // From the first hole of this row to the last one.
            let near = here.iter().map(|h| (h.r.x - soft, h.r.max_x() + soft)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
            let Some((left, right)) = near else {
                self.solid(y, x0..x1, color, alpha);
                continue;
            };
            let near = self.stretch(left, right);
            let from = near.start.clamp(x0, x1);
            let to = near.end.clamp(from, x1);
            self.solid(y, x0..from, color, alpha);
            self.along(y, from..to, color, alpha, |x| {
                here.iter()
                    .map(|h| {
                        let t = (from_edge(h.r, h.radius, x, py) / soft).clamp(0.0, 1.0);
                        1.0 - h.open * (1.0 - t * t * (3.0 - 2.0 * t))
                    })
                    .product()
            });
            self.solid(y, to..x1, color, alpha);
        }
    }

    /// The part `from` of a picture (in its pixels), as big as `r`, with round corners.
    pub fn picture(&mut self, r: Rect, radius: f64, image: &Bgra, from: Rect, alpha: f64) {
        let Some((x0, y0, x1, y1)) = self.span(r).filter(|_| alpha > 0.0 && image.width > 0 && image.height > 0) else { return };
        let (iw, ih) = (image.width as usize, image.height as usize);
        let (kx, ky) = (from.w / r.w, from.h / r.h);
        // Where each column falls in the picture is the same in every row.
        let place = |v: f64, most: usize| {
            let v = (v - 0.5).clamp(0.0, (most - 1) as f64);
            let i = v as usize;
            (i, (i + 1).min(most - 1), ((v - i as f64) * 256.0) as u32)
        };
        let columns: Vec<(usize, usize, u32)> = (x0..x1).map(|x| place(from.x + (x as f64 + 0.5 - r.x) * kx, iw)).collect();
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            let (top, bottom, down) = place(from.y + (py - r.y) * ky, ih);
            let (upper, lower) = (&image.data[top * iw * 4..(top + 1) * iw * 4], &image.data[bottom * iw * 4..(bottom + 1) * iw * 4]);
            let is_corner = py < r.y + radius + 1.0 || py > r.max_y() - radius - 1.0;
            for (x, (a, b, right)) in (x0..x1).zip(&columns) {
                let px = x as f64 + 0.5;
                let is_edge = is_corner || px < r.x + 1.0 || px > r.max_x() - 1.0;
                let cover = if is_edge { (0.5 - from_edge(r, radius, px, py)).clamp(0.0, 1.0) } else { 1.0 };
                if cover <= 0.0 {
                    continue;
                }
                let mut color = [0u8; 3];
                for (i, v) in color.iter_mut().enumerate() {
                    let c = 2 - i;
                    let at = |row: &[u8]| u32::from(row[a * 4 + c]) * (256 - right) + u32::from(row[b * 4 + c]) * right;
                    *v = ((at(upper) * (256 - down) + at(lower) * down + 32768) >> 16) as u8;
                }
                self.blend(x, y, color, (cover * alpha) as f32);
            }
        }
    }

    /// `at`: the left of its baseline.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, font: &FontVec, bold: bool, glyphs: &Glyphs, em: f64, at: Point, text: &str, color: Rgb, alpha: f64) {
        let scale = px_scale(font, em as f32);
        let scaled = font.as_scaled(scale);
        let mut x = at.x;
        let mut prev = None;
        for c in text.chars() {
            let id = scaled.glyph_id(c);
            if let Some(p) = prev {
                x += f64::from(scaled.kern(p, id));
            }
            let glyph = glyphs.get(font, bold, id, scale, Point::new(x, at.y));
            x += f64::from(scaled.h_advance(id));
            prev = Some(id);
            let (glyph, gx, gy) = glyph;
            let (cx0, cy0, cx1, cy1) = self.clip;
            for row in 0..glyph.h {
                let py = gy + row as i64;
                if py < cy0 as i64 || py >= cy1 as i64 {
                    continue;
                }
                for column in 0..glyph.w {
                    let cover = glyph.cover[row * glyph.w + column];
                    let px = gx + column as i64;
                    if cover > 0.0 && px >= cx0 as i64 && px < cx1 as i64 {
                        self.blend(px as usize, py as usize, color, cover * alpha as f32);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
impl<P: AsRef<[u8]>> Canvas<P> {
    /// The colour and opacity of a pixel, without premultiplying.
    pub fn at(&self, x: usize, y: usize) -> (Rgb, u8) {
        let i = (y * self.w + x) * 4;
        let px = &self.px.as_ref()[i..i + 4];
        let a = px[3];
        if a == 0 {
            return ([0, 0, 0], 0);
        }
        let un = |v: u8| ((f64::from(v) * 255.0 / f64::from(a)).round().min(255.0)) as u8;
        ([un(px[2]), un(px[1]), un(px[0])], a)
    }
}

/// `color` over a pixel. `a`: from 0 to 65535.
fn mix(px: &mut [u8], color: Rgb, a: u32) {
    let keep = 65535 - a;
    let over = |own: u8, below: u8| ((u32::from(own) * a + u32::from(below) * keep + 32768) >> 16) as u8;
    px[0] = over(color[2], px[0]);
    px[1] = over(color[1], px[1]);
    px[2] = over(color[0], px[2]);
    px[3] = over(255, px[3]);
}

/// How far a point is from the edge of a rounded rectangle: negative inside.
fn from_edge(r: Rect, radius: f64, x: f64, y: f64) -> f64 {
    let qx = (x - (r.x + r.w / 2.0)).abs() - (r.w / 2.0 - radius);
    let qy = (y - (r.y + r.h / 2.0)).abs() - (r.h / 2.0 - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

pub fn around(c: Point, r: f64) -> Rect {
    Rect::new(c.x - r, c.y - r, 2.0 * r, 2.0 * r)
}

pub fn points_bounds(pts: &[Point], pad: f64) -> Rect {
    let x = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min) - pad;
    let y = pts.iter().map(|p| p.y).fold(f64::INFINITY, f64::min) - pad;
    let mx = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max) + pad;
    let my = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max) + pad;
    Rect::new(x, y, mx - x, my - y)
}

/// The scale with which `ab_glyph` paints the text at `px` pixels per em, like the other programs.
pub fn px_scale(font: &FontVec, px: f32) -> PxScale {
    PxScale::from(px * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0))
}

/// The shape of a letter, already worked out: how covered each of its pixels is.
struct Glyph {
    /// From where the letter is put to its first pixel.
    x: i64,
    y: i64,
    w: usize,
    h: usize,
    cover: Vec<f32>,
}

/// A letter of a font, at a size and at a fraction of a pixel.
type GlyphKey = (bool, u16, u32, u8, u8);

/// The letters already worked out: the same ones come in every frame.
#[derive(Default)]
pub struct Glyphs(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    glyphs: HashMap<GlyphKey, std::sync::Arc<Glyph>>,
    /// The pixels of all of them.
    pixels: usize,
}

impl Glyphs {
    #[cfg(test)]
    pub fn pixels(&self) -> usize {
        self.0.lock().unwrap().pixels
    }

    /// The letter, and the pixel where it starts.
    fn get(&self, font: &FontVec, bold: bool, id: ab_glyph::GlyphId, scale: PxScale, at: Point) -> (std::sync::Arc<Glyph>, i64, i64) {
        // To a quarter of a pixel: nobody sees less, and a text that moves still moves smoothly.
        let quarters = |v: f64| {
            let q = (v * 4.0).round() as i64;
            (q.div_euclid(4), q.rem_euclid(4) as u8)
        };
        let ((x, fx), (y, fy)) = (quarters(at.x), quarters(at.y));
        let key = (bold, id.0, scale.y.to_bits(), fx, fy);
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let glyph = kept.glyphs.get(&key).cloned().unwrap_or_else(|| {
            let glyph = std::sync::Arc::new(Glyph::of(font, id.with_scale_and_position(scale, point(f32::from(fx) / 4.0, f32::from(fy) / 4.0))));
            // An empty one, such as a space, takes something too.
            let pixels = glyph.cover.len() + 64;
            if kept.pixels + pixels > MOST_KEPT {
                *kept = Kept::default();
            }
            kept.pixels += pixels;
            kept.glyphs.insert(key, glyph.clone());
            glyph
        });
        let (gx, gy) = (x + glyph.x, y + glyph.y);
        (glyph, gx, gy)
    }
}

impl Glyph {
    fn of(font: &FontVec, glyph: ab_glyph::Glyph) -> Glyph {
        let Some(outline) = font.outline_glyph(glyph) else { return Glyph { x: 0, y: 0, w: 0, h: 0, cover: Vec::new() } };
        let b = outline.px_bounds();
        let (w, h) = ((b.max.x - b.min.x).ceil().max(0.0) as usize, (b.max.y - b.min.y).ceil().max(0.0) as usize);
        let mut cover = vec![0.0; w * h];
        outline.draw(|gx, gy, c| {
            if let Some(v) = cover.get_mut(gy as usize * w + gx as usize) {
                *v = c;
            }
        });
        Glyph { x: b.min.x as i64, y: b.min.y as i64, w, h, cover }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = [255, 59, 48];

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn a_filled_area_covers_its_inside_and_its_notch_stays_empty() {
        let mut c = Canvas::new(120, 120);
        // A square with a bite on top.
        c.area(&[p(10.0, 10.0), p(50.0, 60.0), p(90.0, 10.0), p(90.0, 90.0), p(10.0, 90.0)], RED, 1.0);
        assert_eq!((c.at(20, 80), c.at(50, 80), c.at(50, 30).1, c.at(5, 50).1, c.at(95, 50).1), ((RED, 255), (RED, 255), 0, 0, 0));
        // The edge of half a pixel is half covered.
        let mut c = Canvas::new(40, 40);
        c.area(&[p(10.5, 10.0), p(30.0, 10.0), p(30.0, 30.0), p(10.5, 30.0)], RED, 1.0);
        assert!((126..=129).contains(&c.at(10, 20).1), "{:?}", c.at(10, 20));
        assert!(c.row.iter().all(|v| *v == 0.0), "the row is left clean");
    }

    #[test]
    fn a_line_drawn_twice_around_is_still_full() {
        let mut c = Canvas::new(60, 60);
        let square = [p(10.0, 10.0), p(50.0, 10.0), p(50.0, 50.0), p(10.0, 50.0), p(10.0, 10.0), p(50.0, 10.0), p(50.0, 50.0), p(10.0, 50.0)];
        c.area(&square, RED, 1.0);
        assert_eq!(c.at(30, 30), (RED, 255));
    }

    #[test]
    fn a_stroke_is_as_thick_as_it_says_in_any_direction() {
        for (a, b) in [(p(10.0, 50.0), p(90.0, 50.0)), (p(50.0, 10.0), p(50.0, 90.0)), (p(20.0, 20.0), p(80.0, 80.0)), (p(10.0, 40.0), p(90.0, 60.0))] {
            let mut c = Canvas::new(100, 100);
            c.stroke(&[a, b], 8.0, RED, 1.0);
            let covered: f64 = (0..100 * 100).map(|i| f64::from(c.at(i % 100, i / 100).1) / 255.0).sum();
            let expected = 8.0 * (b.x - a.x).hypot(b.y - a.y) + std::f64::consts::PI * 16.0;
            assert!((covered - expected).abs() < expected * 0.02, "{covered} {expected}");
            assert!(c.row.iter().all(|v| *v == 0.0));
        }
    }

    #[test]
    fn a_joint_is_not_painted_twice() {
        let mut c = Canvas::new(100, 100);
        c.stroke(&[p(10.0, 50.0), p(50.0, 50.0), p(90.0, 50.0), p(50.0, 50.0)], 10.0, RED, 0.5);
        let all: std::collections::HashSet<u8> = (15..85).map(|x| c.at(x, 50).1).collect();
        assert_eq!(all.len(), 1, "{all:?}");
    }

    #[test]
    fn only_what_is_inside_the_clip_changes() {
        let mut c = Canvas::new(100, 100);
        c.clip_to((20, 30, 40, 10));
        c.disc(p(50.0, 50.0), 45.0, RED, 1.0);
        c.panel(Rect::new(0.0, 0.0, 100.0, 100.0), 5.0, None, RED, 1.0);
        let hole = Hole { r: Rect::new(40.0, 40.0, 5.0, 5.0), radius: 2.0, open: 1.0 };
        c.shade(Rect::new(0.0, 0.0, 100.0, 100.0), &[hole], 4.0, RED, 1.0);
        c.area(&[p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0), p(0.0, 100.0)], RED, 1.0);
        c.stroke(&[p(0.0, 0.0), p(100.0, 100.0)], 30.0, RED, 1.0);
        let painted: Vec<(usize, usize)> = (0..100 * 100).map(|i| (i % 100, i / 100)).filter(|(x, y)| c.at(*x, *y).1 > 0).collect();
        assert_eq!(painted.len(), 400);
        assert!(painted.iter().all(|(x, y)| (20..60).contains(x) && (30..40).contains(y)));
        c.clear();
        assert!(c.px.iter().all(|v| *v == 0));
    }

    #[test]
    fn a_shade_leaves_its_hole_and_darkens_the_rest() {
        let mut c = Canvas::new(200, 100);
        let hole = |x: f64, w: f64, open: f64| Hole { r: Rect::new(x, 30.0, w, 40.0), radius: 6.0, open };
        c.shade(Rect::new(0.0, 0.0, 200.0, 100.0), &[hole(60.0, 80.0, 1.0)], 8.0, [0, 0, 0], 0.6);
        assert_eq!((c.at(100, 50).1, c.at(61, 50).1), (0, 0));
        assert!((152..=154).contains(&c.at(5, 5).1) && c.at(5, 5).1 == c.at(190, 50).1 && c.at(100, 5).1 == c.at(5, 95).1);
        let edge = c.at(56, 50).1;
        assert!(edge > 10 && edge < 140, "{edge}");
        // With two, neither darkens the other, and one can be half open.
        let mut c = Canvas::new(200, 100);
        c.shade(Rect::new(0.0, 0.0, 200.0, 100.0), &[hole(20.0, 40.0, 1.0), hole(120.0, 40.0, 0.5)], 8.0, [0, 0, 0], 0.6);
        assert_eq!((c.at(40, 50).1, c.at(90, 50).1), (0, c.at(5, 5).1));
        assert!((75..=78).contains(&c.at(140, 50).1), "{:?}", c.at(140, 50));
    }

    #[test]
    fn a_picture_is_as_it_was_but_bigger() {
        // Left half white, right half black.
        let data: Vec<u8> = (0..40 * 20).flat_map(|i| if i % 40 < 20 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect();
        let image = Bgra::new(40, 20, data);
        let mut c = Canvas::new(200, 100);
        c.picture(Rect::new(20.0, 10.0, 120.0, 60.0), 0.0, &image, Rect::new(0.0, 0.0, 40.0, 20.0), 1.0);
        assert_eq!((c.at(30, 40), c.at(130, 40), c.at(10, 40).1, c.at(150, 40).1), (([255; 3], 255), ([0; 3], 255), 0, 0));
        assert!((70..90).any(|x| (60..200).contains(&c.at(x, 40).0[0])), "the edge is smooth");
    }
}
