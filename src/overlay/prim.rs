//! What a drawing is made of once it is placed: rings, strokes, areas, boxes, letters and pictures, in desktop units. Two moments
//! of a drawing are compared piece by piece, to paint again only where they differ.

use std::sync::Arc;

use super::Fonts;
use super::canvas::{Canvas, Rgb, around, points_bounds};
use crate::companion::Pointer;
use crate::core::geometry::{Point, Rect};
use crate::core::pen::is_light;
use crate::core::screen::Bgra;

/// The white around what is drawn: with it, it is seen on anything. Around a light colour, which would be lost in it, it is dark.
/// Whoever watches the page still sees through it: with more, or wider, it loses the little things that a mark is on.
pub const HALO: Rgb = [255, 255, 255];
const HALO_ALPHA: f64 = 0.6;
const DARK_HALO: Rgb = [11, 13, 18];
const DARK_HALO_ALPHA: f64 = 0.55;
/// In points.
pub const HALO_W: f64 = 1.5;
/// A stroke is compared by pieces of about this size, in desktop units.
const PIECE: f64 = 192.0;

/// Where a shade lets the screen be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    pub r: Rect,
    pub radius: f64,
    /// 0: closed, 1: open.
    pub open: f64,
}

/// What is painted, in desktop units.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Ring { c: Point, r: f64, w: f64, color: Rgb, alpha: f64 },
    Disc { c: Point, r: f64, color: Rgb, alpha: f64 },
    Line { a: Point, b: Point, w: f64, color: Rgb, alpha: f64 },
    /// A continuous stroke, without joints being painted twice: what is being drawn.
    Path { pts: Vec<Point>, w: f64, color: Rgb, alpha: f64 },
    /// Small and convex.
    Poly { pts: Vec<Point>, color: Rgb, alpha: f64 },
    /// Everything inside an outline of any shape.
    Area { pts: Vec<Point>, color: Rgb, alpha: f64 },
    /// The drop of the capsule, pointing: its corner is at `tip`, and its body, `across` wide, to one side and the other as `towards`
    /// says (1 or -1), with so much `casing` around.
    Drop { tip: Point, across: f64, casing: f64, towards: Point, color: Rgb, alpha: f64 },
    Panel { r: Rect, radius: f64, color: Rgb, alpha: f64 },
    Frame { r: Rect, radius: f64, w: f64, color: Rgb, alpha: f64 },
    /// Everything `within` but the holes, which start little by little along `soft`.
    Shade { within: Rect, holes: Vec<Hole>, soft: f64, color: Rgb, alpha: f64 },
    /// The part `from` of a picture, in its pixels, as big as `r`.
    Picture { r: Rect, radius: f64, image: Pixels, from: Rect, alpha: f64 },
    /// From the left of its baseline.
    Text { at: Point, em: f64, text: String, bold: bool, width: f64, color: Rgb, alpha: f64 },
}

/// The pixels of a picture. The same one is equal to itself: nobody compares them one by one.
#[derive(Clone, Debug)]
pub struct Pixels(pub Arc<Bgra>);

impl PartialEq for Pixels {
    fn eq(&self, other: &Pixels) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Prim {
    /// What it occupies, with one extra pixel for smoothing.
    pub fn bounds(&self) -> Rect {
        match self {
            Prim::Ring { c, r, w, .. } => around(*c, r + w / 2.0 + 1.0),
            Prim::Disc { c, r, .. } => around(*c, r + 1.0),
            Prim::Line { a, b, w, .. } => points_bounds(&[*a, *b], w / 2.0 + 1.0),
            Prim::Path { pts, w, .. } => points_bounds(pts, w / 2.0 + 1.0),
            Prim::Poly { pts, .. } | Prim::Area { pts, .. } => points_bounds(pts, 1.0),
            Prim::Drop { tip, across, casing, towards, .. } => {
                // Its round corner goes a little further than its tip.
                let (before, after) = (0.05 * across + casing + 1.0, 0.97 * across + casing + 1.0);
                let from = |at: f64, way: f64| if way > 0.0 { at - before } else { at - after };
                Rect::new(from(tip.x, towards.x), from(tip.y, towards.y), before + after, before + after)
            }
            Prim::Panel { r, .. } => r.inset(-1.0),
            Prim::Frame { r, w, .. } => r.inset(-(w / 2.0 + 1.0)),
            Prim::Shade { within, .. } => *within,
            Prim::Picture { r, .. } => *r,
            // Some letters go out of the width that they take, such as a j, and the marks of some capitals, above it.
            Prim::Text { at, em, width, .. } => Rect::new(at.x - 1.0 - em * 0.2, at.y - em * 1.3, width + 2.0 + em * 0.4, em * 1.7),
        }
    }

    /// Rectangles that together have all that it paints: of something thin and long, several small ones.
    fn pieces(&self, out: &mut Vec<Rect>) {
        match self {
            Prim::Ring { c, r, w, .. } if *r > PIECE / 2.0 => {
                let count = ((std::f64::consts::TAU * r / PIECE).ceil() as usize).clamp(8, 48);
                // An arc goes out of the lines between its points by this much.
                let bulge = r * (1.0 - (std::f64::consts::PI / (count as f64 * 4.0)).cos());
                let at = |k: usize| {
                    let a = std::f64::consts::TAU * k as f64 / (count * 4) as f64;
                    Point::new(c.x + r * a.cos(), c.y + r * a.sin())
                };
                for i in 0..count {
                    let pts: Vec<Point> = (0..=4).map(|k| at(i * 4 + k)).collect();
                    out.push(points_bounds(&pts, w / 2.0 + 1.0 + bulge));
                }
            }
            Prim::Line { a, b, w, .. } => stretches(&[*a, *b], w / 2.0 + 1.0, out),
            Prim::Path { pts, w, .. } => stretches(pts, w / 2.0 + 1.0, out),
            Prim::Frame { r, radius, w, .. } if r.w.max(r.h) > PIECE => {
                let pad = w / 2.0 + 1.0;
                let edge = (radius + 2.0 * pad).min(r.h / 2.0 + pad);
                out.push(Rect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, edge));
                out.push(Rect::new(r.x - pad, r.max_y() + pad - edge, r.w + 2.0 * pad, edge));
                let (top, tall) = (r.y - pad + edge, r.h + 2.0 * (pad - edge));
                if tall > 0.0 {
                    out.push(Rect::new(r.x - pad, top, 2.0 * pad, tall));
                    out.push(Rect::new(r.max_x() - pad, top, 2.0 * pad, tall));
                }
            }
            _ => out.push(self.bounds()),
        }
    }

    /// Where the painting of this one and of `other`, which was in its place, can be different.
    pub fn changes(&self, other: &Prim, out: &mut Vec<Rect>) {
        if self == other {
            return;
        }
        // Of a shade that lets something else be seen, only the holes.
        if let (
            Prim::Shade { within: a, holes: from, soft: s, color: c, alpha: k },
            Prim::Shade { within: b, holes: to, soft: t, color: d, alpha: l },
        ) = (self, other)
            && (a, s, c, k) == (b, t, d, l)
        {
            out.extend(from.iter().chain(to).filter(|h| !(from.contains(h) && to.contains(h))).map(|h| h.r.inset(-(s + 1.0))));
            return;
        }
        self.pieces(out);
        other.pieces(out);
    }

    /// Where it paints.
    pub fn everything(&self, out: &mut Vec<Rect>) {
        self.pieces(out);
    }

    /// The same, further along.
    pub fn shifted(mut self, by: Point) -> Prim {
        let go = |p: &mut Point| {
            p.x += by.x;
            p.y += by.y;
        };
        let slide = |r: &mut Rect| {
            r.x += by.x;
            r.y += by.y;
        };
        match &mut self {
            Prim::Ring { c, .. } | Prim::Disc { c, .. } | Prim::Drop { tip: c, .. } => go(c),
            Prim::Line { a, b, .. } => {
                go(a);
                go(b);
            }
            Prim::Path { pts, .. } | Prim::Poly { pts, .. } | Prim::Area { pts, .. } => pts.iter_mut().for_each(go),
            Prim::Panel { r, .. } | Prim::Frame { r, .. } | Prim::Picture { r, .. } => slide(r),
            Prim::Shade { holes, .. } => holes.iter_mut().for_each(|h| slide(&mut h.r)),
            Prim::Text { at, .. } => go(at),
        }
        self
    }

    /// The same, `k` times bigger around `c`.
    pub fn scaled(mut self, c: Point, k: f64) -> Prim {
        let far = |p: &mut Point| *p = Point::new(c.x + (p.x - c.x) * k, c.y + (p.y - c.y) * k);
        let grow = |r: &mut Rect| *r = Rect::new(c.x + (r.x - c.x) * k, c.y + (r.y - c.y) * k, r.w * k, r.h * k);
        match &mut self {
            Prim::Ring { c, r, w, .. } => {
                far(c);
                *r *= k;
                *w *= k;
            }
            Prim::Disc { c, r, .. } => {
                far(c);
                *r *= k;
            }
            Prim::Line { a, b, w, .. } => {
                far(a);
                far(b);
                *w *= k;
            }
            Prim::Path { pts, w, .. } => {
                pts.iter_mut().for_each(far);
                *w *= k;
            }
            Prim::Poly { pts, .. } | Prim::Area { pts, .. } => pts.iter_mut().for_each(far),
            Prim::Drop { tip, across, casing, .. } => {
                far(tip);
                *across *= k;
                *casing *= k;
            }
            Prim::Panel { r, radius, .. } | Prim::Picture { r, radius, .. } => {
                grow(r);
                *radius *= k;
            }
            Prim::Frame { r, radius, w, .. } => {
                grow(r);
                *radius *= k;
                *w *= k;
            }
            Prim::Shade { holes, .. } => holes.iter_mut().for_each(|h| grow(&mut h.r)),
            Prim::Text { at, em, width, .. } => {
                far(at);
                *em *= k;
                *width *= k;
            }
        }
        self
    }

    /// The opacity painted, by `k`.
    pub fn faded(mut self, k: f64) -> Prim {
        match &mut self {
            Prim::Ring { alpha, .. }
            | Prim::Disc { alpha, .. }
            | Prim::Line { alpha, .. }
            | Prim::Path { alpha, .. }
            | Prim::Poly { alpha, .. }
            | Prim::Area { alpha, .. }
            | Prim::Drop { alpha, .. }
            | Prim::Panel { alpha, .. }
            | Prim::Frame { alpha, .. }
            | Prim::Shade { alpha, .. }
            | Prim::Picture { alpha, .. }
            | Prim::Text { alpha, .. } => *alpha *= k,
        }
        self
    }

    /// Paints it on a canvas whose pixel (0, 0) is the desktop `origin` and which has `ppu` pixels per unit.
    pub fn paint<P: AsRef<[u8]> + AsMut<[u8]>>(&self, canvas: &mut Canvas<P>, fonts: &Fonts, origin: Point, ppu: f64, opacity: f64) {
        let to = |p: Point| Point::new((p.x - origin.x) * ppu, (p.y - origin.y) * ppu);
        let rect = |r: &Rect| Rect::new((r.x - origin.x) * ppu, (r.y - origin.y) * ppu, r.w * ppu, r.h * ppu);
        if canvas.is_out(rect(&self.bounds()).inset(-1.0)) {
            return;
        }
        let points = |pts: &[Point]| -> Vec<Point> { pts.iter().map(|p| to(*p)).collect() };
        match self {
            Prim::Ring { c, r, w, color, alpha } => canvas.ring(to(*c), r * ppu, w * ppu, *color, alpha * opacity),
            Prim::Disc { c, r, color, alpha } => canvas.disc(to(*c), r * ppu, *color, alpha * opacity),
            Prim::Line { a, b, w, color, alpha } => canvas.stroke(&[to(*a), to(*b)], w * ppu, *color, alpha * opacity),
            Prim::Path { pts, w, color, alpha } => canvas.stroke(&points(pts), w * ppu, *color, alpha * opacity),
            Prim::Poly { pts, color, alpha } => canvas.poly(&points(pts), *color, alpha * opacity),
            Prim::Area { pts, color, alpha } => canvas.area(&points(pts), *color, alpha * opacity),
            Prim::Drop { tip, across, casing, towards, color, alpha } => {
                let drop = Pointer::new(across * ppu, casing * ppu, *color, false);
                canvas.pointer(&drop, to(*tip), *towards, rect(&self.bounds()), alpha * opacity);
            }
            Prim::Panel { r, radius, color, alpha } => canvas.panel(rect(r), radius * ppu, None, *color, alpha * opacity),
            Prim::Frame { r, radius, w, color, alpha } => {
                canvas.panel(rect(r), radius * ppu, Some(w * ppu), *color, alpha * opacity);
            }
            Prim::Shade { within, holes, soft, color, alpha } => {
                let holes: Vec<Hole> = holes.iter().map(|h| Hole { r: rect(&h.r), radius: h.radius * ppu, open: h.open }).collect();
                canvas.shade(rect(within), &holes, soft * ppu, *color, alpha * opacity);
            }
            Prim::Picture { r, radius, image, from, alpha } => canvas.picture(rect(r), radius * ppu, &image.0, *from, alpha * opacity),
            Prim::Text { at, em, text, bold, color, alpha, .. } => {
                canvas.text(fonts.font(*bold), *bold, &fonts.glyphs, em * ppu, to(*at), text, *color, alpha * opacity);
            }
        }
    }
}

/// The rectangles around a stroke, piece by piece.
fn stretches(pts: &[Point], pad: f64, out: &mut Vec<Rect>) {
    let mut piece: Vec<Point> = Vec::new();
    let mut add = |p: Point| {
        piece.push(p);
        let b = points_bounds(&piece, 0.0);
        if b.w.max(b.h) > PIECE {
            out.push(points_bounds(&piece, pad));
            piece = vec![p];
        }
    };
    for (i, p) in pts.iter().enumerate() {
        if let Some(before) = i.checked_sub(1).map(|i| pts[i]) {
            let (dx, dy) = (p.x - before.x, p.y - before.y);
            let steps = (dx.hypot(dy) / PIECE).ceil().max(1.0) as usize;
            for k in 1..steps {
                let t = k as f64 / steps as f64;
                add(Point::new(before.x + dx * t, before.y + dy * t));
            }
        }
        add(*p);
    }
    if !piece.is_empty() {
        out.push(points_bounds(&piece, pad));
    }
}

/// The same area with fewer rectangles: the ones that are almost together become one.
pub fn merged(rects: Vec<Rect>) -> Vec<Rect> {
    let area = |r: &Rect| r.w * r.h;
    let join = |rects: Vec<Rect>| {
        let mut out: Vec<Rect> = Vec::new();
        for r in rects {
            let near = out.iter().position(|o| area(&o.union(r)) <= 1.15 * (area(o) + area(&r)));
            match near {
                Some(i) => out[i] = out[i].union(r),
                None => out.push(r),
            }
        }
        out
    };
    // The second time, the ones that have grown until they were near another.
    join(join(rects))
}

/// A stroke with its casing underneath.
pub fn stroked(out: &mut Vec<Prim>, main: Prim, pt: f64) {
    out.push(halo(&main, pt));
    out.push(main);
}

/// The casing of a stroke: white, or dark if the stroke is of a light colour.
pub fn halo(main: &Prim, pt: f64) -> Prim {
    let wide = |w: &f64| w + 2.0 * HALO_W * pt;
    let around = |c: &Rgb| if is_light(*c) { (DARK_HALO, DARK_HALO_ALPHA) } else { (HALO, HALO_ALPHA) };
    let (color, alpha) = match main {
        Prim::Ring { color, .. } | Prim::Disc { color, .. } | Prim::Line { color, .. } | Prim::Path { color, .. } | Prim::Frame { color, .. } => around(color),
        _ => return main.clone(),
    };
    match main {
        Prim::Ring { c, r, w, .. } => Prim::Ring { c: *c, r: *r, w: wide(w), color, alpha },
        Prim::Disc { c, r, .. } => Prim::Disc { c: *c, r: r + HALO_W * pt, color, alpha },
        Prim::Line { a, b, w, .. } => Prim::Line { a: *a, b: *b, w: wide(w), color, alpha },
        Prim::Path { pts, w, .. } => Prim::Path { pts: pts.clone(), w: wide(w), color, alpha },
        Prim::Frame { r, radius, w, .. } => Prim::Frame { r: *r, radius: *radius, w: wide(w), color, alpha },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    /// Everything that a piece paints is inside of the rectangles that it says.
    #[test]
    fn the_pieces_of_something_long_have_all_of_it_and_are_much_less() {
        let red = [255, 0, 0];
        let long: Vec<Prim> = vec![
            Prim::Ring { c: p(500.0, 500.0), r: 420.0, w: 8.0, color: red, alpha: 1.0 },
            Prim::Line { a: p(20.0, 30.0), b: p(960.0, 900.0), w: 8.0, color: red, alpha: 1.0 },
            Prim::Path { pts: vec![p(20.0, 900.0), p(500.0, 20.0), p(960.0, 930.0)], w: 8.0, color: red, alpha: 1.0 },
            Prim::Frame { r: Rect::new(30.0, 40.0, 900.0, 880.0), radius: 12.0, w: 8.0, color: red, alpha: 1.0 },
        ];
        for prim in long {
            let mut pieces = Vec::new();
            prim.everything(&mut pieces);
            let mut c = Canvas::new(1000, 1000);
            let shape = |prim: &Prim, c: &mut Canvas| match prim {
                Prim::Ring { c: at, r, w, color, alpha } => c.ring(*at, *r, *w, *color, *alpha),
                Prim::Line { a, b, w, color, alpha } => c.stroke(&[*a, *b], *w, *color, *alpha),
                Prim::Path { pts, w, color, alpha } => c.stroke(pts, *w, *color, *alpha),
                Prim::Frame { r, radius, w, color, alpha } => c.panel(*r, *radius, Some(*w), *color, *alpha),
                _ => unreachable!(),
            };
            shape(&prim, &mut c);
            let out = (0..1000 * 1000).filter(|i| c.at(i % 1000, i / 1000).1 > 0).filter(|i| {
                let at = p((i % 1000) as f64 + 0.5, (i / 1000) as f64 + 0.5);
                !pieces.iter().any(|r| r.contains(at))
            });
            assert_eq!(out.count(), 0, "{prim:?}");
            let area: f64 = merged(pieces).iter().map(|r| r.w * r.h).sum();
            assert!(area < 0.35 * 1000.0 * 1000.0, "{area} {prim:?}");
        }
    }

    #[test]
    fn rectangles_that_are_almost_together_become_one() {
        let near = merged(vec![Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(10.0, 0.0, 10.0, 10.0), Rect::new(500.0, 500.0, 10.0, 10.0)]);
        assert_eq!(near.len(), 2);
        assert!(near.contains(&Rect::new(0.0, 0.0, 20.0, 10.0)));
    }

    #[test]
    fn a_shade_that_only_opens_somewhere_else_changes_only_there() {
        let shade = |x: f64| Prim::Shade {
            within: Rect::new(0.0, 0.0, 4000.0, 2000.0),
            holes: vec![
                Hole { r: Rect::new(x, 100.0, 50.0, 50.0), radius: 5.0, open: 1.0 },
                Hole { r: Rect::new(3000.0, 100.0, 50.0, 50.0), radius: 5.0, open: 1.0 },
            ],
            soft: 10.0,
            color: [0; 3],
            alpha: 0.6,
        };
        let mut out = Vec::new();
        shade(100.0).changes(&shade(130.0), &mut out);
        assert_eq!(merged(out), [Rect::new(89.0, 89.0, 102.0, 72.0)]);
        let mut out = Vec::new();
        shade(100.0).changes(&shade(100.0).faded(0.5), &mut out);
        assert!(out.contains(&Rect::new(0.0, 0.0, 4000.0, 2000.0)));
    }
}
