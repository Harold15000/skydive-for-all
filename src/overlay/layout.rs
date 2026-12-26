//! From a mark of the scene to the pieces that are painted: what each shape looks like, with its pen, its style and how far its
//! animation has got. It only depends on the mark and the moment: whoever paints it, on a monitor or on a table, gets the same.

use super::canvas::{Rgb, px_scale};
use super::prim::{HALO_W, Hole, Pixels, Prim, halo, stroked};
use super::{Fonts, ellipsize, measure, wrap};
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{Join, LIT_MS, Lit, Mark, STRIKE_MS, Shape, Shown};
use crate::core::pen::{Pen, is_light};
use crate::core::style::{Anim, Fill, REST_MS, Style, dash};
use ab_glyph::{Font, ScaleFont};

/// Everything is drawn in the colour of the pen, which is the blue of the app until the user chooses another. Only a cross is always
/// red, and a tick, green.
pub const RED: Rgb = [255, 59, 48];
pub const GREEN: Rgb = [48, 209, 100];
/// A highlighter lets the words below be read; the one of a light colour needs more of it to be seen.
const MARKER_ALPHA: f64 = 0.28;
const LIGHT_MARKER_ALPHA: f64 = 0.42;
/// What is written goes on ink: labels, cards, pills and words.
pub const PANEL: Rgb = [11, 13, 18];
const PANEL_ALPHA: f64 = 0.95;
/// The line inside their edge, to see them on something as dark as they are.
const EDGE_ALPHA: f64 = 0.17;
pub const TEXT: Rgb = [245, 247, 250];
const SOFT_TEXT: Rgb = [206, 210, 218];
/// The blue of the app: what is happening now, and, paler, what is written with it on ink.
pub const BLUE: Rgb = crate::companion::BLUE;
const SKY: Rgb = [116, 184, 255];
pub const INK: Rgb = [11, 13, 18];
/// What has passed or is struck through appears dimmer.
const DIM: f64 = 0.55;
/// A shape filled with its own colour, letting what is below show.
const SOFT_ALPHA: f64 = 0.28;
/// How dark everything else gets with a spotlight.
const SHADE_ALPHA: f64 = 0.62;

// Sizes, in points.
pub const STROKE: f64 = 3.5;
pub const RING: f64 = 18.0;
const DOT: f64 = 3.5;
/// The drop that points.
pub const POINTER: f64 = 27.0;
/// The head of an arrow, open.
const HEAD_LEN: f64 = 11.0;
const HEAD_W: f64 = 20.0;
const LABEL_EM: f64 = 14.0;
const LABEL_MAX_W: f64 = 280.0;
pub const CALLOUT_EM: f64 = 15.0;
pub const CALLOUT_W: f64 = 320.0;
const CALLOUT_LINES: usize = 6;
pub const PAD_X: f64 = 13.0;
const PAD_Y: f64 = 7.0;
const RADIUS: f64 = 16.0;
pub const GAP: f64 = 10.0;
pub const LINE_H: f64 = 1.3;
const BOX_RADIUS: f64 = 10.0;
const CARD_TITLE_EM: f64 = 17.0;
const CARD_EM: f64 = 15.0;
const CARD_MAX_W: f64 = 380.0;
const CARD_LINES: usize = 12;
const CARD_PAD_X: f64 = 18.0;
const CARD_PAD_Y: f64 = 14.0;
const CARD_RADIUS: f64 = 18.0;
const PILL_EM: f64 = 15.0;
const PILL_PAD_X: f64 = 14.0;
const PILL_PAD_Y: f64 = 6.0;
const STEP_R: f64 = 14.0;
const TICK_H: f64 = 11.0;
const WORD_EM: f64 = 16.0;
const SIGN: f64 = 11.0;
const TEXT_EM: f64 = 26.0;
const TEXT_LINES: usize = 20;
const COUNT_R: f64 = 30.0;
const COUNT_EM: f64 = 24.0;
const SOFT_EDGE: f64 = 18.0;
const ZOOM_GAP: f64 = 28.0;

/// Where a mark is: the monitor that contains it (so the text fits) and how many units a point measures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Where {
    pub monitor: Rect,
    pub pt: f64,
}

/// What a mark is drawn with on its monitor, in desktop units: the colour and the thickness of its pen, and the sizes that go
/// with them. With the usual thickness they are the ones of above; with a thick one, an arrow still has its head.
struct Ink {
    color: Rgb,
    /// What is written on top of the colour.
    text: Rgb,
    w: f64,
    /// How much further out a thick line goes, so that it does not cover what it surrounds.
    out: f64,
    ring: f64,
    dot: f64,
    /// How big the drop that points is.
    pointer: f64,
    head_len: f64,
    head_w: f64,
    pt: f64,
    /// The inside of a closed shape: its colour and how opaque it is.
    fill: Option<(Rgb, f64)>,
    /// As by hand: what makes each one different.
    hand: Option<u64>,
    /// The line advances: how many of its dashes have gone by.
    march: Option<f64>,
    /// What there is a monitor for, with some room around it: a line can be very long, and out of here nobody sees it.
    seen: Rect,
}

impl Ink {
    fn new(pen: Pen, mark: &Mark, now: f64, monitor: Rect, pt: f64) -> Ink {
        let w = pen.width;
        // It is painted where the page has taken it.
        let by = mark.offset(now);
        let style = &mark.style;
        let still = (now - mark.drawn_at).clamp(0.0, REST_MS);
        Ink {
            color: pen.color,
            text: if is_light(pen.color) { INK } else { TEXT },
            w: w * pt,
            out: (w - STROKE).max(0.0) / 2.0 * pt,
            ring: RING.max(2.5 * w) * pt,
            dot: DOT.max(w) * pt,
            pointer: POINTER.max(4.6 * w) * pt,
            head_len: HEAD_LEN.max(2.9 * w) * pt,
            head_w: HEAD_W.max(5.2 * w) * pt,
            pt,
            fill: style.fill.map(|fill| match fill {
                Fill::Soft => (pen.color, SOFT_ALPHA),
                Fill::Solid => (pen.color, 1.0),
                Fill::Color(color) => (color, 1.0),
            }),
            hand: (style.anim == Some(Anim::Draw)).then_some(mark.id),
            march: style.march().map(|ms| still / ms),
            seen: Rect::new(monitor.x - by.x, monitor.y - by.y, monitor.w, monitor.h).inset(-(6.0 * w + 40.0) * pt),
        }
    }

    /// Nothing but its colour and its thickness.
    fn is_plain(&self) -> bool {
        self.hand.is_none() && self.march.is_none()
    }

    /// The inside of a closed shape, which comes in while its line is drawn.
    fn filled(&self, p: f64, prim: impl FnOnce(Rgb, f64) -> Prim) -> Option<Prim> {
        self.fill.map(|(color, alpha)| prim(color, alpha * p))
    }
}

/// How many times bigger the letters are than usual: what the drawing says, or what the user chose.
fn letters(style: &Style, pen: Pen, em: f64, pt: f64) -> f64 {
    style.size.map_or(pen.text, |size| size / (em * pt)).clamp(0.3, 30.0)
}

/// The start of a stroke, up to fraction `p` of its length.
fn partial(pts: &[Point], p: f64) -> Vec<Point> {
    let total: f64 = length(pts);
    let mut left = total * p.clamp(0.0, 1.0);
    let mut out = vec![pts[0]];
    for s in pts.windows(2) {
        let len = (s[1].x - s[0].x).hypot(s[1].y - s[0].y);
        if len >= left {
            let k = if len > 0.0 { left / len } else { 0.0 };
            out.push(Point::new(s[0].x + (s[1].x - s[0].x) * k, s[0].y + (s[1].y - s[0].y) * k));
            break;
        }
        left -= len;
        out.push(s[1]);
    }
    out
}

fn length(pts: &[Point]) -> f64 {
    pts.windows(2).map(|s| (s[1].x - s[0].x).hypot(s[1].y - s[0].y)).sum()
}

/// The points of an ellipse from the top, clockwise, along `sweep`.
fn arc(c: Point, rx: f64, ry: f64, sweep: f64) -> Vec<Point> {
    let steps = ((rx.max(ry) * sweep).abs() / 6.0).ceil().clamp(8.0, 240.0) as usize;
    (0..=steps)
        .map(|i| {
            let a = -std::f64::consts::FRAC_PI_2 + sweep * i as f64 / steps as f64;
            Point::new(c.x + rx * a.cos(), c.y + ry * a.sin())
        })
        .collect()
}

/// The outline of a rounded rectangle, from top-left clockwise.
fn outline(r: Rect, radius: f64) -> Vec<Point> {
    let mut pts = Vec::new();
    let corners = [
        (r.max_x() - radius, r.y + radius, -90.0_f64),
        (r.max_x() - radius, r.max_y() - radius, 0.0),
        (r.x + radius, r.max_y() - radius, 90.0),
        (r.x + radius, r.y + radius, 180.0),
    ];
    pts.push(Point::new(r.x + radius, r.y));
    for (cx, cy, from) in corners {
        for i in 0..=6 {
            let a = (from + 15.0 * f64::from(i)).to_radians();
            pts.push(Point::new(cx + radius * a.cos(), cy + radius * a.sin()));
        }
    }
    pts.push(Point::new(r.x + radius, r.y));
    pts
}

/// A smooth line that goes through all the points, without the loops that uneven ones make (Catmull-Rom, centripetal).
fn smooth(pts: &[Point], step: f64) -> Vec<Point> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let apart = |a: Point, b: Point| (a.x - b.x).hypot(a.y - b.y);
    let is_closed = apart(pts[0], pts[n - 1]) < 1.0;
    let beyond = |end: Point, before: Point| Point::new(2.0 * end.x - before.x, 2.0 * end.y - before.y);
    let first = if is_closed { pts[n - 2] } else { beyond(pts[0], pts[1]) };
    let last = if is_closed { pts[1] } else { beyond(pts[n - 1], pts[n - 2]) };
    let mut out = vec![pts[0]];
    for i in 0..n - 1 {
        let (a, b) = (pts[i], pts[i + 1]);
        let (before, after) = (if i == 0 { first } else { pts[i - 1] }, if i + 2 < n { pts[i + 2] } else { last });
        let knot = |p: Point, q: Point| apart(p, q).sqrt().max(1e-3);
        let (t0, t1, t2) = (knot(before, a), knot(a, b), knot(b, after));
        let tangent = |axis: fn(Point) -> f64| {
            let (p0, p1, p2, p3) = (axis(before), axis(a), axis(b), axis(after));
            let m1 = p2 - p1 + t1 * ((p1 - p0) / t0 - (p2 - p0) / (t0 + t1));
            let m2 = p2 - p1 + t1 * ((p3 - p2) / t2 - (p3 - p1) / (t1 + t2));
            (p1, p2, m1, m2)
        };
        let (x, y) = (tangent(|p| p.x), tangent(|p| p.y));
        let steps = (apart(a, b) / step.max(1.0)).ceil().clamp(1.0, 200.0) as usize;
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let at = |(p1, p2, m1, m2): (f64, f64, f64, f64)| {
                let (a, b) = (2.0 * (p1 - p2) + m1 + m2, -3.0 * (p1 - p2) - 2.0 * m1 - m2);
                ((a * t + b) * t + m1) * t + p1
            };
            out.push(Point::new(at(x), at(y)));
        }
    }
    out
}

/// Which part of the way from `a` to `b` is inside `r`, from 0 to 1.
fn inside(a: Point, b: Point, r: Rect) -> Option<(f64, f64)> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (at, by, least, most) in [(a.x, b.x - a.x, r.x, r.max_x()), (a.y, b.y - a.y, r.y, r.max_y())] {
        if by.abs() < 1e-9 {
            if at < least || at > most {
                return None;
            }
        } else {
            let (one, other) = ((least - at) / by, (most - at) / by);
            (from, to) = (from.max(one.min(other)), to.min(one.max(other)));
        }
    }
    (from < to).then_some((from, to))
}

/// The same line as a hand draws it: it goes a little out of the way, always in the same places for the same mark. Where it is not
/// `seen`, it goes straight.
fn by_hand(pts: &[Point], seed: u64, pt: f64, seen: Rect) -> Vec<Point> {
    let total = length(pts);
    let far = (total / pt / 350.0).clamp(0.7, 2.6) * pt;
    let turn = |k: u64| (seed.wrapping_mul(2_654_435_761).wrapping_add(k * 40_503) % 6283) as f64 / 1000.0;
    let mut out = Vec::new();
    let mut gone = 0.0;
    let mut push = |p: Point, s: f64| {
        let s = s / pt;
        let away = |a: u64, b: u64| (s * 0.019 + turn(a)).sin() + 0.45 * (s * 0.053 + turn(b)).sin();
        out.push(Point::new(p.x + far * away(1, 2), p.y + far * away(3, 4)));
    };
    push(pts[0], 0.0);
    for s in pts.windows(2) {
        let len = (s[1].x - s[0].x).hypot(s[1].y - s[0].y);
        let steps = (len / (9.0 * pt)).ceil().max(1.0) as usize;
        let at = |t: f64| (t * steps as f64) as usize;
        let (first, last) = inside(s[0], s[1], seen).map_or((steps, steps), |(from, to)| (at(from).max(1), at(to)));
        for k in (first..=last).chain((last < steps).then_some(steps)) {
            let t = k as f64 / steps as f64;
            push(Point::new(s[0].x + (s[1].x - s[0].x) * t, s[0].y + (s[1].y - s[0].y) * t), gone + len * t);
        }
        gone += len;
    }
    out
}

/// A line with everything that its ink has: drawn up to fraction `p`, as by hand, or in dashes that advance.
fn line(out: &mut Vec<Prim>, pts: &[Point], p: f64, ink: &Ink) {
    if pts.len() < 2 {
        return;
    }
    let mut pts = match ink.hand {
        Some(seed) => by_hand(pts, seed, ink.pt, ink.seen),
        None => pts.to_vec(),
    };
    if p < 1.0 {
        pts = partial(&pts, p);
    }
    let stroke = |pts: Vec<Point>| Prim::Path { pts, w: ink.w, color: ink.color, alpha: 1.0 };
    let Some(gone) = ink.march else {
        stroked(out, stroke(pts), ink.pt);
        return;
    };
    let (dash, gap) = dash(ink.w / ink.pt);
    let (dash, gap) = (dash * ink.pt, gap * ink.pt);
    let dashes: Vec<Prim> = dashes(&pts, dash, gap, gone.fract() * (dash + gap), ink.seen).into_iter().map(stroke).collect();
    // Every border first: none goes over the dash beside it.
    out.extend(dashes.iter().map(|d| halo(d, ink.pt)));
    out.extend(dashes);
}

/// The pieces of a dashed line that starts `from` further along: the ones that are `seen`.
fn dashes(pts: &[Point], dash: f64, gap: f64, from: f64, seen: Rect) -> Vec<Vec<Point>> {
    let mut out: Vec<Vec<Point>> = Vec::new();
    // Where the line goes by, in the pattern: it starts as if it had been going for a while.
    let whole = dash + gap;
    let mut at = (whole - from).rem_euclid(whole);
    let mut piece: Vec<Point> = if at < dash { vec![pts[0]] } else { Vec::new() };
    for s in pts.windows(2) {
        let len = (s[1].x - s[0].x).hypot(s[1].y - s[0].y);
        let on = |gone: f64| {
            let t = gone / len;
            Point::new(s[0].x + (s[1].x - s[0].x) * t, s[0].y + (s[1].y - s[0].y) * t)
        };
        let (mut gone, end) = inside(s[0], s[1], seen).map_or((len, len), |(from, to)| (from * len, to * len));
        if gone > 0.0 {
            at = (at + gone).rem_euclid(whole);
            piece = if at < dash { vec![on(gone)] } else { Vec::new() };
        }
        while gone < end {
            let next = if at < dash { dash - at } else { whole - at };
            let step = next.min(end - gone);
            gone += step;
            at += step;
            let p = on(gone);
            if step < next {
                if at < dash {
                    piece.push(p);
                }
            } else if at >= whole - 1e-9 {
                at = 0.0;
                piece = vec![p];
            } else {
                piece.push(p);
                out.push(std::mem::take(&mut piece));
            }
        }
        if end < len {
            at = (at + len - end).rem_euclid(whole);
            piece = if at < dash { vec![s[1]] } else { Vec::new() };
        }
    }
    if piece.len() > 1 {
        out.push(piece);
    }
    out
}

/// A ring that closes in.
fn ring(out: &mut Vec<Prim>, c: Point, r: f64, p: f64, ink: &Ink) {
    if !ink.is_plain() {
        oval(out, c, r, r, p, ink);
    } else if p >= 1.0 {
        stroked(out, Prim::Ring { c, r, w: ink.w, color: ink.color, alpha: 1.0 }, ink.pt);
    } else {
        line(out, &arc(c, r, r, std::f64::consts::TAU * p), 1.0, ink);
    }
}

fn oval(out: &mut Vec<Prim>, c: Point, rx: f64, ry: f64, p: f64, ink: &Ink) {
    if ink.hand.is_none() {
        line(out, &arc(c, rx, ry, std::f64::consts::TAU), p, ink);
        return;
    }
    // A hand does not end just where it started: it goes a little further, a little more inside.
    let pts: Vec<Point> = arc(c, rx, ry, std::f64::consts::TAU * 1.06)
        .into_iter()
        .enumerate()
        .map(|(i, q)| {
            let k = 1.025 - 0.05 * i as f64 / (((rx.max(ry) * std::f64::consts::TAU * 1.06) / 6.0).ceil().clamp(8.0, 240.0));
            Point::new(c.x + (q.x - c.x) * k, c.y + (q.y - c.y) * k)
        })
        .collect();
    line(out, &pts, p, ink);
}

/// An arrow along some points, with its open head at the last one, drawn up to fraction `p`.
fn arrow(out: &mut Vec<Prim>, pts: &[Point], p: f64, ink: &Ink) {
    let Some(end) = pts.last().copied() else { return };
    let len = length(pts);
    if len < 1.0 {
        return;
    }
    let head = ink.head_len.min(len);
    // Where the head starts, on the line: the direction it comes from.
    let base = partial(pts, (len - head) / len).last().copied().unwrap_or(end);
    let far = (end.x - base.x).hypot(end.y - base.y).max(1e-6);
    let (ux, uy) = ((end.x - base.x) / far, (end.y - base.y) / far);
    // Its round tip ends where the arrow does.
    let tip = (ink.w / 2.0).min(len / 2.0);
    let to = Point::new(end.x - ux * tip, end.y - uy * tip);
    let shaft = partial(pts, (len - tip) / len);
    let k = (p / 0.75).min(1.0);
    let mut own = Vec::new();
    if ink.is_plain() && pts.len() == 2 {
        stroked(&mut own, Prim::Line { a: pts[0], b: partial(&shaft, k)[1], w: ink.w, color: ink.color, alpha: 1.0 }, ink.pt);
    } else {
        line(&mut own, &shaft, k, ink);
    }
    // The head opens from the tip.
    let open = ((p - 0.75) / 0.25).clamp(0.0, 1.0);
    if open <= 0.0 {
        out.append(&mut own);
        return;
    }
    let (back, half) = (head * open, ink.head_w / 2.0 * open);
    let arm = |side: f64| Point::new(to.x - ux * back - uy * half * side, to.y - uy * back + ux * half * side);
    let head = Prim::Path { pts: vec![arm(1.0), to, arm(-1.0)], w: ink.w, color: ink.color, alpha: 1.0 };
    // Its casing below everything: it does not cut the line.
    out.push(halo(&head, ink.pt));
    out.append(&mut own);
    out.push(head);
}

/// The baseline of a line with height `line_h` starting at `top`.
fn baseline(fonts: &Fonts, bold: bool, em: f64, top: f64, line_h: f64) -> f64 {
    let font = fonts.font(bold);
    let scaled = font.as_scaled(px_scale(font, em as f32));
    let (ascent, descent) = (f64::from(scaled.ascent()), f64::from(scaled.descent()));
    top + (line_h - (ascent - descent)) / 2.0 + ascent
}

fn text(out: &mut Vec<Prim>, at: Point, em: f64, line: &str, bold: bool, color: Rgb, fonts: &Fonts) {
    let width = measure(fonts.font(bold), em, line);
    out.push(Prim::Text { at, em, text: line.to_string(), bold, width, color, alpha: 1.0 });
}

/// A piece of ink to write on, with the line inside its edge.
fn paper(out: &mut Vec<Prim>, r: Rect, radius: f64, pt: f64) {
    let radius = radius.min(r.h / 2.0).min(r.w / 2.0);
    out.push(Prim::Panel { r, radius, color: PANEL, alpha: PANEL_ALPHA });
    let inside = 0.5 * pt;
    let round = (radius - inside).max(0.0);
    out.push(Prim::Frame { r: r.inset(inside), radius: round, w: pt, color: [255, 255, 255], alpha: EDGE_ALPHA });
}

/// A text box: its ink and its lines.
fn panel(out: &mut Vec<Prim>, r: Rect, lines: &[String], em: f64, bold: bool, fonts: &Fonts, pt: f64) {
    paper(out, r, RADIUS * pt, pt);
    let line_h = em * LINE_H;
    let first = baseline(fonts, bold, em, r.y + PAD_Y * pt, line_h);
    for (i, line) in lines.iter().enumerate() {
        let at = Point::new(r.x + PAD_X * pt, first + i as f64 * line_h);
        text(out, at, em, line, bold, TEXT, fonts);
    }
}

/// The first `n` characters.
fn take(line: &str, n: usize) -> String {
    line.chars().take(n).collect()
}

/// The start of several lines, up to fraction `p` of their letters.
fn written(lines: &[String], p: f64) -> Vec<String> {
    let total: usize = lines.iter().map(|l| l.chars().count()).sum();
    let mut left = (p * total as f64).round() as usize;
    lines
        .iter()
        .map(|l| {
            let t = take(l, left);
            left -= t.chars().count();
            t
        })
        .collect()
}

/// Where a `bw`×`bh` box fits, with its corner at `at`.
fn fit(at: Point, bw: f64, bh: f64, m: Rect) -> Rect {
    let x = at.x.min(m.max_x() - bw).max(m.x);
    let y = at.y.min(m.max_y() - bh).max(m.y);
    Rect::new(x, y, bw, bh)
}

/// A card: the title and its lines, being written, with a dot at the end meanwhile.
fn card(out: &mut Vec<Prim>, at: Point, content: &str, p: f64, fonts: &Fonts, w: &Where) {
    let pt = w.pt;
    let widest = (CARD_MAX_W * pt).min(w.monitor.w - 2.0 * CARD_PAD_X * pt);
    let mut lines: Vec<(String, bool)> = Vec::new();
    for (i, raw) in content.lines().enumerate() {
        let (em, bold) = if i == 0 { (CARD_TITLE_EM, true) } else { (CARD_EM, false) };
        if raw.trim().is_empty() {
            lines.push((String::new(), bold));
            continue;
        }
        let room = CARD_LINES.saturating_sub(lines.len());
        if room == 0 {
            break;
        }
        lines.extend(wrap(fonts.font(bold), em * pt, raw, widest, room).into_iter().map(|l| (l, bold)));
    }
    if lines.is_empty() {
        return;
    }
    let size = |bold: bool| if bold { CARD_TITLE_EM * pt } else { CARD_EM * pt };
    let width = lines.iter().map(|(l, b)| measure(fonts.font(*b), size(*b), l)).fold(0.0, f64::max);
    let height: f64 = lines.iter().map(|(_, b)| size(*b) * LINE_H).sum();
    let r = fit(at, width + 2.0 * CARD_PAD_X * pt, height + 2.0 * CARD_PAD_Y * pt, w.monitor);
    paper(out, r, CARD_RADIUS * pt, pt);
    let total: usize = lines.iter().map(|(l, _)| l.chars().count()).sum();
    let mut left = (p * total as f64).round() as usize;
    let mut top = r.y + CARD_PAD_Y * pt;
    for (line, bold) in &lines {
        let em = size(*bold);
        let line_h = em * LINE_H;
        let shown = take(line, left);
        let x = r.x + CARD_PAD_X * pt;
        let y = baseline(fonts, *bold, em, top, line_h);
        if !shown.is_empty() {
            text(out, Point::new(x, y), em, &shown, *bold, if *bold { TEXT } else { SOFT_TEXT }, fonts);
        }
        let typed = shown.chars().count();
        if p < 1.0 && typed < line.chars().count() {
            let end = x + measure(fonts.font(*bold), em, &shown);
            out.push(Prim::Disc { c: Point::new(end + 6.0 * pt, top + line_h / 2.0), r: 3.5 * pt, color: SKY, alpha: 1.0 });
            break;
        }
        left -= typed;
        top += line_h;
    }
}

fn one_line(content: &str) -> String {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A single-line pill with its corner at `at`. Returns where it ended up.
fn pill(out: &mut Vec<Prim>, at: Point, content: &str, color: Rgb, fonts: &Fonts, w: &Where) -> Rect {
    let pt = w.pt;
    let em = PILL_EM * pt;
    let line = ellipsize(fonts.font(true), em, &one_line(content), CARD_MAX_W * pt);
    let (bw, bh) = (measure(fonts.font(true), em, &line) + 2.0 * PILL_PAD_X * pt, em * LINE_H + 2.0 * PILL_PAD_Y * pt);
    let r = fit(at, bw, bh, w.monitor);
    paper(out, r, r.h / 2.0, pt);
    let y = baseline(fonts, true, em, r.y + PILL_PAD_Y * pt, em * LINE_H);
    text(out, Point::new(r.x + PILL_PAD_X * pt, y), em, &line, true, color, fonts);
    r
}

/// A checkmark (✓) centered at `c`, drawn up to fraction `p`.
fn tick_sign(out: &mut Vec<Prim>, c: Point, size: f64, p: f64, color: Rgb, pt: f64) {
    let pts = [
        Point::new(c.x - size, c.y),
        Point::new(c.x - size * 0.3, c.y + size * 0.7),
        Point::new(c.x + size, c.y - size * 0.7),
    ];
    stroked(out, Prim::Path { pts: partial(&pts, p), w: STROKE * 1.2 * pt, color, alpha: 1.0 }, pt);
}

/// A word with its tick right where the line lights it up.
fn word(out: &mut Vec<Prim>, mark: &Mark, at: Point, content: &str, now: f64, fonts: &Fonts, pt: f64) {
    let em = WORD_EM * pt;
    let line = ellipsize(fonts.font(true), em, &one_line(content), LABEL_MAX_W * pt);
    let (tw, line_h) = (measure(fonts.font(true), em, &line), em * LINE_H);
    let grow = match mark.lit {
        Lit::Now(since) => ((now - since) / LIT_MS).clamp(0.0, 1.0) * 2.0 * pt,
        _ => 0.0,
    };
    let back = Rect::new(at.x - 6.0 * pt, at.y, tw + 12.0 * pt, line_h + 2.0 * pt).inset(-grow);
    let tick = Point::new(at.x, at.y - TICK_H * pt);
    stroked(out, Prim::Line { a: tick, b: Point::new(at.x, at.y - 2.0 * pt), w: 2.0 * pt, color: BLUE, alpha: 1.0 }, pt);
    let (fill, fill_alpha, ink) = match mark.lit {
        Lit::Now(_) => (BLUE, 1.0, TEXT),
        _ => (PANEL, 0.86, SKY),
    };
    out.push(Prim::Panel { r: back, radius: back.h / 2.0, color: fill, alpha: fill_alpha });
    let y = baseline(fonts, true, em, at.y + pt, line_h);
    text(out, Point::new(at.x, y), em, &line, true, ink, fonts);
    if mark.lit == Lit::Past {
        // What already happened, dimmed.
        for prim in out.iter_mut() {
            *prim = prim.clone().faded(DIM);
        }
    }
}

/// Letters alone, right where they are asked for, with a border that makes them readable on anything; or on a box of a colour,
/// if they have a fill.
fn letters_alone(out: &mut Vec<Prim>, at: Point, content: &str, typed: f64, ink: &Ink, fonts: &Fonts, w: &Where) {
    let em = TEXT_EM * w.pt;
    let (pad_x, pad_y) = if ink.fill.is_some() { (0.45 * em, 0.25 * em) } else { (0.0, 0.0) };
    let room = (w.monitor.max_x() - at.x - 2.0 * pad_x).max(12.0 * em).min(w.monitor.w - 2.0 * pad_x);
    let lines = wrap(fonts.font(true), em, content, room, TEXT_LINES);
    let line_h = em * 1.2;
    let width = lines.iter().map(|l| measure(fonts.font(true), em, l)).fold(0.0, f64::max);
    let r = fit(at, width + 2.0 * pad_x, lines.len() as f64 * line_h + 2.0 * pad_y, w.monitor);
    let mut color = ink.color;
    if let Some((back, alpha)) = ink.fill {
        out.push(Prim::Panel { r, radius: 0.25 * em, color: back, alpha });
        // On its own colour, the letters are the ones that contrast with it.
        if alpha >= 1.0 && back == color {
            color = ink.text;
        }
    }
    let first = baseline(fonts, true, em, r.y + pad_y, line_h);
    let has_border = ink.fill.is_none_or(|(_, alpha)| alpha < 1.0);
    let border = if is_light(color) { [0, 0, 0] } else { [255, 255, 255] };
    let shown = written(&lines, typed);
    let place = |i: usize| Point::new(r.x + pad_x, first + i as f64 * line_h);
    if has_border {
        let far = (0.045 * em).max(1.2 * ink.pt);
        for (i, line) in shown.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            for k in 0..8 {
                let a = std::f64::consts::FRAC_PI_4 * f64::from(k);
                let at = place(i);
                text(out, Point::new(at.x + far * a.cos(), at.y + far * a.sin()), em, line, true, border, fonts);
            }
        }
    }
    for (i, line) in shown.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
        text(out, place(i), em, line, true, color, fonts);
    }
}

/// Where the magnified area goes: beside it, on the side where it fits bigger, up to `by` times.
pub fn beside(area: Rect, by: f64, w: &Where) -> Rect {
    let m = w.monitor.inset(8.0 * w.pt);
    let gap = ZOOM_GAP * w.pt;
    let (cx, cy) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
    let fits = |room_w: f64, room_h: f64| (room_w / area.w).min(room_h / area.h).min(by);
    let sides = [
        (fits(m.max_x() - area.max_x() - gap, m.h), 1.0, 0.0),
        (fits(area.x - m.x - gap, m.h), -1.0, 0.0),
        (fits(m.w, m.max_y() - area.max_y() - gap), 0.0, 1.0),
        (fits(m.w, area.y - m.y - gap), 0.0, -1.0),
    ];
    let mut best = sides[0];
    for side in &sides[1..] {
        if side.0 > best.0 * 1.02 {
            best = *side;
        }
    }
    let (mut k, sx, sy) = best;
    // With no room on any side, it goes over it: the user asked to see it bigger.
    let is_over = k < 1.15;
    if is_over {
        k = fits(m.w, m.h).max(1.0);
    }
    let (bw, bh) = (area.w * k, area.h * k);
    let away = if is_over { 0.0 } else { 1.0 };
    let x = cx - bw / 2.0 + sx * away * (area.w / 2.0 + gap + bw / 2.0);
    let y = cy - bh / 2.0 + sy * away * (area.h / 2.0 + gap + bh / 2.0);
    fit(Point::new(x, y), bw, bh, m)
}

/// An area and the same one bigger beside it, joined by two lines.
fn zoom(out: &mut Vec<Prim>, mark: &Mark, area: Rect, by: f64, ink: &Ink, w: &Where) {
    let pt = w.pt;
    let thin = Ink { w: (ink.w * 0.6).max(1.5 * pt), ..Ink { fill: None, hand: None, march: None, ..*ink } };
    let source = Prim::Frame { r: area, radius: 6.0 * pt, w: thin.w, color: ink.color, alpha: 1.0 };
    let Some(picture) = &mark.picture else {
        stroked(out, source, pt);
        return;
    };
    let r = beside(area, by, w);
    if r.intersection(&area).is_none() {
        stroked(out, source, pt);
        // From the corners that look at each other.
        let is_across = r.x >= area.max_x() || r.max_x() <= area.x;
        let ends = |a: Rect, b: Rect| {
            if is_across {
                let x = if b.x >= a.max_x() { a.max_x() } else { a.x };
                [Point::new(x, a.y), Point::new(x, a.max_y())]
            } else {
                let y = if b.y >= a.max_y() { a.max_y() } else { a.y };
                [Point::new(a.x, y), Point::new(a.max_x(), y)]
            }
        };
        for (a, b) in ends(area, r).into_iter().zip(ends(r, area)) {
            stroked(out, Prim::Line { a, b, w: thin.w, color: ink.color, alpha: 0.9 }, pt);
        }
    }
    let radius = 14.0 * pt;
    out.push(Prim::Panel { r: r.inset(-ink.w / 2.0), radius: radius + ink.w / 2.0, color: PANEL, alpha: 1.0 });
    out.push(Prim::Picture { r, radius, image: Pixels(picture.image.clone()), from: picture.from, alpha: 1.0 });
    stroked(out, Prim::Frame { r, radius, w: ink.w, color: ink.color, alpha: 1.0 }, pt);
}

/// The seconds that are left, in a ring that empties.
fn countdown(out: &mut Vec<Prim>, at: Point, left: f64, seconds: f64, label: Option<&str>, ink: &Ink, fonts: &Fonts, w: &Where) {
    let pt = w.pt;
    let r = COUNT_R * pt;
    out.push(Prim::Disc { c: at, r: r + 1.8 * ink.w, color: PANEL, alpha: PANEL_ALPHA });
    out.push(Prim::Ring { c: at, r, w: ink.w, color: TEXT, alpha: 0.18 });
    let part = (left / seconds.max(1e-3)).clamp(0.0, 1.0);
    if part > 0.0 {
        // It empties clockwise: what is left is the end of the round.
        let whole = std::f64::consts::TAU;
        let from = whole * (1.0 - part);
        let count = ((r * whole * part) / 5.0).ceil().clamp(2.0, 90.0) as usize;
        let pts = (0..=count)
            .map(|i| {
                let a = -std::f64::consts::FRAC_PI_2 + from + whole * part * i as f64 / count as f64;
                Point::new(at.x + r * a.cos(), at.y + r * a.sin())
            })
            .collect();
        out.push(Prim::Path { pts, w: ink.w, color: ink.color, alpha: 1.0 });
    }
    let whole = left.ceil().max(0.0) as u64;
    let number = if whole >= 60 { format!("{}:{:02}", whole / 60, whole % 60) } else { whole.to_string() };
    let em = COUNT_EM * pt * if number.len() > 3 { 0.72 } else { 1.0 };
    let tw = measure(fonts.font(true), em, &number);
    let y = baseline(fonts, true, em, at.y - em * LINE_H / 2.0, em * LINE_H);
    text(out, Point::new(at.x - tw / 2.0, y), em, &number, true, TEXT, fonts);
    if let Some(label) = label.filter(|l| !l.trim().is_empty()) {
        let line = ellipsize(fonts.font(true), PILL_EM * pt, &one_line(label), CARD_MAX_W * pt);
        let width = measure(fonts.font(true), PILL_EM * pt, &line) + 2.0 * PILL_PAD_X * pt;
        pill(out, Point::new(at.x - width / 2.0, at.y + r + 1.8 * ink.w + GAP * pt), label, TEXT, fonts, w);
    }
}

/// A hole of a shade: the area of a spotlight.
pub fn hole(area: Rect, open: f64, pt: f64) -> Hole {
    Hole { r: area.inset(-6.0 * pt), radius: (10.0 * pt).min(area.w / 2.0 + 6.0 * pt).min(area.h / 2.0 + 6.0 * pt), open }
}

/// The dark of the spotlights of a monitor.
pub fn shade(holes: Vec<Hole>, w: &Where) -> Prim {
    Prim::Shade { within: w.monitor, holes, soft: SOFT_EDGE * w.pt, color: [0, 0, 0], alpha: SHADE_ALPHA }
}

/// How far a mark that beats goes out of where it is still, in points, whatever its size: a big one does not jump over the whole
/// screen.
pub const BEAT: f64 = 7.0;

/// How much bigger a mark that beats is at this moment: it goes up at once and comes down slowly.
fn beat(mark: &Mark, now: f64) -> f64 {
    let gone = now - mark.drawn_at - mark.shape.anim_ms();
    let Some(ms) = mark.style.beat().filter(|_| gone > 0.0 && now - mark.drawn_at < REST_MS) else { return 0.0 };
    let t = (gone / ms).fract();
    if t < 0.25 { (t / 0.25 * std::f64::consts::FRAC_PI_2).sin() } else { (1.0 + ((t - 0.25) / 0.75 * std::f64::consts::PI).cos()) / 2.0 }
}

/// What gets painted for a mark at `now`, where it was drawn: whoever calls it moves it to where it is.
pub fn layout(shown: &Shown, fonts: &Fonts, w: &Where, now: f64) -> Vec<Prim> {
    let (mark, pen) = (&shown.mark, shown.pen);
    let pt = w.pt;
    let m = w.monitor;
    let ink = &Ink::new(pen, mark, now, m, pt);
    let p = mark.progress(now);
    let typed = mark.typed(now);
    let style = &mark.style;
    // Everything that has letters grows with them.
    let sized = |em: f64| Where { pt: pt * letters(style, pen, em, pt), ..*w };
    let mut out = Vec::new();
    match &mark.shape {
        Shape::Point { at, label } => {
            let at = *at;
            ring(&mut out, at, ink.ring, p, ink);
            // The drop touches the ring with its corner, from below and from the right, or from wherever there is room. Not the spot: it
            // would cover what they have to see.
            let corner = ink.ring * std::f64::consts::FRAC_1_SQRT_2;
            let reach = corner + ink.pointer;
            let towards = |at: f64, end: f64| if at + reach + 4.0 * pt <= end { 1.0 } else { -1.0 };
            let towards = Point::new(towards(at.x, m.max_x()), towards(at.y, m.max_y()));
            let tip = Point::new(at.x + towards.x * corner, at.y + towards.y * corner);
            let grown = 0.6 + 0.4 * p;
            let (across, casing) = (ink.pointer * grown, HALO_W * pt * grown);
            out.push(Prim::Drop { tip, across, casing, towards, color: ink.color, alpha: p.sqrt() });
            if let Some(label) = label.as_deref().filter(|l| !l.trim().is_empty()) {
                let pt = sized(LABEL_EM).pt;
                let em = LABEL_EM * pt;
                let text = ellipsize(fonts.font(true), em, &one_line(label), LABEL_MAX_W * pt);
                let tw = measure(fonts.font(true), em, &text);
                let (bw, bh) = (tw + 2.0 * PAD_X * pt, em * LINE_H + 2.0 * PAD_Y * pt);
                // To the right of the drop, at its height; if it does not fit, on the other side.
                let far = |has_drop: bool| if has_drop { reach.max(ink.ring + ink.out) } else { ink.ring + ink.out } + GAP * w.pt;
                let right = at.x + far(towards.x > 0.0);
                let x = if right + bw <= m.max_x() { right } else { at.x - far(towards.x < 0.0) - bw };
                let y = (tip.y + towards.y * 0.52 * ink.pointer - bh / 2.0).clamp(m.y, (m.max_y() - bh).max(m.y));
                panel(&mut out, Rect::new(x, y, bw, bh), &[text], em, true, fonts, pt);
            }
        }
        Shape::Circle { center, r } => {
            out.extend(ink.filled(p, |color, alpha| Prim::Disc { c: *center, r: r + ink.out, color, alpha }));
            ring(&mut out, *center, r + ink.out, p, ink);
        }
        Shape::Ellipse { center, rx, ry } => {
            let (rx, ry) = (rx + ink.out, ry + ink.out);
            out.extend(ink.filled(p, |color, alpha| Prim::Area { pts: arc(*center, rx, ry, std::f64::consts::TAU), color, alpha }));
            oval(&mut out, *center, rx, ry, p, ink);
        }
        Shape::Box(r) => {
            let r = r.inset(-ink.out);
            let radius = (BOX_RADIUS * pt + ink.out).min(r.w / 2.0).min(r.h / 2.0);
            out.extend(ink.filled(p, |color, alpha| Prim::Panel { r, radius, color, alpha }));
            if p >= 1.0 && ink.is_plain() {
                stroked(&mut out, Prim::Frame { r, radius, w: ink.w, color: ink.color, alpha: 1.0 }, pt);
            } else {
                line(&mut out, &outline(r, radius), p, ink);
            }
        }
        Shape::Highlight(r) => {
            let radius = (5.0 * pt).min(r.w / 2.0).min(r.h / 2.0);
            let grown = Rect::new(r.x, r.y, (r.w * p).max(2.0 * radius), r.h);
            let alpha = if is_light(ink.color) { LIGHT_MARKER_ALPHA } else { MARKER_ALPHA };
            out.push(Prim::Panel { r: grown, radius, color: ink.color, alpha });
        }
        Shape::Arrow { from, to } => arrow(&mut out, &[*from, *to], p, ink),
        Shape::Stroke { pts, join } => {
            let step = 5.0 * pt;
            match join {
                Join::Arrow => arrow(&mut out, &smooth(pts, step), p, ink),
                Join::Line => line(&mut out, pts, p, ink),
                Join::Path => {
                    let pts = smooth(pts, step);
                    out.extend(ink.filled(p, |color, alpha| Prim::Area { pts: pts.clone(), color, alpha }));
                    line(&mut out, &pts, p, ink);
                }
                Join::Polygon => {
                    let round: Vec<Point> = pts.iter().chain(pts.first()).copied().collect();
                    out.extend(ink.filled(p, |color, alpha| Prim::Area { pts: pts.clone(), color, alpha }));
                    line(&mut out, &round, p, ink);
                }
            }
        }
        Shape::Text { at, text: content } => letters_alone(&mut out, *at, content, typed, ink, fonts, &sized(TEXT_EM)),
        // The dark is of all the spotlights together: see `plan`.
        Shape::Spotlight(_) => {}
        Shape::Zoom { area, by } => zoom(&mut out, mark, *area, *by, ink, w),
        Shape::Countdown { at, seconds, text } => {
            let left = seconds - (now - mark.drawn_at) / 1000.0;
            countdown(&mut out, *at, left, *seconds, text.as_deref(), ink, fonts, &sized(COUNT_EM));
        }
        Shape::Callout { at, text: content } => {
            let at = *at;
            let pt = sized(CALLOUT_EM).pt;
            let em = CALLOUT_EM * pt;
            let widest = (CALLOUT_W * pt).min(m.w - 2.0 * PAD_X * pt);
            let lines = wrap(fonts.font(false), em, content, widest, CALLOUT_LINES);
            let tw = lines.iter().map(|l| measure(fonts.font(false), em, l)).fold(0.0, f64::max);
            let (bw, bh) = (tw + 2.0 * PAD_X * pt, lines.len() as f64 * em * LINE_H + 2.0 * PAD_Y * pt);
            // Top right of the spot; if it does not fit, bottom or left.
            let off = 14.0 * w.pt;
            let x = if at.x + off + bw <= m.max_x() { at.x + off } else { (at.x - off - bw).max(m.x) };
            let y = if at.y - off - bh >= m.y { at.y - off - bh } else { (at.y + off).min((m.max_y() - bh).max(m.y)) };
            let r = Rect::new(x, y, bw, bh);
            // A line from the spot to the nearest corner of the box.
            let cx = if (at.x - r.x).abs() < (at.x - r.max_x()).abs() { r.x + RADIUS * pt * 0.6 } else { r.max_x() - RADIUS * pt * 0.6 };
            let cy = if (at.y - r.y).abs() < (at.y - r.max_y()).abs() { r.y + RADIUS * pt * 0.6 } else { r.max_y() - RADIUS * pt * 0.6 };
            let thin = (2.0 * w.pt).max(ink.w / 2.0);
            stroked(&mut out, Prim::Line { a: at, b: Point::new(cx, cy), w: thin, color: ink.color, alpha: 1.0 }, w.pt);
            stroked(&mut out, Prim::Disc { c: at, r: ink.dot + 0.5 * w.pt, color: ink.color, alpha: 1.0 }, w.pt);
            panel(&mut out, r, &written(&lines, typed), em, false, fonts, pt);
        }
        Shape::Card { at, text: content } => card(&mut out, *at, content, typed, fonts, &sized(CARD_EM)),
        Shape::Pill { at, text: content } => {
            pill(&mut out, *at, content, style.color.unwrap_or(TEXT), fonts, &sized(PILL_EM));
        }
        Shape::Now { at, text: content } => {
            // Grows slightly on exit.
            let color = style.color.unwrap_or(SKY);
            let r = pill(&mut out, *at, content, color, fonts, &sized(PILL_EM));
            let pop = 1.0 - ((now - mark.drawn_at) / LIT_MS).clamp(0.0, 1.0);
            if pop > 0.0 {
                out.push(Prim::Frame { r: r.inset(-4.0 * pt * (1.0 + pop)), radius: r.h, w: 2.0 * pt, color, alpha: pop });
            }
        }
        Shape::Step { at, n, text: content } => {
            let at = *at;
            let w = &sized(PILL_EM);
            let pt = w.pt;
            stroked(&mut out, Prim::Disc { c: at, r: STEP_R * pt, color: ink.color, alpha: 1.0 }, pt);
            let em = 16.0 * pt;
            let number = n.to_string();
            let tw = measure(fonts.font(true), em, &number);
            let y = baseline(fonts, true, em, at.y - em * LINE_H / 2.0, em * LINE_H);
            text(&mut out, Point::new(at.x - tw / 2.0, y), em, &number, true, ink.text, fonts);
            if let Some(content) = content.as_deref().filter(|c| !c.trim().is_empty()) {
                let h = PILL_EM * pt * LINE_H + 2.0 * PILL_PAD_Y * pt;
                let x = at.x + (STEP_R + GAP) * pt;
                let wide = measure(fonts.font(true), PILL_EM * pt, content) + 2.0 * PILL_PAD_X * pt;
                let x = if x + wide <= m.max_x() { x } else { at.x - (STEP_R + GAP) * pt - wide };
                pill(&mut out, Point::new(x, at.y - h / 2.0), content, TEXT, fonts, w);
            }
        }
        Shape::Check { at } => tick_sign(&mut out, *at, SIGN * pt, p, style.color.unwrap_or(GREEN), pt),
        Shape::Cross { at } => {
            let s = SIGN * pt * 0.8;
            let color = style.color.unwrap_or(RED);
            // The casing of the second one below the first one: it does not cut it.
            let mut strokes = Vec::new();
            for (k, (a, b)) in [((-s, -s), (s, s)), ((s, -s), (-s, s))].into_iter().enumerate() {
                let q = ((p - 0.5 * k as f64) * 2.0).clamp(0.0, 1.0);
                if q > 0.0 {
                    let from = Point::new(at.x + a.0, at.y + a.1);
                    let to = Point::new(at.x + a.0 + (b.0 - a.0) * q, at.y + a.1 + (b.1 - a.1) * q);
                    let stroke = Prim::Line { a: from, b: to, w: STROKE * 1.2 * pt, color, alpha: 1.0 };
                    out.push(halo(&stroke, pt));
                    strokes.push(stroke);
                }
            }
            out.append(&mut strokes);
        }
        Shape::Word { at, text: content } => word(&mut out, mark, *at, content, now, fonts, sized(WORD_EM).pt),
    }
    let big = beat(mark, now);
    if big > 0.0
        && let Some(b) = out.iter().map(Prim::bounds).reduce(Rect::union)
    {
        let k = 1.0 + big * (BEAT * pt / (b.w.max(b.h) / 2.0).max(1.0)).min(0.25);
        let c = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
        out = out.into_iter().map(|prim| prim.scaled(c, k)).collect();
    }
    // Struck through: dimmed, with its slash and a check in front.
    if let Some(since) = mark.struck_at
        && let Some(b) = out.iter().map(Prim::bounds).reduce(Rect::union)
    {
        let q = ((now - since) / STRIKE_MS).clamp(0.0, 1.0);
        out = out.into_iter().map(|prim| prim.faded(DIM)).collect();
        let y = b.y + b.h / 2.0;
        let a = Point::new(b.x + 6.0 * pt, y);
        let end = Point::new(b.x + 6.0 * pt + (b.w - 12.0 * pt).max(0.0) * q, y);
        stroked(&mut out, Prim::Line { a, b: end, w: 2.5 * pt, color: GREEN, alpha: 1.0 }, pt);
        let c = fit(Point::new(b.x - 2.6 * SIGN * pt, y - SIGN * pt), 2.0 * SIGN * pt, 2.0 * SIGN * pt, m);
        tick_sign(&mut out, Point::new(c.x + SIGN * pt, c.y + SIGN * pt), SIGN * pt * 0.8, q, GREEN, pt);
    }
    out
}

/// The order in which they are painted: the dark of a spotlight, the highlighter, the strokes, the text boxes and, on top,
/// checks and crosses.
pub fn layer(shape: &Shape) -> u8 {
    match shape {
        Shape::Spotlight(_) => 0,
        Shape::Highlight(_) => 1,
        Shape::Circle { .. }
        | Shape::Ellipse { .. }
        | Shape::Box(_)
        | Shape::Arrow { .. }
        | Shape::Stroke { .. }
        | Shape::Point { .. } => 2,
        Shape::Card { .. }
        | Shape::Pill { .. }
        | Shape::Now { .. }
        | Shape::Word { .. }
        | Shape::Step { .. }
        | Shape::Text { .. }
        | Shape::Zoom { .. }
        | Shape::Countdown { .. }
        | Shape::Callout { .. } => 3,
        Shape::Check { .. } | Shape::Cross { .. } => 4,
    }
}

/// The boxes already placed: the cards and loose pills move away from them vertically, so they do not overlap (the
/// model's «NOW» often lands on another pill).
#[derive(Default)]
pub struct Taken(Vec<Rect>);

impl Taken {
    pub fn place(&mut self, shape: &Shape, mut prims: Vec<Prim>, w: &Where) -> Vec<Prim> {
        // The highlighter goes on top of the text on purpose, and what a shape is filled with is not a box: they do not count.
        if layer(shape) < 3 && !matches!(shape, Shape::Point { .. }) {
            return prims;
        }
        let panel = |prims: &[Prim]| {
            prims.iter().filter_map(|p| if let Prim::Panel { r, .. } = p { Some(*r) } else { None }).reduce(Rect::union)
        };
        let Some(mut r) = panel(&prims) else { return prims };
        if matches!(shape, Shape::Card { .. } | Shape::Pill { .. } | Shape::Now { .. }) {
            let gap = 6.0 * w.pt;
            let free = |q: Rect| self.0.iter().all(|t| q.inset(-gap / 2.0).intersection(t).is_none());
            if !free(r) {
                // Right below or above something that gets in the way: the nearest free spot.
                let dy = self
                    .0
                    .iter()
                    .flat_map(|t| [t.max_y() + gap - r.y, t.y - gap - r.max_y()])
                    .filter(|dy| {
                        let q = Rect::new(r.x, r.y + dy, r.w, r.h);
                        q.y >= w.monitor.y && q.max_y() <= w.monitor.max_y() && free(q)
                    })
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()));
                if let Some(dy) = dy {
                    prims = prims.into_iter().map(|p| p.shifted(Point::new(0.0, dy))).collect();
                    r.y += dy;
                }
            }
        }
        self.0.push(r);
        prims
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect::new(-1e6, -1e6, 2e6, 2e6);

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn a_smooth_line_goes_through_all_its_points_and_never_far_from_them() {
        let pts = [p(0.0, 0.0), p(100.0, 80.0), p(104.0, 84.0), p(300.0, 0.0), p(320.0, 200.0)];
        let line = smooth(&pts, 4.0);
        for q in pts {
            assert!(line.iter().any(|l| (l.x - q.x).hypot(l.y - q.y) < 0.01), "{q:?}");
        }
        assert!(line.iter().all(|l| l.x > -30.0 && l.x < 380.0 && l.y > -40.0 && l.y < 210.0));
        assert!(line.windows(2).all(|s| (s[1].x - s[0].x).hypot(s[1].y - s[0].y) < 12.0));
        // A closed one has no corner where it closes.
        let round = [p(0.0, -50.0), p(50.0, 0.0), p(0.0, 50.0), p(-50.0, 0.0), p(0.0, -50.0)];
        let line = smooth(&round, 2.0);
        assert!(line.iter().all(|l| (l.x.hypot(l.y) - 50.0).abs() < 6.0));
        assert!((line[1].y - line[0].y).abs() < 0.6, "it leaves flat: {:?} {:?}", line[0], line[1]);
    }

    /// Of a line that comes from far away and goes far away, what is seen is the same.
    #[test]
    fn what_is_out_of_sight_is_not_worked_out() {
        let seen = Rect::new(0.0, 0.0, 800.0, 600.0);
        let pts = [p(-3_000.0, -500.0), p(400.0, 300.0), p(410.0, 9_000.0), p(700.0, 9_000.0), p(700.0, 100.0), p(5_000.0, 90.0)];
        let is_seen = |q: &Point| seen.inset(10.0).contains(*q);
        for from in [0.0, 7.0, 16.0, 23.0] {
            let whole = |pieces: Vec<Vec<Point>>| pieces.into_iter().filter(|d| d.iter().all(is_seen)).collect::<Vec<_>>();
            let every = dashes(&pts, 15.0, 9.0, from, ALL);
            let (some, all) = (dashes(&pts, 15.0, 9.0, from, seen), whole(every.clone()));
            assert!(some.len() * 5 < every.len() && all.len() > 40, "{} of {}, {}", some.len(), every.len(), all.len());
            let some = whole(some);
            let is_as = |a: &Vec<Point>, b: &Vec<Point>| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.x - b.x).hypot(a.y - b.y) < 1e-3);
            assert!(some.len() == all.len() && some.iter().zip(&all).all(|(a, b)| is_as(a, b)), "{from}: {some:?} {all:?}");
        }
        let (some, all) = (by_hand(&pts, 7, 1.0, seen), by_hand(&pts, 7, 1.0, ALL));
        assert!(some.len() * 5 < all.len(), "{} of {}", some.len(), all.len());
        assert!(all.iter().filter(|q| is_seen(q)).all(|q| some.contains(q)));
    }

    #[test]
    fn dashes_advance_towards_the_end_and_leave_gaps() {
        let dashes = |pts: &[Point], dash: f64, gap: f64, from: f64| super::dashes(pts, dash, gap, from, ALL);
        let pts = [p(0.0, 0.0), p(60.0, 0.0), p(200.0, 0.0)];
        let covered = |from: f64| -> f64 { dashes(&pts, 10.0, 10.0, from).iter().map(|d| length(d)).sum() };
        assert!((covered(0.0) - 100.0).abs() < 1e-6 && (covered(7.0) - 100.0).abs() < 10.0);
        let first = |from: f64| dashes(&pts, 10.0, 10.0, from).iter().map(|d| d[0].x).find(|x| *x > 30.0).unwrap();
        assert!((first(5.0) - first(2.0) - 3.0).abs() < 1e-6, "{} {}", first(2.0), first(5.0));
        // One that goes around the corner is a single one.
        assert!(dashes(&pts, 10.0, 10.0, 15.0).iter().any(|d| d.len() == 3), "{:?}", dashes(&pts, 10.0, 10.0, 15.0));
    }

    #[test]
    fn by_hand_it_is_almost_the_same_line_and_always_the_same_one() {
        let pts = [p(0.0, 0.0), p(400.0, 0.0)];
        let (one, again, other) = (by_hand(&pts, 7, 1.0, ALL), by_hand(&pts, 7, 1.0, ALL), by_hand(&pts, 8, 1.0, ALL));
        assert!(one == again && one != other);
        let far = one.iter().map(|q| q.y.abs()).fold(0.0, f64::max);
        assert!(far > 0.3 && far < 5.0, "{far}");
    }

    #[test]
    fn the_magnified_area_goes_beside_it_and_never_over_it_if_there_is_room() {
        let w = Where { monitor: Rect::new(0.0, 0.0, 1920.0, 1080.0), pt: 1.0 };
        for area in [Rect::new(100.0, 100.0, 200.0, 120.0), Rect::new(1700.0, 900.0, 200.0, 100.0), Rect::new(860.0, 20.0, 200.0, 100.0)] {
            let r = beside(area, 3.0, &w);
            assert!(r.intersection(&area).is_none(), "{area:?} {r:?}");
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.max_x() <= 1920.0 && r.max_y() <= 1080.0, "{r:?}");
            assert!((r.w / area.w - r.h / area.h).abs() < 1e-9 && r.w / area.w > 2.9, "{r:?}");
        }
        // Almost the whole screen: it does not fit beside it.
        let r = beside(Rect::new(100.0, 100.0, 1700.0, 900.0), 3.0, &w);
        assert!(r.x >= 0.0 && r.max_x() <= 1920.0 && r.w >= 1700.0, "{r:?}");
    }
}
