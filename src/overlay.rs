//! The drawn marks: rings, lines, arrows, rounded rectangles, and text on a premultiplied BGRA canvas, the same on
//! every system. Each one puts it on the screen: a layered window (Windows), a Wayland layer (Linux) or a panel (macOS).
//!
//! Everything is placed in desktop units (physical pixels on Windows, logical ones on Linux, points on macOS) and painted in canvas pixels.
//! Sizes are in points: `pt` says how many desktop units one measures on the mark's monitor.

mod canvas;
mod layout;
mod prim;

use ab_glyph::{Font, FontVec, ScaleFont};

pub use canvas::Canvas;
use canvas::{Glyphs, px_scale};
pub use layout::Where;
use layout::{BEAT, Taken, layer, layout};
use prim::{Prim, merged};

use crate::core::geometry::{Point, Rect};
use crate::core::marks::{APPEAR_MS, Cover, Mark, Shape, Shown};
use crate::core::pen::Pen;
use crate::core::style::Anim;

/// While something moves, there is another image of it each time this passes.
pub const FRAME_MS: f64 = 16.0;

/// How long it is from an image that took `took` ms to the next one: a heavy drawing leaves the computer half of the time.
pub fn pace(took: f64) -> f64 {
    FRAME_MS.max(2.0 * took)
}

pub struct Fonts {
    regular: FontVec,
    bold: FontVec,
    /// The letters that have already been worked out.
    glyphs: Glyphs,
}

impl Fonts {
    fn new(regular: FontVec, bold: FontVec) -> Fonts {
        Fonts { regular, bold, glyphs: Glyphs::default() }
    }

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
        Ok(Fonts::new(regular, bold))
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
        Ok(Fonts::new(regular, bold))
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
        Ok(Fonts::new(regular, bold))
    }

    fn font(&self, bold: bool) -> &FontVec {
        if bold { &self.bold } else { &self.regular }
    }

    /// Words like those of any page, for the tests. `at`: the left of the line that they stand on.
    #[cfg(test)]
    pub fn say(&self, canvas: &mut Canvas<&mut [u8]>, em: f64, at: Point, text: &str, color: [u8; 3]) {
        canvas.text(self.font(false), false, &self.glyphs, em, at, text, color, 1.0);
    }
}

#[cfg(test)]
thread_local! {
    /// How many letters have been measured on this thread, for the tests of what it costs: the time depends on the computer.
    static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn measure(font: &FontVec, em: f64, text: &str) -> f64 {
    #[cfg(test)]
    MEASURED.set(MEASURED.get() + text.chars().count());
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
    // Up to where it fits alone, and from there back: it can be a whole page.
    let scaled = font.as_scaled(px_scale(font, em as f32));
    let mut long = 0.0;
    let fits = text.char_indices().find(|(_, c)| {
        long += f64::from(scaled.h_advance(scaled.glyph_id(*c)));
        long > width + em
    });
    let mut out: String = text[..fits.map_or(text.len(), |(at, c)| at + c.len_utf8())].to_string();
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

/// What the marks occupy on the desktop, whole and in any of the moments of their animation: what the guide watcher ignores.
pub fn mark_bounds(marks: &[Shown], fonts: &Fonts, place: Where) -> Vec<Rect> {
    let mut taken = Taken::default();
    let mut out: Vec<Rect> = marks
        .iter()
        .filter(|shown| !shown.mark.away)
        .filter_map(|shown| {
            let mut shown = shown.clone();
            // The dashes that advance are at any place of their line.
            shown.mark.style.anim.take_if(|anim| *anim == Anim::March);
            let mark = &shown.mark;
            let done = mark.drawn_at + mark.anim_ms() + 1.0;
            let prims = taken.place(&mark.shape, layout(&shown, fonts, &place, done), &place);
            let beat = if mark.style.beat().is_some() { BEAT * place.pt } else { 0.0 };
            let still = prims.iter().map(Prim::bounds).reduce(Rect::union)?.inset(-beat);
            // One that goes along a path takes up all of it, wherever it is now.
            ways(mark).into_iter().map(|by| Rect::new(still.x + by.x, still.y + by.y, still.w, still.h)).reduce(Rect::union)
        })
        .collect();
    // Of a spotlight, the dark: what it always lets see can be looked at.
    let is_spotlight = |s: &&Shown| !s.mark.away && matches!(s.mark.shape, Shape::Spotlight(_));
    let always = |s: &Shown| {
        let r = s.mark.shape.subject();
        let places = ways(&s.mark).into_iter().map(|by| Rect::new(r.x + by.x, r.y + by.y, r.w, r.h));
        places.map(Some).reduce(|a, b| a?.intersection(&b?)).flatten()
    };
    let holes: Vec<Option<Rect>> = marks.iter().filter(is_spotlight).map(always).collect();
    if holes.iter().any(Option::is_none) {
        out.push(place.monitor);
    } else if let Some(all) = holes.into_iter().flatten().reduce(Rect::union) {
        let (m, a) = (place.monitor, all.inset(-6.0 * place.pt));
        out.push(Rect::new(m.x, m.y, m.w, (a.y - m.y).max(0.0)));
        out.push(Rect::new(m.x, a.max_y(), m.w, (m.max_y() - a.max_y()).max(0.0)));
        out.push(Rect::new(m.x, m.y, (a.x - m.x).max(0.0), m.h));
        out.push(Rect::new(a.max_x(), m.y, (m.max_x() - a.max_x()).max(0.0), m.h));
    }
    out
}

/// How far from where it was drawn a mark is at each corner of its path. Without a path, how far the page has taken it.
fn ways(mark: &Mark) -> Vec<Point> {
    let (from, moved) = (mark.shape.anchor(), mark.moved);
    match &mark.glide {
        Some(glide) => glide.path.iter().map(|p| Point::new(moved.x + p.x - from.x, moved.y + p.y - from.y)).collect(),
        None => vec![moved],
    }
}

/// What some marks cover of an `area` at `now`, or once they are drawn if they are not yet, with `per` pixels in each unit of the
/// desktop.
pub fn cover(marks: &[Shown], fonts: &Fonts, place: Where, area: Rect, per: f64, now: f64) -> Cover {
    let (across, down) = ((area.w * per).ceil().max(0.0) as usize, (area.h * per).ceil().max(0.0) as usize);
    let mut canvas = Canvas::new(across, down);
    let drawn = |mark: &Mark| now.max(mark.drawn_at + mark.anim_ms().max(APPEAR_MS) + 1.0);
    let whole = |shown: &Shown| {
        let mut mark = shown.mark.clone();
        if drawn(&mark) > now {
            // It is where it is now, and its dashes go by all along its line.
            (mark.moved, mark.glide) = (mark.offset(now), None);
            if mark.style.march().is_some() {
                (mark.style.anim, mark.style.time) = (None, None);
            }
        }
        Shown { mark, fade_at: None, ..shown.clone() }
    };
    // All of them together, as they are painted: one can move another one aside, and two spotlights are a single dark.
    let marks: Vec<Shown> = marks.iter().map(whole).collect();
    plan_at(&marks, fonts, drawn, |_| place).paint(&mut canvas, fonts, Point::new(area.x, area.y), per);
    Cover { area, px: canvas.px, across }
}

/// The area of a spotlight, where it is now.
fn lit_area(shown: &Shown, now: f64) -> Option<Rect> {
    match shown.mark.placed(now) {
        Shape::Spotlight(r) => Some(r),
        _ => None,
    }
}

/// The whole pixels that `r`, a piece of the desktop, touches in a canvas of `size` whose pixel (0, 0) is `origin`: where they
/// start, and how many. None if it does not touch any.
pub fn pixels(r: &Rect, origin: Point, ppu: f64, size: (usize, usize)) -> Option<(usize, usize, usize, usize)> {
    let from = |v: f64, most: usize| (v.floor().max(0.0) as usize).min(most);
    let to = |v: f64, most: usize| (v.ceil().max(0.0) as usize).min(most);
    let (x0, y0) = (from((r.x - origin.x) * ppu, size.0), from((r.y - origin.y) * ppu, size.1));
    let (x1, y1) = (to((r.max_x() - origin.x) * ppu, size.0), to((r.max_y() - origin.y) * ppu, size.1));
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// A mark, placed.
#[derive(Clone, Debug)]
struct Placed {
    id: u64,
    layer: u8,
    prims: Vec<Prim>,
    opacity: f64,
}

/// The marks of a moment, placed: what is painted for each, with its opacity, and what they occupy together.
#[derive(Clone, Debug, Default)]
pub struct Drawing {
    marks: Vec<Placed>,
    pub bounds: Option<Rect>,
}

/// Places the marks visible in `now`. `place` gives, for each one's position, its monitor and scale.
pub fn plan(marks: &[Shown], fonts: &Fonts, now: f64, place: impl Fn(Point) -> Where) -> Drawing {
    plan_at(marks, fonts, |_| now, place)
}

/// The same, with the moment of each one.
fn plan_at(marks: &[Shown], fonts: &Fonts, when: impl Fn(&Mark) -> f64, place: impl Fn(Point) -> Where) -> Drawing {
    let mut out: Vec<Placed> = Vec::new();
    let mut taken = Taken::default();
    // The spotlights of each monitor make a single dark, with a hole for each one.
    let mut darks: Vec<(Where, u64, f64, Vec<(Rect, f64)>)> = Vec::new();
    for shown in marks {
        let mark = &shown.mark;
        let now = when(mark);
        let opacity = shown.opacity(now);
        if opacity <= 0.0 {
            continue;
        }
        let w = place(shown.home);
        if let Some(area) = lit_area(shown, now) {
            match darks.iter_mut().find(|d| d.0 == w) {
                Some(dark) => {
                    dark.2 = dark.2.max(opacity);
                    dark.3.push((area, opacity));
                }
                None => darks.push((w, mark.id, opacity, vec![(area, opacity)])),
            }
            continue;
        }
        let mut prims = taken.place(&mark.shape, layout(shown, fonts, &w, now), &w);
        // Where it goes with the page, once everything is in its place: the boxes do not jump around while it moves.
        let by = mark.offset(now);
        if by != Point::new(0.0, 0.0) {
            prims = prims.into_iter().map(|p| p.shifted(by)).collect();
        }
        out.push(Placed { id: mark.id, layer: layer(&mark.shape), prims, opacity });
    }
    for (w, id, opacity, areas) in darks {
        let holes = areas.into_iter().map(|(area, own)| layout::hole(area, own / opacity, w.pt)).collect();
        out.push(Placed { id, layer: 0, prims: vec![layout::shade(holes, &w)], opacity });
    }
    // Strokes below and text boxes above, so an arrow does not strike through a word; within each layer, in order.
    out.sort_by_key(|m| m.layer);
    let bounds = out.iter().flat_map(|m| &m.prims).map(Prim::bounds).reduce(Rect::union);
    Drawing { marks: out, bounds }
}

impl Drawing {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Paints on `canvas`, whose pixel (0, 0) is the desktop `origin` and which has `ppu` pixels per unit. Only
    /// touches what the marks occupy: the rest of the canvas stays as it was.
    pub fn paint<P: AsRef<[u8]> + AsMut<[u8]>>(&self, canvas: &mut Canvas<P>, fonts: &Fonts, origin: Point, ppu: f64) {
        for mark in &self.marks {
            for prim in &mark.prims {
                prim.paint(canvas, fonts, origin, ppu, mark.opacity);
            }
        }
    }

    /// The same over pixels that have `before` painted: only what is not as in it is painted again. False if `is_over` said to leave
    /// it before the end: then the canvas is neither one nor the other.
    #[allow(clippy::too_many_arguments)]
    pub fn repaint<P: AsRef<[u8]> + AsMut<[u8]>>(
        &self,
        before: &Drawing,
        canvas: &mut Canvas<P>,
        fonts: &Fonts,
        origin: Point,
        ppu: f64,
        is_over: &dyn Fn() -> bool,
    ) -> bool {
        let size = (canvas.w, canvas.h);
        let changes = self.changes(before);
        if changes.is_empty() {
            return true;
        }
        // A line that advances is hundreds of pieces, and few of them are in each place that changes.
        let pieces: Vec<(Rect, &Prim, f64)> =
            self.marks.iter().flat_map(|m| m.prims.iter().map(|p| (p.bounds(), p, m.opacity))).collect();
        for r in changes {
            let Some(place) = pixels(&r, origin, ppu, size) else { continue };
            canvas.clip_to(place);
            canvas.clear();
            // As big as the whole pixels that it touches.
            let r = r.inset(-1.0 / ppu);
            for (_, prim, opacity) in pieces.iter().filter(|(b, ..)| b.intersection(&r).is_some()) {
                if is_over() {
                    return false;
                }
                prim.paint(canvas, fonts, origin, ppu, *opacity);
            }
        }
        true
    }

    /// Where this one and `before` are not painted the same: with only that painted again, `before` becomes this one.
    pub fn changes(&self, before: &Drawing) -> Vec<Rect> {
        let mut out = Vec::new();
        let ids = |d: &Drawing, other: &Drawing| -> Vec<u64> {
            d.marks.iter().map(|m| m.id).filter(|id| other.marks.iter().any(|o| o.id == *id)).collect()
        };
        // If the ones that are in both are in another order, so is what covers what.
        let is_same_order = ids(self, before) == ids(before, self);
        let old = |id: u64| before.marks.iter().find(|m| m.id == id).filter(|_| is_same_order);
        for mark in &self.marks {
            match old(mark.id).filter(|o| o.opacity == mark.opacity) {
                Some(o) => {
                    for i in 0..mark.prims.len().max(o.prims.len()) {
                        match (mark.prims.get(i), o.prims.get(i)) {
                            (Some(a), Some(b)) => a.changes(b, &mut out),
                            (Some(only), None) | (None, Some(only)) => only.everything(&mut out),
                            (None, None) => {}
                        }
                    }
                }
                None => mark.prims.iter().for_each(|p| p.everything(&mut out)),
            }
        }
        for o in &before.marks {
            let is_kept = is_same_order && self.marks.iter().any(|m| m.id == o.id && m.opacity == o.opacity);
            if !is_kept {
                o.prims.iter().for_each(|p| p.everything(&mut out));
            }
        }
        merged(out)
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

/// The overlay test mark: a large circle, red whatever the pen of the user, already whole, outside the center of `display` (in the
/// center, a scale deviation would not be visible). Also returns its center.
pub fn probe_mark(display: Rect) -> (Vec<Shown>, Point) {
    let center = Point::new(display.x + display.w * 0.3, display.y + display.h * 0.4);
    let shape = Shape::Circle { center, r: (display.h / 6.0).max(60.0) };
    let red = Shown::plain(shape, crate::core::clock::now_ms() - 10_000.0);
    (vec![Shown { pen: Pen { color: layout::RED, ..red.pen }, ..red }], center)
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
    use super::canvas::Rgb;
    use super::layout::*;
    use super::prim::{HALO, HALO_W};
    use super::*;
    use crate::core::marks::{Join, Lit};

    fn shown(shape: Shape) -> Shown {
        Shown::plain(shape, 0.0)
    }

    /// The mark painted in `now` on a 1280×720 canvas with the whole monitor.
    fn painted(mark: Shown, now: f64, fonts: &Fonts) -> Canvas {
        with_pen(Pen::default(), mark, now, fonts)
    }

    fn with_pen(pen: Pen, mark: Shown, now: f64, fonts: &Fonts) -> Canvas {
        let d = plan(&[Shown { pen, ..mark }], fonts, now, |_| monitor());
        let mut c = Canvas::new(1280, 720);
        d.paint(&mut c, fonts, Point::new(0.0, 0.0), 1.0);
        c
    }

    #[test]
    fn the_pen_of_the_settings_draws_and_never_covers_what_it_surrounds() {
        let Some(fonts) = fonts() else { return };
        let own = Pen { color: [25, 179, 91], width: 9.0, ..Pen::default() };
        let circle = shown(Shape::Circle { center: Point::new(200.0, 200.0), r: 40.0 });
        let frame = shown(Shape::Box(Rect::new(100.0, 100.0, 80.0, 40.0)));
        for (mark, inside, on, beyond) in [(circle, 237, 243, 250), (frame, 177, 183, 190)] {
            let y = if inside == 237 { 200 } else { 120 };
            let (usual, thick) = (painted(mark.clone(), 1000.0, &fonts), with_pen(own, mark.clone(), 1000.0, &fonts));
            assert_eq!((thick.at(on, y), usual.at(on, y).0), ((own.color, 255), HALO), "{:?}", mark.mark.shape);
            assert!((inside - 20..=inside).all(|x| usual.at(x, y) == thick.at(x, y)), "what is inside is seen the same");
            assert_eq!((usual.at(beyond, y).1, thick.at(beyond, y).1), (0, 0));
            // Also while it is being drawn.
            let half = with_pen(own, mark, 200.0, &fonts);
            assert!(count(&half, |rgb, a| rgb == own.color && a == 255) > 100);
        }
    }

    #[test]
    fn a_thick_arrow_still_has_its_head_and_a_point_shows_what_it_points_at() {
        let Some(fonts) = fonts() else { return };
        for width in [2.0, 3.5, 6.0, 11.0] {
            let pen = Pen { width, ..Pen::default() };
            let arrow = with_pen(pen, shown(Shape::Arrow { from: Point::new(100.0, 300.0), to: Point::new(400.0, 300.0) }), 1000.0, &fonts);
            let tall = |x: usize| (0..720).filter(|y| arrow.at(x, *y) == (BLUE, 255)).count();
            let head = (300..400).map(tall).max().unwrap();
            assert!(head as f64 > 2.2 * tall(200) as f64, "{width}: head {head}, shaft {}", tall(200));
            let point = with_pen(pen, shown(Shape::Point { at: Point::new(400.0, 300.0), label: None }), 1000.0, &fonts);
            // What is inside of the ring is what they have to see: the drop touches it from outside, below and to the right.
            let along = |by: f64| point.at((400.0 + by).round() as usize, (300.0 + by).round() as usize);
            let (corner, drop) = (RING.max(2.5 * width) * std::f64::consts::FRAC_1_SQRT_2, POINTER.max(4.6 * width));
            assert!((-6..=6).all(|by| along(f64::from(by)).1 == 0), "{width}");
            assert_eq!(along(-corner), (BLUE, 255), "{width}");
            assert!(along(corner + 1.0).1 > 200 && along(corner + 10.0).1 == 255 && along(corner + drop + 9.0).1 < 60, "{width}");
        }
    }

    #[test]
    fn a_cross_is_always_red_a_check_green_and_a_number_can_be_read() {
        let Some(fonts) = fonts() else { return };
        let yellow = Pen { color: [255, 196, 0], width: 6.0, ..Pen::default() };
        let at = Point::new(300.0, 100.0);
        assert_eq!(with_pen(yellow, shown(Shape::Cross { at }), 10_000.0, &fonts).at(300, 100).0, RED);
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
    fn a_word_has_its_tick_and_lights_up() {
        let Some(fonts) = fonts() else { return };
        let mut word = shown(Shape::Word { at: Point::new(400.0, 300.0), text: "Hold".into() });
        let off = painted(word.clone(), 10_000.0, &fonts);
        // The little line, right at its x, on top of the word.
        assert!(off.at(400, 293).1 > 200 && off.at(400, 293).0[2] > 180, "{:?}", off.at(400, 293));
        let lit = |rgb: Rgb, a: u8| a == 255 && rgb == BLUE;
        word.mark.lit = Lit::Now(9_000.0);
        let on = painted(word, 10_000.0, &fonts);
        assert!(count(&on, lit) > 3 * count(&off, lit), "{} {}", count(&on, lit), count(&off, lit));
    }

    #[test]
    fn a_step_a_check_a_cross_and_a_struck_pill() {
        let Some(fonts) = fonts() else { return };
        let step = painted(shown(Shape::Step { at: Point::new(100.0, 100.0), n: 2, text: Some("Abre".into()) }), 10_000.0, &fonts);
        assert_eq!(step.at(100 - 10, 100).0, BLUE);
        assert!(step.at(100 + 40, 100).1 > 200, "the pill goes to the right");
        let green = |[r, g, _]: Rgb, a: u8| a > 200 && g > 180 && r < 100;
        let check = painted(shown(Shape::Check { at: Point::new(300.0, 100.0) }), 10_000.0, &fonts);
        assert!(count(&check, green) > 30);
        let cross = painted(shown(Shape::Cross { at: Point::new(300.0, 100.0) }), 10_000.0, &fonts);
        assert_eq!(cross.at(300, 100).0, RED);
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
        let same = (405..430).filter(|&x| alone.at(x, 312).1 > 0 && c.at(x, 312).0 != BLUE).count();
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

    fn with(shape: Shape, words: &str) -> Shown {
        let mut one = shown(shape);
        words.split_whitespace().for_each(|w| one.mark.style.read(w));
        one.pen = one.mark.style.pen(Pen::default());
        one
    }

    #[test]
    fn what_beats_or_advances_never_goes_out_of_its_bounds() {
        let Some(fonts) = fonts() else { return };
        let at = Point::new(400.0, 300.0);
        let shapes = [
            Shape::Circle { center: at, r: 30.0 },
            Shape::Box(Rect::new(320.0, 280.0, 160.0, 44.0)),
            Shape::Point { at, label: Some("Here".into()) },
            Shape::Stroke { pts: vec![Point::new(100.0, 100.0), Point::new(500.0, 130.0), Point::new(600.0, 400.0)], join: Join::Line },
        ];
        for shape in shapes {
            for words in ["anim=pulse", "anim=pulse width=9 fill=solid", "anim=march", "anim=march width=9"] {
                let marks = [with(shape.clone(), words)];
                let said = mark_bounds(&marks, &fonts, monitor())[0];
                for i in 0..40 {
                    let b = plan(&marks, &fonts, 3_000.0 + 37.0 * f64::from(i), |_| monitor()).bounds.unwrap();
                    assert_eq!(said.union(b), said, "{shape:?} {words}: {b:?} goes out of {said:?}");
                }
                let rest = mark_bounds(&[with(shape.clone(), &words.replace("anim=pulse", ""))], &fonts, monitor())[0];
                assert!(said.w < rest.w + 20.0 && said.h < rest.h + 20.0, "{shape:?} {words}: {said:?}, still {rest:?}");
            }
        }
    }

    /// Where they come out in the captures, whoever follows the page has to know which pixels are not of it.
    #[test]
    fn what_they_cover_together_is_what_is_painted() {
        let Some(fonts) = fonts() else { return };
        let pill = |x, y| shown(Shape::Pill { at: Point::new(x, y), text: "Start when the line gets here".into() });
        let light = |x| shown(Shape::Spotlight(Rect::new(x, 200.0, 150.0, 100.0)));
        let card = shown(Shape::Card { at: Point::new(100.0, 90.0), text: "Export\nPress the button on the right".into() });
        let scenes = [vec![pill(60.0, 100.0), pill(70.0, 108.0)], vec![card, pill(130.0, 110.0)], vec![light(100.0), light(500.0)]];
        for mut marks in scenes {
            // One of them has just been asked for: it counts from now on.
            marks[1].mark.drawn_at = 9_990.0;
            let area = Rect::new(0.0, 0.0, 800.0, 600.0);
            let said = cover(&marks, &fonts, monitor(), area, 1.0, 10_000.0);
            let mut real = Canvas::new(800, 600);
            plan(&marks, &fonts, 20_000.0, |_| monitor()).paint(&mut real, &fonts, Point::new(0.0, 0.0), 1.0);
            let wrong = said.px.iter().zip(&real.px).filter(|(a, b)| a != b).count();
            assert_eq!(wrong, 0, "{:?}", marks.iter().map(|m| &m.mark.shape).collect::<Vec<_>>());
        }
    }

    /// While its line is drawn, the dashes go by already, and what goes along a path is on its way.
    #[test]
    fn what_is_being_drawn_does_not_paint_out_of_what_it_covers() {
        let Some(fonts) = fonts() else { return };
        let at = Point::new(200.0, 200.0);
        let mut ball = with(Shape::Circle { center: at, r: 30.0 }, "");
        ball.mark.glide =
            Some(crate::core::style::Glide { path: vec![at, Point::new(600.0, 200.0)], from: 10_000.0, ms: 500.0, repeats: false });
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        for mut mark in [ball, with(Shape::Box(Rect::new(300.0, 250.0, 200.0, 90.0)), "anim=march")] {
            mark.mark.drawn_at = 10_000.0;
            let marks = [mark];
            for ms in [20.0, 100.0, 200.0, 300.0, 330.0, 480.0] {
                let mut real = Canvas::new(800, 600);
                plan(&marks, &fonts, 10_000.0 + ms, |_| monitor()).paint(&mut real, &fonts, Point::new(0.0, 0.0), 1.0);
                let said = cover(&marks, &fonts, monitor(), area, 1.0, 10_000.0 + ms);
                // The end of a piece of a line can touch, barely, some pixel beside the ones of the whole one.
                let out = real.px.chunks(4).zip(said.px.chunks(4)).filter(|(is, said)| is[3] > 32 && said[3] == 0).count();
                assert_eq!(out, 0, "{:?}, after {ms} ms", marks[0].mark.shape);
            }
        }
    }

    /// As big as the local API takes them.
    #[test]
    fn a_line_that_goes_far_out_of_the_monitor_costs_what_is_seen_of_it() {
        let Some(fonts) = fonts() else { return };
        let far = |i: i32| Point::new(if i % 2 == 0 { -20_000.0 } else { 20_000.0 }, 5.0 * f64::from(i));
        for words in ["anim=march", "anim=draw"] {
            let mark = with(Shape::Stroke { pts: (0..200).map(far).collect(), join: Join::Path }, words);
            let pieces = |prim: &Prim| if let Prim::Path { pts, .. } = prim { pts.len() } else { 1 };
            let all: usize = plan(&[mark], &fonts, 10_000.0, |_| monitor()).marks[0].prims.iter().map(pieces).sum();
            assert!(all > 1_000 && all < 150_000, "{words}: {all}");
        }
    }

    #[test]
    fn what_goes_along_a_path_covers_where_it_is_and_takes_up_all_of_it() {
        let Some(fonts) = fonts() else { return };
        let mut dot = shown(Shape::Circle { center: Point::new(100.0, 100.0), r: 20.0 });
        let path = vec![Point::new(100.0, 100.0), Point::new(500.0, 100.0), Point::new(500.0, 400.0)];
        dot.mark.glide = Some(crate::core::style::Glide { path, from: 1_000.0, ms: 2_000.0, repeats: false });
        dot.mark.moved = Point::new(0.0, 10.0);
        let marks = [dot];
        let all = mark_bounds(&marks, &fonts, monitor())[0];
        assert!(all.x < 81.0 && all.y < 91.0 && all.max_x() > 519.0 && all.max_y() > 429.0, "{all:?}");
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let is_covered = |now: f64, x: f64, y: f64| cover(&marks, &fonts, monitor(), area, 1.0, now).seen(Point::new(x, y)) != Some(1.0);
        // The ring, before it goes and once it has arrived.
        assert!(is_covered(1_000.0, 120.0, 110.0) && !is_covered(1_000.0, 520.0, 410.0));
        assert!(is_covered(3_000.0, 520.0, 410.0) && !is_covered(3_000.0, 120.0, 110.0));
    }

    fn fonts() -> Option<Fonts> {
        Fonts::load().ok()
    }

    fn monitor() -> Where {
        Where { monitor: Rect::new(0.0, 0.0, 800.0, 600.0), pt: 1.0 }
    }

    #[test]
    fn big_letters_are_painted_whole() {
        let Some(fonts) = fonts() else { return };
        for (size, word) in [(60.0, "juega"), (200.0, "ÁÉÍ"), (200.0, "ftf"), (400.0, "Å")] {
            let mut mark = shown(Shape::Text { at: Point::new(200.0, 200.0), text: word.into() });
            mark.mark.style.read(&format!("size={size}"));
            let d = plan(&[mark], &fonts, 5_000.0, |_| monitor());
            let [mut whole, mut part] = [Canvas::new(1280, 720), Canvas::new(1280, 720)];
            d.paint(&mut whole, &fonts, Point::new(0.0, 0.0), 1.0);
            d.repaint(&Drawing::default(), &mut part, &fonts, Point::new(0.0, 0.0), 1.0, &|| false);
            assert!(whole.px == part.px, "{word} {size}");
            let b = d.bounds.unwrap();
            let is_out = |i: usize| !b.contains(Point::new((i % 1280) as f64 + 0.5, (i / 1280) as f64 + 0.5));
            assert!(whole.px.chunks_exact(4).enumerate().all(|(i, p)| p[3] == 0 || !is_out(i)), "{word} {size} goes out of {b:?}");
        }
    }

    #[test]
    fn letters_that_beat_do_not_take_all_the_memory() {
        let Some(fonts) = fonts() else { return };
        let mut mark = shown(Shape::Text { at: Point::new(10.0, 10.0), text: "LOOK".into() });
        for word in ["size=300", "anim=pulse"] {
            mark.mark.style.read(word);
        }
        let mut canvas = Canvas::new(1280, 720);
        for i in 0..40 {
            plan(&[mark.clone()], &fonts, 1_000.0 + 16.0 * f64::from(i), |_| monitor()).paint(&mut canvas, &fonts, Point::new(0.0, 0.0), 1.0);
            assert!(fonts.glyphs.pixels() < 5_000_000, "{}", fonts.glyphs.pixels());
        }
    }

    #[test]
    fn a_label_as_long_as_a_page_is_cut_at_once() {
        let Some(fonts) = fonts() else { return };
        let page = "words ".repeat(2_000);
        // How many letters are measured to cut it, besides going over all of it once.
        let cost = |text: &str| {
            MEASURED.set(0);
            assert!(ellipsize(&fonts.regular, 14.0, text, 300.0).ends_with('…'));
            MEASURED.get() - text.len()
        };
        assert_eq!(cost(&page), cost(&page[..600]), "a longer one does not cost more");
        assert!(cost(&page) < 1_000, "{}", cost(&page));
        // As it was cut before: as many letters as fit.
        let cut = ellipsize(&fonts.regular, 14.0, &page, 300.0);
        let longer = format!("{}{}…", cut.trim_end_matches('…'), &page[cut.len() - '…'.len_utf8()..][..2]);
        assert!(measure(&fonts.regular, 14.0, &cut) <= 300.0 && measure(&fonts.regular, 14.0, &longer) > 300.0, "{cut}");
        assert_eq!(ellipsize(&fonts.regular, 14.0, "short", 300.0), "short");
        assert_eq!(ellipsize(&fonts.regular, 14.0, "word", 1.0), "…");
    }

    #[test]
    fn a_spotlight_that_goes_along_a_path_changes_the_whole_screen() {
        let Some(fonts) = fonts() else { return };
        let mut mark = shown(Shape::Spotlight(Rect::new(100.0, 100.0, 200.0, 100.0)));
        let is_watched = |mark: &Shown, x: f64, y: f64| {
            !mark_bounds(std::slice::from_ref(mark), &fonts, monitor()).iter().any(|r| r.contains(Point::new(x, y)))
        };
        assert!(is_watched(&mark, 200.0, 150.0) && !is_watched(&mark, 400.0, 150.0));
        let way = |x: f64| crate::core::style::Glide { path: vec![Point::new(100.0, 100.0), Point::new(x, 100.0)], from: 0.0, ms: 2_000.0, repeats: false };
        // What it lets see all the time.
        mark.mark.glide = Some(way(200.0));
        assert!(is_watched(&mark, 250.0, 150.0) && !is_watched(&mark, 120.0, 150.0) && !is_watched(&mark, 390.0, 150.0));
        mark.mark.glide = Some(way(500.0));
        assert!(![150.0, 400.0, 600.0].iter().any(|x| is_watched(&mark, *x, 150.0)));
    }

    #[test]
    fn a_long_frame_can_be_left_half_painted() {
        let Some(fonts) = fonts() else { return };
        let marks: Vec<Shown> = (0..4).map(|i| Shown { mark: Mark { id: i, ..shown(Shape::Circle { center: Point::new(100.0 + 90.0 * i as f64, 100.0), r: 40.0 }).mark }, ..shown(Shape::Check { at: Point::new(0.0, 0.0) }) }).collect();
        let d = plan(&marks, &fonts, 5_000.0, |_| monitor());
        let mut canvas = Canvas::new(800, 600);
        let left = std::cell::Cell::new(3);
        let is_over = || left.replace(left.get() - 1) == 0;
        assert!(!d.repaint(&Drawing::default(), &mut canvas, &fonts, Point::new(0.0, 0.0), 1.0, &is_over));
        let mut whole = Canvas::new(800, 600);
        assert!(d.repaint(&Drawing::default(), &mut whole, &fonts, Point::new(0.0, 0.0), 1.0, &|| false));
        let count = |c: &Canvas| c.px.chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(count(&canvas) < count(&whole));
    }

    #[test]
    fn a_circle_is_a_blue_ring_in_white_with_nothing_inside() {
        let Some(fonts) = fonts() else { return };
        let d = plan(&[shown(Shape::Circle { center: Point::new(100.0, 100.0), r: 40.0 })], &fonts, 1000.0, |_| monitor());
        let b = d.bounds.unwrap();
        // The ring, its stroke and its casing: 40 + 3.5/2 + 1.5 + 1.
        assert!((b.x - (100.0 - 40.0 - 1.75 - 1.5 - 1.0)).abs() < 0.01, "{b:?}");
        let mut c = Canvas::new(200, 200);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        let (rgb, a) = c.at(140, 100);
        assert_eq!((rgb, a), (Pen::default().color, 255));
        assert_eq!(Pen::default().color, BLUE);
        // The white, outside the stroke (which ends at 141.75).
        let (rgb, a) = c.at(142, 100);
        assert!(rgb[0] > 240 && a > 130, "{rgb:?} {a}");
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
        assert_eq!(c.at(280, 200), (BLUE, 255));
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
        // At half opacity, the stroke and its casing: 0.5 + 0.6 × 0.5 × 0.5.
        let (_, a) = c.at(20, 45);
        assert!((160..=171).contains(&a), "{a}");
        let gone = plan(&[s], &fonts, 1000.0 + crate::core::marks::FADE_MS, |_| monitor());
        assert!(gone.is_empty() && gone.bounds.is_none());
    }

    #[test]
    fn a_highlight_lets_the_text_below_show() {
        let Some(fonts) = fonts() else { return };
        let marker = |pen: Pen| with_pen(pen, shown(Shape::Highlight(Rect::new(10.0, 10.0, 100.0, 20.0))), 1000.0, &fonts).at(50, 20);
        let is_near = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 4);
        let (rgb, a) = marker(Pen::default());
        assert!(is_near(rgb, BLUE) && (66..=76).contains(&a), "{rgb:?} {a}");
        // A light one needs more to be seen.
        let yellow = Pen { color: [255, 196, 0], ..Pen::default() };
        let (rgb, a) = marker(yellow);
        assert!(is_near(rgb, yellow.color) && (100..=115).contains(&a), "{rgb:?} {a}");
    }

    #[test]
    fn an_arrow_ends_in_a_point_at_its_target() {
        let Some(fonts) = fonts() else { return };
        let d = plan(&[shown(Shape::Arrow { from: Point::new(10.0, 50.0), to: Point::new(150.0, 50.0) })], &fonts, 1000.0, |_| monitor());
        let mut c = Canvas::new(200, 100);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        assert_eq!(c.at(60, 50).0, BLUE);
        // Its head opens to both sides of the line, which goes on up to the tip.
        for (x, y) in [(142, 44), (142, 55), (147, 50)] {
            assert_eq!(c.at(x, y), (BLUE, 255), "{x} {y}");
        }
        assert_eq!(c.at(60, 55).1, 0);
        assert_eq!(c.at(170, 50).1, 0);
    }

    #[test]
    fn a_point_has_its_label_beside_it_and_inside_the_monitor() {
        let Some(fonts) = fonts() else { return };
        let label = Shape::Point { at: Point::new(100.0, 100.0), label: Some("Precio".into()) };
        let d = plan(&[shown(label)], &fonts, 1000.0, |_| monitor());
        let b = d.bounds.unwrap();
        // To the right of the drop, at its height.
        let beside = 100.0 + RING * std::f64::consts::FRAC_1_SQRT_2 + POINTER + GAP;
        assert!(b.max_x() > beside + 30.0, "{b:?}");
        let mut c = Canvas::new(400, 300);
        d.paint(&mut c, &fonts, Point::new(0.0, 0.0), 1.0);
        let y = 127;
        let dark = (beside as usize..b.max_x() as usize).filter(|x| c.at(*x, y).0 == PANEL).count();
        let light = (beside as usize..b.max_x() as usize).filter(|x| c.at(*x, y).0[0] > 200 && c.at(*x, y).0[1] > 200).count();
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

    /// What a frame costs on a 4K monitor, for each kind of thing: at 60 per second there are 16.7 ms for everything. Run it
    /// with `cargo test --release what_a_frame_costs -- --ignored --nocapture`.
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_a_frame_costs() {
        let Some(fonts) = fonts() else { return };
        let display = Rect::new(0.0, 0.0, 3840.0, 2160.0);
        let at = |x: f64, y: f64| Point::new(x, y);
        let with = |shape: Shape, words: &str| {
            let mut one = shown(shape);
            words.split(' ').for_each(|w| one.mark.style.read(w));
            one
        };
        let wave: Vec<Point> = (0..60).map(|i| at(200.0 + 58.0 * f64::from(i), 1080.0 + 700.0 * (f64::from(i) / 4.0).sin())).collect();
        let photo = crate::core::screen::Bgra::new(640, 400, vec![90; 640 * 400 * 4]);
        let mut zoom = shown(Shape::Zoom { area: Rect::new(1000.0, 800.0, 640.0, 400.0), by: 2.5 });
        zoom.mark.picture = Some(crate::core::marks::Picture { image: std::sync::Arc::new(photo), from: Rect::new(0.0, 0.0, 640.0, 400.0) });
        let scenes: Vec<(&str, Vec<Shown>)> = vec![
            ("a circle on a button", vec![shown(Shape::Circle { center: at(900.0, 700.0), r: 60.0 })]),
            ("a circle of half the screen", vec![shown(Shape::Circle { center: at(1900.0, 1080.0), r: 1000.0 })]),
            ("a box around the screen", vec![shown(Shape::Box(Rect::new(40.0, 40.0, 3760.0, 2080.0)))]),
            ("an arrow across the screen", vec![shown(Shape::Arrow { from: at(100.0, 2000.0), to: at(3700.0, 100.0) })]),
            ("a card", vec![shown(Shape::Card { at: at(100.0, 100.0), text: "Title\none line of text\nand another line of text".into() })]),
            (
                "a guide of forty words",
                (0..40).map(|i| shown(Shape::Word { at: at(200.0 + 80.0 * f64::from(i), 1500.0), text: "word".into() })).collect(),
            ),
            ("a wave all along the screen", vec![shown(Shape::Stroke { pts: wave.clone(), join: Join::Path })]),
            ("an arrow whose line advances", vec![with(Shape::Arrow { from: at(100.0, 2000.0), to: at(3700.0, 100.0) }, "anim=march")]),
            ("a circle that beats", vec![with(Shape::Circle { center: at(900.0, 700.0), r: 60.0 }, "anim=pulse fill=soft")]),
            ("a big filled figure", vec![with(Shape::Stroke { pts: wave, join: Join::Polygon }, "fill=soft")]),
            ("a spotlight", vec![shown(Shape::Spotlight(Rect::new(1000.0, 800.0, 900.0, 500.0)))]),
            ("a magnifier", vec![zoom]),
            ("a countdown", vec![shown(Shape::Countdown { at: at(1900.0, 1000.0), seconds: 60.0, text: None })]),
        ];
        let middle = |mut spent: Vec<f64>| {
            spent.sort_by(f64::total_cmp);
            spent[spent.len() / 2]
        };
        for (name, marks) in scenes {
            let mut marks = marks;
            marks.iter_mut().zip(1..).for_each(|(m, id)| m.mark.id = id);
            let (mut whole, mut changed, mut area) = (Vec::new(), Vec::new(), 0.0);
            let mut paper = Canvas::new(3840, 2160);
            let mut before = Drawing::default();
            for i in 0..12 {
                let place = |_: Point| Where { monitor: display, pt: 2.0 };
                let start = std::time::Instant::now();
                let d = plan(&marks, &fonts, 10_000.0 + 16.0 * f64::from(i), place);
                let b = d.bounds.unwrap();
                let (x0, y0) = (b.x.floor().max(0.0), b.y.floor().max(0.0));
                let mut c = Canvas::new((b.max_x().ceil() - x0) as usize, (b.max_y().ceil() - y0) as usize);
                d.paint(&mut c, &fonts, Point::new(x0, y0), 1.0);
                std::hint::black_box(&c.px);
                whole.push(start.elapsed().as_secs_f64() * 1000.0);
                // Only what is not as in the frame before, over the same pixels.
                let start = std::time::Instant::now();
                let d = plan(&marks, &fonts, 10_000.0 + 16.0 * f64::from(i), place);
                d.repaint(&before, &mut paper, &fonts, Point::new(0.0, 0.0), 1.0, &|| false);
                if i > 0 {
                    changed.push(start.elapsed().as_secs_f64() * 1000.0);
                    area = d.changes(&before).iter().map(|r| r.w * r.h).sum::<f64>() / 1e6;
                }
                before = d;
            }
            println!("{name}: {:.2} ms; the next frame, {:.2} ms and {area:.2} Mpx", middle(whole), middle(changed));
        }
    }

    /// Over what was painted two or three frames ago, painting only what is not the same leaves the pixels of painting it all.
    #[test]
    fn painting_only_what_changes_is_as_painting_it_all() {
        let Some(fonts) = fonts() else { return };
        let display = Rect::new(100.0, 50.0, 640.0, 400.0);
        let at = |x: f64, y: f64| Point::new(x, y);
        let one = |id: u64, shape: Shape, words: &str| {
            let mut one = shown(shape);
            (one.mark.id, one.mark.drawn_at) = (id, 100.0 * id as f64);
            words.split(' ').for_each(|w| one.mark.style.read(w));
            one
        };
        let mut marks = [
            one(1, Shape::Arrow { from: at(150.0, 400.0), to: at(600.0, 120.0) }, "anim=march"),
            one(2, Shape::Circle { center: at(300.0, 200.0), r: 50.0 }, "anim=pulse fill=soft"),
            one(3, Shape::Card { at: at(420.0, 260.0), text: "Title\none line\nand another".into() }, ""),
            one(4, Shape::Stroke { pts: vec![at(130.0, 90.0), at(250.0, 160.0), at(340.0, 80.0), at(500.0, 140.0)], join: Join::Path }, "anim=draw"),
            one(5, Shape::Countdown { at: at(200.0, 330.0), seconds: 3.0, text: Some("Ya".into()) }, ""),
            one(6, Shape::Text { at: at(560.0, 90.0), text: "Hola".into() }, "size=30 color=blue"),
            one(7, Shape::Spotlight(Rect::new(250.0, 150.0, 120.0, 90.0)), ""),
        ];
        marks[2].fade_at = Some(1_500.0);
        marks[5].mark.glide = Some(crate::core::style::Glide { path: vec![at(560.0, 90.0), at(300.0, 300.0)], from: 700.0, ms: 900.0, repeats: false });
        for ppu in [1.0, 1.5] {
            let size = ((display.w * ppu) as usize, (display.h * ppu) as usize);
            let origin = at(display.x, display.y);
            // Three papers that take turns, as the buffers of a compositor.
            let mut papers: Vec<(Canvas, Drawing)> = (0..3).map(|_| (Canvas::new(size.0, size.1), Drawing::default())).collect();
            for i in 0..150 {
                let now = 60.0 + 17.0 * f64::from(i);
                // One goes away half way, and another comes back on top of the rest.
                let there: Vec<Shown> = marks.iter().filter(|m| m.mark.id != 2 || !(60..90).contains(&i)).cloned().collect();
                let d = plan(&there, &fonts, now, |_| Where { monitor: display, pt: 1.0 });
                let (paper, before) = &mut papers[i as usize % 3];
                d.repaint(before, paper, &fonts, origin, ppu, &|| false);
                *before = d.clone();
                if i % 10 == 9 {
                    let mut whole = Canvas::new(size.0, size.1);
                    d.paint(&mut whole, &fonts, origin, ppu);
                    let wrong = paper.px.iter().zip(&whole.px).position(|(a, b)| a.abs_diff(*b) > 1);
                    assert_eq!(wrong.map(|i| (i / 4 % size.0, i / 4 / size.0)), None, "frame {i}, at {ppu} pixels per unit");
                }
            }
        }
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
