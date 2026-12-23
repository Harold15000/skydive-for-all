//! The drawn marks: rings, lines, arrows, rounded rectangles, and text on a premultiplied BGRA canvas, the same on
//! every system. Each one puts it on the screen: a layered window (Windows), a Wayland layer (Linux) or a panel (macOS).
//!
//! Everything is placed in desktop units (physical pixels on Windows, logical ones on Linux, points on macOS) and painted in canvas pixels.
//! Sizes are in points: `pt` says how many desktop units one measures on the mark's monitor.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};

use crate::core::geometry::{Point, Rect};
use crate::core::marks::{LIT_MS, Lit, Mark, STRIKE_MS, Shape, Shown};
use crate::core::pen::Pen;

pub struct Fonts {
    regular: FontVec,
    bold: FontVec,
}

impl Fonts {
    #[cfg(target_os = "linux")]
    pub fn load() -> Result<Fonts, String> {
        use crate::linux::capsule::find_font;
        const REGULAR: [&str; 3] = [
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        ];
        const BOLD: [&str; 3] = [
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        ];
        let regular = find_font("sans-serif", &REGULAR).ok_or("marks: no font found")?;
        let bold = match find_font("sans-serif:bold", &BOLD) {
            Some(f) => f,
            None => find_font("sans-serif", &REGULAR).ok_or("marks: no font found")?,
        };
        Ok(Fonts { regular, bold })
    }

    /// Segoe UI, the Windows font; if missing, Arial.
    #[cfg(windows)]
    pub fn load() -> Result<Fonts, String> {
        let dir = std::path::PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into())).join("Fonts");
        let read = |names: &[&str]| {
            names.iter().find_map(|n| std::fs::read(dir.join(n)).ok().and_then(|b| FontVec::try_from_vec(b).ok()))
        };
        let regular = read(&["segoeui.ttf", "arial.ttf"]).ok_or("marks: neither Segoe UI nor Arial is there")?;
        let bold = match read(&["segoeuib.ttf", "arialbd.ttf"]) {
            Some(f) => f,
            None => read(&["segoeui.ttf", "arial.ttf"]).ok_or("marks: neither Segoe UI nor Arial is there")?,
        };
        Ok(Fonts { regular, bold })
    }

    /// San Francisco, the letter of macOS, with its weight axis for the bold; if it is not there, Arial.
    #[cfg(target_os = "macos")]
    pub fn load() -> Result<Fonts, String> {
        use ab_glyph::VariableFont;
        const SYSTEM: &str = "/System/Library/Fonts/SFNS.ttf";
        const ARIAL: &str = "/System/Library/Fonts/Supplemental/Arial";
        let read = |path: &str| std::fs::read(path).ok().and_then(|b| FontVec::try_from_vec(b).ok());
        let weight = |value: f32| {
            let mut font = read(SYSTEM)?;
            font.set_variation(b"wght", value).then_some(font)
        };
        let missing = "marks: neither San Francisco nor Arial is there";
        let regular = weight(400.0).or_else(|| read(&format!("{ARIAL}.ttf"))).ok_or(missing)?;
        let bold = weight(700.0).or_else(|| read(&format!("{ARIAL} Bold.ttf"))).or_else(|| read(&format!("{ARIAL}.ttf"))).ok_or(missing)?;
        Ok(Fonts { regular, bold })
    }

    fn font(&self, bold: bool) -> &FontVec {
        if bold { &self.bold } else { &self.regular }
    }
}

/// The ab_glyph size so the letter measures `em` pixels of body, like a Windows font.
fn px_scale(font: &FontVec, em: f32) -> PxScale {
    let units = font.units_per_em().unwrap_or(1000.0);
    PxScale::from(em * font.height_unscaled() / units)
}

fn measure(font: &FontVec, em: f64, text: &str) -> f64 {
    let scaled = font.as_scaled(px_scale(font, em as f32));
    let mut width = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = scaled.glyph_id(c);
        if let Some(p) = prev {
            width += scaled.kern(p, id);
        }
        width += scaled.h_advance(id);
        prev = Some(id);
    }
    f64::from(width)
}

/// What fits of `text` in `width`, with «…» if truncated.
fn ellipsize(font: &FontVec, em: f64, text: &str, width: f64) -> String {
    if measure(font, em, text) <= width {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() {
        out.pop();
        let candidate = format!("{}…", out.trim_end());
        if measure(font, em, &candidate) <= width {
            return candidate;
        }
    }
    "…".into()
}

/// Splits the text into lines that fit in `width`, up to `max`; the last one has «…» if there is overflow.
fn wrap(font: &FontVec, em: f64, text: &str, width: f64, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if measure(font, em, &candidate) <= width || line.is_empty() {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    while lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.len() > max {
        lines.truncate(max);
        let last = lines.pop().unwrap_or_default();
        lines.push(format!("{last}…"));
    }
    lines.into_iter().map(|l| ellipsize(font, em, &l, width)).collect()
}

type Rgb = [u8; 3];

/// Vivid red, with a thin dark border: visible on light and dark backgrounds. A cross is always of this colour; the rest, of
/// the one of the pen, which is this one until the user chooses another.
const ACCENT: Rgb = [255, 59, 48];
const HALO: Rgb = [0, 0, 0];
const HALO_ALPHA: f64 = 0.45;
/// The highlighter.
const MARKER: Rgb = [255, 214, 10];
const MARKER_ALPHA: f64 = 0.42;
/// Text boxes, in the capsule color.
const PANEL: Rgb = [28, 28, 30];
const PANEL_ALPHA: f64 = 0.94;
const TEXT: Rgb = [245, 245, 247];
/// Guides: near-black cards and pills, the «now» in green, and words in cyan.
const CARD: Rgb = [14, 14, 16];
const CARD_ALPHA: f64 = 0.95;
const SOFT_TEXT: Rgb = [214, 214, 220];
const GREEN: Rgb = [48, 209, 100];
const CYAN: Rgb = [64, 200, 240];
const INK: Rgb = [8, 22, 30];
/// What has passed or is struck through appears dimmer.
const DIM: f64 = 0.55;

// Sizes, in points.
const STROKE: f64 = 3.5;
const HALO_W: f64 = 1.5;
const RING: f64 = 16.0;
const DOT: f64 = 3.5;
const POINTER_LEN: f64 = 30.0;
const HEAD_LEN: f64 = 14.0;
const HEAD_W: f64 = 13.0;
const LABEL_EM: f64 = 14.0;
const LABEL_MAX_W: f64 = 280.0;
const CALLOUT_EM: f64 = 15.0;
const CALLOUT_W: f64 = 320.0;
const CALLOUT_LINES: usize = 6;
const PAD_X: f64 = 10.0;
const PAD_Y: f64 = 6.0;
const RADIUS: f64 = 9.0;
const GAP: f64 = 10.0;
const LINE_H: f64 = 1.3;
const BORDER: f64 = 1.5;
const CARD_TITLE_EM: f64 = 17.0;
const CARD_EM: f64 = 15.0;
const CARD_MAX_W: f64 = 380.0;
const CARD_LINES: usize = 12;
const CARD_PAD_X: f64 = 14.0;
const CARD_PAD_Y: f64 = 10.0;
const CARD_RADIUS: f64 = 14.0;
const PILL_EM: f64 = 15.0;
const PILL_PAD_X: f64 = 14.0;
const PILL_PAD_Y: f64 = 6.0;
const STEP_R: f64 = 14.0;
const TICK_H: f64 = 11.0;
const WORD_EM: f64 = 16.0;
const SIGN: f64 = 11.0;

/// What is painted, in desktop units.
#[derive(Clone, Debug)]
enum Prim {
    Ring { c: Point, r: f64, w: f64, color: Rgb, alpha: f64 },
    Disc { c: Point, r: f64, color: Rgb, alpha: f64 },
    Line { a: Point, b: Point, w: f64, color: Rgb, alpha: f64 },
    /// A continuous stroke, without joints being painted twice: what is being drawn.
    Path { pts: Vec<Point>, w: f64, color: Rgb, alpha: f64 },
    /// Convex.
    Poly { pts: Vec<Point>, color: Rgb, alpha: f64 },
    Panel { r: Rect, radius: f64, color: Rgb, alpha: f64 },
    Frame { r: Rect, radius: f64, w: f64, color: Rgb, alpha: f64 },
    /// From the left of its baseline.
    Text { at: Point, em: f64, text: String, bold: bool, width: f64, color: Rgb, alpha: f64 },
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.max_x().max(b.max_x()) - x, a.max_y().max(b.max_y()) - y)
}

fn around(c: Point, r: f64) -> Rect {
    Rect::new(c.x - r, c.y - r, 2.0 * r, 2.0 * r)
}

fn points_bounds(pts: &[Point], pad: f64) -> Rect {
    let x = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min) - pad;
    let y = pts.iter().map(|p| p.y).fold(f64::INFINITY, f64::min) - pad;
    let mx = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max) + pad;
    let my = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max) + pad;
    Rect::new(x, y, mx - x, my - y)
}

impl Prim {
    /// What it occupies, with one extra pixel for smoothing.
    fn bounds(&self) -> Rect {
        match self {
            Prim::Ring { c, r, w, .. } => around(*c, r + w / 2.0 + 1.0),
            Prim::Disc { c, r, .. } => around(*c, r + 1.0),
            Prim::Line { a, b, w, .. } => points_bounds(&[*a, *b], w / 2.0 + 1.0),
            Prim::Path { pts, w, .. } => points_bounds(pts, w / 2.0 + 1.0),
            Prim::Poly { pts, .. } => points_bounds(pts, 1.0),
            Prim::Panel { r, .. } => r.inset(-1.0),
            Prim::Frame { r, w, .. } => r.inset(-(w / 2.0 + 1.0)),
            Prim::Text { at, em, width, .. } => Rect::new(at.x - 1.0, at.y - em * 1.1, width + 2.0, em * 1.5),
        }
    }

    /// The same, `dy` lower.
    fn shifted(mut self, dy: f64) -> Prim {
        match &mut self {
            Prim::Ring { c, .. } | Prim::Disc { c, .. } => c.y += dy,
            Prim::Line { a, b, .. } => {
                a.y += dy;
                b.y += dy;
            }
            Prim::Path { pts, .. } | Prim::Poly { pts, .. } => pts.iter_mut().for_each(|p| p.y += dy),
            Prim::Panel { r, .. } | Prim::Frame { r, .. } => r.y += dy,
            Prim::Text { at, .. } => at.y += dy,
        }
        self
    }

    /// The opacity painted, by `k`.
    fn faded(mut self, k: f64) -> Prim {
        match &mut self {
            Prim::Ring { alpha, .. }
            | Prim::Disc { alpha, .. }
            | Prim::Line { alpha, .. }
            | Prim::Path { alpha, .. }
            | Prim::Poly { alpha, .. }
            | Prim::Panel { alpha, .. }
            | Prim::Frame { alpha, .. }
            | Prim::Text { alpha, .. } => *alpha *= k,
        }
        self
    }
}

/// A stroke with a dark outline underneath.
fn stroked(out: &mut Vec<Prim>, main: Prim, pt: f64) {
    let halo = match &main {
        Prim::Ring { c, r, w, .. } => Prim::Ring { c: *c, r: *r, w: w + 2.0 * HALO_W * pt, color: HALO, alpha: HALO_ALPHA },
        Prim::Disc { c, r, .. } => Prim::Disc { c: *c, r: r + HALO_W * pt, color: HALO, alpha: HALO_ALPHA },
        Prim::Line { a, b, w, .. } => Prim::Line { a: *a, b: *b, w: w + 2.0 * HALO_W * pt, color: HALO, alpha: HALO_ALPHA },
        Prim::Path { pts, w, .. } => Prim::Path { pts: pts.clone(), w: w + 2.0 * HALO_W * pt, color: HALO, alpha: HALO_ALPHA },
        Prim::Poly { pts, .. } => Prim::Poly { pts: grow(pts, HALO_W * pt), color: HALO, alpha: HALO_ALPHA },
        Prim::Frame { r, radius, w, .. } => {
            Prim::Frame { r: *r, radius: *radius, w: w + 2.0 * HALO_W * pt, color: HALO, alpha: HALO_ALPHA }
        }
        other => other.clone(),
    };
    out.push(halo);
    out.push(main);
}

/// A convex polygon, scaled up by `d` from its center.
fn grow(pts: &[Point], d: f64) -> Vec<Point> {
    let n = pts.len().max(1) as f64;
    let c = Point::new(pts.iter().map(|p| p.x).sum::<f64>() / n, pts.iter().map(|p| p.y).sum::<f64>() / n);
    pts.iter()
        .map(|p| {
            let (dx, dy) = (p.x - c.x, p.y - c.y);
            let len = dx.hypot(dy).max(1e-6);
            Point::new(p.x + dx / len * d * 1.6, p.y + dy / len * d * 1.6)
        })
        .collect()
}

/// The start of a stroke, up to fraction `p` of its length.
fn partial(pts: &[Point], p: f64) -> Vec<Point> {
    let total: f64 = pts.windows(2).map(|s| (s[1].x - s[0].x).hypot(s[1].y - s[0].y)).sum();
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

fn arc(c: Point, r: f64, sweep: f64) -> Vec<Point> {
    let steps = ((r * sweep).abs() / 6.0).ceil().clamp(8.0, 96.0) as usize;
    (0..=steps)
        .map(|i| {
            let a = -std::f64::consts::FRAC_PI_2 + sweep * i as f64 / steps as f64;
            Point::new(c.x + r * a.cos(), c.y + r * a.sin())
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

/// What a mark is drawn with on its monitor, in desktop units: the colour and the thickness that the user chose, and the sizes
/// that go with them. With the usual thickness they are the ones of above; with a thick one, an arrow still has its head.
struct Ink {
    color: Rgb,
    /// What is written on top of the colour.
    text: Rgb,
    w: f64,
    /// How much further out a thick line goes, so that it does not cover what it surrounds.
    out: f64,
    ring: f64,
    dot: f64,
    pointer: f64,
    head_len: f64,
    head_w: f64,
    pt: f64,
}

impl Ink {
    fn new(pen: Pen, pt: f64) -> Ink {
        let w = pen.width;
        let head_len = HEAD_LEN.max(3.2 * w);
        Ink {
            color: pen.color,
            text: if pen.is_light() { INK } else { TEXT },
            w: w * pt,
            out: (w - STROKE).max(0.0) / 2.0 * pt,
            ring: RING.max(2.5 * w) * pt,
            dot: DOT.max(w) * pt,
            pointer: POINTER_LEN.max(head_len + 3.0 * w) * pt,
            head_len: head_len * pt,
            head_w: HEAD_W.max(3.0 * w) * pt,
            pt,
        }
    }
}

/// A ring that closes in.
fn ring(out: &mut Vec<Prim>, c: Point, r: f64, p: f64, ink: &Ink) {
    if p >= 1.0 {
        stroked(out, Prim::Ring { c, r, w: ink.w, color: ink.color, alpha: 1.0 }, ink.pt);
    } else {
        let pts = arc(c, r, std::f64::consts::TAU * p);
        stroked(out, Prim::Path { pts, w: ink.w, color: ink.color, alpha: 1.0 }, ink.pt);
    }
}

/// An arrow from `from` to `to`: the shaft and the head, drawn up to fraction `p`.
fn arrow(out: &mut Vec<Prim>, from: Point, to: Point, p: f64, ink: &Ink) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head = ink.head_len.min(len);
    let base = Point::new(to.x - ux * head, to.y - uy * head);
    let half = ink.head_w / 2.0;
    if len > head + 1.0 {
        // The shaft ends inside the head to avoid a gap.
        let end = Point::new(base.x + ux * head * 0.3, base.y + uy * head * 0.3);
        let k = (p / 0.75).min(1.0);
        let end = Point::new(from.x + (end.x - from.x) * k, from.y + (end.y - from.y) * k);
        stroked(out, Prim::Line { a: from, b: end, w: ink.w, color: ink.color, alpha: 1.0 }, ink.pt);
    }
    if p >= 0.75 {
        let left = Point::new(base.x - uy * half, base.y + ux * half);
        let right = Point::new(base.x + uy * half, base.y - ux * half);
        stroked(out, Prim::Poly { pts: vec![to, left, right], color: ink.color, alpha: 1.0 }, ink.pt);
    }
}

/// The baseline of a line with height `line_h` starting at `top`.
fn baseline(font: &FontVec, em: f64, top: f64, line_h: f64) -> f64 {
    let scaled = font.as_scaled(px_scale(font, em as f32));
    let (ascent, descent) = (f64::from(scaled.ascent()), f64::from(scaled.descent()));
    top + (line_h - (ascent - descent)) / 2.0 + ascent
}

#[allow(clippy::too_many_arguments)]
fn text(out: &mut Vec<Prim>, at: Point, em: f64, line: &str, bold: bool, color: Rgb, fonts: &Fonts) {
    let width = measure(fonts.font(bold), em, line);
    out.push(Prim::Text { at, em, text: line.to_string(), bold, width, color, alpha: 1.0 });
}

/// A dark text box with a border of the colour of the pen: its rectangle, background, border, and lines.
fn panel(out: &mut Vec<Prim>, r: Rect, lines: &[String], em: f64, bold: bool, fonts: &Fonts, ink: &Ink) {
    let pt = ink.pt;
    let radius = (RADIUS * pt).min(r.h / 2.0);
    out.push(Prim::Panel { r, radius, color: PANEL, alpha: PANEL_ALPHA });
    out.push(Prim::Frame { r, radius, w: BORDER * pt, color: ink.color, alpha: 1.0 });
    let line_h = em * LINE_H;
    let first = baseline(fonts.font(bold), em, r.y + PAD_Y * pt, line_h);
    for (i, line) in lines.iter().enumerate() {
        let at = Point::new(r.x + PAD_X * pt, first + i as f64 * line_h);
        text(out, at, em, line, bold, TEXT, fonts);
    }
}

/// The first `n` characters.
fn take(line: &str, n: usize) -> String {
    line.chars().take(n).collect()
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
        lines.extend(wrap(fonts.font(bold), em * pt, raw, CARD_MAX_W * pt, room).into_iter().map(|l| (l, bold)));
    }
    if lines.is_empty() {
        return;
    }
    let size = |bold: bool| if bold { CARD_TITLE_EM * pt } else { CARD_EM * pt };
    let width = lines.iter().map(|(l, b)| measure(fonts.font(*b), size(*b), l)).fold(0.0, f64::max);
    let height: f64 = lines.iter().map(|(_, b)| size(*b) * LINE_H).sum();
    let r = fit(at, width + 2.0 * CARD_PAD_X * pt, height + 2.0 * CARD_PAD_Y * pt, w.monitor);
    out.push(Prim::Panel { r, radius: (CARD_RADIUS * pt).min(r.h / 2.0), color: CARD, alpha: CARD_ALPHA });
    let total: usize = lines.iter().map(|(l, _)| l.chars().count()).sum();
    let mut left = (p * total as f64).round() as usize;
    let mut top = r.y + CARD_PAD_Y * pt;
    for (line, bold) in &lines {
        let em = size(*bold);
        let line_h = em * LINE_H;
        let shown = take(line, left);
        let x = r.x + CARD_PAD_X * pt;
        let y = baseline(fonts.font(*bold), em, top, line_h);
        if !shown.is_empty() {
            text(out, Point::new(x, y), em, &shown, *bold, if *bold { TEXT } else { SOFT_TEXT }, fonts);
        }
        let typed = shown.chars().count();
        if p < 1.0 && typed < line.chars().count() {
            let end = x + measure(fonts.font(*bold), em, &shown);
            out.push(Prim::Disc { c: Point::new(end + 5.0 * pt, top + line_h / 2.0), r: 3.5 * pt, color: TEXT, alpha: 1.0 });
            break;
        }
        left -= typed;
        top += line_h;
    }
}

/// A single-line pill with its corner at `at`. Returns where it ended up.
fn pill(out: &mut Vec<Prim>, at: Point, content: &str, color: Rgb, fonts: &Fonts, w: &Where) -> Rect {
    let pt = w.pt;
    let em = PILL_EM * pt;
    let line = ellipsize(&fonts.bold, em, &content.split_whitespace().collect::<Vec<_>>().join(" "), CARD_MAX_W * pt);
    let (bw, bh) = (measure(&fonts.bold, em, &line) + 2.0 * PILL_PAD_X * pt, em * LINE_H + 2.0 * PILL_PAD_Y * pt);
    let r = fit(at, bw, bh, w.monitor);
    out.push(Prim::Panel { r, radius: r.h / 2.0, color: CARD, alpha: CARD_ALPHA });
    let y = baseline(&fonts.bold, em, r.y + PILL_PAD_Y * pt, em * LINE_H);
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
    let line = ellipsize(&fonts.bold, em, &content.split_whitespace().collect::<Vec<_>>().join(" "), LABEL_MAX_W * pt);
    let (tw, line_h) = (measure(&fonts.bold, em, &line), em * LINE_H);
    let lit = matches!(mark.lit, Lit::Now(_));
    let grow = match mark.lit {
        Lit::Now(since) => ((now - since) / LIT_MS).clamp(0.0, 1.0) * 2.0 * pt,
        _ => 0.0,
    };
    let back = Rect::new(at.x - 6.0 * pt, at.y, tw + 12.0 * pt, line_h + 2.0 * pt).inset(-grow);
    let tick = Point::new(at.x, at.y - TICK_H * pt);
    stroked(out, Prim::Line { a: tick, b: Point::new(at.x, at.y - 2.0 * pt), w: 2.0 * pt, color: CYAN, alpha: 1.0 }, pt);
    let (fill, fill_alpha, ink) = match mark.lit {
        Lit::Now(_) => (CYAN, 1.0, INK),
        _ => (CARD, 0.82, CYAN),
    };
    out.push(Prim::Panel { r: back, radius: back.h / 2.0, color: fill, alpha: fill_alpha });
    let y = baseline(&fonts.bold, em, at.y + pt, line_h);
    text(out, Point::new(at.x, y), em, &line, true, ink, fonts);
    if mark.lit == Lit::Past && !lit {
        // What already happened, dimmed.
        for prim in out.iter_mut() {
            *prim = prim.clone().faded(DIM);
        }
    }
}

/// Where a mark is: the monitor that contains it (so the text fits) and how many units a point measures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Where {
    pub monitor: Rect,
    pub pt: f64,
}

/// What gets painted for a mark at `now`.
fn layout(pen: Pen, mark: &Mark, fonts: &Fonts, w: &Where, now: f64) -> Vec<Prim> {
    let pt = w.pt;
    let ink = &Ink::new(pen, pt);
    let m = w.monitor;
    let p = mark.progress(now);
    let typed = mark.typed(now);
    let mut out = Vec::new();
    match &mark.shape {
        Shape::Point { at, label } => {
            let at = *at;
            ring(&mut out, at, ink.ring, p, ink);
            stroked(&mut out, Prim::Disc { c: at, r: ink.dot, color: ink.color, alpha: 1.0 }, pt);
            // The arrow comes from the top left, or from wherever there is room.
            let room = ink.ring + ink.pointer + 20.0 * pt;
            let sx = if at.x - m.x >= room { -1.0 } else { 1.0 };
            let sy = if at.y - m.y >= room { -1.0 } else { 1.0 };
            let d = std::f64::consts::FRAC_1_SQRT_2;
            let away = ink.ring + ink.out + 5.0 * pt;
            let tip = Point::new(at.x + sx * d * away, at.y + sy * d * away);
            let tail = Point::new(tip.x + sx * d * ink.pointer, tip.y + sy * d * ink.pointer);
            arrow(&mut out, tail, tip, p, ink);
            if let Some(label) = label.as_deref().filter(|l| !l.trim().is_empty()) {
                let em = LABEL_EM * pt;
                let text = ellipsize(&fonts.bold, em, &label.split_whitespace().collect::<Vec<_>>().join(" "), LABEL_MAX_W * pt);
                let tw = measure(&fonts.bold, em, &text);
                let (bw, bh) = (tw + 2.0 * PAD_X * pt, em * LINE_H + 2.0 * PAD_Y * pt);
                // To the right of the ring, on the side opposite the arrow; if it does not fit, the other side.
                let aside = ink.ring + ink.out + GAP * pt;
                let right = at.x + aside;
                let x = if right + bw <= m.max_x() { right } else { at.x - aside - bw };
                let y = (at.y - bh / 2.0).clamp(m.y, (m.max_y() - bh).max(m.y));
                panel(&mut out, Rect::new(x, y, bw, bh), &[text], em, true, fonts, ink);
            }
        }
        Shape::Circle { center, r } => ring(&mut out, *center, r + ink.out, p, ink),
        Shape::Box(r) => {
            let r = r.inset(-ink.out);
            let radius = (6.0 * pt + ink.out).min(r.w / 2.0).min(r.h / 2.0);
            if p >= 1.0 {
                stroked(&mut out, Prim::Frame { r, radius, w: ink.w, color: ink.color, alpha: 1.0 }, pt);
            } else {
                let pts = partial(&outline(r, radius), p);
                stroked(&mut out, Prim::Path { pts, w: ink.w, color: ink.color, alpha: 1.0 }, pt);
            }
        }
        Shape::Highlight(r) => {
            let radius = (3.0 * pt).min(r.w / 2.0).min(r.h / 2.0);
            let grown = Rect::new(r.x, r.y, (r.w * p).max(2.0 * radius), r.h);
            out.push(Prim::Panel { r: grown, radius, color: MARKER, alpha: MARKER_ALPHA });
        }
        Shape::Arrow { from, to } => arrow(&mut out, *from, *to, p, ink),
        Shape::Callout { at, text: content } => {
            let at = *at;
            let em = CALLOUT_EM * pt;
            let lines = wrap(&fonts.regular, em, content, CALLOUT_W * pt, CALLOUT_LINES);
            let tw = lines.iter().map(|l| measure(&fonts.regular, em, l)).fold(0.0, f64::max);
            let (bw, bh) = (tw + 2.0 * PAD_X * pt, lines.len() as f64 * em * LINE_H + 2.0 * PAD_Y * pt);
            // Top right of the spot; if it does not fit, bottom or left.
            let off = 14.0 * pt;
            let x = if at.x + off + bw <= m.max_x() { at.x + off } else { (at.x - off - bw).max(m.x) };
            let y = if at.y - off - bh >= m.y { at.y - off - bh } else { (at.y + off).min((m.max_y() - bh).max(m.y)) };
            let r = Rect::new(x, y, bw, bh);
            // A line from the spot to the nearest corner of the box.
            let cx = if (at.x - r.x).abs() < (at.x - r.max_x()).abs() { r.x + RADIUS * pt * 0.6 } else { r.max_x() - RADIUS * pt * 0.6 };
            let cy = if (at.y - r.y).abs() < (at.y - r.max_y()).abs() { r.y + RADIUS * pt * 0.6 } else { r.max_y() - RADIUS * pt * 0.6 };
            stroked(&mut out, Prim::Line { a: at, b: Point::new(cx, cy), w: (2.0 * pt).max(ink.w / 2.0), color: ink.color, alpha: 1.0 }, pt);
            stroked(&mut out, Prim::Disc { c: at, r: ink.dot + 0.5 * pt, color: ink.color, alpha: 1.0 }, pt);
            let total: usize = lines.iter().map(|l| l.chars().count()).sum();
            let mut left = (typed * total as f64).round() as usize;
            let written: Vec<String> = lines
                .iter()
                .map(|l| {
                    let t = take(l, left);
                    left -= t.chars().count();
                    t
                })
                .collect();
            panel(&mut out, r, &written, em, false, fonts, ink);
        }
        Shape::Card { at, text: content } => card(&mut out, *at, content, typed, fonts, w),
        Shape::Pill { at, text: content } => {
            pill(&mut out, *at, content, TEXT, fonts, w);
        }
        Shape::Now { at, text: content } => {
            // Grows slightly on exit.
            let r = pill(&mut out, *at, content, GREEN, fonts, w);
            let pop = 1.0 - ((now - mark.drawn_at) / LIT_MS).clamp(0.0, 1.0);
            if pop > 0.0 {
                out.push(Prim::Frame { r: r.inset(-4.0 * pt * (1.0 + pop)), radius: r.h, w: 2.0 * pt, color: GREEN, alpha: pop });
            }
        }
        Shape::Step { at, n, text: content } => {
            let at = *at;
            stroked(&mut out, Prim::Disc { c: at, r: STEP_R * pt, color: ink.color, alpha: 1.0 }, pt);
            let em = 16.0 * pt;
            let number = n.to_string();
            let tw = measure(&fonts.bold, em, &number);
            let y = baseline(&fonts.bold, em, at.y - em * LINE_H / 2.0, em * LINE_H);
            text(&mut out, Point::new(at.x - tw / 2.0, y), em, &number, true, ink.text, fonts);
            if let Some(content) = content.as_deref().filter(|c| !c.trim().is_empty()) {
                let h = PILL_EM * pt * LINE_H + 2.0 * PILL_PAD_Y * pt;
                let x = at.x + (STEP_R + GAP) * pt;
                let fits = x + measure(&fonts.bold, PILL_EM * pt, content) + 2.0 * PILL_PAD_X * pt <= m.max_x();
                let x = if fits {
                    x
                } else {
                    at.x - (STEP_R + GAP) * pt - measure(&fonts.bold, PILL_EM * pt, content) - 2.0 * PILL_PAD_X * pt
                };
                pill(&mut out, Point::new(x, at.y - h / 2.0), content, TEXT, fonts, w);
            }
        }
        Shape::Check { at } => tick_sign(&mut out, *at, SIGN * pt, p, GREEN, pt),
        Shape::Cross { at } => {
            let s = SIGN * pt * 0.8;
            for (k, (a, b)) in [((-s, -s), (s, s)), ((s, -s), (-s, s))].into_iter().enumerate() {
                let q = ((p - 0.5 * k as f64) * 2.0).clamp(0.0, 1.0);
                if q > 0.0 {
                    let from = Point::new(at.x + a.0, at.y + a.1);
                    let to = Point::new(at.x + a.0 + (b.0 - a.0) * q, at.y + a.1 + (b.1 - a.1) * q);
                    stroked(&mut out, Prim::Line { a: from, b: to, w: STROKE * 1.2 * pt, color: ACCENT, alpha: 1.0 }, pt);
                }
            }
        }
        Shape::Word { at, text: content } => word(&mut out, mark, *at, content, now, fonts, pt),
    }
    // Struck through: dimmed, with its slash and a check in front.
    if let Some(since) = mark.struck_at
        && let Some(b) = out.iter().map(Prim::bounds).reduce(union)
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

/// The order in which they are painted: the highlighter, the strokes, the text boxes and, on top, checks and crosses.
fn layer(shape: &Shape) -> u8 {
    match shape {
        Shape::Highlight(_) => 0,
        Shape::Circle { .. } | Shape::Box(_) | Shape::Arrow { .. } | Shape::Point { .. } => 1,
        Shape::Card { .. }
        | Shape::Pill { .. }
        | Shape::Now { .. }
        | Shape::Word { .. }
        | Shape::Step { .. }
        | Shape::Callout { .. } => 2,
        Shape::Check { .. } | Shape::Cross { .. } => 3,
    }
}

/// The boxes already placed: the cards and loose pills move away from them vertically, so they do not overlap (the
/// model's «NOW» often lands on another pill).
#[derive(Default)]
struct Taken(Vec<Rect>);

impl Taken {
    fn place(&mut self, shape: &Shape, mut prims: Vec<Prim>, w: &Where) -> Vec<Prim> {
        // The highlighter goes on top of the text on purpose: it does not count.
        if matches!(shape, Shape::Highlight(_)) {
            return prims;
        }
        let panel = |prims: &[Prim]| {
            prims.iter().filter_map(|p| if let Prim::Panel { r, .. } = p { Some(*r) } else { None }).reduce(union)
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
                    prims = prims.into_iter().map(|p| p.shifted(dy)).collect();
                    r.y += dy;
                }
            }
        }
        self.0.push(r);
        prims
    }
}

/// What each whole mark occupies on the desktop: what the guide watcher ignores.
pub fn mark_bounds(marks: &[Shown], fonts: &Fonts, place: Where) -> Vec<Rect> {
    bounds_with(crate::config::current().pen, marks, fonts, place)
}

fn bounds_with(pen: Pen, marks: &[Shown], fonts: &Fonts, place: Where) -> Vec<Rect> {
    let mut taken = Taken::default();
    marks
        .iter()
        .filter_map(|shown| {
            let done = shown.mark.drawn_at + shown.mark.shape.anim_ms() + 1.0;
            let prims = taken.place(&shown.mark.shape, layout(pen, &shown.mark, fonts, &place, done), &place);
            prims.iter().map(Prim::bounds).reduce(union)
        })
        .collect()
}

/// The marks of a moment, placed: what is painted for each, with its opacity, and what they occupy together.
pub struct Drawing {
    marks: Vec<(Vec<Prim>, f64)>,
    pub bounds: Option<Rect>,
}

/// Places the marks visible in `now`, with the pen of the settings of this moment. `place` gives, for each one's position, its
/// monitor and scale.
pub fn plan(marks: &[Shown], fonts: &Fonts, now: f64, place: impl Fn(Point) -> Where) -> Drawing {
    plan_with(crate::config::current().pen, marks, fonts, now, place)
}

fn plan_with(pen: Pen, marks: &[Shown], fonts: &Fonts, now: f64, place: impl Fn(Point) -> Where) -> Drawing {
    let mut out = Vec::new();
    let mut bounds: Option<Rect> = None;
    let mut taken = Taken::default();
    for shown in marks {
        let opacity = shown.opacity(now);
        if opacity <= 0.0 {
            continue;
        }
        let w = place(shown.mark.shape.anchor());
        let prims = taken.place(&shown.mark.shape, layout(pen, &shown.mark, fonts, &w, now), &w);
        for p in &prims {
            let b = p.bounds();
            bounds = Some(bounds.map_or(b, |a| union(a, b)));
        }
        out.push((layer(&shown.mark.shape), prims, opacity));
    }
    // Strokes below and text boxes above, so an arrow does not strike through a word; within each layer, in order.
    out.sort_by_key(|m| m.0);
    Drawing { marks: out.into_iter().map(|m| (m.1, m.2)).collect(), bounds }
}

impl Drawing {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Paints on `canvas`, whose pixel (0, 0) is the desktop `origin` and which has `ppu` pixels per unit. Only
    /// touches what the marks occupy: the rest of the canvas stays as it was.
    pub fn paint(&self, canvas: &mut Canvas, fonts: &Fonts, origin: Point, ppu: f64) {
        let to = |p: Point| Point::new((p.x - origin.x) * ppu, (p.y - origin.y) * ppu);
        for (prims, opacity) in &self.marks {
            for prim in prims {
                match prim {
                    Prim::Ring { c, r, w, color, alpha } => canvas.ring(to(*c), r * ppu, w * ppu, *color, alpha * opacity),
                    Prim::Disc { c, r, color, alpha } => canvas.disc(to(*c), r * ppu, *color, alpha * opacity),
                    Prim::Line { a, b, w, color, alpha } => canvas.line(to(*a), to(*b), w * ppu, *color, alpha * opacity),
                    Prim::Path { pts, w, color, alpha } => {
                        let pts: Vec<Point> = pts.iter().map(|p| to(*p)).collect();
                        canvas.path(&pts, w * ppu, *color, alpha * opacity);
                    }
                    Prim::Poly { pts, color, alpha } => {
                        let pts: Vec<Point> = pts.iter().map(|p| to(*p)).collect();
                        canvas.poly(&pts, *color, alpha * opacity);
                    }
                    Prim::Panel { r, radius, color, alpha } => {
                        let at = to(Point::new(r.x, r.y));
                        canvas.panel(Rect::new(at.x, at.y, r.w * ppu, r.h * ppu), radius * ppu, None, *color, alpha * opacity);
                    }
                    Prim::Frame { r, radius, w, color, alpha } => {
                        let at = to(Point::new(r.x, r.y));
                        canvas.panel(Rect::new(at.x, at.y, r.w * ppu, r.h * ppu), radius * ppu, Some(w * ppu), *color, alpha * opacity);
                    }
                    Prim::Text { at, em, text, bold, color, alpha, .. } => {
                        canvas.text(fonts.font(*bold), em * ppu, to(*at), text, *color, alpha * opacity);
                    }
                }
            }
        }
    }
}

/// Premultiplied BGRA pixels, top to bottom: what `UpdateLayeredWindow` and `wl_shm` (ARGB8888) want.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![0; w * h * 4] }
    }

    /// Transparent again in `r` (canvas pixels).
    pub fn clear(&mut self, r: Rect) {
        let Some((x0, y0, x1, y1)) = self.span(r) else { return };
        for y in y0..y1 {
            let row = (y * self.w + x0) * 4..(y * self.w + x1) * 4;
            self.px[row].fill(0);
        }
    }

    /// The whole pixels that `r` touches, clipped to the canvas.
    fn span(&self, r: Rect) -> Option<(usize, usize, usize, usize)> {
        let x0 = r.x.floor().max(0.0) as usize;
        let y0 = r.y.floor().max(0.0) as usize;
        let x1 = (r.max_x().ceil().max(0.0) as usize).min(self.w);
        let y1 = (r.max_y().ceil().max(0.0) as usize).min(self.h);
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
    }

    fn blend(&mut self, x: usize, y: usize, color: Rgb, a: f64) {
        if a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * self.w + x) * 4;
        let keep = 1.0 - a;
        let px = &mut self.px[i..i + 4];
        px[0] = (f64::from(color[2]) * a + f64::from(px[0]) * keep).round().min(255.0) as u8;
        px[1] = (f64::from(color[1]) * a + f64::from(px[1]) * keep).round().min(255.0) as u8;
        px[2] = (f64::from(color[0]) * a + f64::from(px[2]) * keep).round().min(255.0) as u8;
        px[3] = (255.0 * a + f64::from(px[3]) * keep).round().min(255.0) as u8;
    }

    /// Paints `cover(x, y)` (from 0 to 1, at the center of each pixel) inside `r`.
    fn fill(&mut self, r: Rect, color: Rgb, alpha: f64, cover: impl Fn(f64, f64) -> f64) {
        if alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.span(r) else { return };
        for y in y0..y1 {
            for x in x0..x1 {
                let c = cover(x as f64 + 0.5, y as f64 + 0.5);
                if c > 0.0 {
                    self.blend(x, y, color, c.min(1.0) * alpha);
                }
            }
        }
    }

    fn ring(&mut self, c: Point, r: f64, w: f64, color: Rgb, alpha: f64) {
        let pad = r + w / 2.0 + 1.0;
        self.fill(around(c, pad), color, alpha, |x, y| (w / 2.0 + 0.5 - ((x - c.x).hypot(y - c.y) - r).abs()).clamp(0.0, 1.0));
    }

    fn disc(&mut self, c: Point, r: f64, color: Rgb, alpha: f64) {
        self.fill(around(c, r + 1.0), color, alpha, |x, y| (r + 0.5 - (x - c.x).hypot(y - c.y)).clamp(0.0, 1.0));
    }

    fn line(&mut self, a: Point, b: Point, w: f64, color: Rgb, alpha: f64) {
        let bounds = Prim::Line { a, b, w, color, alpha }.bounds();
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = (dx * dx + dy * dy).max(1e-9);
        self.fill(bounds, color, alpha, |x, y| {
            let t = (((x - a.x) * dx + (y - a.y) * dy) / len2).clamp(0.0, 1.0);
            let d = (x - (a.x + t * dx)).hypot(y - (a.y + t * dy));
            (w / 2.0 + 0.5 - d).clamp(0.0, 1.0)
        });
    }

    /// A continuous stroke: each pixel, once, with whatever covers it most.
    fn path(&mut self, pts: &[Point], w: f64, color: Rgb, alpha: f64) {
        if pts.len() < 2 || alpha <= 0.0 {
            return;
        }
        let bounds = points_bounds(pts, w / 2.0 + 1.0);
        let Some((x0, y0, x1, y1)) = self.span(bounds) else { return };
        let (bw, bh) = (x1 - x0, y1 - y0);
        let mut cover = vec![0.0f32; bw * bh];
        for s in pts.windows(2) {
            let Some((sx0, sy0, sx1, sy1)) = self.span(points_bounds(s, w / 2.0 + 1.0)) else { continue };
            let (a, b) = (s[0], s[1]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len2 = (dx * dx + dy * dy).max(1e-9);
            for y in sy0.max(y0)..sy1.min(y1) {
                for x in sx0.max(x0)..sx1.min(x1) {
                    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                    let t = (((px - a.x) * dx + (py - a.y) * dy) / len2).clamp(0.0, 1.0);
                    let d = (px - (a.x + t * dx)).hypot(py - (a.y + t * dy));
                    let c = (w / 2.0 + 0.5 - d).clamp(0.0, 1.0) as f32;
                    let cell = &mut cover[(y - y0) * bw + x - x0];
                    *cell = cell.max(c);
                }
            }
        }
        for y in 0..bh {
            for x in 0..bw {
                let c = cover[y * bw + x];
                if c > 0.0 {
                    self.blend(x0 + x, y0 + y, color, f64::from(c) * alpha);
                }
            }
        }
    }

    /// A convex polygon, in any direction.
    fn poly(&mut self, pts: &[Point], color: Rgb, alpha: f64) {
        if pts.len() < 3 {
            return;
        }
        let area: f64 = (0..pts.len()).map(|i| {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            p.x * q.y - q.x * p.y
        }).sum();
        let sign = if area >= 0.0 { 1.0 } else { -1.0 };
        let bounds = Prim::Poly { pts: pts.to_vec(), color, alpha }.bounds();
        self.fill(bounds, color, alpha, |x, y| {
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
    fn panel(&mut self, r: Rect, radius: f64, stroke: Option<f64>, color: Rgb, alpha: f64) {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (hx, hy) = (r.w / 2.0 - radius, r.h / 2.0 - radius);
        let pad = stroke.map_or(1.0, |w| w / 2.0 + 1.0);
        self.fill(r.inset(-pad), color, alpha, |x, y| {
            let (qx, qy) = ((x - cx).abs() - hx, (y - cy).abs() - hy);
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
            match stroke {
                Some(w) => (w / 2.0 + 0.5 - d.abs()).clamp(0.0, 1.0),
                None => (0.5 - d).clamp(0.0, 1.0),
            }
        });
    }

    fn text(&mut self, font: &FontVec, em: f64, at: Point, text: &str, color: Rgb, alpha: f64) {
        let scale = px_scale(font, em as f32);
        let scaled = font.as_scaled(scale);
        let mut x = at.x as f32;
        let mut prev = None;
        for c in text.chars() {
            let id = scaled.glyph_id(c);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            let glyph = id.with_scale_and_position(scale, point(x, at.y as f32));
            x += scaled.h_advance(id);
            prev = Some(id);
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cover| {
                let (px, py) = (b.min.x as i64 + i64::from(gx), b.min.y as i64 + i64::from(gy));
                if px >= 0 && py >= 0 && (px as usize) < self.w && (py as usize) < self.h {
                    self.blend(px as usize, py as usize, color, f64::from(cover) * alpha);
                }
            });
        }
    }

    /// The color and opacity of a pixel, without premultiplying: for the tests.
    #[cfg(test)]
    fn at(&self, x: usize, y: usize) -> (Rgb, u8) {
        let i = (y * self.w + x) * 4;
        let a = self.px[i + 3];
        if a == 0 {
            return ([0, 0, 0], 0);
        }
        let un = |v: u8| ((f64::from(v) * 255.0 / f64::from(a)).round().min(255.0)) as u8;
        ([un(self.px[i + 2]), un(self.px[i + 1]), un(self.px[i])], a)
    }
}

/// For the overlay test: how many pixels of `frame` are the red of the marks and were not in `before`. Only counts:
/// the image is not saved or leaves here.
pub fn red_pixels(frame: &crate::core::screen::Bgra, before: &crate::core::screen::Bgra) -> usize {
    let red = |px: &[u8]| px[2] > 190 && px[1] < 120 && px[0] < 120;
    if frame.width != before.width || frame.height != before.height {
        return frame.data.chunks_exact(4).filter(|p| red(p)).count();
    }
    frame.data.chunks_exact(4).zip(before.data.chunks_exact(4)).filter(|(a, b)| red(a) && !red(b)).count()
}

/// Where the new red falls in the image (the mean of its pixels, in image pixels): to see that a mark appears where
/// the app thinks it is, the same count used to place the model's clicks.
pub fn red_center(frame: &crate::core::screen::Bgra, before: &crate::core::screen::Bgra) -> Option<Point> {
    let red = |px: &[u8]| px[2] > 190 && px[1] < 120 && px[0] < 120;
    if frame.width != before.width || frame.height != before.height {
        return None;
    }
    let width = frame.width as usize;
    let (mut n, mut sx, mut sy) = (0usize, 0.0, 0.0);
    for (i, (a, b)) in frame.data.chunks_exact(4).zip(before.data.chunks_exact(4)).enumerate() {
        if red(a) && !red(b) {
            n += 1;
            sx += (i % width) as f64 + 0.5;
            sy += (i / width) as f64 + 0.5;
        }
    }
    (n > 0).then(|| Point::new(sx / n as f64, sy / n as f64))
}

/// The overlay test mark: a large red circle, already whole, outside the center of `display` (in the center, a scale
/// deviation would not be visible). Also returns its center.
pub fn probe_mark(display: Rect) -> (Vec<Shown>, Point) {
    let center = Point::new(display.x + display.w * 0.3, display.y + display.h * 0.4);
    let shape = Shape::Circle { center, r: (display.h / 6.0).max(60.0) };
    let drawn_at = crate::core::clock::now_ms() - 10_000.0;
    let mark = Mark { id: 1, shape, drawn_at, name: None, lit: Lit::Off, struck_at: None, kept: false };
    (vec![Shown { mark, fade_at: None }], center)
}

/// How far the red is from where the app thinks the mark is, in image pixels, with one decimal.
pub fn probe_offset(seen: Option<Point>, expected: Point) -> Option<[f64; 2]> {
    let round = |v: f64| (v * 10.0).round() / 10.0;
    seen.map(|p| [round(p.x - expected.x), round(p.y - expected.y)])
}

/// The offsets of each time, for the report: `offset_x=[…] offset_y=[…]` (`null` if nothing red was seen).
pub fn offsets(list: &[Option<[f64; 2]>]) -> String {
    let part = |i: usize| list.iter().map(|o| o.map_or("null".to_string(), |v| format!("{:.1}", v[i]))).collect::<Vec<_>>().join(", ");
    format!("offset_x=[{}] offset_y=[{}]", part(0), part(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::marks::Mark;

    fn shown(shape: Shape) -> Shown {
        Shown { mark: Mark { id: 1, shape, drawn_at: 0.0, name: None, lit: Lit::Off, struck_at: None, kept: false }, fade_at: None }
    }

    /// With the usual pen: the settings of this moment are the ones of whatever other test runs meanwhile.
    fn plan(marks: &[Shown], fonts: &Fonts, now: f64, place: impl Fn(Point) -> Where) -> Drawing {
        plan_with(Pen::default(), marks, fonts, now, place)
    }

    fn mark_bounds(marks: &[Shown], fonts: &Fonts, place: Where) -> Vec<Rect> {
        bounds_with(Pen::default(), marks, fonts, place)
    }

    /// The mark painted in `now` on a 1280×720 canvas with the whole monitor.
    fn painted(mark: Shown, now: f64, fonts: &Fonts) -> Canvas {
        with_pen(Pen::default(), mark, now, fonts)
    }

    fn with_pen(pen: Pen, mark: Shown, now: f64, fonts: &Fonts) -> Canvas {
        let d = plan_with(pen, &[mark], fonts, now, |_| monitor());
        let mut c = Canvas::new(1280, 720);
        d.paint(&mut c, fonts, Point::new(0.0, 0.0), 1.0);
        c
    }

    #[test]
    fn the_pen_of_the_settings_draws_and_never_covers_what_it_surrounds() {
        let Some(fonts) = fonts() else { return };
        let blue = Pen { color: [23, 135, 255], width: 9.0 };
        let circle = shown(Shape::Circle { center: Point::new(200.0, 200.0), r: 40.0 });
        let frame = shown(Shape::Box(Rect::new(100.0, 100.0, 80.0, 40.0)));
        for (mark, inside, on, beyond) in [(circle, 237, 243, 250), (frame, 177, 183, 190)] {
            let y = if inside == 237 { 200 } else { 120 };
            let (usual, thick) = (painted(mark.clone(), 1000.0, &fonts), with_pen(blue, mark.clone(), 1000.0, &fonts));
            assert_eq!((thick.at(on, y), usual.at(on, y).0), ((blue.color, 255), HALO), "{:?}", mark.mark.shape);
            assert!((inside - 20..=inside).all(|x| usual.at(x, y) == thick.at(x, y)), "what is inside is seen the same");
            assert_eq!((usual.at(beyond, y).1, thick.at(beyond, y).1), (0, 0));
            // Also while it is being drawn.
            let half = with_pen(blue, mark, 200.0, &fonts);
            assert!(count(&half, |rgb, a| rgb == blue.color && a == 255) > 100);
        }
    }

    #[test]
    fn a_thick_arrow_still_has_its_head_and_a_thick_point_its_dot() {
        let Some(fonts) = fonts() else { return };
        for width in [2.0, 3.5, 6.0, 11.0] {
            let pen = Pen { width, ..Pen::default() };
            let arrow = with_pen(pen, shown(Shape::Arrow { from: Point::new(100.0, 300.0), to: Point::new(400.0, 300.0) }), 1000.0, &fonts);
            let tall = |x: usize| (0..720).filter(|y| arrow.at(x, *y) == (ACCENT, 255)).count();
            let head = (300..400).map(tall).max().unwrap();
            assert!(head as f64 > 2.2 * tall(200) as f64, "{width}: head {head}, shaft {}", tall(200));
            let point = with_pen(pen, shown(Shape::Point { at: Point::new(400.0, 300.0), label: None }), 1000.0, &fonts);
            assert_eq!(point.at(400, 300), (ACCENT, 255));
            // Between the dot and the ring there is something of what is below.
            assert!((400..440).any(|x| point.at(x, 300).1 == 0 && (x..440).any(|x| point.at(x, 300) == (ACCENT, 255))), "{width}");
        }
    }

    #[test]
    fn a_cross_is_always_red_a_check_green_and_a_number_can_be_read() {
        let Some(fonts) = fonts() else { return };
        let yellow = Pen { color: [255, 196, 0], width: 6.0 };
        let at = Point::new(300.0, 100.0);
        assert_eq!(with_pen(yellow, shown(Shape::Cross { at }), 10_000.0, &fonts).at(300, 100).0, ACCENT);
        let check = with_pen(yellow, shown(Shape::Check { at }), 10_000.0, &fonts);
        assert!(count(&check, |rgb, a| rgb == GREEN && a == 255) > 30 && count(&check, |rgb, _| rgb == yellow.color) == 0);
        let step = shown(Shape::Step { at, n: 1, text: None });
        let number = |pen: Pen, color: Rgb| count(&with_pen(pen, step.clone(), 10_000.0, &fonts), |rgb, a| rgb == color && a == 255);
        assert!(number(yellow, INK) > 10 && number(yellow, TEXT) == 0);
        assert!(number(Pen::default(), TEXT) > 10 && number(Pen::default(), INK) == 0);
    }

    fn count(c: &Canvas, pick: impl Fn(Rgb, u8) -> bool) -> usize {
        (0..c.w * c.h).filter(|i| { let (rgb, a) = c.at(i % c.w, i / c.w); pick(rgb, a) }).count()
    }

    fn text_pixels(c: &Canvas) -> usize {
        count(c, |[r, g, b], a| a > 200 && r > 180 && g > 180 && b > 180)
    }

    #[test]
    fn a_card_types_itself_and_stays_on_the_monitor() {
        let Some(fonts) = fonts() else { return };
        let card = shown(Shape::Card { at: Point::new(1200.0, 700.0), text: "Letra\nHold on when the lights burn low\nLet go".into() });
        let half = painted(card.clone(), card.mark.shape.anim_ms() / 4.0, &fonts);
        let full = painted(card.clone(), 10_000.0, &fonts);
        assert!(text_pixels(&half) < text_pixels(&full) / 2, "{} {}", text_pixels(&half), text_pixels(&full));
        // Near the corner, it goes inside.
        let d = plan(&[card], &fonts, 10_000.0, |_| monitor());
        let b = d.bounds.unwrap();
        assert!(b.max_x() <= 1281.0 && b.max_y() <= 721.0, "{b:?}");
    }

    #[test]
    fn strokes_draw_themselves() {
        let Some(fonts) = fonts() else { return };
        let circle = shown(Shape::Circle { center: Point::new(600.0, 300.0), r: 60.0 });
        // A quarter of the time, the stroke goes to the right: to the left there is still nothing.
        let early = painted(circle.clone(), 80.0, &fonts);
        assert_eq!(early.at(540, 300).1, 0);
        assert!(painted(circle, 10_000.0, &fonts).at(540, 300).1 > 200);
    }

    #[test]
    fn a_word_has_its_tick_and_lights_up_cyan() {
        let Some(fonts) = fonts() else { return };
        let mut word = shown(Shape::Word { at: Point::new(400.0, 300.0), text: "Hold".into() });
        let off = painted(word.clone(), 10_000.0, &fonts);
        // The little line, right at its x, on top of the word.
        assert!(off.at(400, 293).1 > 200 && off.at(400, 293).0[2] > 180, "{:?}", off.at(400, 293));
        let cyan = |[r, g, b]: Rgb, a: u8| a > 230 && r < 110 && g > 170 && b > 200;
        word.mark.lit = Lit::Now(9_000.0);
        let on = painted(word, 10_000.0, &fonts);
        assert!(count(&on, cyan) > 3 * count(&off, cyan), "{} {}", count(&on, cyan), count(&off, cyan));
    }

    #[test]
    fn a_step_a_check_a_cross_and_a_struck_pill() {
        let Some(fonts) = fonts() else { return };
        let step = painted(shown(Shape::Step { at: Point::new(100.0, 100.0), n: 2, text: Some("Abre".into()) }), 10_000.0, &fonts);
        assert_eq!(step.at(100 - 10, 100).0, ACCENT);
        assert!(step.at(100 + 40, 100).1 > 200, "the pill goes to the right");
        let green = |[r, g, _]: Rgb, a: u8| a > 200 && g > 180 && r < 100;
        let check = painted(shown(Shape::Check { at: Point::new(300.0, 100.0) }), 10_000.0, &fonts);
        assert!(count(&check, green) > 30);
        let cross = painted(shown(Shape::Cross { at: Point::new(300.0, 100.0) }), 10_000.0, &fonts);
        assert_eq!(cross.at(300, 100).0, ACCENT);
        let mut pill = shown(Shape::Pill { at: Point::new(500.0, 100.0), text: "Exportar".into() });
        let before = painted(pill.clone(), 10_000.0, &fonts);
        pill.mark.struck_at = Some(0.0);
        let after = painted(pill, 10_000.0, &fonts);
        assert!(count(&after, green) > count(&before, green) + 50);
        assert!(text_pixels(&after) < text_pixels(&before));
    }

    #[test]
    fn strokes_go_under_the_text_boxes() {
        let Some(fonts) = fonts() else { return };
        let word = shown(Shape::Word { at: Point::new(400.0, 300.0), text: "Hold".into() });
        let arrow = shown(Shape::Arrow { from: Point::new(380.0, 360.0), to: Point::new(440.0, 280.0) });
        let both = plan(&[word.clone(), arrow], &fonts, 10_000.0, |_| monitor());
        let mut c = Canvas::new(800, 600);
        both.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        // In the middle of the word the word wins, even if the arrow was drawn later.
        let mut alone = Canvas::new(800, 600);
        plan(&[word], &fonts, 10_000.0, |_| monitor()).paint(&mut alone, &fonts, Point::new(0.0, 0.0), 1.0);
        let inside = (405..430).filter(|&x| alone.at(x, 312).1 > 0).count();
        let same = (405..430).filter(|&x| alone.at(x, 312).1 > 0 && c.at(x, 312).0 != ACCENT).count();
        assert!(inside > 10 && same == inside, "{same} de {inside}");
    }

    #[test]
    fn pills_move_out_of_each_others_way() {
        let Some(fonts) = fonts() else { return };
        let pill = |x, y| shown(Shape::Pill { at: Point::new(x, y), text: "Start when the line gets here".into() });
        let now = shown(Shape::Now { at: Point::new(120.0, 85.0), text: "AHORA".into() });
        let marks = [pill(60.0, 100.0), now];
        let b = mark_bounds(&marks, &fonts, monitor());
        assert!(b[0].intersection(&b[1]).is_none(), "{b:?}");
        // It goes up, which is what moves the least, and what does not collide stays where the model put it.
        assert!(b[1].y < 85.0, "{b:?}");
        assert_eq!(mark_bounds(&[pill(60.0, 100.0), pill(700.0, 100.0)], &fonts, monitor())[1].y.round(), b[0].y.round());
    }

    #[test]
    fn mark_bounds_cover_the_whole_mark_even_while_it_is_being_drawn() {
        let Some(fonts) = fonts() else { return };
        let card = shown(Shape::Card { at: Point::new(100.0, 100.0), text: "Title\na long test line of text".into() });
        let full = plan(std::slice::from_ref(&card), &fonts, 10_000.0, |_| monitor()).bounds.unwrap();
        let b = mark_bounds(&[card], &fonts, monitor());
        assert_eq!(b, vec![full]);
    }

    fn fonts() -> Option<Fonts> {
        Fonts::load().ok()
    }

    fn monitor() -> Where {
        Where { monitor: Rect::new(0.0, 0.0, 800.0, 600.0), pt: 1.0 }
    }

    #[test]
    fn a_circle_is_a_red_ring_with_a_dark_edge_and_nothing_inside() {
        let Some(fonts) = fonts() else { return };
        let d = plan(&[shown(Shape::Circle { center: Point::new(100.0, 100.0), r: 40.0 })], &fonts, 1000.0, |_| monitor());
        let b = d.bounds.unwrap();
        // The ring, its stroke and its border: 40 + 3.5/2 + 1.5 + 1.
        assert!((b.x - (100.0 - 40.0 - 1.75 - 1.5 - 1.0)).abs() < 0.01, "{b:?}");
        let mut c = Canvas::new(200, 200);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        let (rgb, a) = c.at(140, 100);
        assert_eq!((rgb, a), (ACCENT, 255));
        // The dark border, outside the stroke (which ends at 141.75).
        let (rgb, a) = c.at(142, 100);
        assert!(rgb[0] < 60 && a > 60, "{rgb:?} {a}");
        assert_eq!(c.at(100, 100).1, 0);
        assert_eq!(c.at(10, 10).1, 0);
    }

    #[test]
    fn the_canvas_can_be_somewhere_else_and_denser() {
        let Some(fonts) = fonts() else { return };
        // A 2x monitor starting at (1920, 0): the same ring, in canvas pixels.
        let d = plan(&[shown(Shape::Circle { center: Point::new(2020.0, 100.0), r: 40.0 })], &fonts, 1000.0, |_| monitor());
        let mut c = Canvas::new(400, 400);
        d.paint(&mut c, &fonts, Point::new(1920.0, 0.0), 2.0);
        assert_eq!(c.at(280, 200), (ACCENT, 255));
        assert_eq!(c.at(200, 200).1, 0);
    }

    #[test]
    fn what_fades_is_drawn_lighter_and_what_is_gone_is_not_drawn() {
        let Some(fonts) = fonts() else { return };
        let mut s = shown(Shape::Box(Rect::new(20.0, 20.0, 100.0, 50.0)));
        s.fade_at = Some(1000.0);
        let half = plan(&[s.clone()], &fonts, 1000.0 + crate::core::marks::FADE_MS / 2.0, |_| monitor());
        let mut c = Canvas::new(200, 200);
        half.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        // At half opacity, the stroke and its border: 0.5 + 0.45 × 0.5 × 0.5.
        let (_, a) = c.at(20, 45);
        assert!((150..=162).contains(&a), "{a}");
        let gone = plan(&[s], &fonts, 1000.0 + crate::core::marks::FADE_MS, |_| monitor());
        assert!(gone.is_empty() && gone.bounds.is_none());
    }

    #[test]
    fn a_highlight_lets_the_text_below_show() {
        let Some(fonts) = fonts() else { return };
        let d = plan(&[shown(Shape::Highlight(Rect::new(10.0, 10.0, 100.0, 20.0)))], &fonts, 1000.0, |_| monitor());
        let mut c = Canvas::new(200, 100);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        let (rgb, a) = c.at(50, 20);
        assert_eq!(rgb, MARKER);
        assert!((100..=115).contains(&a), "{a}");
    }

    #[test]
    fn an_arrow_ends_in_a_point_at_its_target() {
        let Some(fonts) = fonts() else { return };
        let d = plan(&[shown(Shape::Arrow { from: Point::new(10.0, 50.0), to: Point::new(150.0, 50.0) })], &fonts, 1000.0, |_| monitor());
        let mut c = Canvas::new(200, 100);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        assert_eq!(c.at(60, 50).0, ACCENT);
        // The tip is wider than the shaft.
        assert!(c.at(138, 54).1 > 200 && c.at(60, 54).1 < 100, "{:?} {:?}", c.at(138, 54), c.at(60, 54));
        assert_eq!(c.at(170, 50).1, 0);
    }

    #[test]
    fn a_point_has_its_label_beside_it_and_inside_the_monitor() {
        let Some(fonts) = fonts() else { return };
        let label = Shape::Point { at: Point::new(100.0, 100.0), label: Some("Precio".into()) };
        let d = plan(&[shown(label)], &fonts, 1000.0, |_| monitor());
        let b = d.bounds.unwrap();
        // To the right of the ring.
        assert!(b.max_x() > 100.0 + RING + GAP + 30.0, "{b:?}");
        let mut c = Canvas::new(400, 300);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        let dark = (130..b.max_x() as usize).filter(|x| c.at(*x, 100).0 == PANEL).count();
        let light = (130..b.max_x() as usize).filter(|x| c.at(*x, 100).0[0] > 200 && c.at(*x, 100).0[1] > 200).count();
        assert!(dark > 5 && light > 0, "dark {dark} light {light}");
        // Near the right edge, the label moves to the left.
        let edge = Shape::Point { at: Point::new(790.0, 300.0), label: Some("Precio".into()) };
        let d = plan(&[shown(edge)], &fonts, 1000.0, |_| monitor());
        assert!(d.bounds.unwrap().max_x() <= 800.0 + RING + STROKE + 2.0 * HALO_W + 1.0, "{:?}", d.bounds);
    }

    #[test]
    fn a_callout_fits_its_text_and_stays_on_the_monitor() {
        let Some(fonts) = fonts() else { return };
        let text = "Call John tomorrow before ten about the new contract for the office";
        let d = plan(&[shown(Shape::Callout { at: Point::new(30.0, 20.0), text: text.into() })], &fonts, 1000.0, |_| monitor());
        let b = d.bounds.unwrap();
        // It does not fit above: it goes below, and long text wraps to multiple lines.
        assert!(b.y >= 0.0 && b.max_y() > 20.0 + 14.0 + 2.0 * CALLOUT_EM * LINE_H, "{b:?}");
        assert!(b.w <= CALLOUT_W + 2.0 * PAD_X + 60.0, "{b:?}");
    }

    /// The layer test count: the red of the test circle, painted as the layer paints it (a canvas of its footprint,
    /// in place), lands in its center. If the test on a machine yields something else, it is not the drawing.
    #[test]
    fn the_probe_circle_is_red_around_its_center() {
        use crate::core::screen::Bgra;
        let Some(fonts) = fonts() else { return };
        let display = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let (marks, center) = probe_mark(display);
        let d = plan(&marks, &fonts, crate::core::clock::now_ms(), |_| Where { monitor: display, pt: 1.0 });
        let b = d.bounds.unwrap();
        let (x0, y0) = (b.x.floor(), b.y.floor());
        let mut c = Canvas::new((b.max_x().ceil() - x0) as usize, (b.max_y().ceil() - y0) as usize);
        d.paint(&mut c, &fonts, Point::new(x0, y0), 1.0);
        // In a monitor image, over black (the canvas is premultiplied BGRA, as the compositor composites it).
        let mut data = vec![0u8; 1280 * 720 * 4];
        for y in 0..c.h {
            for x in 0..c.w {
                let (to, from) = (((y + y0 as usize) * 1280 + x + x0 as usize) * 4, (y * c.w + x) * 4);
                data[to..to + 4].copy_from_slice(&c.px[from..from + 4]);
            }
        }
        let seen = red_center(&Bgra::new(1280, 720, data), &Bgra::new(1280, 720, vec![0u8; 1280 * 720 * 4])).unwrap();
        assert!((seen.x - center.x).abs() < 0.2 && (seen.y - center.y).abs() < 0.2, "{seen:?} {center:?}");
    }
}
