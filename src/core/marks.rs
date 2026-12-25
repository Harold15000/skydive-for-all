//! On-screen marks: what the model points to, circles, underlines, or annotates over any app, and where the user's
//! pointer was while speaking («here», «there»). Here, without a system: what marks exist, when they fade, and how
//! they are reported to the model, which does not see them in its images. Each system draws them (`MarksView`).

use std::cell::OnceCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::geometry::{Geometry, Point, Rect};
use super::ink::Turn;
use super::pen::{Pen, PenChange, PenKeeper};
use super::rejection::Rejection;
use super::screen::{Bgra, Frame, SIGNATURE_CELLS, SIGNATURE_COLUMNS, SIGNATURE_ROWS};
use super::style::{Anim, Glide, REST_MS, Stick, Style, dash};

/// How long it takes to fade, once its time is over (`Pen::seconds`, from when it is drawn or the user finishes speaking).
pub const FADE_MS: f64 = 600.0;
/// Its time, if the user has not chosen another. What they go round themselves always has this one.
pub const HOLD_MS: f64 = 8_000.0;
/// How long it takes to appear.
pub const APPEAR_MS: f64 = 150.0;
/// At most this many at once: a new one removes the oldest. A guide with its text word by word takes up space.
pub const MAX_MARKS: usize = 40;
/// Nothing is drawn bigger than this, in units of the desktop: all the screens together are not. What is painted, and what it
/// takes, grows with the size, also where nobody sees it.
pub const MOST_SIZE: f64 = 40_000.0;
/// `keep_marks` brings back those that left less than this long ago.
pub const REVIVE_MS: f64 = 30_000.0;
/// The «NOW» says «now»: it goes away on its own.
pub const NOW_MS: f64 = 1_500.0;
/// A guide with nothing new is removed after this time.
pub const GUIDE_IDLE_MS: f64 = 600_000.0;
/// What is drawn up to this time before the first guide piece belongs to it: the arrow usually arrives before the
/// card.
const GUIDE_BEFORE_MS: f64 = 10_000.0;
/// How long it takes for a word to light up, and for something to be struck through.
pub const LIT_MS: f64 = 140.0;
pub const STRIKE_MS: f64 = 250.0;
/// Pending signals, at most.
pub const MAX_CUES: usize = 40;
/// Margin around a click area, in desktop units.
const CLICK_MARGIN: f64 = 8.0;
/// Without a key for this long, the user has finished typing what a step asked for.
pub const WORKED_PAUSE_MS: f64 = 1_500.0;
/// The mouse has been still for this long: the hand that was going round something with it has finished.
pub const HAND_RESTS_MS: f64 = 500.0;
/// It is moving if it goes this many points in this time, or less: slower than that, or to and fro, it is only resting on the mouse.
const HAND_GOES: f64 = 8.0;
const HAND_GOES_MS: f64 = 400.0;
/// What a click or a key does can take this long to show: an image from just after it may not have it.
const SHOWS_MS: f64 = 500.0;
/// A countdown shows its zero this long.
pub const ZERO_MS: f64 = 500.0;
/// In how many steps its ring empties: more are not seen.
const RING_STEPS: f64 = 400.0;
/// A line that goes less than a point in this long is not painted before: nobody would see it, and each image costs.
const STEP_MS: f64 = 30.0;
/// A mark that looks another way this soon is moving.
const SOON_MS: f64 = 250.0;

/// From the end of a capture without the marks until the images have them again.
const BACK_MS: f64 = 150.0;
/// An image of the captures has the marks as they were painted at some moment, up to this long before it was taken. How often one that
/// moves by itself is looked at in that time.
pub const PAINTED_MS: f64 = 70.0;
const PAINTED_EVERY_MS: f64 = 35.0;
/// Or up to this long after: an image counts as taken a bit before it was copied, and on a still screen what is painted is copied at once.
pub const COPIED_MS: f64 = 4.0;
/// For how long it is remembered how the marks were, and how many times at most. And what they had painted, which takes more.
const PAST_MS: f64 = 2_000.0;
const PAST: usize = 64;
const COAT_MS: f64 = 300.0;
/// How big the pieces are that what they paint is painted in, in units of the desktop.
const PIECE: f64 = 128.0;
/// Two paints that are no more different than this, of 255, are the same one.
const EVEN: u8 = 4;

/// How the points of a line are joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// Straight, from one to the next.
    Line,
    /// A stroke as by hand, which goes through all of them.
    Path,
    /// Straight, and from the last one to the first.
    Polygon,
    /// Like a stroke, with the head of an arrow at the end.
    Arrow,
}

/// A mark, in image pixels (what the model writes) or desktop pixels (what is drawn).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Several points joined.
    Stroke { pts: Vec<Point>, join: Join },
    Ellipse { center: Point, rx: f64, ry: f64 },
    /// Letters alone, with no box: their top left corner.
    Text { at: Point, text: String },
    /// Everything goes dark but this area.
    Spotlight(Rect),
    /// This area, `by` times bigger, beside it.
    Zoom { area: Rect, by: f64 },
    /// A ring that empties around the seconds that are left.
    Countdown { at: Point, seconds: f64, text: Option<String> },
    Point { at: Point, label: Option<String> },
    Circle { center: Point, r: f64 },
    Box(Rect),
    Arrow { from: Point, to: Point },
    Highlight(Rect),
    Callout { at: Point, text: String },
    // Live guides.
    /// A card: its top-left corner and its lines; the first is the title.
    Card { at: Point, text: String },
    /// A text pill.
    Pill { at: Point, text: String },
    /// The green «now» pill, which disappears on its own.
    Now { at: Point, text: String },
    /// A numbered step: the center of its number.
    Step { at: Point, n: u32, text: Option<String> },
    Check { at: Point },
    Cross { at: Point },
    /// A word (or a moment) in its place: the line that follows lights up when it reaches `at.x`.
    Word { at: Point, text: String },
}

/// A number for the model: integer.
fn n(v: f64) -> String {
    format!("{}", v.round() as i64)
}

/// A short text for the model, on one line.
fn short(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = one.chars().collect();
    if chars.len() <= 40 { one } else { format!("{}…", chars[..39].iter().collect::<String>()) }
}

/// The points of a line for the model, as many as say where it goes.
fn listed(pts: &[Point]) -> String {
    const MOST: usize = 6;
    let some: Vec<String> = pts.iter().take(MOST).map(|p| format!("{} {}", n(p.x), n(p.y))).collect();
    format!("{}{}", some.join(" "), if pts.len() > MOST { " …" } else { "" })
}

/// The rectangle around some points.
fn around(pts: &[Point]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in pts {
        (x0, y0, x1, y1) = (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y));
    }
    if pts.is_empty() { Rect::new(0.0, 0.0, 0.0, 0.0) } else { Rect::new(x0, y0, x1 - x0, y1 - y0) }
}

impl Shape {
    /// The name of its command.
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Stroke { join: Join::Line, .. } => "line",
            Shape::Stroke { join: Join::Path, .. } => "path",
            Shape::Stroke { join: Join::Polygon, .. } => "polygon",
            Shape::Stroke { join: Join::Arrow, .. } => "arrow",
            Shape::Ellipse { .. } => "ellipse",
            Shape::Text { .. } => "text",
            Shape::Spotlight(_) => "spotlight",
            Shape::Zoom { .. } => "zoom",
            Shape::Countdown { .. } => "countdown",
            Shape::Point { .. } => "point",
            Shape::Circle { .. } => "circle",
            Shape::Box(_) => "box",
            Shape::Arrow { .. } => "arrow",
            Shape::Highlight(_) => "highlight",
            Shape::Callout { .. } => "callout",
            Shape::Card { .. } => "card",
            Shape::Pill { .. } => "pill",
            Shape::Now { .. } => "now",
            Shape::Step { .. } => "step",
            Shape::Check { .. } => "check",
            Shape::Cross { .. } => "cross",
            Shape::Word { .. } => "word",
        }
    }

    /// The pieces of a guide: they stay for its duration.
    pub fn is_guide(&self) -> bool {
        matches!(self, Shape::Card { .. } | Shape::Pill { .. } | Shape::Step { .. } | Shape::Word { .. })
    }

    /// It says something of what is below it, and not of the whole screen.
    pub fn is_about_a_place(&self) -> bool {
        let is_panel = matches!(self, Shape::Card { .. } | Shape::Pill { .. } | Shape::Now { .. } | Shape::Countdown { .. });
        !is_panel && !matches!(self, Shape::Word { .. })
    }

    /// How long it takes to draw or write.
    pub fn anim_ms(&self) -> f64 {
        match self {
            Shape::Point { .. } | Shape::Circle { .. } | Shape::Box(_) | Shape::Arrow { .. } | Shape::Highlight(_) => 320.0,
            Shape::Callout { .. } | Shape::Ellipse { .. } => 320.0,
            Shape::Stroke { pts, .. } => (240.0 + 40.0 * pts.len() as f64).min(700.0),
            Shape::Text { text, .. } => (text.chars().count() as f64 * 12.0).clamp(160.0, 500.0),
            Shape::Spotlight(_) => 200.0,
            Shape::Zoom { .. } => 260.0,
            Shape::Countdown { .. } => 160.0,
            Shape::Card { text, .. } => (text.chars().count() as f64 * 12.0).clamp(200.0, 700.0),
            Shape::Pill { .. } | Shape::Now { .. } | Shape::Word { .. } => 160.0,
            Shape::Step { .. } => 220.0,
            Shape::Check { .. } | Shape::Cross { .. } => 260.0,
        }
    }

    /// The place that decides which monitor it is on, for as long as it lasts: what it is about can be half out of the screen.
    pub fn home(&self) -> Point {
        self.subject().middle()
    }

    /// The place it refers to: the one that goes along a path.
    pub fn anchor(&self) -> Point {
        match self {
            Shape::Point { at, .. }
            | Shape::Callout { at, .. }
            | Shape::Card { at, .. }
            | Shape::Pill { at, .. }
            | Shape::Now { at, .. }
            | Shape::Step { at, .. }
            | Shape::Check { at }
            | Shape::Cross { at }
            | Shape::Word { at, .. }
            | Shape::Text { at, .. }
            | Shape::Countdown { at, .. } => *at,
            Shape::Circle { center, .. } | Shape::Ellipse { center, .. } => *center,
            Shape::Box(r) | Shape::Highlight(r) | Shape::Spotlight(r) | Shape::Zoom { area: r, .. } => Point::new(r.x, r.y),
            Shape::Arrow { to, .. } => *to,
            Shape::Stroke { pts, join: Join::Arrow } => pts.last().copied().unwrap_or(Point::new(0.0, 0.0)),
            Shape::Stroke { pts, .. } => {
                let r = around(pts);
                Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
            }
        }
    }

    /// What it is about: what it goes around, covers or points at. Without what is around it, such as its text.
    pub fn subject(&self) -> Rect {
        let spot = |at: &Point| Rect::new(at.x, at.y, 0.0, 0.0);
        match self {
            Shape::Point { at, .. }
            | Shape::Callout { at, .. }
            | Shape::Card { at, .. }
            | Shape::Pill { at, .. }
            | Shape::Now { at, .. }
            | Shape::Step { at, .. }
            | Shape::Check { at }
            | Shape::Cross { at }
            | Shape::Word { at, .. }
            | Shape::Text { at, .. }
            | Shape::Countdown { at, .. } => spot(at),
            Shape::Circle { center, r } => Rect::new(center.x - r, center.y - r, 2.0 * r, 2.0 * r),
            Shape::Ellipse { center, rx, ry } => Rect::new(center.x - rx, center.y - ry, 2.0 * rx, 2.0 * ry),
            Shape::Box(r) | Shape::Highlight(r) | Shape::Spotlight(r) | Shape::Zoom { area: r, .. } => *r,
            Shape::Arrow { to, .. } => spot(to),
            Shape::Stroke { pts, join: Join::Arrow } => pts.last().map_or(Rect::new(0.0, 0.0, 0.0, 0.0), spot),
            Shape::Stroke { pts, .. } => around(pts),
        }
    }

    /// Whether the other one is this same figure in the same place, whatever they look like.
    fn is_again(&self, other: &Shape) -> bool {
        // The model writes it in the pixels of its image, which are bigger than those of the screen.
        const NEAR: f64 = 6.0;
        let points = |s: &Shape| match s {
            Shape::Stroke { pts, .. } => pts.clone(),
            Shape::Arrow { from, to } => vec![*from, *to],
            _ => {
                let r = s.subject();
                vec![Point::new(r.x, r.y), Point::new(r.max_x(), r.max_y())]
            }
        };
        let (a, b) = (points(self), points(other));
        let is_near = |(a, b): (&Point, &Point)| (a.x - b.x).hypot(a.y - b.y) <= NEAR;
        self.kind() == other.kind() && self.letters() == other.letters() && a.len() == b.len() && a.iter().zip(&b).all(is_near)
    }

    /// What it says, if it says something.
    fn letters(&self) -> Option<&str> {
        match self {
            Shape::Text { text, .. }
            | Shape::Callout { text, .. }
            | Shape::Card { text, .. }
            | Shape::Pill { text, .. }
            | Shape::Now { text, .. }
            | Shape::Word { text, .. } => Some(text),
            Shape::Point { label: text, .. } | Shape::Countdown { text, .. } | Shape::Step { text, .. } => text.as_deref(),
            _ => None,
        }
    }

    /// The same shape, further along.
    pub fn moved(&self, by: Point) -> Shape {
        let rect = |r: &Rect| Some(Rect::new(r.x + by.x, r.y + by.y, r.w, r.h));
        self.map(|p| Some(Point::new(p.x + by.x, p.y + by.y)), 1.0, 1.0, rect).unwrap_or_else(|| self.clone())
    }

    /// The same shape around something that is `k` times bigger, with its anchor in the same place. What only points at it, or
    /// says something of it, is as big as it was.
    pub fn grown(&self, k: f64) -> Shape {
        let goes_around = matches!(
            self,
            Shape::Circle { .. } | Shape::Ellipse { .. } | Shape::Box(_) | Shape::Highlight(_) | Shape::Spotlight(_) | Shape::Zoom { .. }
        ) || matches!(self, Shape::Stroke { join, .. } if *join != Join::Arrow);
        if k == 1.0 || !goes_around {
            return self.clone();
        }
        let a = self.anchor();
        let to = |p: Point| Point::new(a.x + (p.x - a.x) * k, a.y + (p.y - a.y) * k);
        let rect = |r: &Rect| Some(Rect::new(r.x, r.y, r.w * k, r.h * k));
        self.map(|p| Some(to(p)), k, k, rect).unwrap_or_else(|| self.clone())
    }

    /// The same shape with each point changed to `f` and the sizes to `sx`, `sy`. None if `f` does not know one, or if a size
    /// is not one that can be drawn.
    fn map(&self, f: impl Fn(Point) -> Option<Point>, sx: f64, sy: f64, rect: impl Fn(&Rect) -> Option<Rect>) -> Option<Shape> {
        let size = |v: f64, by: f64| Some(v * by).filter(|v| *v > 0.0 && *v <= MOST_SIZE);
        Some(match self {
            Shape::Stroke { pts, join } => {
                let pts: Vec<Point> = pts.iter().map(|p| f(*p)).collect::<Option<_>>()?;
                if pts.len() < if *join == Join::Polygon { 3 } else { 2 } {
                    return None;
                }
                Shape::Stroke { pts, join: *join }
            }
            Shape::Ellipse { center, rx, ry } => Shape::Ellipse { center: f(*center)?, rx: size(*rx, sx)?, ry: size(*ry, sy)? },
            Shape::Text { at, text } => Shape::Text { at: f(*at)?, text: text.clone() },
            Shape::Spotlight(r) => Shape::Spotlight(rect(r)?),
            Shape::Zoom { area, by } => Shape::Zoom { area: rect(area)?, by: *by },
            Shape::Countdown { at, seconds, text } => Shape::Countdown { at: f(*at)?, seconds: *seconds, text: text.clone() },
            Shape::Point { at, label } => Shape::Point { at: f(*at)?, label: label.clone() },
            Shape::Circle { center, r } => Shape::Circle { center: f(*center)?, r: size(*r, (sx + sy) / 2.0)? },
            Shape::Box(r) => Shape::Box(rect(r)?),
            Shape::Highlight(r) => Shape::Highlight(rect(r)?),
            Shape::Arrow { from, to } => Shape::Arrow { from: f(*from)?, to: f(*to)? },
            Shape::Callout { at, text } => Shape::Callout { at: f(*at)?, text: text.clone() },
            Shape::Card { at, text } => Shape::Card { at: f(*at)?, text: text.clone() },
            Shape::Pill { at, text } => Shape::Pill { at: f(*at)?, text: text.clone() },
            Shape::Now { at, text } => Shape::Now { at: f(*at)?, text: text.clone() },
            Shape::Step { at, n, text } => Shape::Step { at: f(*at)?, n: *n, text: text.clone() },
            Shape::Check { at } => Shape::Check { at: f(*at)? },
            Shape::Cross { at } => Shape::Cross { at: f(*at)? },
            Shape::Word { at, text } => Shape::Word { at: f(*at)?, text: text.clone() },
        })
    }

    /// From the image to the desktop. None if a point falls outside the image; a rectangle that goes out is clipped, and a line
    /// that goes out stays at the edge.
    pub fn to_desktop(&self, g: &Geometry) -> Option<Shape> {
        let (sx, sy) = (g.scale_x(), g.scale_y());
        if let Shape::Stroke { pts, .. } = self
            && !pts.iter().any(|p| g.point(p.x, p.y).is_some())
        {
            return None;
        }
        let is_line = matches!(self, Shape::Stroke { .. });
        let (right, bottom) = ((g.width as f64 - 1.0).max(0.0), (g.height as f64 - 1.0).max(0.0));
        let point = |p: Point| {
            let inside = is_line && p.x.is_finite() && p.y.is_finite();
            if inside { g.point(p.x.clamp(0.0, right), p.y.clamp(0.0, bottom)) } else { g.point(p.x, p.y) }
        };
        self.map(point, sx, sy, |r| area_to_desktop(r, g))
    }

    /// From the desktop to the current image. None if its place is not in it (another monitor).
    pub fn to_image(&self, g: &Geometry) -> Option<Shape> {
        let a = g.to_image(self.anchor());
        if !(a.x >= 0.0 && a.y >= 0.0 && a.x < g.width as f64 && a.y < g.height as f64) {
            return None;
        }
        let (sx, sy) = (g.scale_x(), g.scale_y());
        self.map(|p| Some(g.to_image(p)), 1.0 / sx, 1.0 / sy, |r| Some(area_to_image(r, g)))
    }

    /// For the log: the class and the numbers, rounded; for the texts, only how long they are.
    pub fn numbers(&self) -> serde_json::Value {
        use serde_json::json;
        let r = |v: f64| v.round();
        let len = |t: &str| t.chars().count();
        match self {
            Shape::Point { at, label } => {
                json!({"kind": "point", "x": r(at.x), "y": r(at.y), "label_length": label.as_ref().map_or(0, |l| len(l))})
            }
            Shape::Circle { center, r: radius } => json!({"kind": "circle", "x": r(center.x), "y": r(center.y), "r": r(*radius)}),
            Shape::Stroke { pts, .. } => {
                let b = around(pts);
                json!({"kind": self.kind(), "points": pts.len(), "x": r(b.x), "y": r(b.y), "w": r(b.w), "h": r(b.h)})
            }
            Shape::Ellipse { center, rx, ry } => json!({"kind": "ellipse", "x": r(center.x), "y": r(center.y), "rx": r(*rx), "ry": r(*ry)}),
            Shape::Text { at, text } => json!({"kind": "text", "x": r(at.x), "y": r(at.y), "text_length": len(text)}),
            Shape::Zoom { area: b, by } => json!({"kind": "zoom", "x": r(b.x), "y": r(b.y), "w": r(b.w), "h": r(b.h), "by": by}),
            Shape::Countdown { at, seconds, text } => {
                json!({"kind": "countdown", "x": r(at.x), "y": r(at.y), "seconds": seconds, "text_length": text.as_ref().map_or(0, |t| len(t))})
            }
            Shape::Box(b) | Shape::Highlight(b) | Shape::Spotlight(b) => {
                json!({"kind": self.kind(), "x": r(b.x), "y": r(b.y), "w": r(b.w), "h": r(b.h)})
            }
            Shape::Arrow { from, to } => {
                json!({"kind": "arrow", "x1": r(from.x), "y1": r(from.y), "x2": r(to.x), "y2": r(to.y)})
            }
            Shape::Callout { at, text }
            | Shape::Card { at, text }
            | Shape::Pill { at, text }
            | Shape::Now { at, text }
            | Shape::Word { at, text } => {
                json!({"kind": self.kind(), "x": r(at.x), "y": r(at.y), "text_length": len(text)})
            }
            Shape::Step { at, n, text } => {
                json!({"kind": "step", "x": r(at.x), "y": r(at.y), "n": n, "text_length": text.as_ref().map_or(0, |t| len(t))})
            }
            Shape::Check { at } | Shape::Cross { at } => json!({"kind": self.kind(), "x": r(at.x), "y": r(at.y)}),
        }
    }

    /// As the model would write it, with texts truncated.
    pub fn describe(&self) -> String {
        self.describe_named(None)
    }

    pub fn describe_named(&self, name: Option<&str>) -> String {
        let kind = match name {
            Some(id) => format!("{}@{id}", self.kind()),
            None => self.kind().to_string(),
        };
        match self {
            Shape::Point { at, label: None } | Shape::Check { at } | Shape::Cross { at } => {
                format!("{kind} {} {}", n(at.x), n(at.y))
            }
            Shape::Point { at, label: Some(l) } => format!("{kind} {} {} «{}»", n(at.x), n(at.y), short(l)),
            Shape::Circle { center, r } => format!("{kind} {} {} {}", n(center.x), n(center.y), n(*r)),
            Shape::Ellipse { center, rx, ry } => format!("{kind} {} {} {} {}", n(center.x), n(center.y), n(*rx), n(*ry)),
            Shape::Box(r) | Shape::Highlight(r) | Shape::Spotlight(r) | Shape::Zoom { area: r, .. } => {
                format!("{kind} {} {} {} {}", n(r.x), n(r.y), n(r.w), n(r.h))
            }
            Shape::Arrow { from, to } => format!("{kind} {} {} {} {}", n(from.x), n(from.y), n(to.x), n(to.y)),
            Shape::Stroke { pts, .. } => format!("{kind} {}", listed(pts)),
            Shape::Countdown { at, seconds, .. } => format!("{kind} {} {} {}", n(at.x), n(at.y), n(*seconds)),
            Shape::Text { at, text }
            | Shape::Callout { at, text }
            | Shape::Card { at, text }
            | Shape::Pill { at, text }
            | Shape::Now { at, text }
            | Shape::Word { at, text } => format!("{kind} {} {} «{}»", n(at.x), n(at.y), short(text)),
            Shape::Step { at, n: number, text } => match text {
                Some(t) => format!("{kind} {} {} {number} «{}»", n(at.x), n(at.y), short(t)),
                None => format!("{kind} {} {} {number}", n(at.x), n(at.y)),
            },
        }
    }
}

/// An area of the image, on the desktop, clipped to the image. None if it starts outside or has no size.
pub fn area_to_desktop(r: &Rect, g: &Geometry) -> Option<Rect> {
    if !(r.w.is_finite() && r.h.is_finite()) || r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let at = g.point(r.x, r.y)?;
    let w = r.w.min(g.width as f64 - r.x) * g.scale_x();
    let h = r.h.min(g.height as f64 - r.y) * g.scale_y();
    Some(Rect::new(at.x, at.y, w, h))
}

fn area_to_image(r: &Rect, g: &Geometry) -> Rect {
    let at = g.to_image(Point::new(r.x, r.y));
    Rect::new(at.x, at.y, r.w / g.scale_x(), r.h / g.scale_y())
}

/// Whether a word is lit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Lit {
    #[default]
    Off,
    /// The current one, lit since then.
    Now(f64),
    /// It has already passed.
    Past,
}

/// How the names of what another program of the user draws start. The model cannot write it in a name, so neither one
/// changes what the other drew.
pub const OUTSIDE: char = '/';

/// How the names of the sample of the pen start, which the model cannot write either.
const SAMPLE: char = '~';
/// How long that sample stays.
const SAMPLE_MS: f64 = 2_500.0;

/// How long a mark on something that moves by itself stays, at least, if nobody has said it.
const HUNT_MS: f64 = 60_000.0;

/// And how the names of what the user goes round with the pointer start.
const INK: char = '^';
/// It is drawn at once: they have just made it.
const INK_MS: f64 = 180.0;

/// What a `zoom` shows bigger: a piece of a capture without marks.
#[derive(Clone, Debug)]
pub struct Picture {
    pub image: Arc<Bgra>,
    /// The part of it that is shown, in its pixels.
    pub from: Rect,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Picture) -> bool {
        Arc::ptr_eq(&self.image, &other.image) && self.from == other.from
    }
}

/// A drawn mark, in desktop pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub id: u64,
    pub shape: Shape,
    pub drawn_at: f64,
    /// Its name (`card@lyrics`), to change it or erase it.
    pub name: Option<String>,
    pub lit: Lit,
    pub struck_at: Option<f64>,
    /// The user asked to leave it there: it does not fade, and it outlives the task.
    pub kept: bool,
    pub style: Style,
    pub picture: Option<Picture>,
    /// How far what it is about has gone since it was drawn: the page scrolled, or its window moved.
    pub moved: Point,
    /// How big that is, in times what it was: something that comes closer.
    pub grown: f64,
    /// What it is about is not in view: neither is the mark, until it comes back.
    pub away: bool,
    pub glide: Option<Glide>,
}

impl Mark {
    /// One with nothing special.
    pub fn plain(id: u64, shape: Shape, drawn_at: f64) -> Mark {
        Mark {
            id,
            shape,
            drawn_at,
            name: None,
            lit: Lit::Off,
            struck_at: None,
            kept: false,
            style: Style::default(),
            picture: None,
            moved: Point::new(0.0, 0.0),
            grown: 1.0,
            away: false,
            glide: None,
        }
    }

    /// It only shows how things are drawn now: the model did not draw it.
    fn is_sample(&self) -> bool {
        self.name.as_deref().is_some_and(|n| n.starts_with(SAMPLE))
    }

    /// The user went round it.
    pub fn is_ink(&self) -> bool {
        self.name.as_deref().is_some_and(|n| n.starts_with(INK))
    }

    /// The model drew it, or can take it for its own.
    fn is_the_models(&self) -> bool {
        !self.is_outside() && !self.is_sample() && !self.is_ink()
    }

    /// Another program drew it, not the model.
    pub fn is_outside(&self) -> bool {
        self.name.as_deref().is_some_and(|n| n.starts_with(OUTSIDE))
    }

    /// How long it takes to draw itself.
    pub fn anim_ms(&self) -> f64 {
        self.style.draws_in().unwrap_or_else(|| self.shape.anim_ms())
    }

    /// How far it is painted at `now` from where it was drawn.
    pub fn offset(&self, now: f64) -> Point {
        let Some(glide) = &self.glide else { return self.moved };
        let (at, from) = (glide.at(now), self.shape.anchor());
        Point::new(self.moved.x + at.x - from.x, self.moved.y + at.y - from.y)
    }

    /// Its shape where it is now.
    pub fn placed(&self, now: f64) -> Shape {
        self.shape.grown(self.grown).moved(self.offset(now))
    }

    /// What it is about where the page has taken it, without the way that it goes by itself.
    fn subject(&self) -> Rect {
        let r = self.shape.grown(self.grown).subject();
        Rect::new(r.x + self.moved.x, r.y + self.moved.y, r.w, r.h)
    }

    /// Drawn again at `now` where it was last seen: what it has moved is part of its shape.
    fn drawn_again(self, now: f64) -> Mark {
        let by = self.moved;
        let shifted = |p: &Point| Point::new(p.x + by.x, p.y + by.y);
        let glide = self.glide.map(|g| Glide { path: g.path.iter().map(shifted).collect(), ..g });
        Mark { shape: self.shape.grown(self.grown).moved(by), glide, moved: Point::new(0.0, 0.0), grown: 1.0, drawn_at: now, ..self }
    }

    /// Until when something of it moves that will end, as far as is known now.
    fn busy_until(&self) -> f64 {
        let drawn = self.drawn_at + self.anim_ms().max(APPEAR_MS);
        let arrived = self.glide.as_ref().map_or(drawn, Glide::until);
        let lit = if let Lit::Now(at) = self.lit { at + LIT_MS } else { drawn };
        let struck = self.struck_at.map_or(drawn, |at| at + STRIKE_MS);
        [arrived, lit, struck].into_iter().fold(drawn, f64::max)
    }

    /// When a line that only advances looks another way, with a pen of this width. A thing that never stops rests after `REST_MS`.
    fn next_dash(&self, now: f64, width: f64) -> Option<f64> {
        let (dash, gap) = dash(width);
        let goes_slowly = self.style.march().is_some_and(|ms| ms / (dash + gap) >= STEP_MS);
        let is_moving = self.style.is_endless() && now < self.drawn_at + REST_MS;
        is_moving.then_some(if goes_slowly { now + STEP_MS } else { now })
    }

    /// When a countdown looks another way: the ring of a long one goes slowly, but the number changes when it has to.
    fn next_count(&self, now: f64) -> Option<f64> {
        let Shape::Countdown { seconds, .. } = self.shape else { return None };
        let left = Some(self.drawn_at + seconds * 1000.0 - now).filter(|left| *left > 0.0)?;
        let number = Some(left % 1000.0).filter(|ms| *ms > 0.0).map_or(1000.0, |ms| ms.max(1.0));
        Some(now + number.min((seconds * 1000.0 / RING_STEPS).clamp(16.0, 250.0)))
    }

    /// How much is drawn, from 0 to 1, at the typing pace.
    pub fn typed(&self, now: f64) -> f64 {
        ((now - self.drawn_at) / self.anim_ms()).clamp(0.0, 1.0)
    }

    /// The same for a stroke, slowing down at the end.
    pub fn progress(&self, now: f64) -> f64 {
        let t = self.typed(now);
        1.0 - (1.0 - t) * (1.0 - t)
    }
}

/// What a system draws: each mark, with everything that whoever paints it has to know, on a screen or on a table.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub mark: Mark,
    /// The place that decides which monitor it is on: the one where it was drawn, however much it has grown since.
    pub home: Point,
    /// When it starts to fade (None: it does not fade now).
    pub fade_at: Option<f64>,
    /// What it is drawn with.
    pub pen: Pen,
}

impl Shown {
    /// One with nothing special, which does not fade.
    pub fn plain(shape: Shape, drawn_at: f64) -> Shown {
        Shown { home: shape.home(), mark: Mark::plain(1, shape, drawn_at), fade_at: None, pen: Pen::default() }
    }

    /// How opaque it looks in `now`: it appears, stays, and fades.
    pub fn opacity(&self, now: f64) -> f64 {
        if self.mark.away {
            return 0.0;
        }
        // The «NOW» pops up: it says «now».
        let appear = match self.mark.shape {
            Shape::Now { .. } => 1.0,
            _ => ((now - self.mark.drawn_at) / APPEAR_MS).clamp(0.0, 1.0),
        };
        let fade = self.fade_at.map_or(1.0, |at| 1.0 - ((now - at) / FADE_MS).clamp(0.0, 1.0));
        appear * fade
    }

    /// Between those moments it is the same all the time, or only a bit bigger and smaller.
    fn only_beats(&self, from: f64, to: f64) -> bool {
        let is_all_there = from >= self.mark.busy_until() && self.fade_at.is_none_or(|at| to <= at);
        let advances = self.mark.style.march().is_some() || matches!(self.mark.shape, Shape::Countdown { .. });
        self.mark.away || is_all_there && !advances
    }

    /// It is no longer visible.
    pub fn gone(&self, now: f64) -> bool {
        self.fade_at.is_some_and(|at| now >= at + FADE_MS)
    }

    /// The same one going only along the piece of its path where it went by between those moments. None if it was not going along one.
    fn on_its_way(&self, from: f64, to: f64) -> Option<Shown> {
        let glide = self.mark.glide.as_ref().filter(|g| from < g.until())?;
        let glide = Glide { path: glide.way(from, to), ..glide.clone() };
        Some(Shown { mark: Mark { glide: Some(glide), ..self.mark.clone() }, ..self.clone() })
    }

    /// When it stops looking as in a frame painted at `now`, or None if it stays like that until the marks change.
    pub fn next_change(&self, now: f64) -> Option<f64> {
        // One that is not in view does not cost frames, and one that has gone, never again.
        let mark = &self.mark;
        let moving = match () {
            () if mark.away || self.gone(now) => None,
            () if now < mark.busy_until() => Some(now),
            () => mark.next_dash(now, self.pen.width).or_else(|| mark.next_count(now)),
        };
        let fading = match self.fade_at {
            Some(at) if now < at => Some(at),
            Some(at) if now < at + FADE_MS => Some(now),
            _ => None,
        };
        [moving, fading].into_iter().flatten().reduce(f64::min)
    }
}

/// When a frame painted at `painted` is out of date; infinity if it is good until the marks change. It takes when it was
/// painted, not the current time: the frame just before the end of a movement still needs one more.
pub fn out_of_date(marks: &[Shown], painted: f64) -> f64 {
    marks.iter().filter_map(|m| m.next_change(painted)).fold(f64::INFINITY, f64::min)
}

/// What some marks of a monitor cover in it as they are at `at`: a piece as big as all of them.
fn covered(view: &dyn MarksView, marks: &[Shown], monitor: Rect, at: f64) -> Option<Cover> {
    let areas = view.occupied(marks, monitor);
    let Some(all) = areas.into_iter().reduce(Rect::union).and_then(|a| a.intersection(&monitor)) else {
        return Some(Cover::default());
    };
    // Whole units: the samples are the ones of the desktop.
    let (x, y) = (all.x.floor(), all.y.floor());
    view.cover(marks, Rect::new(x, y, all.max_x().ceil() - x, all.max_y().ceil() - y), monitor, 1.0, at)
}

/// The marks of a monitor, for the systems that draw each one apart. A mark is of the one where it was drawn: when the page takes
/// it out of there, it does not come out in the next one.
pub fn on_monitor(marks: &[Shown], monitor: Rect) -> Vec<Shown> {
    marks.iter().filter(|m| monitor.contains(m.home)).cloned().collect()
}

/// Which part of an area the marks cover, where they come out in the captures: that is not what the screen has there.
#[derive(Clone, Debug, Default)]
pub struct Cover {
    /// On the desktop.
    pub area: Rect,
    /// What is painted there, by rows of `across` pixels spread over it: blue, green, red and how opaque, the colours times that.
    pub px: Vec<u8>,
    pub across: usize,
}

impl Cover {
    /// How much of what is at `at` is still seen: 1 if there is nothing over it. None: the border of something is there, and nobody
    /// can say. With a pixel for each unit of the desktop.
    pub fn seen(&self, at: Point) -> Option<f64> {
        let (x, y) = ((at.x - self.area.x).floor(), (at.y - self.area.y).floor());
        let alpha = |x: f64, y: f64| {
            let is_in = x >= 0.0 && y >= 0.0 && x < self.across as f64;
            is_in.then(|| self.px.get((y as usize * self.across + x as usize) * 4 + 3)).flatten().copied().unwrap_or(0)
        };
        let here = alpha(x, y);
        let is_even = [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)].iter().all(|(dx, dy)| alpha(x + dx, y + dy).abs_diff(here) <= EVEN);
        is_even.then(|| 1.0 - f64::from(here) / 255.0)
    }

    /// How `page`, the blue, green and red of what is at `at`, is seen with what is painted there. With a pixel for each unit of the
    /// desktop.
    pub fn over(&self, at: Point, page: [u8; 3]) -> [u8; 3] {
        let paint = self.paint(at);
        let left = 255 - u32::from(paint[3]);
        std::array::from_fn(|c| (u32::from(paint[c]) + u32::from(page[c]) * left / 255).min(255) as u8)
    }

    fn paint(&self, at: Point) -> [u8; 4] {
        let (x, y) = ((at.x - self.area.x).floor(), (at.y - self.area.y).floor());
        if x < 0.0 || y < 0.0 || x >= self.across as f64 {
            return [0; 4];
        }
        let from = (y as usize * self.across + x as usize) * 4;
        self.px.get(from..from + 4).and_then(|px| px.try_into().ok()).unwrap_or_default()
    }

    /// The cells of the signature of a capture of `display` that have something painted on them.
    pub fn cells(&self, display: &Rect) -> Vec<bool> {
        let mut out = vec![false; SIGNATURE_CELLS];
        let rows = self.px.len() / 4 / self.across.max(1);
        if rows == 0 {
            return out;
        }
        let (w, h) = (display.w / SIGNATURE_COLUMNS as f64, display.h / SIGNATURE_ROWS as f64);
        for i in (0..rows * self.across).filter(|i| self.px[i * 4 + 3] > 0) {
            let x = self.area.x + ((i % self.across) as f64 + 0.5) * self.area.w / self.across as f64 - display.x;
            let y = self.area.y + ((i / self.across) as f64 + 0.5) * self.area.h / rows as f64 - display.y;
            if x >= 0.0 && y >= 0.0 && x < display.w && y < display.h {
                out[(y / h) as usize * SIGNATURE_COLUMNS + (x / w) as usize] = true;
            }
        }
        out
    }
}

/// An image of the captures: when it was taken, and until when there was no other one.
#[derive(Clone, Copy, Debug)]
pub struct Taken {
    pub at: f64,
    pub until: f64,
}

/// What some marks of a monitor paint on it, as they are at some moment. Each piece of it is painted the first time that somebody asks for
/// something that is there: the dark of a spotlight is as big as the screen, and what matters is around a few of its points.
struct Coat {
    view: Arc<dyn MarksView>,
    marks: Vec<Shown>,
    pieces: Pieces,
    at: f64,
    areas: OnceLock<Vec<Rect>>,
    painted: Vec<OnceLock<Piece>>,
}

/// A monitor in squares, by rows. The ones at its right and at its bottom may be smaller.
#[derive(Clone, Copy, PartialEq)]
struct Pieces {
    monitor: Rect,
}

enum Piece {
    /// The same paint all over it.
    Even(Paint),
    Uneven(Cover),
}

/// Blue, green, red and how opaque, the colours times that.
type Paint = [u8; 4];

const BARE: Paint = [0; 4];

impl Pieces {
    fn across(&self) -> usize {
        (self.monitor.w / PIECE).ceil() as usize
    }

    fn count(&self) -> usize {
        self.across() * (self.monitor.h / PIECE).ceil() as usize
    }

    /// The one that a point is in. None: it is out of the monitor.
    fn at(&self, at: Point) -> Option<usize> {
        let (x, y) = ((at.x - self.monitor.x) / PIECE, (at.y - self.monitor.y) / PIECE);
        self.monitor.contains(at).then(|| y as usize * self.across() + x as usize)
    }

    /// With what is next to it, to know the borders there too.
    fn area(&self, i: usize) -> Option<Rect> {
        let (x, y) = ((i % self.across()) as f64, (i / self.across()) as f64);
        let piece = Rect::new(self.monitor.x + PIECE * x, self.monitor.y + PIECE * y, PIECE, PIECE);
        piece.inset(-1.0).intersection(&self.monitor)
    }
}

impl Coat {
    /// What is painted at `at`. None: the border of something is there.
    fn paint(&self, at: Point) -> Option<Paint> {
        let Some(i) = self.pieces.at(at) else { return Some(BARE) };
        match self.piece(i) {
            Piece::Even(paint) => Some(*paint),
            Piece::Uneven(cover) => cover.seen(at).map(|_| cover.paint(at)),
        }
    }

    fn piece(&self, i: usize) -> &Piece {
        self.painted[i].get_or_init(|| {
            let areas = self.areas.get_or_init(|| self.view.occupied(&self.marks, self.pieces.monitor));
            let piece = self.pieces.area(i).filter(|piece| areas.iter().any(|area| area.intersection(piece).is_some()));
            let cover = piece.and_then(|piece| self.view.cover(&self.marks, piece, self.pieces.monitor, 1.0, self.at));
            let Some(cover) = cover else { return Piece::Even(BARE) };
            let first = cover.px.first_chunk().copied().unwrap_or_default();
            if cover.px.chunks_exact(4).all(|px| px == first) { Piece::Even(first) } else { Piece::Uneven(cover) }
        })
    }
}

/// What the app painted on a monitor in some images of it, where that comes out in them.
#[derive(Clone, Default)]
pub struct Painted {
    /// Each way in which the marks were. Of the ones that beat, some moments of it.
    looks: Vec<Arc<Coat>>,
    /// Some of the images may not have them.
    may_be_bare: bool,
    /// The same while something of them came out, went away or advanced, and where the ones that go along a path went by: how that was
    /// exactly in an image is not known.
    half_seen: Vec<Arc<Coat>>,
    ways: Vec<Rect>,
    /// How much is seen through it in each piece of the monitor where that is the same all over it, once somebody has asked.
    whole: OnceCell<Vec<OnceCell<Option<Option<f64>>>>>,
}

impl Painted {
    /// How much of what is at `at` was seen through it, if it was the same all the time. None: it was not, or nobody can say.
    pub fn seen(&self, at: Point) -> Option<f64> {
        if self.ways.iter().any(|w| w.contains(at)) {
            return None;
        }
        let Some(pieces) = self.looks.first().or(self.half_seen.first()).map(|coat| coat.pieces) else { return Some(1.0) };
        let i = pieces.at(at);
        let whole = self.whole.get_or_init(|| vec![OnceCell::new(); pieces.count()]);
        if let Some(seen) = i.and_then(|i| *whole[i].get_or_init(|| self.all_over(i))) {
            return seen;
        }
        if self.half_seen.iter().any(|coat| coat.paint(at) != Some(BARE)) {
            return None;
        }
        self.through(self.looks.iter().map(|coat| coat.paint(at)))
    }

    /// The same in all of a piece. None: it is not.
    fn all_over(&self, i: usize) -> Option<Option<f64>> {
        let even = |coat: &Arc<Coat>| match coat.piece(i) {
            Piece::Even(paint) => Some(*paint),
            Piece::Uneven(_) => None,
        };
        let half_seen: Vec<Paint> = self.half_seen.iter().map(even).collect::<Option<_>>()?;
        let looks: Vec<Paint> = self.looks.iter().map(even).collect::<Option<_>>()?;
        Some(if half_seen.iter().all(|paint| *paint == BARE) { self.through(looks.into_iter().map(Some)) } else { None })
    }

    /// How much is seen through what there is in the same place in each of the looks, if it is the same.
    fn through(&self, looks: impl Iterator<Item = Option<Paint>>) -> Option<f64> {
        let mut looks = self.may_be_bare.then_some(Some(BARE)).into_iter().chain(looks);
        let Some(first) = looks.next() else { return Some(1.0) };
        let first = first?;
        let is_as_it = |paint: Option<Paint>| paint.is_some_and(|paint| paint.iter().zip(first).all(|(a, b)| a.abs_diff(b) <= EVEN));
        looks.all(is_as_it).then(|| 1.0 - f64::from(first[3]) / 255.0)
    }

    /// Each way in which it was, by itself: an image has one of them, or nearly, and nobody knows which one. Empty if there was nothing.
    pub fn each(self) -> Vec<Painted> {
        let coats = || self.looks.iter().chain(&self.half_seen);
        if coats().all(|coat| coat.marks.is_empty()) {
            return Vec::new();
        }
        let one = |looks: Vec<Arc<Coat>>| Painted { looks, ways: self.ways.clone(), ..Painted::default() };
        coats().map(|coat| one(vec![coat.clone()])).chain(self.may_be_bare.then(|| one(Vec::new()))).collect()
    }
}

/// The image where the place of a mark was chosen.
#[derive(Clone, Debug)]
pub struct Seen {
    pub image: Arc<Bgra>,
    /// When it was on the screen.
    pub at: f64,
    /// Its monitor.
    pub display: Rect,
    /// What the app itself had drawn there: it is not what the mark is about.
    pub cover: Option<Cover>,
}

impl PartialEq for Seen {
    fn eq(&self, other: &Seen) -> bool {
        Arc::ptr_eq(&self.image, &other.image)
    }
}

/// A mark that stays with what it is about.
#[derive(Clone, Debug)]
pub struct Stuck {
    pub id: u64,
    /// With the number, it says which one it is: one that takes the place of another is not it.
    pub drawn_at: f64,
    /// What it is about, and its place: `Shape::subject` and `Shape::anchor`.
    pub subject: Rect,
    pub anchor: Point,
    pub stick: Stick,
    /// Another program asked for it: it counts with the screen as it was then, and not with the image that the app had.
    pub is_outside: bool,
    /// Only the first time.
    pub seen: Option<Seen>,
}

impl Stuck {
    pub fn is_as(&self, other: &Stuck) -> bool {
        (self.id, self.drawn_at) == (other.id, other.drawn_at)
    }
}

/// Where what a mark is about is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Went {
    pub id: u64,
    pub drawn_at: f64,
    /// How far from where it was.
    pub moved: Point,
    /// How big it is, in times what it was.
    pub grown: f64,
    /// It is not in view.
    pub is_away: bool,
}

/// Whoever says where the marks that stay with something have to be.
pub trait Follower: Send + Sync {
    /// The marks have changed. It must not wait for anything.
    fn poke(&self);
    /// The model has been given an image, and may draw something on what is there; or the order is over, and it will not.
    fn expect(&self, _on: bool) {}
}

/// How marks are drawn in a system.
pub trait MarksView: Send + Sync {
    /// Current marks. Arrive with every change; must not wait for anything.
    fn show(&self, marks: Vec<Shown>);
    /// Marks appear in screen captures (Linux): remove them for the model's view.
    fn in_captures(&self) -> bool {
        false
    }
    /// Remove marks from the screen while `take` runs, receiving from when they are no longer visible.
    fn hidden(&self, take: &mut dyn FnMut(f64)) {
        take(super::clock::now_ms());
    }
    /// Where they appear in captures, what they occupy in `monitor`: the guide's watcher does not look at them.
    fn occupied(&self, _marks: &[Shown], _monitor: Rect) -> Vec<Rect> {
        Vec::new()
    }
    /// The same, exactly, in an `area` of the `monitor`, as they are at `now`, with these many pixels in each unit of it.
    fn cover(&self, _marks: &[Shown], _area: Rect, _monitor: Rect, _per: f64, _now: f64) -> Option<Cover> {
        None
    }
}

/// Why they were removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleared {
    /// Esc.
    Escape,
    /// `clear_marks`.
    Model,
    /// Input of the app, which changes the screen.
    Input,
    /// The user performed a step of a walk.
    Step,
    /// The task was stopped, or ended with a step still to do.
    Ended,
}

impl Cleared {
    pub fn code(self) -> &'static str {
        match self {
            Cleared::Escape => "escape",
            Cleared::Model => "model",
            Cleared::Input => "input",
            Cleared::Step => "step",
            Cleared::Ended => "ended",
        }
    }
}

/// When a signal runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trigger {
    /// The tracked line reaches this x on the desktop. Becomes valid again if the line starts over.
    Line(f64),
    /// This time arrives, once.
    At(f64),
    /// The user clicks inside, once. They form from one zone into one, in order: a walk.
    Click(Rect),
}

/// What a signal does. Only draws: never sends input.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Add(Option<String>, Shape, Box<Extra>),
    Erase(String),
    Strike(String),
    /// Moves the mark with that name along a path, in these milliseconds, once or without end.
    Glide(String, Vec<Point>, f64, bool),
}

#[derive(Clone, Debug)]
struct Cue {
    trigger: Trigger,
    action: Action,
    fired: bool,
}

/// What a step waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UserStep {
    /// `wait_user`: a click inside the area. Without it, a click anywhere, typing or the wheel.
    Click(Option<Rect>),
    /// `wait_keys`: what the user types.
    Keys,
}

/// How the awaited step goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Pending,
    Clicked,
    /// They typed and paused.
    Typed,
}

#[derive(Clone, Copy, Debug)]
struct UserWait {
    step: UserStep,
    clicked: bool,
    /// When they last pressed a key or, if the step is not typing, moved the wheel. And if there has been any key.
    worked_at: Option<f64>,
    has_typed: bool,
    /// Since when it is awaited, which says which step it is.
    since: f64,
    /// They did it some other way: what they had to click is not there any more.
    is_gone: bool,
}

impl UserWait {
    fn paused(&self, now: f64) -> bool {
        self.worked_at.is_some_and(|t| now - t >= WORKED_PAUSE_MS)
    }

    fn click(&mut self, at: Point) {
        self.clicked |= matches!(self.step, UserStep::Click(area) if hit(area, at));
    }
}

/// What a step waits for a click on, for whoever looks whether it is still there.
pub struct Target {
    /// Which step it is of.
    pub since: f64,
    /// Where it is now, on the desktop.
    pub area: Rect,
    /// The image where the model saw it, and where it was there: from before the user did anything, whenever they did it.
    pub seen: (Arc<Frame>, Rect),
}

/// A reply is drawing, and nobody knows yet whether it is a step for the user.
#[derive(Clone, Copy, Debug)]
struct Drawing {
    since: f64,
    /// What they did that takes control, if it was no step after all.
    held: Option<Rejection>,
}

/// What the user did last during a walk, or while a reply draws. They may do a step before it is asked for: as soon as
/// they see it, or while the model still thinks.
#[derive(Clone, Copy, Debug, Default)]
struct Did {
    click: Option<(Point, f64)>,
    typed_at: Option<f64>,
}

fn hit(area: Option<Rect>, at: Point) -> bool {
    area.is_none_or(|a| a.inset(-CLICK_MARGIN).contains(at))
}

/// The mark that is on a zone, if there is one, with what comes with it here.
fn on_zone<T>(zone: &Rect, marks: impl Iterator<Item = (Rect, T)>) -> Option<(Rect, T)> {
    let size = |r: &Rect| r.w * r.h;
    // How much of the two is of both.
    let shared = |about: &Rect| {
        let (a, b) = (about.inset(-CLICK_MARGIN), zone.inset(-CLICK_MARGIN));
        a.intersection(&b).map(|both| size(&both) / (size(&a) + size(&b) - size(&both)))
    };
    let on_it = marks.filter_map(|(about, with)| Some((shared(&about)?, about, with))).max_by(|a, b| a.0.total_cmp(&b.0));
    on_it.map(|(_, about, with)| (about, with))
}

/// Where a zone is after what the marks are about has gone from one place to another: it goes with the mark that is on it.
fn goes_with(zone: &Rect, marks: impl Iterator<Item = (Rect, Rect)>) -> Rect {
    let Some((was, is)) = on_zone(zone, marks) else { return *zone };
    let k = if was.w > 0.0 { is.w / was.w } else { 1.0 };
    let (from, to) = (was.middle(), is.middle());
    Rect::new(to.x + (zone.x - from.x) * k, to.y + (zone.y - from.y) * k, zone.w * k, zone.h * k)
}

/// What the guide watcher has to look at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideState {
    /// Changes when marks are removed or another zone is followed: what was learned from the line no longer applies.
    pub generation: u64,
    /// The zone, on the desktop, through which the followed line goes.
    pub follow: Option<Rect>,
}

/// The current guide: which marks are its own and when it was last touched.
#[derive(Clone, Copy, Debug)]
struct Guide {
    from: f64,
    /// What is drawn later, from a new task, is no longer its own.
    until: Option<f64>,
    touched: f64,
}

/// What a mark has besides its shape and its name, in desktop pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extra {
    pub style: Style,
    pub picture: Option<Picture>,
    pub seen: Option<Seen>,
}

#[derive(Default)]
struct State {
    marks: Vec<Mark>,
    /// What everything is drawn with where a drawing does not say otherwise.
    pen: Pen,
    /// Somebody follows what the marks are about, and the images where the places of the last ones were chosen, for them.
    is_followed: bool,
    seen: Vec<(u64, Seen)>,
    /// The ones whose place says nothing now of what they are about (see `Board::followed`).
    elsewhere: Vec<(u64, f64)>,
    speaking: bool,
    /// When the user last stopped talking.
    spoke_at: f64,
    /// When they last moved the pointer while they talked.
    pointed_at: Option<f64>,
    /// Where it was a moment ago in this sentence, and since when.
    hand: Option<(Point, f64)>,
    /// The last two places where the app has taken it.
    taken_to: [Option<Point>; 2],
    /// The last ones that faded, and when, for `keep_marks`.
    gone: Vec<Mark>,
    gone_at: f64,
    next_id: u64,
    /// When the task in progress was asked for.
    asked_at: f64,
    guide: Option<Guide>,
    follow: Option<Rect>,
    cues: Vec<Cue>,
    generation: u64,
    waiting: Option<UserWait>,
    /// The monitor that the last awaited step was asked from.
    asked_from: Option<Rect>,
    /// The task in progress is a walk: the user's mouse and keys are part of it until it ends.
    walking: bool,
    /// The time of a click whose location the system did not report: the zone changing confirms it.
    unseen_click: Option<f64>,
    /// A reply is drawing, and it has sent no input since.
    drawing: Option<Drawing>,
    /// The image that the model asks for the next step from. And the one of the awaited step, with the place where it asked for the
    /// click. Only where the captures have the marks.
    asks_on: Option<Arc<Frame>>,
    asked_on: Option<(Arc<Frame>, Rect)>,
    did: Did,
    /// How many captures are being taken without the marks, and when the last one ended.
    aside: usize,
    aside_until: f64,
}

impl State {
    fn fade_at(&self, mark: &Mark) -> Option<f64> {
        match mark.shape {
            Shape::Now { .. } => return Some(mark.drawn_at + NOW_MS),
            Shape::Countdown { seconds, .. } => return Some(mark.drawn_at + seconds * 1000.0 + ZERO_MS),
            _ => {}
        }
        // While a step is awaited, what is on the screen is that step, whichever task drew it.
        if mark.kept || self.speaking || self.waiting.is_some() {
            return None;
        }
        // One that is still on its way gets there.
        let arrives = mark.glide.as_ref().filter(|g| !g.repeats).map_or(mark.drawn_at, |g| g.from + g.ms);
        let last = mark.drawn_at.max(self.spoke_at);
        if let Some(stay) = mark.style.stay {
            return Some(last.max(arrives) + stay);
        }
        let hold = self.pen.seconds * 1000.0;
        // They want to see where it goes.
        let hold = if mark.style.stick == Some(Stick::Object) { hold.max(HUNT_MS) } else { hold };
        if mark.is_outside() {
            // Each on its own: a card of another program is not part of the guide of the model.
            let stays = if mark.shape.is_guide() { GUIDE_IDLE_MS } else { hold };
            return Some(last + stays);
        }
        let guided = self
            .guide
            .filter(|g| mark.drawn_at >= g.from && g.until.is_none_or(|u| mark.drawn_at < u));
        Some(match guided {
            Some(g) => g.touched.max(self.spoke_at) + GUIDE_IDLE_MS,
            None => last.max(arrives) + hold,
        })
    }

    /// A piece of guide, a signal, or a zone to follow: the guide starts or stays alive.
    fn touch_guide(&mut self, now: f64) {
        match self.guide.as_mut() {
            Some(g) if g.until.is_none() => g.touched = now,
            _ => self.guide = Some(Guide { from: now - GUIDE_BEFORE_MS, until: None, touched: now }),
        }
    }

    /// Whether it stays with what it is about, and how. The ones that are a panel of the app, or a guide over a line that moves,
    /// have their place on the screen.
    fn sticks(&self, mark: &Mark) -> Option<Stick> {
        match mark.style.stick {
            Some(Stick::Screen) => None,
            Some(other) => Some(other),
            None => (self.pen.follows && self.follow.is_none() && mark.shape.is_about_a_place()).then_some(Stick::Page),
        }
    }

    /// The ones that do not go with anything any more are seen where they are: nobody will say that what they are about is back.
    fn loosen(&mut self) {
        let stuck: Vec<u64> = self.marks.iter().filter(|m| self.sticks(m).is_some()).map(|m| m.id).collect();
        self.marks.iter_mut().filter(|m| !stuck.contains(&m.id)).for_each(|m| m.away = false);
        self.elsewhere.retain(|(id, _)| stuck.contains(id));
    }

    /// Draws, or replaces the one with the same name in its place. Returns its number.
    fn insert(&mut self, name: Option<String>, shape: Shape, extra: Extra, now: f64) -> u64 {
        let seen = extra.seen.filter(|_| self.is_followed);
        // Something that moves is not any more where the model saw it: the mark comes out when it is known where it is.
        let is_away = self.is_followed && extra.style.stick == Some(Stick::Object);
        let id = self.put(name, shape, extra.style, extra.picture, now);
        self.marks.iter_mut().filter(|m| m.id == id).for_each(|m| m.away = is_away);
        self.seen.retain(|(other, _)| *other != id);
        self.seen.extend(seen.map(|seen| (id, seen)));
        id
    }

    fn put(&mut self, name: Option<String>, shape: Shape, style: Style, picture: Option<Picture>, now: f64) -> u64 {
        let mark = Mark { name: name.clone(), style, picture, ..Mark::plain(self.next_id + 1, shape, now) };
        let is_outside = mark.is_outside();
        if mark.shape.is_guide() && !is_outside {
            self.touch_guide(now);
        }
        let same_name = |m: &Mark| name.is_some() && m.name == name;
        // Drawn again in the same place, to look another way: «in green», when it was already there.
        let can_be_again = |m: &Mark| mark.is_the_models() && m.is_the_models() && (name.is_none() || m.name.is_none());
        let again = |m: &Mark| can_be_again(m) && m.placed(now).is_again(&mark.shape);
        if let Some(i) = self.marks.iter().position(same_name).or_else(|| self.marks.iter().position(again)) {
            let old = &mut self.marks[i];
            let (id, kept, name) = (old.id, old.kept, mark.name.clone().or_else(|| old.name.take()));
            *old = Mark { id, kept, name, ..mark };
            return id;
        }
        self.next_id += 1;
        self.marks.push(mark);
        // Each one has its room: another program does not push out what an order shows.
        let is_like_it = |m: &Mark| m.is_outside() == is_outside;
        if self.marks.iter().filter(|m| is_like_it(m)).count() > MAX_MARKS
            && let Some(oldest) = self.marks.iter().position(is_like_it)
        {
            self.marks.remove(oldest);
        }
        self.next_id
    }

    fn remove(&mut self, name: &str) -> bool {
        let before = self.marks.len();
        self.marks.retain(|m| m.name.as_deref() != Some(name));
        self.marks.len() != before
    }

    fn strike(&mut self, name: &str, now: f64) -> bool {
        let mut any = false;
        for m in self.marks.iter_mut().filter(|m| m.name.as_deref() == Some(name)) {
            m.struck_at.get_or_insert(now);
            any = true;
        }
        any
    }

    /// The mark with that name goes along `path`, from where it is.
    fn glide(&mut self, name: &str, path: &[Point], ms: f64, repeats: bool, now: f64) -> bool {
        let mut any = false;
        for m in self.marks.iter_mut().filter(|m| m.name.as_deref() == Some(name)) {
            let at = m.placed(now).anchor();
            // What it moves with the page is on top of its way.
            let from = Point::new(at.x - m.moved.x, at.y - m.moved.y);
            let mut way = vec![from];
            way.extend(path.iter().map(|p| Point::new(p.x - m.moved.x, p.y - m.moved.y)));
            m.glide = Some(Glide { path: way, from: now, ms: ms.max(1.0), repeats });
            any = true;
        }
        any
    }

    fn run(&mut self, action: Action, now: f64) {
        match action {
            Action::Add(name, shape, extra) => {
                self.insert(name, shape, *extra, now);
            }
            Action::Glide(name, path, ms, repeats) => {
                self.glide(&name, &path, ms, repeats, now);
            }
            Action::Erase(name) => {
                self.remove(&name);
            }
            Action::Strike(name) => {
                self.strike(&name, now);
            }
        }
    }

    /// There is a guide waiting for the user.
    fn expects_user(&self) -> bool {
        self.walking || self.waiting.is_some() || self.armed_click().is_some()
    }

    /// They did something else than what is awaited, and paused, and its place can say whether it was the same step done some other way.
    fn has_worked_instead(&self, now: f64) -> bool {
        let Some(wait) = self.waiting.filter(|w| w.paused(now)) else { return false };
        let UserStep::Click(Some(zone)) = wait.step else { return true };
        let marks = self.marks.iter().filter(|m| m.is_the_models()).map(|m| (m.subject(), m));
        let Some((_, mark)) = on_zone(&zone, marks) else { return true };
        // The wheel only takes it out of view.
        !(self.elsewhere.contains(&(mark.id, mark.drawn_at)) || mark.away && !wait.has_typed)
    }

    /// What the user does now can be a step, also one that nobody has asked for yet.
    fn can_be_step(&self) -> bool {
        self.expects_user() || self.drawing.is_some()
    }

    /// Nobody waits for the user any more, and what they did was no step.
    fn over(&mut self) {
        self.walking = false;
        self.waiting = None;
        self.unseen_click = None;
        self.drawing = None;
        (self.asks_on, self.asked_on) = (None, None);
        self.did = Did::default();
    }

    /// The armed click zone: the one from the first unfulfilled click signal.
    fn armed_click(&self) -> Option<Rect> {
        self.cues.iter().find_map(|c| match c.trigger {
            Trigger::Click(area) if !c.fired => Some(area),
            _ => None,
        })
    }

    /// Where the user is expected to click, now or in the next steps.
    fn zones(&mut self) -> impl Iterator<Item = &mut Rect> {
        let waiting = self.waiting.as_mut().and_then(|w| match &mut w.step {
            UserStep::Click(area) => area.as_mut(),
            UserStep::Keys => None,
        });
        let steps = self.cues.iter_mut().filter(|c| !c.fired).filter_map(|c| match &mut c.trigger {
            Trigger::Click(area) => Some(area),
            Trigger::Line(_) | Trigger::At(_) => None,
        });
        waiting.into_iter().chain(steps)
    }

    /// A zone of a reply that began at `since`, where it is now: the model gave it in the image where it drew its marks, and the
    /// page may have moved since then.
    fn zone_now(&self, zone: Rect, since: Option<f64>) -> Rect {
        let is_of_it = |m: &&Mark| m.is_the_models() && since.is_some_and(|t| m.drawn_at >= t);
        let drawn = self.marks.iter().filter(is_of_it).map(|m| (m.shape.subject(), m.subject()));
        goes_with(&zone, drawn)
    }

    /// The user clicked in the armed zone: its signals run.
    fn click_cues(&mut self, area: Rect, now: f64) -> usize {
        let mut due = Vec::new();
        for cue in self.cues.iter_mut().filter(|c| !c.fired && c.trigger == Trigger::Click(area)) {
            cue.fired = true;
            due.push(cue.action.clone());
        }
        let count = due.len();
        for action in due {
            self.run(action, now);
        }
        if count > 0 {
            self.touch_guide(now);
        }
        count
    }

    /// The ones that already left go to `gone`.
    fn prune(&mut self, now: f64) {
        let (mut stay, mut went) = (Vec::new(), Vec::new());
        for m in std::mem::take(&mut self.marks) {
            match self.fade_at(&m) {
                Some(at) if now >= at + FADE_MS => went.push(m),
                _ => stay.push(m),
            }
        }
        self.marks = stay;
        // The «NOW» does not return with `keep_marks`: it was for a moment, like a countdown. Nor does what another program drew.
        // Nor a sample of the pen, what the user went round, or what went out of view and nobody knows where it is.
        went.retain(|m| !matches!(m.shape, Shape::Now { .. } | Shape::Countdown { .. }) && m.is_the_models() && !m.away);
        if !went.is_empty() {
            self.gone = went;
            self.gone_at = now;
        }
    }

    fn snapshot(&self) -> Vec<Shown> {
        // Whoever paints them only has to put each one in its place.
        let sized = |m: &Mark| Mark { shape: m.shape.grown(m.grown), grown: 1.0, ..m.clone() };
        let shown = |m: &Mark| Shown { mark: sized(m), home: m.shape.home(), fade_at: self.fade_at(m), pen: m.style.pen(self.pen) };
        self.marks.iter().map(shown).collect()
    }
}

/// The marks as the system has been given them, one time after another, where they come out in the captures: an image has the ones that
/// there were when it was taken.
#[derive(Default)]
struct Past {
    /// The last ones.
    given: Given,
    before: VecDeque<Given>,
}

struct Given {
    marks: Vec<Shown>,
    /// Until when they were the last ones.
    until: f64,
    /// How they looked at the moments that somebody has asked for.
    coats: Vec<Arc<Coat>>,
}

impl Default for Given {
    fn default() -> Given {
        Given { marks: Vec::new(), until: f64::INFINITY, coats: Vec::new() }
    }
}

impl Past {
    fn give(&mut self, marks: &[Shown], now: f64) {
        self.before.retain(|given| now - given.until < PAST_MS);
        self.before.iter_mut().filter(|given| now - given.until >= COAT_MS).for_each(|given| given.coats.clear());
        if self.given.marks != marks {
            let was = std::mem::replace(&mut self.given, Given { marks: marks.to_vec(), ..Given::default() });
            self.before.push_back(Given { until: now, ..was });
        }
        if self.before.len() > PAST {
            self.before.pop_front();
        }
    }
}

impl Given {
    /// How the ones of a monitor look at `at`.
    fn coat(&mut self, view: &Arc<dyn MarksView>, monitor: Rect, at: f64) -> Arc<Coat> {
        let pieces = Pieces { monitor };
        let is_the_same = |coat: &&Arc<Coat>| coat.pieces == pieces && (coat.at == at || coat.at < at && out_of_date(&coat.marks, coat.at) > at);
        if let Some(coat) = self.coats.iter().find(is_the_same) {
            return coat.clone();
        }
        let mut marks = on_monitor(&self.marks, monitor);
        marks.retain(|m| !m.gone(at));
        let painted = std::iter::repeat_with(OnceLock::new).take(pieces.count()).collect();
        let coat = Arc::new(Coat { view: view.clone(), marks, pieces, at, areas: OnceLock::new(), painted });
        self.coats.retain(|coat| at - coat.at < COAT_MS);
        self.coats.push(coat.clone());
        coat
    }
}

/// The marks that exist. The brain sets them, Esc or the input removes them, and a system draws them.
#[derive(Default)]
pub struct Board {
    state: Mutex<State>,
    view: Mutex<Option<Arc<dyn MarksView>>>,
    /// Taken while the marks are handed over to the system.
    showing: Mutex<()>,
    past: Mutex<Past>,
    /// There is a guide watcher in progress.
    watched: std::sync::atomic::AtomicBool,
    /// Whoever saves what the user changes of the pen.
    keeper: Mutex<Option<Arc<dyn PenKeeper>>>,
    follower: Mutex<Option<Arc<dyn Follower>>>,
}

impl Board {
    pub fn new() -> Arc<Board> {
        Arc::new(Board::default())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn view(&self) -> Option<Arc<dyn MarksView>> {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_view(&self, view: Arc<dyn MarksView>) {
        *self.view.lock().unwrap_or_else(|e| e.into_inner()) = Some(view);
    }

    /// This system knows how to draw them.
    pub fn available(&self) -> bool {
        self.view().is_some()
    }

    /// What the current marks occupy in the `monitor` captures.
    pub fn occupied(&self, now: f64, monitor: Rect) -> Vec<Rect> {
        let Some(view) = self.view().filter(|v| v.in_captures()) else { return Vec::new() };
        view.occupied(&on_monitor(&self.snapshot(now), monitor), monitor)
    }

    fn past(&self) -> MutexGuard<'_, Past> {
        self.past.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The marks that the system had at that moment, which may be a bit before now.
    fn shown_at(&self, at: f64) -> Vec<Shown> {
        let past = self.past();
        let given = past.before.iter().find(|given| at < given.until).unwrap_or(&past.given);
        given.marks.iter().filter(|m| !m.gone(at)).cloned().collect()
    }

    /// From when until when the system was given the marks that an image has. One that stays on the screen has the last ones: with others
    /// there would have been another image.
    fn given_for(&self, image: &Taken) -> (f64, f64) {
        let rest = image.until - BACK_MS;
        let is_still = || out_of_date(&self.shown_at(rest), rest) > image.until;
        if rest >= image.at && is_still() { (rest, rest) } else { (image.at - PAINTED_MS, image.at + COPIED_MS) }
    }

    /// What the marks cover in a capture of the `monitor` that was taken at that moment. None where they do not come out in them.
    pub fn cover(&self, at: f64, monitor: Rect) -> Option<Cover> {
        let view = self.view().filter(|v| v.in_captures())?;
        let at = at + COPIED_MS;
        covered(&*view, &on_monitor(&self.shown_at(at), monitor), monitor, at)
    }

    /// The same of a piece of it, `area`, with `most` pixels in its longest side at most.
    pub fn cover_in(&self, at: f64, monitor: Rect, area: Rect, most: f64) -> Option<Cover> {
        let view = self.view().filter(|v| v.in_captures())?;
        let area = area.intersection(&monitor)?;
        let (x, y) = (area.x.floor(), area.y.floor());
        let area = Rect::new(x, y, area.max_x().ceil() - x, area.max_y().ceil() - y);
        let at = at + COPIED_MS;
        view.cover(&on_monitor(&self.shown_at(at), monitor), area, monitor, (most / area.w.max(area.h)).min(1.0), at)
    }

    /// All that the marks can have painted in some images of the `monitor`, one after another.
    pub fn painted(&self, taken: &[Taken], monitor: Rect) -> Painted {
        let mut out = Painted::default();
        let Some(view) = self.view().filter(|v| v.in_captures()) else { return out };
        let mut whens: Vec<(f64, f64)> = Vec::new();
        for (from, to) in taken.iter().map(|image| self.given_for(image)) {
            match whens.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => whens.push((from, to)),
            }
        }
        let Some(first) = whens.first().map(|w| w.0) else { return out };
        out.may_be_bare = taken.iter().any(|image| self.were_aside(image.at));
        let mut past = self.past();
        let Past { given, before } = &mut *past;
        let mut since = f64::NEG_INFINITY;
        for given in before.iter_mut().filter(|given| given.until >= first).chain([given]) {
            let (marks, until) = (on_monitor(&given.marks, monitor), given.until);
            let is_then = |(from, to): &(f64, f64)| from <= to;
            for (from, to) in whens.iter().map(|(from, to)| (from.max(since), to.min(until))).filter(is_then) {
                if out_of_date(&marks, from) > to {
                    let look = given.coat(&view, monitor, to);
                    if !out.looks.iter().any(|other| Arc::ptr_eq(other, &look)) {
                        out.looks.push(look);
                    }
                    continue;
                }
                // Always at the same moments: the next image has most of them too.
                let (first, last) = ((from / PAINTED_EVERY_MS).floor(), (to / PAINTED_EVERY_MS).ceil());
                let moments = (0..=(last - first) as u32).map(|i| (first + f64::from(i)) * PAINTED_EVERY_MS);
                let looks = if marks.iter().all(|m| m.only_beats(from, to)) { &mut out.looks } else { &mut out.half_seen };
                looks.extend(moments.map(|at| given.coat(&view, monitor, at)));
                let went = marks.iter().filter_map(|m| m.on_its_way(from, to)).collect::<Vec<_>>();
                if !went.is_empty() {
                    // The pixels at the border are painted only in part.
                    out.ways.extend(view.occupied(&went, monitor).iter().map(|r| r.inset(-1.0)));
                }
            }
            since = until;
        }
        out
    }

    /// The marks look the same in all the captures of the `monitor` of that time: nobody changed them, and none of them moves by itself.
    pub fn were_still(&self, from: f64, to: f64, monitor: Rect) -> bool {
        let to = to + COPIED_MS;
        let marks = |at: f64| on_monitor(&self.shown_at(at), monitor);
        let (first, last) = (marks(from), marks(to));
        // That now it is known when one will go, or that it will not, is not seen.
        let is_as_it_was = |(was, is): (&Shown, &Shown)| (&was.mark, was.home, was.pen) == (&is.mark, is.home, is.pen);
        out_of_date(&first, from) > to && first.len() == last.len() && first.iter().zip(&last).all(is_as_it_was)
    }

    /// What the marks that were moving by themselves at that moment occupy in the captures of the `monitor`. Nothing where they do not
    /// come out in them.
    pub fn moving(&self, at: f64, monitor: Rect) -> Vec<Rect> {
        let Some(view) = self.view().filter(|v| v.in_captures()) else { return Vec::new() };
        let mut marks = on_monitor(&self.shown_at(at), monitor);
        marks.retain(|m| m.next_change(at).is_some_and(|next| next <= at + SOON_MS));
        if marks.is_empty() { Vec::new() } else { view.occupied(&marks, monitor) }
    }

    /// Sends the current state to the system and to whoever follows it, without the lock taken.
    fn changed(&self, now: f64) {
        if self.show(now) {
            let follower = self.follower.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(follower) = follower {
                follower.poke();
            }
        }
    }

    /// The model has been given an image, and may draw something on it; or the order is over.
    fn expect(&self, on: bool) {
        let follower = self.follower.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(follower) = follower {
            follower.expect(on);
        }
    }

    /// The same, only to the system. True if there is somebody to follow what the marks are about.
    fn show(&self, now: f64) -> bool {
        // One after another: the last that the system is given is how they are.
        let _turn = self.showing.lock().unwrap_or_else(|e| e.into_inner());
        let (snapshot, is_followed) = {
            let mut s = self.lock();
            s.prune(now);
            (s.snapshot(), s.is_followed)
        };
        if let Some(view) = self.view() {
            if view.in_captures() {
                self.past().give(&snapshot, now);
            }
            view.show(snapshot);
        }
        is_followed
    }

    pub fn set_follower(&self, follower: Arc<dyn Follower>) {
        *self.follower.lock().unwrap_or_else(|e| e.into_inner()) = Some(follower);
        self.lock().is_followed = true;
    }

    /// The marks that stay with what they are about.
    pub fn stuck(&self, now: f64) -> Vec<Stuck> {
        let mut s = self.lock();
        s.prune(now);
        let mut seen = std::mem::take(&mut s.seen);
        let mut take = |id: u64| seen.iter().position(|(other, _)| *other == id).map(|i| seen.swap_remove(i).1);
        let mut stuck = |m: &Mark| {
            let (subject, anchor, stick) = (m.shape.subject(), m.shape.anchor(), s.sticks(m)?);
            Some(Stuck { id: m.id, drawn_at: m.drawn_at, subject, anchor, stick, is_outside: m.is_outside(), seen: take(m.id) })
        };
        s.marks.iter().filter_map(&mut stuck).collect()
    }

    /// Draws a mark (in desktop pixels) and returns its number.
    pub fn add(&self, shape: Shape, now: f64) -> u64 {
        self.add_named(None, shape, now)
    }

    /// Like `add`; with a name, it replaces the one that already had it.
    pub fn add_named(&self, name: Option<&str>, shape: Shape, now: f64) -> u64 {
        self.draw(name, shape, Extra::default(), now)
    }

    /// Like `add_named`, with what it has of its own.
    pub fn draw(&self, name: Option<&str>, shape: Shape, extra: Extra, now: f64) -> u64 {
        let id = {
            let mut s = self.lock();
            s.prune(now);
            s.insert(name.map(str::to_string), shape, extra, now)
        };
        self.changed(now);
        id
    }

    /// What everything is drawn with from now on, also what is on the screen already.
    pub fn set_pen(&self, pen: Pen, now: f64) {
        {
            let mut s = self.lock();
            if s.pen == pen {
                return;
            }
            s.prune(now);
            s.pen = pen;
            if s.marks.is_empty() {
                return;
            }
            s.loosen();
        }
        self.changed(now);
    }

    pub fn pen(&self) -> Pen {
        self.lock().pen
    }

    pub fn set_keeper(&self, keeper: Arc<dyn PenKeeper>) {
        *self.keeper.lock().unwrap_or_else(|e| e.into_inner()) = Some(keeper);
    }

    /// What the user asks to change of how everything is drawn, also what is on the screen. If it cannot be saved, everything
    /// stays as it was. `order`: the words that it comes from.
    pub fn ask_pen(&self, change: &PenChange, order: u64, now: f64) -> Result<Pen, String> {
        let keeper = self.keeper.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let pen = keeper.ok_or("this computer has nowhere to keep it")?.keep(change, order)?;
        self.set_pen(pen, now);
        Ok(pen)
    }

    /// With nothing on the screen, a stroke and two letters say for a moment how things are drawn now.
    pub fn sample(&self, display: &Rect, now: f64) {
        {
            let mut s = self.lock();
            s.prune(now);
            if s.marks.iter().any(|m| !m.is_sample()) || self.view().is_none() {
                return;
            }
            let (u, c) = (display.h / 100.0, Point::new(display.x + display.w / 2.0, display.y + display.h * 0.42));
            let pts = (0..7).map(|i| Point::new(c.x + (f64::from(i) * 4.0 - 16.0) * u, c.y + if i % 2 == 0 { 2.5 } else { -2.5 } * u));
            let stroke = Shape::Stroke { pts: pts.collect(), join: Join::Path };
            let letters = Shape::Text { at: Point::new(c.x + 11.0 * u, c.y - 2.5 * u), text: "Aa".into() };
            let style = Style { stay: Some(SAMPLE_MS), stick: Some(Stick::Screen), ..Style::default() };
            for (name, shape) in [("line", stroke), ("letters", letters)] {
                s.insert(Some(format!("{SAMPLE}{name}")), shape, Extra { style: style.clone(), ..Extra::default() }, now);
            }
        }
        self.changed(now);
    }

    /// What the user has gone round with the pointer while they said `words`, drawn back to them: that is what was understood.
    /// What they went round with other words is over, unless they asked to keep it.
    pub fn ink(&self, turns: &[Turn], words: u64, now: f64) {
        let these = format!("{INK}{words} ");
        if !turns.is_empty() {
            self.lock().marks.retain(|m| !m.is_ink() || m.kept || m.name.as_ref().is_some_and(|n| n.starts_with(&these)));
        }
        for (i, turn) in turns.iter().enumerate() {
            let shape = Shape::Stroke { pts: turn.pts.clone(), join: Join::Path };
            let style = Style { anim: Some(Anim::Draw), time: Some(INK_MS), stay: Some(HOLD_MS), ..Style::default() };
            self.draw(Some(&format!("{these}{} {i}", now as u64)), shape, Extra { style, ..Extra::default() }, now);
        }
    }

    /// `glide name …`: that mark goes along a path. True if there was one.
    pub fn glide(&self, name: &str, path: &[Point], ms: f64, repeats: bool, now: f64) -> bool {
        let had = {
            let mut s = self.lock();
            s.prune(now);
            s.glide(name, path, ms, repeats, now)
        };
        if had {
            self.changed(now);
        }
        had
    }

    /// What some marks are about has moved, or has gone out of view.
    pub fn went(&self, news: &[Went], now: f64) {
        self.followed(news, Vec::new(), now);
    }

    /// The same. `elsewhere`: the ones whose place says nothing now of what they are about, by their number and when they were drawn.
    /// It has gone out of view with its page, or nobody knows where it is.
    pub fn followed(&self, news: &[Went], elsewhere: Vec<(u64, f64)>, now: f64) {
        let any = {
            let mut s = self.lock();
            s.elsewhere = elsewhere;
            let mut any = false;
            // Where what each mark is about was, and where it is.
            let mut gone: Vec<(Rect, Rect)> = Vec::new();
            for m in s.marks.iter_mut() {
                let was = m.subject();
                if let Some(new) = news.iter().find(|n| (n.id, n.drawn_at) == (m.id, m.drawn_at))
                    && (m.moved, m.grown, m.away) != (new.moved, new.grown, new.is_away)
                {
                    (m.moved, m.grown, m.away) = (new.moved, new.grown, new.is_away);
                    any = true;
                }
                if m.is_the_models() {
                    gone.push((was, m.subject()));
                }
            }
            if any {
                s.zones().for_each(|zone| *zone = goes_with(zone, gone.iter().copied()));
            }
            any
        };
        if any {
            self.show(now);
        }
    }

    /// The monitor of these ones is not as it was: from now on, they are of the place where they are. One that was out of view is over:
    /// nobody would know when to show it.
    pub fn settle(&self, marks: &[Went], now: f64) {
        {
            let mut s = self.lock();
            let is_one = |m: &Mark| marks.iter().any(|w| (w.id, w.drawn_at) == (m.id, m.drawn_at));
            s.marks.retain(|m| !(m.away && is_one(m)));
            s.marks.iter_mut().filter(|m| is_one(m)).for_each(|m| *m = m.clone().drawn_again(m.drawn_at));
        }
        self.show(now);
    }

    /// `erase name`. True if there was one.
    pub fn erase(&self, name: &str, now: f64) -> bool {
        let had = {
            let mut s = self.lock();
            s.prune(now);
            s.remove(name)
        };
        if had {
            self.changed(now);
        }
        had
    }

    /// `strike name`: struck through, with its check mark. True if there was one.
    pub fn strike(&self, name: &str, now: f64) -> bool {
        let had = {
            let mut s = self.lock();
            s.prune(now);
            s.strike(name, now)
        };
        if had {
            self.changed(now);
        }
        had
    }

    /// Removes all of them, with the zone that was followed and the signals. True if there was anything.
    pub fn clear(&self, now: f64) -> bool {
        self.remove_marks(false, now)
    }

    /// The same, except for the ones the user asked to keep and those of another program.
    pub fn clear_loose(&self, now: f64) -> bool {
        self.remove_marks(true, now)
    }

    fn remove_marks(&self, but_kept: bool, now: f64) -> bool {
        let had = {
            let mut s = self.lock();
            s.prune(now);
            let stays = |m: &Mark| but_kept && (m.kept || m.is_outside());
            let had = !s.marks.iter().all(stays) || s.follow.is_some() || !s.cues.is_empty() || s.waiting.is_some();
            s.marks.retain(stays);
            s.gone.clear();
            s.guide = None;
            s.follow = None;
            s.cues.clear();
            s.waiting = None;
            s.asked_on = None;
            s.unseen_click = None;
            s.generation += 1;
            had
        };
        if had {
            self.changed(now);
        }
        had
    }

    /// `follow x y w h` (on the desktop): the zone through which the line that lights up words and signals goes.
    pub fn follow(&self, area: Rect, now: f64) {
        {
            let mut s = self.lock();
            s.follow = Some(area);
            s.generation += 1;
            s.touch_guide(now);
            s.loosen();
        }
        self.changed(now);
    }

    /// A new signal. False if there were already too many.
    pub fn cue(&self, trigger: Trigger, action: Action, now: f64) -> bool {
        let fired = {
            let mut s = self.lock();
            if s.cues.len() >= MAX_CUES {
                return false;
            }
            let since = s.drawing.map(|d| d.since);
            let trigger = if let Trigger::Click(zone) = trigger { Trigger::Click(s.zone_now(zone, since)) } else { trigger };
            s.cues.push(Cue { trigger, action, fired: false });
            s.touch_guide(now);
            // They already clicked there, on what the first lines of this reply drew.
            let clicked = s.drawing.and_then(|d| s.did.click.filter(|c| c.1 >= d.since));
            match s.armed_click().filter(|a| trigger == Trigger::Click(*a) && clicked.is_some_and(|c| hit(Some(*a), c.0))) {
                Some(area) => {
                    s.prune(now);
                    s.click_cues(area, now)
                }
                None => 0,
            }
        };
        if fired > 0 {
            self.changed(now);
        }
        true
    }

    /// A new task: what is drawn from now on is no longer from the previous guide, and its pending steps are no
    /// longer valid.
    pub fn new_task(&self, now: f64) {
        let mut s = self.lock();
        s.asked_at = now;
        if let Some(g) = s.guide.as_mut().filter(|g| g.until.is_none()) {
            g.until = Some(now);
        }
        s.cues.retain(|c| !matches!(c.trigger, Trigger::Click(_)));
        s.over();
    }

    /// A reply drew something. From now on and until `reply_over`, what the user does may be the step it is about to ask
    /// for, so it is remembered and does not take control yet.
    pub fn drawing(&self, now: f64) {
        self.lock().drawing.get_or_insert(Drawing { since: now, held: None });
    }

    /// The reply ended without a step, or it is about to send input. If the user did something meanwhile that takes
    /// control, it does now: what it was.
    pub fn reply_over(&self) -> Option<Rejection> {
        self.lock().drawing.take().and_then(|d| d.held)
    }

    /// Something is being drawn, and what the user does now may be part of it: a reply draws what may be a step for them, or it is
    /// their own hand, that goes round something while they talk.
    pub fn is_drawing(&self) -> bool {
        let s = self.lock();
        s.drawing.is_some() || s.speaking
    }

    /// The user did something that takes control. False if it does right away: no reply is drawing and no step awaited. While they
    /// talk, moving the mouse never does: what they go round with it goes with their words.
    pub fn hold_takeover(&self, reason: Rejection) -> bool {
        let mut s = self.lock();
        if s.expects_user() || s.speaking && reason == Rejection::TakeoverMove {
            return true;
        }
        match s.drawing.as_mut() {
            Some(drawing) => {
                drawing.held.get_or_insert(reason);
                true
            }
            None => false,
        }
    }

    /// They moved the mouse, whether that would take control or not.
    pub fn hand_moved(&self, now: f64) {
        self.lock().pointed_at = Some(now);
    }

    /// Where the pointer is, told all the time while they talk, and how many pixels a point has there. The hand that goes round something
    /// small, or slowly, never goes far enough at once to take control, and it has not stopped.
    pub fn pointer_is_at(&self, p: Point, point: f64, now: f64) {
        let mut s = self.lock();
        let far = |a: Point| (a.x - p.x).hypot(a.y - p.y) / point;
        let (from, since) = *s.hand.get_or_insert((p, now));
        let has_gone = far(from) >= HAND_GOES;
        // It may be the app that has taken it there.
        if has_gone && !s.taken_to.iter().flatten().any(|to| far(*to) < 2.0) {
            s.pointed_at = Some(now);
        }
        if has_gone || now - since >= HAND_GOES_MS {
            s.hand = Some((p, now));
        }
    }

    /// The app takes the pointer there.
    pub fn takes_pointer(&self, to: Point) {
        let mut s = self.lock();
        s.taken_to = [Some(to), s.taken_to[0]];
    }

    /// They are moving the mouse while they talk: what has to be clicked for them waits until that hand rests.
    pub fn is_pointing(&self, now: f64) -> bool {
        let s = self.lock();
        s.speaking && s.pointed_at.is_some_and(|at| now - at < HAND_RESTS_MS)
    }

    /// The walk ended (the task, or it is about to send input): the user's input takes control back.
    pub fn end_walk(&self) {
        self.lock().over();
    }

    /// The task ended, `stopped` by the user or not. If they stopped it, or a step was still to do, its marks say nothing
    /// any more; what they asked to keep stays. True if there was anything.
    pub fn end_task(&self, stopped: bool, now: f64) -> bool {
        self.expect(false);
        let over = stopped || self.lock().waiting.is_some();
        let had = over && self.clear_loose(now);
        self.end_walk();
        had
    }

    /// `wait_user` and `wait_keys`: waits for the user to take the step. The model asks for it from an image that shows what
    /// they had done until `seen`; what they did after that counts. Until they take it, nothing on the screen fades.
    pub fn await_user(&self, step: UserStep, seen: f64, now: f64) {
        {
            let mut s = self.lock();
            s.prune(now);
            s.walking = true;
            let since = s.drawing.take().map(|d| d.since);
            let image = s.asks_on.take();
            s.asked_on = match step {
                UserStep::Click(Some(zone)) => image.map(|image| (image, zone)),
                _ => None,
            };
            let step = if let UserStep::Click(Some(zone)) = step { UserStep::Click(Some(s.zone_now(zone, since))) } else { step };
            let after = seen - SHOWS_MS;
            let worked_at = s.did.typed_at.filter(|t| *t > after);
            let mut wait = UserWait { step, clicked: false, worked_at, has_typed: worked_at.is_some(), since: now, is_gone: false };
            if let Some((at, _)) = s.did.click.filter(|c| c.1 > after) {
                wait.click(at);
            }
            s.waiting = Some(wait);
            s.unseen_click = None;
            if s.guide.is_some() {
                s.touch_guide(now);
            }
        }
        self.changed(now);
    }

    /// The model asks for the next step from this image. If it says no zone, what the user does is looked for on its monitor.
    pub fn ask_from(&self, image: &Arc<Frame>) {
        let seen = self.in_captures().then(|| image.clone());
        let mut s = self.lock();
        (s.asked_from, s.asks_on) = (Some(image.geometry.display), seen);
    }

    pub fn asked_from(&self) -> Option<Rect> {
        self.lock().asked_from
    }

    /// How the awaited step goes, or None if it is no longer awaited. A click that did it is spent: it does not do the next
    /// one too.
    pub fn user_done(&self, now: f64) -> Option<Progress> {
        let mut s = self.lock();
        let w = s.waiting?;
        Some(if w.clicked {
            s.did.click = None;
            Progress::Clicked
        } else if w.is_gone || (w.paused(now) && matches!(w.step, UserStep::Keys | UserStep::Click(None))) {
            Progress::Typed
        } else {
            Progress::Pending
        })
    }

    /// The user pressed a key, or holds one down (`keys`), or moved the wheel, which is not typing.
    pub fn user_worked(&self, keys: bool, now: f64) {
        let mut s = self.lock();
        if keys && s.can_be_step() {
            s.did.typed_at = Some(now);
        }
        if let Some(w) = s.waiting.as_mut().filter(|w| keys || w.step != UserStep::Keys) {
            (w.worked_at, w.has_typed) = (Some(now), w.has_typed || keys);
        }
    }

    /// The user has typed since the step is awaited.
    pub fn is_typing(&self) -> bool {
        self.lock().waiting.is_some_and(|w| w.worked_at.is_some())
    }

    /// A click was awaited, and they typed or moved the wheel instead, and paused: it has to be looked whether what was marked is
    /// still there. False where the captures have the marks, as the guide watcher looks at it then: it knows what they paint.
    pub fn worked_instead(&self, now: f64) -> bool {
        !self.in_captures() && self.lock().has_worked_instead(now)
    }

    /// The same where the captures have the marks: what the click was awaited on.
    pub fn target(&self, now: f64) -> Option<Target> {
        let s = self.lock();
        let w = s.waiting.filter(|w| !w.clicked && s.has_worked_instead(now))?;
        let UserStep::Click(Some(area)) = w.step else { return None };
        Some(Target { since: w.since, area, seen: s.asked_on.clone()? })
    }

    /// The target of the step awaited since `since` is not there any more, after the user typed or moved the wheel.
    pub fn target_gone(&self, since: f64) {
        if let Some(w) = self.lock().waiting.as_mut().filter(|w| w.since == since) {
            w.is_gone = true;
        }
    }

    /// There is a guide waiting for the user: their mouse and keys are part of it, they do not take control.
    pub fn expects_user(&self) -> bool {
        self.lock().expects_user()
    }

    /// The user clicked, at `at` (from the desktop) if the system knows it. True if the guide expected it.
    pub fn user_clicked(&self, at: Option<Point>, now: f64) -> bool {
        let (expected, changed) = {
            let mut s = self.lock();
            let expected = s.expects_user();
            let mut changed = 0;
            if let Some(at) = at {
                if s.can_be_step() {
                    s.did.click = Some((at, now));
                }
                if let Some(w) = s.waiting.as_mut() {
                    w.click(at);
                }
                if let Some(area) = s.armed_click().filter(|a| hit(Some(*a), at)) {
                    s.prune(now);
                    changed = s.click_cues(area, now);
                }
            } else if expected {
                s.unseen_click = Some(now);
            }
            (expected, changed)
        };
        if changed > 0 {
            self.changed(now);
        }
        expected
    }

    /// The zones to check to find where a click went that the system did not report: the armed signal zone and the
    /// awaited one (no zone, the whole screen: None).
    pub fn click_areas(&self) -> Vec<Option<Rect>> {
        let s = self.lock();
        let mut out: Vec<Option<Rect>> = s.armed_click().map(Some).into_iter().collect();
        if let Some(UserStep::Click(area)) = s.waiting.filter(|w| !w.clicked).map(|w| w.step)
            && !out.contains(&area)
        {
            out.push(area);
        }
        out
    }

    /// Where the click of the awaited step is expected now: the page may have moved since the model asked for it.
    pub fn awaited_area(&self) -> Option<Rect> {
        match self.lock().waiting.map(|w| w.step) {
            Some(UserStep::Click(area)) => area,
            _ => None,
        }
    }

    /// A click here would be the awaited step.
    pub fn awaits_click(&self, at: Point) -> bool {
        matches!(self.lock().waiting.map(|w| w.step), Some(UserStep::Click(area)) if hit(area, at))
    }

    /// The time of the unlocated click that has not been confirmed yet.
    pub fn unseen_click(&self) -> Option<f64> {
        self.lock().unseen_click
    }

    /// Time passed and the zone did not change: the click was not there.
    pub fn forget_click(&self) {
        self.lock().unseen_click = None;
    }

    /// The zone changed after an unlocated click: it was there.
    pub fn confirm_click(&self, area: Option<Rect>, now: f64) {
        let changed = {
            let mut s = self.lock();
            s.unseen_click = None;
            if let Some(w) = s.waiting.as_mut().filter(|w| w.step == UserStep::Click(area)) {
                w.clicked = true;
            }
            match s.armed_click().filter(|a| Some(*a) == area) {
                Some(a) => {
                    s.prune(now);
                    s.click_cues(a, now)
                }
                None => 0,
            }
        };
        if changed > 0 {
            self.changed(now);
        }
    }

    /// What to watch, or None if nothing.
    pub fn guide_state(&self, now: f64) -> Option<GuideState> {
        let s = self.lock();
        let timed = s.cues.iter().any(|c| matches!(c.trigger, Trigger::At(_)));
        // Also between the steps of a walk: the user may do more while the model thinks.
        let user = s.expects_user();
        let idle = s.guide.is_some_and(|g| now >= g.touched + GUIDE_IDLE_MS);
        ((s.follow.is_some() || timed || user) && !idle)
            .then_some(GuideState { generation: s.generation, follow: s.follow })
    }

    /// The line moved from `from` to `to` (desktop x): turns on the words and runs the signals it crossed. Returns
    /// the x of what changed, for the log.
    pub fn crossed(&self, from: f64, to: f64, now: f64) -> Vec<f64> {
        let reached = {
            let mut s = self.lock();
            if s.follow.is_none() {
                return Vec::new();
            }
            s.prune(now);
            let inside = |x: f64| x > from && x <= to;
            let mut reached = Vec::new();
            let mut words: Vec<(f64, u64)> = s
                .marks
                .iter()
                .filter(|m| m.lit == Lit::Off && !m.is_outside())
                .filter_map(|m| match &m.shape {
                    Shape::Word { at, .. } if inside(at.x) => Some((at.x, m.id)),
                    _ => None,
                })
                .collect();
            words.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (x, id) in words {
                for m in s.marks.iter_mut() {
                    if m.id == id {
                        m.lit = Lit::Now(now);
                    } else if matches!(m.lit, Lit::Now(_)) {
                        m.lit = Lit::Past;
                    }
                }
                reached.push(x);
            }
            let mut due: Vec<(f64, Action)> = Vec::new();
            for cue in s.cues.iter_mut().filter(|c| !c.fired) {
                if let Trigger::Line(x) = cue.trigger
                    && inside(x)
                {
                    cue.fired = true;
                    due.push((x, cue.action.clone()));
                }
            }
            due.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (x, action) in due {
                reached.push(x);
                s.run(action, now);
            }
            if !reached.is_empty() {
                s.touch_guide(now);
            }
            reached
        };
        if !reached.is_empty() {
            self.changed(now);
        }
        reached
    }

    /// The line started over: the words turn off and the line signals are valid again.
    pub fn rearm(&self, now: f64) {
        let any = {
            let mut s = self.lock();
            let mut any = false;
            for m in s.marks.iter_mut().filter(|m| m.lit != Lit::Off) {
                m.lit = Lit::Off;
                any = true;
            }
            for c in s.cues.iter_mut().filter(|c| matches!(c.trigger, Trigger::Line(_))) {
                c.fired = false;
            }
            any
        };
        if any {
            self.changed(now);
        }
    }

    /// Runs the time signals that are due, in order. Returns how many.
    pub fn tick(&self, now: f64) -> usize {
        let count = {
            let mut s = self.lock();
            let mut due: Vec<(f64, Action)> = Vec::new();
            s.cues.retain(|c| match c.trigger {
                Trigger::At(at) if at <= now => {
                    due.push((at, c.action.clone()));
                    false
                }
                _ => true,
            });
            if due.is_empty() {
                return 0;
            }
            due.sort_by(|a, b| a.0.total_cmp(&b.0));
            let count = due.len();
            s.prune(now);
            for (_, action) in due {
                s.run(action, now);
            }
            s.touch_guide(now);
            count
        };
        self.changed(now);
        count
    }

    /// The time of the next time signal.
    pub fn next_timed(&self) -> Option<f64> {
        self.lock()
            .cues
            .iter()
            .filter_map(|c| match c.trigger {
                Trigger::At(at) => Some(at),
                Trigger::Line(_) | Trigger::Click(_) => None,
            })
            .min_by(f64::total_cmp)
    }

    /// The uncrossed x's, to know when to look.
    pub fn line_targets(&self) -> Vec<f64> {
        let s = self.lock();
        let cues = s.cues.iter().filter(|c| !c.fired).filter_map(|c| match c.trigger {
            Trigger::Line(x) => Some(x),
            Trigger::At(_) | Trigger::Click(_) => None,
        });
        let words = s.marks.iter().filter(|m| m.lit == Lit::Off && !m.is_outside()).filter_map(|m| match &m.shape {
            Shape::Word { at, .. } => Some(at.x),
            _ => None,
        });
        cues.chain(words).collect()
    }

    /// A single watcher: True for whoever keeps it.
    pub(crate) fn claim_watch(&self) -> bool {
        !self.watched.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn release_watch(&self) {
        self.watched.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// `keep_marks`: they do not fade until removed. If there were none, the ones that left recently return. Returns
    /// how many remain.
    pub fn keep(&self, now: f64) -> usize {
        let count = {
            let mut s = self.lock();
            s.prune(now);
            if !s.marks.iter().any(Mark::is_the_models) && now - s.gone_at < REVIVE_MS {
                let back = std::mem::take(&mut s.gone);
                s.marks.extend(back.into_iter().map(|m| m.drawn_again(now)));
            }
            // What the user has gone round is usually to say it: it only stays if there is nothing else.
            let is_ink_left = !s.marks.iter().any(Mark::is_the_models);
            for m in s.marks.iter_mut().filter(|m| !m.is_sample() && (is_ink_left || !m.is_ink())) {
                m.kept = true;
            }
            s.marks.iter().filter(|m| m.kept).count()
        };
        self.changed(now);
        count
    }

    /// What another program drew, and only that, does not fade until it is removed.
    pub fn keep_outside(&self, now: f64) {
        {
            let mut s = self.lock();
            s.prune(now);
            s.marks.iter_mut().filter(|m| m.is_outside()).for_each(|m| m.kept = true);
        }
        self.changed(now);
    }

    /// The user starts or stops talking: while talking, none fade; when done, the time of each one starts again.
    pub fn speaking(&self, on: bool, now: f64) {
        let any = {
            let mut s = self.lock();
            if s.speaking == on {
                return;
            }
            s.prune(now);
            (s.speaking, s.hand) = (on, None);
            if !on {
                s.spoke_at = now;
            }
            !s.marks.is_empty()
        };
        if any {
            self.changed(now);
        }
    }

    /// The visible ones, in desktop pixels.
    pub fn visible(&self, now: f64) -> Vec<Mark> {
        let mut s = self.lock();
        s.prune(now);
        s.marks.clone()
    }

    pub fn snapshot(&self, now: f64) -> Vec<Shown> {
        let mut s = self.lock();
        s.prune(now);
        s.snapshot()
    }

    /// What is told to the model with each image, which does not show them: its own. None if there are no marks in it.
    pub fn describe(&self, g: &Geometry, now: f64) -> Option<String> {
        self.told(&[(None, *g)], now)
    }

    /// The same with several monitors, each with its number: also the marks of those that this request does not show.
    pub fn describe_on(&self, screens: &[(usize, Geometry)], now: f64) -> Option<String> {
        let screens: Vec<(Option<usize>, Geometry)> = screens.iter().map(|(number, g)| (Some(*number), *g)).collect();
        self.told(&screens, now)
    }

    fn told(&self, screens: &[(Option<usize>, Geometry)], now: f64) -> Option<String> {
        self.expect(true);
        let (marks, follow, cues, asked_at) = {
            let mut s = self.lock();
            s.prune(now);
            (s.marks.iter().filter(|m| m.is_the_models()).cloned().collect::<Vec<_>>(), s.follow, s.cues.len(), s.asked_at)
        };
        let kept = marks.iter().all(|m| m.kept);
        let guide = marks.iter().any(|m| m.shape.is_guide()) || follow.is_some();
        let how = if kept {
            "kept until the user removes them"
        } else if guide {
            "a guide: they stay until you clear them"
        } else {
            "they fade by themselves"
        };
        let mut out = String::new();
        // Asked for the same again, the model would take what is still there for what it is asked for now.
        for ((number, g), is_earlier) in screens.iter().flat_map(|screen| [(screen, false), (screen, true)]) {
            let listed: Vec<String> = marks
                .iter()
                .filter(|m| !m.away && (m.drawn_at < asked_at) == is_earlier)
                .filter_map(|m| {
                    let text = m.placed(now).to_image(g)?.describe_named(m.name.as_deref());
                    Some(if m.kept && !kept { format!("{text} (kept until the user removes it)") } else { text })
                })
                .collect();
            if !listed.is_empty() {
                let screen = number.map_or_else(|| "the screen".to_string(), |k| format!("screen {k}"));
                let of = if is_earlier { " from earlier orders, which do not count as done for this one and" } else { ", which" };
                out += &format!(" Your marks on {screen}{of} the image does not show ({how}): {}.", listed.join("; "));
            }
        }
        // Among several, the line is on only one of them.
        let holds = |g: &Geometry, area: &Rect| screens.len() == 1 || g.display.contains(Point::new(area.x, area.y));
        if let Some(area) = follow
            && let Some((number, g)) = screens.iter().find(|(_, g)| holds(g, &area))
        {
            let a = area_to_image(&area, g);
            let screen = number.map(|k| format!(" on screen {k}")).unwrap_or_default();
            out += &format!(
                " You are following the moving line in {} {} {} {}{screen}, with {cues} cues waiting.",
                n(a.x),
                n(a.y),
                n(a.w),
                n(a.h)
            );
        }
        (!out.is_empty()).then_some(out)
    }

    /// A capture for the model without the marks, where they appear in captures (Linux). `take` receives since when
    /// they are no longer visible. None if not needed: the system leaves them out, or there are none.
    pub fn without_marks<R>(&self, now: f64, take: impl FnOnce(f64) -> R) -> Option<R> {
        let view = self.view().filter(|v| v.in_captures())?;
        if self.visible(now).is_empty() {
            return None;
        }
        let mut take = Some(take);
        let mut out = None;
        self.lock().aside += 1;
        view.hidden(&mut |since| {
            if let Some(t) = take.take() {
                out = Some(t(since));
            }
        });
        let mut s = self.lock();
        (s.aside, s.aside_until) = (s.aside - 1, super::clock::now_ms());
        out
    }

    /// An image that was on the screen at that time may not have the marks, although they are there: they had stepped aside for a
    /// capture, or they were coming back.
    pub fn were_aside(&self, at: f64) -> bool {
        let s = self.lock();
        s.aside > 0 || at < s.aside_until + BACK_MS
    }

    /// The marks appear in this system's captures.
    pub fn in_captures(&self) -> bool {
        self.view().is_some_and(|v| v.in_captures())
    }

    /// Removes them, and where they appear in captures, runs `take` when they are no longer visible (with since
    /// when). None if there were none or no need to wait.
    pub fn clear_then<R>(&self, now: f64, take: impl FnOnce(f64) -> R) -> Option<R> {
        if !self.clear(now) {
            return None;
        }
        let view = self.view().filter(|v| v.in_captures())?;
        let mut take = Some(take);
        let mut out = None;
        view.hidden(&mut |since| {
            if let Some(t) = take.take() {
                out = Some(t(since));
            }
        });
        out
    }
}

/// Where the user's pointer was while saying each phrase: «here» and «there». In desktop pixels.
#[derive(Default)]
pub struct Trail {
    samples: Mutex<VecDeque<(u64, f64, Point)>>,
}

/// What is stored: about 30 s, one each `TRAIL_MS` and the last one.
const TRAIL_KEPT: usize = 200;
const TRAIL_MS: f64 = 150.0;
/// The previous locations that are counted, separated by at least this much in the image.
const TRAIL_EARLIER: usize = 3;
const TRAIL_GAP: f64 = 40.0;

impl Trail {
    pub fn push(&self, utterance: u64, at: f64, p: Point) {
        let mut s = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        // The last one is where the pointer is now, however soon it comes after the one before.
        if s.len() >= 2 && s.range(s.len() - 2..).all(|(u, ..)| *u == utterance) && s[s.len() - 1].1 - s[s.len() - 2].1 < TRAIL_MS {
            s.pop_back();
        }
        s.push_back((utterance, at, p));
        while s.len() > TRAIL_KEPT {
            s.pop_front();
        }
    }

    /// The words of that phrase go on with another number.
    pub fn rename(&self, from: u64, to: u64) {
        let mut s = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        s.iter_mut().filter(|(u, ..)| *u == from).for_each(|(u, ..)| *u = to);
    }

    /// The ones from a phrase, from oldest to newest.
    pub fn of(&self, utterance: u64) -> Vec<Point> {
        self.since(utterance, f64::NEG_INFINITY)
    }

    /// The ones from a phrase that came after that time.
    pub fn since(&self, utterance: u64, time: f64) -> Vec<Point> {
        let s = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        s.iter().filter(|(u, at, _)| *u == utterance && *at > time).map(|(_, _, p)| *p).collect()
    }

    /// What goes with the spoken words: the last location and up to three previous ones, in the image. None without
    /// samples.
    pub fn describe(points: &[Point], g: &Geometry) -> Option<String> {
        Trail::told(points, &[(None, *g)])
    }

    /// The same with several monitors, each with its number: every location says which one it is on.
    pub fn describe_on(points: &[Point], screens: &[(usize, Geometry)]) -> Option<String> {
        let screens: Vec<(Option<usize>, Geometry)> = screens.iter().map(|(number, g)| (Some(*number), *g)).collect();
        Trail::told(points, &screens)
    }

    fn told(points: &[Point], screens: &[(Option<usize>, Geometry)]) -> Option<String> {
        points.last()?;
        let Some(mut places) = Trail::places(points, screens) else {
            return Some("(The user's pointer was on another screen while saying it.)".into());
        };
        let now = places.pop()?;
        Some(if places.is_empty() {
            format!("(The user's pointer while saying it: {now}.)")
        } else {
            format!("(The user's pointer while saying it: {now}; before that: {}.)", places.join(", "))
        })
    }

    /// What goes with what they went round: the same places, of the ones that came after it.
    pub fn describe_after(points: &[Point], screens: &[(Option<usize>, Geometry)]) -> Option<String> {
        points.last()?;
        let places = Trail::places(points, screens).map_or("another screen".into(), |places| places.join(", "));
        Some(format!("(After going round that, the user's pointer went to {places}.)"))
    }

    /// Up to three previous locations and the last one, from oldest to newest. None if the last one is in no image.
    fn places(points: &[Point], screens: &[(Option<usize>, Geometry)]) -> Option<Vec<String>> {
        let inside = |p: Point| {
            screens.iter().find_map(|(number, g)| {
                let i = g.to_image(p);
                (i.x >= 0.0 && i.y >= 0.0 && i.x < g.width as f64 && i.y < g.height as f64).then_some((*number, i))
            })
        };
        let mut from = inside(*points.last()?)?;
        let mut places = vec![from];
        for p in points.iter().rev().skip(1).filter_map(|p| inside(*p)) {
            if places.len() > TRAIL_EARLIER {
                break;
            }
            if p.0 != from.0 || (p.1.x - from.1.x).hypot(p.1.y - from.1.y) >= TRAIL_GAP {
                places.push(p);
                from = p;
            }
        }
        let at = |(number, p): &(Option<usize>, Point)| {
            let screen = number.map(|k| format!(" on screen {k}")).unwrap_or_default();
            format!("{} {}{screen}", n(p.x), n(p.y))
        };
        Some(places.iter().rev().map(at).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2560×1440 monitor to the right of another, seen in a 1280×720 image.
    fn geometry() -> Geometry {
        Geometry { display: Rect::new(1920.0, 0.0, 2560.0, 1440.0), width: 1280, height: 720 }
    }

    #[derive(Default)]
    struct Seen {
        shows: Mutex<Vec<Vec<Shown>>>,
    }

    impl MarksView for Seen {
        fn show(&self, marks: Vec<Shown>) {
            self.shows.lock().unwrap().push(marks);
        }
    }

    fn board() -> (Arc<Board>, Arc<Seen>) {
        let board = Board::new();
        let seen = Arc::new(Seen::default());
        board.set_view(seen.clone());
        (board, seen)
    }

    fn circle() -> Shape {
        Shape::Circle { center: Point::new(2000.0, 300.0), r: 40.0 }
    }

    fn click_in(area: Rect) -> UserStep {
        UserStep::Click(Some(area))
    }

    #[test]
    fn the_last_place_of_the_pointer_is_always_known() {
        let trail = Trail::default();
        (0..=20).for_each(|i| trail.push(1, f64::from(i) * 25.0, Point::new(f64::from(i), 0.0)));
        let xs = |utterance| trail.of(utterance).iter().map(|p| p.x).collect::<Vec<_>>();
        assert_eq!(xs(1), [0.0, 6.0, 12.0, 18.0, 20.0], "one each 150 ms, and the newest");
        trail.push(2, 510.0, Point::new(7.0, 0.0));
        assert_eq!((xs(1).len(), xs(2)), (5, vec![7.0]));
    }

    #[test]
    fn image_points_go_to_the_desktop_and_back() {
        let g = geometry();
        let c = Shape::Circle { center: Point::new(640.0, 360.0), r: 30.0 }.to_desktop(&g).unwrap();
        assert_eq!(c, Shape::Circle { center: Point::new(3200.0, 720.0), r: 60.0 });
        assert_eq!(c.to_image(&g).unwrap().describe(), "circle 640 360 30");
        // A rectangle that extends beyond the image is clipped; one that starts outside is not drawn.
        let b = Shape::Box(Rect::new(1200.0, 700.0, 200.0, 50.0)).to_desktop(&g).unwrap();
        assert_eq!(b, Shape::Box(Rect::new(1920.0 + 2400.0, 1400.0, 160.0, 40.0)));
        assert_eq!(Shape::Box(Rect::new(1300.0, 10.0, 20.0, 20.0)).to_desktop(&g), None);
        assert_eq!(Shape::Box(Rect::new(10.0, 10.0, 0.0, 20.0)).to_desktop(&g), None);
        assert_eq!(Shape::Arrow { from: Point::new(1.0, 1.0), to: Point::new(1290.0, 1.0) }.to_desktop(&g), None);
        assert_eq!(Shape::Circle { center: Point::new(1.0, 1.0), r: f64::NAN }.to_desktop(&g), None);
        // A size that no screen has would take all the memory.
        for r in [1e9, 1e300, f64::INFINITY, 30_000.0, -3.0, 0.0] {
            assert_eq!(Shape::Ellipse { center: Point::new(1.0, 1.0), rx: r, ry: 40.0 }.to_desktop(&g), None, "{r}");
            assert_eq!(Shape::Ellipse { center: Point::new(1.0, 1.0), rx: 40.0, ry: r }.to_desktop(&g), None, "{r}");
            assert_eq!(Shape::Circle { center: Point::new(1.0, 1.0), r }.to_desktop(&g), None, "{r}");
        }
        assert!(Shape::Circle { center: Point::new(1.0, 1.0), r: 5_000.0 }.to_desktop(&g).is_some());
        // On another monitor, it does not count.
        assert_eq!(Shape::Point { at: Point::new(100.0, 100.0), label: None }.to_image(&g), None);
        let long = "a very long label that goes on and on and never ends";
        let p = Shape::Point { at: Point::new(2000.4, 20.0), label: Some(long.into()) };
        assert_eq!(p.to_image(&g).unwrap().describe(), "point 40 10 «a very long label that goes on and on a…»");
    }

    #[test]
    fn a_movement_ends_with_a_frame_of_its_own() {
        // A note types its text: without that frame, it stays without its last letter.
        let (board, _) = board();
        board.add(Shape::Callout { at: Point::new(100.0, 100.0), text: "Saved as report.pdf".into() }, 1000.0);
        let shown = board.snapshot(1000.0);
        let end = 1000.0 + shown[0].mark.shape.anim_ms();
        assert!(shown[0].mark.typed(end - 5.0) < 1.0);
        assert!(out_of_date(&shown, end - 5.0) <= end);
        // With everything written, nothing changes until it fades, and the last frame of that is the empty one.
        let fade = shown[0].fade_at.unwrap();
        assert_eq!(out_of_date(&shown, end), fade);
        assert!(out_of_date(&shown, fade + FADE_MS - 5.0) < fade + FADE_MS);
        assert_eq!(out_of_date(&shown, fade + FADE_MS), f64::INFINITY);
    }

    #[test]
    fn what_has_gone_asks_for_no_more_frames() {
        let (board, _) = board();
        let beats = Style { anim: Some(crate::core::style::Anim::Pulse), ..Style::default() };
        board.draw(None, circle(), Extra { style: beats, ..Extra::default() }, 0.0);
        board.draw(None, Shape::Countdown { at: Point::new(9.0, 9.0), seconds: 60.0, text: None }, Extra::default(), 0.0);
        let mut shown = board.snapshot(0.0);
        assert!(shown.iter().all(|m| m.next_change(3_000.0).is_some_and(|at| at < 3_300.0)));
        // Taken away long before they would stop.
        shown.iter_mut().for_each(|m| m.fade_at = Some(4_000.0));
        assert_eq!(out_of_date(&shown, 4_000.0 + FADE_MS), f64::INFINITY);
    }

    #[test]
    fn a_countdown_is_drawn_again_when_it_looks_another_way() {
        let next = |seconds: f64, now: f64| {
            let shown = Shown::plain(Shape::Countdown { at: Point::new(9.0, 9.0), seconds, text: None }, 0.0);
            shown.next_change(now).unwrap() - now
        };
        // While it appears, as everything.
        assert_eq!(next(60.0, 50.0), 0.0);
        // The ring of a minute moves slowly, but the number changes when it has to, and the last frame is the one of the zero.
        assert!((100.0..=250.0).contains(&next(60.0, 10_100.0)));
        assert_eq!(next(60.0, 10_950.0), 50.0);
        assert!((100.0..=250.0).contains(&next(60.0, 11_000.0)));
        assert_eq!(next(60.0, 59_970.0), 30.0);
        // The one of three seconds, as anything that moves.
        assert!(next(3.0, 1_100.0) <= 17.0);
        let over = Shown::plain(Shape::Countdown { at: Point::new(9.0, 9.0), seconds: 60.0, text: None }, 0.0);
        assert_eq!(over.next_change(60_000.0), None);
    }

    #[test]
    fn a_line_that_advances_is_drawn_again_when_its_dashes_have_moved() {
        let next = |words: &str, now: f64| {
            let mut mark = Mark::plain(1, Shape::Arrow { from: Point::new(9.0, 9.0), to: Point::new(200.0, 90.0) }, 0.0);
            words.split(' ').for_each(|w| mark.style.read(w));
            let shown = Shown { home: mark.shape.home(), pen: mark.style.pen(Pen::default()), mark, fade_at: None };
            shown.next_change(now).map(|at| at - now)
        };
        // While it is drawn, as everything.
        assert_eq!(next("anim=march", 100.0), Some(0.0));
        // Then, they go less than a point in each frame.
        assert!(next("anim=march", 1_000.0).is_some_and(|ms| (25.0..=34.0).contains(&ms)));
        // The ones of a thicker line are longer, and a hurry is a hurry.
        assert_eq!(next("anim=march width=9", 1_000.0), Some(0.0));
        assert_eq!(next("anim=march time=0.3", 1_000.0), Some(0.0));
        assert_eq!(next("anim=pulse", 1_000.0), Some(0.0));
        assert_eq!(next("anim=march", REST_MS + 1.0), None);
    }

    #[test]
    fn marks_fade_eight_seconds_after_drawing_unless_kept() {
        let (board, seen) = board();
        board.add(circle(), 1000.0);
        let shown = board.snapshot(1000.0);
        assert_eq!(shown[0].fade_at, Some(1000.0 + HOLD_MS));
        assert_eq!(shown[0].opacity(1000.0), 0.0);
        assert_eq!(shown[0].opacity(1000.0 + APPEAR_MS), 1.0);
        assert!((shown[0].opacity(1000.0 + HOLD_MS + FADE_MS / 2.0) - 0.5).abs() < 1e-9);
        assert!(board.visible(1000.0 + HOLD_MS + FADE_MS - 1.0).len() == 1);
        assert!(board.visible(1000.0 + HOLD_MS + FADE_MS).is_empty());
        assert_eq!(seen.shows.lock().unwrap().len(), 1);
        // `keep_marks` brings back the ones that left a moment ago, and they no longer go away on their own.
        assert_eq!(board.keep(20_000.0), 1);
        let kept = board.snapshot(20_000.0);
        assert_eq!((kept[0].fade_at, kept[0].mark.drawn_at), (None, 20_000.0));
        assert_eq!(board.visible(1e9).len(), 1);
        // Esc removes them, and then they do not come back.
        assert!(board.clear(1e9));
        assert_eq!(board.keep(1e9 + 1.0), 0);
        assert!(!board.clear(1e9 + 2.0));
    }

    #[test]
    fn what_went_long_ago_does_not_come_back() {
        let (board, _) = board();
        board.add(circle(), 0.0);
        assert!(board.visible(HOLD_MS + FADE_MS).is_empty());
        assert_eq!(board.keep(HOLD_MS + FADE_MS + REVIVE_MS), 0);
    }

    #[test]
    fn while_the_user_talks_nothing_fades() {
        let (board, seen) = board();
        board.add(circle(), 0.0);
        // It was already fading: it returns whole while speaking.
        board.speaking(true, HOLD_MS + 100.0);
        let shown = board.snapshot(HOLD_MS + 100.0);
        assert_eq!(shown[0].fade_at, None);
        assert_eq!(shown[0].opacity(60_000.0), 1.0);
        assert_eq!(board.visible(60_000.0).len(), 1);
        // After finishing speaking, another 8 s from that moment.
        board.speaking(false, 60_000.0);
        assert_eq!(board.snapshot(60_000.0)[0].fade_at, Some(60_000.0 + HOLD_MS));
        assert_eq!(seen.shows.lock().unwrap().len(), 3);
        // No change, nothing to redraw.
        board.speaking(false, 61_000.0);
        assert_eq!(seen.shows.lock().unwrap().len(), 3);
    }

    #[test]
    fn at_most_twelve_and_a_new_one_takes_the_oldest() {
        let (board, _) = board();
        for i in 0..(MAX_MARKS + 2) {
            board.add(Shape::Circle { center: Point::new(2000.0 + 20.0 * i as f64, 300.0), r: 10.0 }, i as f64);
        }
        let marks = board.visible(20.0);
        assert_eq!(marks.len(), MAX_MARKS);
        assert_eq!(marks[0].shape.anchor().x, 2040.0);
    }

    #[test]
    fn the_model_is_told_which_marks_it_cannot_see() {
        let (board, _) = board();
        let g = geometry();
        assert_eq!(board.describe(&g, 0.0), None);
        board.add(Shape::Circle { center: Point::new(3200.0, 720.0), r: 60.0 }, 0.0);
        board.add(Shape::Callout { at: Point::new(2000.0, 100.0), text: "Llamar\na Juan".into() }, 0.0);
        // This one is on the other monitor.
        board.add(Shape::Point { at: Point::new(10.0, 10.0), label: None }, 0.0);
        assert_eq!(
            board.describe(&g, 10.0).unwrap(),
            " Your marks on the screen, which the image does not show (they fade by themselves): circle 640 360 30; \
callout 40 50 «Llamar a Juan»."
        );
        board.keep(20.0);
        assert!(board.describe(&g, 20.0).unwrap().contains("(kept until the user removes them)"));
    }

    /// Asked for a house while the last one was still there, it said that it was done.
    #[test]
    fn what_was_drawn_for_an_earlier_order_is_told_apart() {
        let (board, _) = board();
        let g = geometry();
        let circle = |x: f64| Shape::Circle { center: Point::new(x, 720.0), r: 60.0 };
        board.new_task(5.0);
        board.add(circle(3200.0), 10.0);
        let mine = " Your marks on the screen, which the image does not show (they fade by themselves): circle ";
        assert_eq!(board.describe(&g, 15.0).unwrap(), format!("{mine}640 360 30."));
        board.new_task(20.0);
        let earlier = " Your marks on the screen from earlier orders, which do not count as done for this one and the image does \
not show (they fade by themselves): circle 640 360 30.";
        assert_eq!(board.describe(&g, 30.0).unwrap(), earlier);
        board.add(circle(3000.0), 40.0);
        assert_eq!(board.describe(&g, 50.0).unwrap(), format!("{mine}540 360 30.{earlier}"));
    }

    #[test]
    fn what_is_painted_covers_its_cells_of_a_capture() {
        let display = Rect::new(1920.0, 0.0, 640.0, 400.0);
        // The left half of an area in the middle, which has four cells across and two down.
        let px = (0..2 * 8).flat_map(|i| [0, 0, 0, if i % 8 < 4 { 200 } else { 0 }]).collect();
        let cover = Cover { area: Rect::new(1920.0 + 320.0, 200.0, 40.0, 20.0), px, across: 8 };
        let cells = cover.cells(&display);
        let painted: Vec<usize> = (0..cells.len()).filter(|c| cells[*c]).collect();
        let first = 20 * SIGNATURE_COLUMNS + 32;
        assert_eq!(painted, [first, first + 1, first + SIGNATURE_COLUMNS, first + SIGNATURE_COLUMNS + 1]);
        assert!(!Cover::default().cells(&display).contains(&true));
    }

    #[test]
    fn each_monitor_draws_only_its_marks() {
        let at = |x: f64| Shown::plain(Shape::Check { at: Point::new(x, 300.0) }, 0.0);
        let (left, right) = (Rect::new(-1280.0, 0.0, 1280.0, 720.0), Rect::new(0.0, 0.0, 1920.0, 1080.0));
        let marks = [at(-10.0), at(0.0), at(500.0), at(5_000.0)];
        assert_eq!(on_monitor(&marks, left), [at(-10.0)]);
        assert_eq!(on_monitor(&marks, right), [at(0.0), at(500.0)]);
    }

    #[test]
    fn with_several_monitors_each_mark_is_told_with_its_screen() {
        let (board, _) = board();
        let left = Geometry { display: Rect::new(0.0, 0.0, 1920.0, 1080.0), width: 1280, height: 720 };
        let both = [(1, left), (2, geometry())];
        assert_eq!(board.describe_on(&both, 0.0), None);
        board.add(Shape::Circle { center: Point::new(3200.0, 720.0), r: 60.0 }, 0.0);
        board.add(Shape::Point { at: Point::new(15.0, 30.0), label: None }, 0.0);
        assert_eq!(
            board.describe_on(&both, 10.0).unwrap(),
            " Your marks on screen 1, which the image does not show (they fade by themselves): point 10 20. Your marks on screen 2, \
which the image does not show (they fade by themselves): circle 640 360 30."
        );
        // The line that it follows is on one of them.
        board.clear(20.0);
        board.follow(Rect::new(1920.0, 1000.0, 2560.0, 80.0), 30.0);
        assert_eq!(
            board.describe_on(&both, 40.0).unwrap(),
            " You are following the moving line in 0 500 1280 40 on screen 2, with 0 cues waiting."
        );
        assert_eq!(board.describe(&geometry(), 40.0).unwrap(), " You are following the moving line in 0 500 1280 40, with 0 cues waiting.");
    }

    struct InCaptures {
        hid: Mutex<u32>,
    }

    impl MarksView for InCaptures {
        fn show(&self, _: Vec<Shown>) {}
        fn in_captures(&self) -> bool {
            true
        }
        fn hidden(&self, take: &mut dyn FnMut(f64)) {
            *self.hid.lock().unwrap() += 1;
            take(42.0);
        }
    }

    /// It says that each mark fills its whole monitor.
    struct Filling;

    impl MarksView for Filling {
        fn show(&self, _: Vec<Shown>) {}
        fn in_captures(&self) -> bool {
            true
        }
        fn occupied(&self, marks: &[Shown], monitor: Rect) -> Vec<Rect> {
            marks.iter().map(|_| monitor).collect()
        }
    }

    #[test]
    fn a_mark_takes_no_place_in_the_captures_of_another_monitor() {
        let board = Board::new();
        board.set_view(Arc::new(Filling));
        let (here, beside) = (Rect::new(1920.0, 0.0, 2560.0, 1440.0), Rect::new(0.0, 0.0, 1920.0, 1080.0));
        board.add(circle(), 0.0);
        assert_eq!(board.occupied(10.0, here), [here]);
        assert!(board.occupied(10.0, beside).is_empty());
    }

    #[test]
    fn a_capture_without_marks_hides_them_only_when_there_are_some() {
        let board = Board::new();
        let view = Arc::new(InCaptures { hid: Mutex::new(0) });
        board.set_view(view.clone());
        assert_eq!(board.without_marks(0.0, |since| since), None);
        board.add(circle(), 0.0);
        assert_eq!(board.without_marks(10.0, |since| since), Some(42.0));
        assert_eq!(*view.hid.lock().unwrap(), 1);
        // Where they do not appear in captures, it is never needed.
        let (other, _) = self::board();
        other.add(circle(), 0.0);
        assert_eq!(other.without_marks(10.0, |since| since), None);
    }

    #[test]
    fn the_pointer_goes_with_the_words_in_image_pixels() {
        let g = geometry();
        let trail = Trail::default();
        assert_eq!(Trail::describe(&trail.of(7), &g), None);
        // Still: a single location.
        for t in 0..5 {
            trail.push(7, f64::from(t) * 150.0, Point::new(3200.0, 720.0));
        }
        assert_eq!(Trail::describe(&trail.of(7), &g).unwrap(), "(The user's pointer while saying it: 640 360.)");
        // Moving: previous locations, separated, from oldest to newest.
        let trail = Trail::default();
        for (i, x) in [2000.0, 2010.0, 2200.0, 2400.0, 2600.0, 2800.0, 3200.0].iter().enumerate() {
            trail.push(8, i as f64 * 150.0, Point::new(*x, 720.0));
        }
        trail.push(9, 2000.0, Point::new(100.0, 100.0));
        assert_eq!(
            Trail::describe(&trail.of(8), &g).unwrap(),
            "(The user's pointer while saying it: 640 360; before that: 240 360, 340 360, 440 360.)"
        );
        // On another monitor.
        assert_eq!(Trail::describe(&trail.of(9), &g).unwrap(), "(The user's pointer was on another screen while saying it.)");
        // When the model sees both, it says which one.
        let both = [(1, Geometry { display: Rect::new(0.0, 0.0, 1920.0, 1080.0), width: 1280, height: 720 }), (2, g)];
        assert_eq!(Trail::describe_on(&trail.of(9), &both).unwrap(), "(The user's pointer while saying it: 67 67 on screen 1.)");
        trail.push(9, 2150.0, Point::new(3200.0, 720.0));
        assert_eq!(
            Trail::describe_on(&trail.of(9), &both).unwrap(),
            "(The user's pointer while saying it: 640 360 on screen 2; before that: 67 67 on screen 1.)"
        );
    }

    #[test]
    fn once_they_have_gone_round_something_only_where_the_pointer_goes_next_is_told() {
        let trail = Trail::default();
        for (i, x) in [2000.0, 2200.0, 2400.0, 2600.0, 2800.0, 3200.0].iter().enumerate() {
            trail.push(8, i as f64 * 150.0, Point::new(*x, 720.0));
        }
        trail.push(9, 900.0, Point::new(100.0, 100.0));
        let after = |utterance, time| Trail::describe_after(&trail.since(utterance, time), &[(None, geometry())]);
        assert_eq!(after(8, 450.0).unwrap(), "(After going round that, the user's pointer went to 440 360, 640 360.)");
        assert_eq!(after(8, 600.0).unwrap(), "(After going round that, the user's pointer went to 640 360.)");
        assert_eq!(after(8, 750.0), None);
        assert_eq!(after(9, 750.0).unwrap(), "(After going round that, the user's pointer went to another screen.)");
    }

    #[test]
    fn two_places_far_apart_on_the_same_spot_of_two_screens_are_two() {
        let left = Geometry { display: Rect::new(0.0, 0.0, 1920.0, 1080.0), width: 1280, height: 720 };
        let points = [Point::new(960.0, 540.0), Point::new(1920.0 + 1280.0, 720.0)];
        assert_eq!(
            Trail::describe_on(&points, &[(1, left), (2, geometry())]).unwrap(),
            "(The user's pointer while saying it: 640 360 on screen 2; before that: 640 360 on screen 1.)"
        );
    }

    // MARK: Live guides

    fn card(text: &str) -> Shape {
        Shape::Card { at: Point::new(2000.0, 100.0), text: text.into() }
    }

    fn word(x: f64, text: &str) -> Shape {
        Shape::Word { at: Point::new(x, 500.0), text: text.into() }
    }

    fn now_pill() -> Shape {
        Shape::Now { at: Point::new(2100.0, 400.0), text: "NOW".into() }
    }

    fn lit(board: &Board, now: f64) -> Vec<Lit> {
        board.visible(now).iter().filter(|m| matches!(m.shape, Shape::Word { .. })).map(|m| m.lit).collect()
    }

    #[test]
    fn a_named_mark_is_replaced_erased_and_struck() {
        let (board, _) = board();
        board.add_named(Some("lyrics"), card("uno"), 0.0);
        board.add(circle(), 10.0);
        board.add_named(Some("lyrics"), card("dos"), 20.0);
        let v = board.visible(30.0);
        assert_eq!(v.len(), 2);
        // It is replaced in place, with the previous number.
        assert_eq!((v[0].shape.clone(), v[0].id, v[0].name.as_deref()), (card("dos"), 1, Some("lyrics")));
        assert!(board.strike("lyrics", 40.0));
        assert_eq!(board.visible(40.0)[0].struck_at, Some(40.0));
        assert!(!board.strike("nada", 45.0));
        assert!(board.erase("lyrics", 50.0));
        assert!(!board.erase("lyrics", 60.0));
        assert_eq!(board.visible(60.0).len(), 1);
    }

    fn looking(words: &[&str]) -> Extra {
        let mut style = Style::default();
        words.iter().for_each(|w| style.read(w));
        Extra { style, ..Extra::default() }
    }

    #[test]
    fn what_is_drawn_again_in_the_same_place_takes_the_place_of_the_old_one() {
        let (board, _) = board();
        let line = |y: f64| Shape::Highlight(Rect::new(2000.0, y, 400.0, 22.0));
        let green = || looking(&["color=green"]);
        let first = board.add(line(300.0), 0.0);
        // The next line of the text is another thing.
        board.add(line(318.0), 1.0);
        assert_eq!(board.draw(None, line(301.5), green(), 10.0), first);
        let v = board.visible(20.0);
        assert_eq!((v.len(), v[0].style.color, v[1].style.color), (2, green().style.color, None));
        // It has gone with the page since.
        board.went(&[Went { id: first, drawn_at: 10.0, moved: Point::new(0.0, -120.0), grown: 1.0, is_away: false }], 30.0);
        assert_eq!(board.draw(None, line(181.0), looking(&["color=blue"]), 40.0), first);
        assert_eq!(board.visible(50.0).len(), 2);
        // It keeps its name, and two with other names are two.
        let named = board.add_named(Some("a"), circle(), 60.0);
        assert_eq!(board.draw(None, circle(), green(), 70.0), named);
        assert_eq!(board.visible(80.0)[2].name.as_deref(), Some("a"));
        assert_ne!(board.add_named(Some("b"), circle(), 90.0), named);
    }

    #[test]
    fn two_figures_on_the_same_area_are_two() {
        let (board, _) = board();
        let line = |a: (f64, f64), b: (f64, f64)| Shape::Stroke { pts: vec![Point::new(a.0, a.1), Point::new(b.0, b.1)], join: Join::Line };
        board.add(line((2000.0, 100.0), (2100.0, 200.0)), 0.0);
        // The other half of a cross.
        board.add(line((2100.0, 100.0), (2000.0, 200.0)), 0.0);
        board.add(Shape::Circle { center: Point::new(2050.0, 150.0), r: 50.0 }, 0.0);
        board.add(Shape::Circle { center: Point::new(2050.0, 150.0), r: 30.0 }, 0.0);
        board.add(Shape::Text { at: Point::new(2050.0, 150.0), text: "one".into() }, 0.0);
        board.add(Shape::Text { at: Point::new(2050.0, 150.0), text: "two".into() }, 0.0);
        assert_eq!(board.visible(10.0).len(), 6);
    }

    #[test]
    fn what_the_user_went_round_stays_with_its_words() {
        let (board, _) = board();
        let turn = |x: f64| {
            let pts = vec![Point::new(x, 300.0), Point::new(x + 60.0, 340.0), Point::new(x, 300.0)];
            Turn { area: around(&pts), pts }
        };
        board.set_pen(Pen { seconds: 600.0, ..Pen::default() }, 0.0);
        board.ink(&[turn(1900.0), turn(2100.0)], 1, 0.0);
        board.ink(&[turn(2300.0)], 1, 500.0);
        board.ink(&[], 2, 550.0);
        assert_eq!(board.visible(600.0).len(), 3);
        // They go round another thing, for other words.
        board.ink(&[turn(2600.0)], 2, 1_000.0);
        let v = board.visible(1_100.0);
        assert_eq!((v.len(), v[0].shape.subject().x), (1, 2600.0));
        // It says what was understood: it is not a drawing that they want to stay.
        assert!(board.visible(1_000.0 + HOLD_MS + FADE_MS).is_empty());
    }

    #[test]
    fn a_guide_stays_until_idle_and_the_now_pill_is_brief() {
        let (board, _) = board();
        // The arrow arrives before the card, in the same response: it is also from the guide.
        board.add(Shape::Arrow { from: Point::new(2000.0, 600.0), to: Point::new(2000.0, 500.0) }, 900.0);
        board.add(card("Letra"), 1000.0);
        board.add(now_pill(), 1100.0);
        assert_eq!(board.visible(1100.0 + NOW_MS - 1.0).len(), 3);
        // At 8 s, the guide part continues; the «NOW» is gone.
        assert_eq!(board.visible(1000.0 + HOLD_MS + FADE_MS + 100.0).len(), 2);
        assert!(board.visible(1100.0 + GUIDE_IDLE_MS + FADE_MS).is_empty());
    }

    #[test]
    fn marks_drawn_after_a_new_task_fade_as_usual_and_the_guide_stays() {
        let (board, _) = board();
        board.add(card("Letra"), 1000.0);
        board.new_task(20_000.0);
        board.add(circle(), 30_000.0);
        let v = board.visible(30_000.0 + HOLD_MS + FADE_MS);
        assert_eq!(v.iter().map(|m| m.shape.kind()).collect::<Vec<_>>(), ["card"]);
    }

    #[test]
    fn words_light_up_when_the_line_reaches_them_and_cues_fire() {
        let (board, _) = board();
        board.follow(Rect::new(1950.0, 400.0, 400.0, 60.0), 0.0);
        board.add(word(2000.0, "Hold"), 0.0);
        board.add(word(2100.0, "on"), 0.0);
        board.cue(Trigger::Line(2000.0), Action::Add(Some("n".into()), now_pill(), Box::default()), 0.0);
        assert!(board.guide_state(0.0).is_some_and(|g| g.follow == Some(Rect::new(1950.0, 400.0, 400.0, 60.0))));
        // The line crosses 2000: the word lights up and the «NOW» appears.
        assert_eq!(board.crossed(1960.0, 2005.0, 100.0), [2000.0, 2000.0]);
        assert_eq!(lit(&board, 100.0), [Lit::Now(100.0), Lit::Off]);
        assert_eq!(board.visible(100.0).iter().filter(|m| m.shape.kind() == "now").count(), 1);
        assert_eq!(board.crossed(2005.0, 2100.0, 600.0), [2100.0]);
        assert_eq!(lit(&board, 600.0), [Lit::Past, Lit::Now(600.0)]);
        // It starts over: everything is off and set up again.
        board.rearm(700.0);
        assert_eq!(lit(&board, 700.0), [Lit::Off, Lit::Off]);
        assert_eq!(board.crossed(1960.0, 2000.0, 800.0).len(), 2);
        // The same name does not accumulate.
        assert_eq!(board.visible(800.0).iter().filter(|m| m.shape.kind() == "now").count(), 1);
    }

    #[test]
    fn timed_cues_fire_once_at_their_time() {
        let (board, _) = board();
        board.cue(Trigger::At(500.0), Action::Add(Some("t".into()), card("x"), Box::default()), 0.0);
        board.cue(Trigger::At(900.0), Action::Erase("t".into()), 0.0);
        assert_eq!(board.next_timed(), Some(500.0));
        assert_eq!(board.tick(499.0), 0);
        assert_eq!(board.tick(500.0), 1);
        assert_eq!(board.visible(600.0).len(), 1);
        assert_eq!(board.next_timed(), Some(900.0));
        assert_eq!(board.tick(901.0), 1);
        assert!(board.visible(902.0).is_empty());
        assert_eq!(board.next_timed(), None);
        assert!(board.guide_state(902.0).is_none(), "with nothing pending, the watcher stops");
    }

    #[test]
    fn clearing_stops_the_guide() {
        let (board, _) = board();
        board.follow(Rect::new(0.0, 0.0, 100.0, 20.0), 0.0);
        board.cue(Trigger::Line(50.0), Action::Add(None, now_pill(), Box::default()), 0.0);
        board.add(word(2000.0, "Hold"), 0.0);
        let before = board.guide_state(1.0).unwrap().generation;
        assert!(board.clear(10.0));
        assert!(board.guide_state(20.0).is_none());
        assert!(board.crossed(0.0, 1e9, 30.0).is_empty());
        board.follow(Rect::new(0.0, 0.0, 100.0, 20.0), 40.0);
        assert_ne!(board.guide_state(40.0).unwrap().generation, before);
    }

    #[test]
    fn a_walk_advances_one_armed_area_at_a_time() {
        let (board, _) = board();
        let first = Rect::new(2000.0, 100.0, 100.0, 40.0);
        let second = Rect::new(2000.0, 300.0, 100.0, 40.0);
        board.add_named(Some("s"), Shape::Step { at: Point::new(1980.0, 120.0), n: 1, text: None }, 0.0);
        board.cue(Trigger::Click(first), Action::Add(Some("s".into()), Shape::Step { at: Point::new(1980.0, 320.0), n: 2, text: None }, Box::default()), 0.0);
        board.cue(Trigger::Click(second), Action::Strike("s".into()), 0.0);
        assert!(board.expects_user());
        // Outside the armed zone (even if it is the second one): the click was expected, but it does not advance.
        assert!(board.user_clicked(Some(Point::new(2050.0, 320.0)), 10.0));
        assert_eq!(board.visible(10.0)[0].shape.anchor(), Point::new(1980.0, 120.0));
        assert!(board.user_clicked(Some(Point::new(2050.0, 144.0)), 20.0), "with a margin");
        assert_eq!(board.visible(20.0)[0].shape.anchor(), Point::new(1980.0, 320.0));
        assert!(board.user_clicked(Some(Point::new(2050.0, 320.0)), 30.0));
        assert_eq!(board.visible(30.0)[0].struck_at, Some(30.0));
        assert!(!board.expects_user(), "after the walk, a click is of the user again");
        assert!(!board.user_clicked(Some(Point::new(2050.0, 320.0)), 40.0));
    }

    #[test]
    fn waiting_for_the_user_is_met_by_a_click_in_its_area_or_by_a_confirmed_change() {
        let (board, _) = board();
        let area = Rect::new(2000.0, 100.0, 100.0, 40.0);
        board.await_user(click_in(area), 0.0, 0.0);
        assert!(board.expects_user() && board.guide_state(0.0).is_some());
        assert!(board.user_clicked(Some(Point::new(10.0, 10.0)), 1.0));
        assert_eq!(board.user_done(1.0), Some(Progress::Pending));
        assert!(board.user_clicked(Some(Point::new(2010.0, 110.0)), 2.0));
        assert_eq!(board.user_done(2.0), Some(Progress::Clicked));
        board.clear(2.2);
        assert_eq!(board.user_done(2.2), None);
        // The walk continues: between steps, its click does not take over, until it ends.
        assert!(board.expects_user() && board.user_clicked(Some(Point::new(1.0, 1.0)), 2.5));
        board.end_walk();
        assert!(!board.expects_user());
        // Without knowing where: it waits for the zone to change.
        board.await_user(click_in(area), 3.0, 3.0);
        assert!(board.user_clicked(None, 4.0));
        assert_eq!((board.unseen_click(), board.click_areas()), (Some(4.0), vec![Some(area)]));
        board.confirm_click(Some(area), 5.0);
        assert_eq!((board.user_done(5.0), board.unseen_click()), (Some(Progress::Clicked), None));
        // A new task forgets it.
        board.await_user(UserStep::Click(None), 6.0, 6.0);
        board.cue(Trigger::Click(area), Action::Erase("x".into()), 6.0);
        board.new_task(7.0);
        assert!(!board.expects_user());
    }

    #[test]
    fn nothing_fades_while_a_step_is_awaited_whichever_task_drew_it() {
        let (board, seen) = board();
        // The step of an earlier task, and a mark that is not a piece of a guide.
        board.add(Shape::Step { at: Point::new(1980.0, 120.0), n: 1, text: None }, 0.0);
        board.new_task(20_000.0);
        board.add(circle(), 20_000.0);
        board.await_user(UserStep::Click(None), 21_000.0, 21_000.0);
        assert_eq!(board.visible(250_000.0).len(), 2);
        assert!(seen.shows.lock().unwrap().last().unwrap().iter().all(|m| m.fade_at.is_none()), "the system knows it too");
        // The task ends with the step still to do.
        assert!(board.end_task(false, 250_000.0));
        assert!(board.visible(250_000.0).is_empty() && seen.shows.lock().unwrap().last().unwrap().is_empty());
        assert!(!board.expects_user());
    }

    #[test]
    fn a_stopped_task_takes_its_marks_away_and_a_finished_one_leaves_them() {
        let (board, _) = board();
        board.add(circle(), 0.0);
        assert!(!board.end_task(false, 10.0));
        assert_eq!(board.visible(20.0).len(), 1);
        assert!(board.end_task(true, 30.0));
        assert!(board.visible(40.0).is_empty());
        // What the user asked to keep stays.
        board.add(circle(), 50.0);
        board.keep(60.0);
        assert!(!board.end_task(true, 70.0));
        assert_eq!(board.visible(99_000.0).len(), 1);
    }

    #[test]
    fn a_step_done_before_it_was_asked_for_counts_unless_the_model_saw_it() {
        let area = Rect::new(2000.0, 100.0, 40.0, 20.0);
        let (inside, outside) = (Some(Point::new(2010.0, 110.0)), Some(Point::new(10.0, 10.0)));
        let (board, _) = board();
        // Nothing drawn: a click is not for the guide.
        assert!(!board.user_clicked(inside, 0.0) && !board.is_drawing());
        board.await_user(click_in(area), 1_000.0, 2_000.0);
        assert_eq!(board.user_done(2_000.0), Some(Progress::Pending));
        board.end_walk();
        // The box is there, and the line that waits is not yet.
        board.drawing(10_000.0);
        board.add(Shape::Box(area), 10_000.0);
        board.user_clicked(inside, 10_100.0);
        board.await_user(click_in(area), 8_000.0, 10_200.0);
        assert_eq!(board.user_done(10_200.0), Some(Progress::Clicked));
        board.clear(10_300.0);
        // It was somewhere else.
        board.drawing(20_000.0);
        board.user_clicked(outside, 20_100.0);
        board.await_user(click_in(area), 18_000.0, 20_200.0);
        assert_eq!(board.user_done(20_200.0), Some(Progress::Pending));
        // Their own words interrupted the wait, and they did the step after the new image was taken, or so little before
        // that it does not show there.
        for clicked in [29_700.0, 31_000.0] {
            board.user_clicked(inside, clicked);
            board.await_user(click_in(area), 30_000.0, 32_000.0);
            assert_eq!(board.user_done(32_000.0), Some(Progress::Clicked));
        }
        // The model saw it done and asks for another one.
        board.user_clicked(outside, 39_000.0);
        board.await_user(UserStep::Click(None), 40_000.0, 42_000.0);
        assert_eq!(board.user_done(42_000.0), Some(Progress::Pending));
        // «Next», and «Next» again in the same place: one click for each, however soon the new image comes.
        for step in [43_000.0, 45_000.0] {
            board.await_user(click_in(area), step, step);
            assert_eq!(board.user_done(step), Some(Progress::Pending));
            board.user_clicked(inside, step + 1_800.0);
            assert_eq!(board.user_done(step + 1_800.0), Some(Progress::Clicked));
            board.clear_loose(step + 1_800.0);
        }
        board.end_walk();
        // The same with the steps that are declared in advance: all that this click triggers, and only that.
        board.clear(50_000.0);
        board.drawing(50_000.0);
        board.add_named(Some("one"), Shape::Box(area), 50_000.0);
        board.user_clicked(inside, 50_100.0);
        let next = Rect::new(2400.0, 500.0, 40.0, 20.0);
        assert!(board.cue(Trigger::Click(area), Action::Erase("one".into()), 50_200.0));
        assert!(board.cue(Trigger::Click(area), Action::Add(Some("two".into()), Shape::Box(next), Box::default()), 50_300.0));
        assert!(board.cue(Trigger::Click(next), Action::Erase("two".into()), 50_400.0));
        let names: Vec<_> = board.visible(50_500.0).into_iter().map(|m| m.name.unwrap()).collect();
        assert_eq!(names, ["two"]);
        assert_eq!(board.click_areas(), vec![Some(next)]);
    }

    #[test]
    fn a_step_with_the_keyboard_ends_when_the_user_pauses() {
        let (board, _) = board();
        board.await_user(UserStep::Keys, 0.0, 0.0);
        // The click that puts the cursor in the field, and the wheel, are not typing.
        board.user_clicked(Some(Point::new(2010.0, 110.0)), 10.0);
        board.user_worked(false, 20.0);
        assert_eq!((board.user_done(9_000.0), board.is_typing()), (Some(Progress::Pending), false));
        for at in [10_000.0, 11_000.0, 12_400.0] {
            board.user_worked(true, at);
            assert_eq!(board.user_done(at + WORKED_PAUSE_MS - 1.0), Some(Progress::Pending));
        }
        assert!(board.is_typing());
        assert_eq!(board.user_done(12_400.0 + WORKED_PAUSE_MS), Some(Progress::Typed));
        // It was only a pause: they finish while the model looks, and it asks for the same again.
        board.clear_loose(14_000.0);
        board.user_worked(true, 16_000.0);
        board.await_user(UserStep::Keys, 14_500.0, 17_000.0);
        assert_eq!(board.user_done(17_000.0), Some(Progress::Pending));
        assert_eq!(board.user_done(16_000.0 + WORKED_PAUSE_MS), Some(Progress::Typed));
        // What the model has already seen is not the next step.
        board.clear_loose(18_000.0);
        board.await_user(UserStep::Keys, 18_500.0, 19_000.0);
        assert_eq!(board.user_done(29_000.0), Some(Progress::Pending));
        // Without an area, a click step also ends like that. With one, it is only told.
        board.await_user(UserStep::Click(None), 30_000.0, 30_000.0);
        board.user_worked(false, 30_100.0);
        assert_eq!(board.user_done(32_000.0), Some(Progress::Typed));
        board.await_user(click_in(Rect::new(2000.0, 100.0, 40.0, 20.0)), 40_000.0, 40_000.0);
        board.user_worked(true, 40_100.0);
        assert!(!board.worked_instead(41_000.0) && board.worked_instead(42_000.0));
        assert_eq!(board.user_done(42_000.0), Some(Progress::Pending));
        // Typed as soon as the step was seen.
        board.end_walk();
        board.drawing(50_000.0);
        board.user_worked(true, 50_100.0);
        board.await_user(UserStep::Keys, 48_000.0, 50_200.0);
        assert_eq!(board.user_done(50_100.0 + WORKED_PAUSE_MS), Some(Progress::Typed));
    }

    #[test]
    fn control_is_taken_when_the_reply_turns_out_not_to_be_a_step() {
        let (board, _) = board();
        assert!(!board.hold_takeover(Rejection::TakeoverMove), "nothing is drawing: it is taken now");
        board.drawing(0.0);
        assert!(board.hold_takeover(Rejection::TakeoverMove) && board.hold_takeover(Rejection::TakeoverClick));
        // That the reply removes its own marks changes nothing.
        board.clear(1.0);
        assert_eq!(board.reply_over(), Some(Rejection::TakeoverMove));
        assert_eq!(board.reply_over(), None);
        assert!(!board.hold_takeover(Rejection::TakeoverMove));
        // It was a step: the mouse is part of it.
        board.drawing(2.0);
        board.hold_takeover(Rejection::TakeoverMove);
        board.await_user(UserStep::Click(None), 2.0, 3.0);
        assert!(board.hold_takeover(Rejection::TakeoverMove));
        assert_eq!(board.reply_over(), None);
    }

    #[test]
    fn what_they_go_round_while_they_talk_does_not_take_control() {
        use Rejection::{TakeoverClick, TakeoverKey, TakeoverMove, TakeoverScroll};
        let (board, _) = board();
        board.speaking(true, 0.0);
        // Nothing is drawn for them: only the mouse goes with their words.
        assert!(board.is_drawing() && board.hold_takeover(TakeoverMove));
        assert!(![TakeoverClick, TakeoverScroll, TakeoverKey].into_iter().any(|what| board.hold_takeover(what)));
        // A reply draws before they finish: that they move it does not count at its end, and a click does.
        board.drawing(10.0);
        assert!(board.hold_takeover(TakeoverMove));
        assert_eq!(board.reply_over(), None);
        board.drawing(20.0);
        assert!(board.hold_takeover(TakeoverMove) && board.hold_takeover(TakeoverClick));
        assert_eq!(board.reply_over(), Some(TakeoverClick));
        // Their hand is on the mouse until it has been still for a while, or they are silent.
        board.hand_moved(25.0);
        assert!(board.is_pointing(26.0) && !board.is_pointing(25.0 + HAND_RESTS_MS));
        board.speaking(false, 30.0);
        assert!(!board.is_pointing(31.0) && !board.is_drawing() && !board.hold_takeover(TakeoverMove));
    }

    #[test]
    fn a_hand_that_goes_slowly_has_not_stopped_and_one_that_rests_on_the_mouse_has() {
        let at = |x: f64| Point::new(2000.0 + x, 100.0);
        let (board, _) = board();
        // Where it is looked at, each 40 ms: whether it is moving for a second and a half, after the first moment.
        let goes = |way: &dyn Fn(f64) -> f64, point: f64, from: f64| {
            board.speaking(false, from);
            board.speaking(true, from);
            let is_pointing = |i| {
                let now = from + 40.0 * f64::from(i);
                board.pointer_is_at(at(way(now - from) * point), point, now);
                board.is_pointing(now)
            };
            (0..=45).map(is_pointing).skip(8).collect::<Vec<_>>()
        };
        for (i, point) in [1.0, 1.5, 2.0].into_iter().enumerate() {
            let from = 10_000.0 * f64::from(i as u32);
            // 40 points each second, and an icon, a turn in 0.7 s.
            assert!(goes(&|ms| 0.04 * ms, point, from).into_iter().all(|yes| yes), "{point}");
            let round = |ms: f64| 10.0 * (ms / 700.0 * std::f64::consts::TAU).cos();
            assert!(goes(&round, point, from + 3_000.0).into_iter().all(|yes| yes), "{point}");
            // It trembles, and it slips a bit while they talk.
            assert!(!goes(&|ms| 3.0 * (ms / 40.0).cos(), point, from + 6_000.0).into_iter().any(|yes| yes), "{point}");
            assert!(!goes(&|ms| 0.01 * ms, point, from + 9_000.0).into_iter().any(|yes| yes), "{point}");
        }
    }

    #[test]
    fn where_the_app_takes_the_pointer_is_not_their_hand() {
        let at = |x: f64| Point::new(2000.0 + x, 100.0);
        let (board, _) = board();
        board.speaking(true, 0.0);
        board.pointer_is_at(at(0.0), 1.0, 40.0);
        // It drags something: when it is looked at, the next step may be already on its way.
        for i in 1..=5 {
            let x = 30.0 * f64::from(i);
            board.takes_pointer(at(x));
            board.takes_pointer(at(x + 15.0));
            board.pointer_is_at(at(x), 1.0, 40.0 + 40.0 * f64::from(i));
        }
        assert!(!board.is_pointing(241.0));
        board.pointer_is_at(at(200.0), 1.0, 280.0);
        assert!(board.is_pointing(281.0));
    }

    #[test]
    fn what_they_click_or_type_while_they_ask_for_something_is_not_a_step_of_it() {
        let area = Rect::new(2000.0, 100.0, 40.0, 20.0);
        let (board, _) = board();
        board.speaking(true, 0.0);
        assert!(!board.user_clicked(Some(Point::new(2010.0, 110.0)), 1_000.0));
        board.user_worked(true, 1_000.0);
        for step in [click_in(area), UserStep::Keys] {
            board.await_user(step, 900.0, 5_000.0);
            assert_eq!(board.user_done(9_000.0), Some(Progress::Pending), "{step:?}");
        }
    }

    #[test]
    fn only_what_was_there_is_kept() {
        let (board, _) = board();
        let note = |text: &str| Shape::Callout { at: Point::new(2000.0, 300.0), text: text.into() };
        board.add_named(Some("note"), note("call Ana"), 0.0);
        assert_eq!(board.keep(10.0), 1);
        // What comes later fades, and a guide that is stopped goes; the note does not, not even with another text.
        board.add(circle(), 20.0);
        board.add_named(Some("note"), note("call Ana today"), 30.0);
        let text = board.describe(&geometry(), 40.0).unwrap();
        assert_eq!(text.matches("(kept until the user removes it)").count(), 1, "{text}");
        assert_eq!(board.visible(20_000.0).len(), 1);
        assert!(board.describe(&geometry(), 20_000.0).unwrap().contains("(kept until the user removes them)"));
        board.add(Shape::Step { at: Point::new(2100.0, 400.0), n: 1, text: None }, 20_000.0);
        assert!(board.end_task(true, 20_100.0) && !board.end_task(true, 20_200.0));
        assert_eq!(board.visible(1e9).len(), 1);
        assert!(board.clear(1e9) && board.visible(1e9).is_empty());
    }

    /// What the mark is about goes `by`, or out of view.
    fn goes(board: &Board, id: u64, by: (f64, f64), is_away: bool, now: f64) {
        let drawn_at = board.visible(now).iter().find(|m| m.id == id).unwrap().drawn_at;
        board.went(&[Went { id, drawn_at, moved: Point::new(by.0, by.1), grown: 1.0, is_away }], now);
    }

    #[test]
    fn the_place_of_a_step_goes_with_the_mark_that_shows_it() {
        let area = Rect::new(2000.0, 500.0, 100.0, 40.0);
        let (there, here) = (Point::new(2050.0, 520.0), Point::new(2050.0, 320.0));
        for is_drawn_moved in [false, true] {
            let (board, _) = board();
            board.drawing(0.0);
            // Another mark that stays.
            board.add(Shape::Box(Rect::new(2150.0, 500.0, 60.0, 40.0)), 0.0);
            let id = board.add_named(Some("one"), Shape::Box(area), 0.0);
            // The page can move before the model gets to say what it waits for, or after.
            if is_drawn_moved {
                goes(&board, id, (0.0, -150.0), false, 5.0);
            }
            assert!(board.cue(Trigger::Click(area), Action::Strike("one".into()), 6.0));
            board.await_user(click_in(area), 0.0, 10.0);
            goes(&board, id, (0.0, -200.0), false, 20.0);
            // The step of the walk is where that one is, too.
            let is_struck = || board.visible(40.0).iter().any(|m| m.id == id && m.struck_at.is_some());
            assert!(board.user_clicked(Some(there), 30.0));
            assert_eq!((board.user_done(30.0), is_struck()), (Some(Progress::Pending), false), "there is nothing there any more");
            assert!(board.user_clicked(Some(here), 40.0));
            assert_eq!((board.user_done(40.0), is_struck()), (Some(Progress::Clicked), true));
        }
    }

    #[test]
    fn a_step_on_a_mark_of_another_reply_is_where_the_model_sees_it() {
        let (board, _) = board();
        let id = board.add(Shape::Box(Rect::new(2000.0, 500.0, 100.0, 40.0)), 0.0);
        goes(&board, id, (0.0, -30.0), false, 10.0);
        // The next image has it already where it is.
        board.drawing(20.0);
        board.await_user(click_in(Rect::new(2000.0, 470.0, 100.0, 40.0)), 15.0, 30.0);
        goes(&board, id, (0.0, -90.0), false, 40.0);
        // Up to its lower edge: it has gone up only what the page has since then.
        assert!(board.user_clicked(Some(Point::new(2050.0, 449.0)), 50.0));
        assert_eq!(board.user_done(50.0), Some(Progress::Clicked));
    }

    #[test]
    fn what_comes_back_is_what_was_drawn_and_where_it_was_last() {
        let display = Rect::new(1920.0, 0.0, 2560.0, 1440.0);
        let gone = HOLD_MS + FADE_MS + 10.0;
        let turn = || Turn { pts: vec![Point::new(1950.0, 250.0), Point::new(2050.0, 250.0), Point::new(2050.0, 350.0)], area: Rect::new(1950.0, 250.0, 100.0, 100.0) };
        // Meanwhile, a sample of the pen, also once it has gone, or what the user goes round to say it.
        for (what, at) in [("sample", 1_200.0), ("sample", 6_000.0), ("ink", 1_200.0), ("", 1_200.0)] {
            let (board, _) = board();
            let id = board.add(circle(), 0.0);
            goes(&board, id, (0.0, -90.0), false, 10.0);
            assert!(board.visible(gone).is_empty());
            match what {
                "sample" => board.sample(&display, gone + 100.0),
                "ink" => board.ink(&[turn()], 7, gone + 100.0),
                _ => {}
            }
            board.visible(gone + at - 1.0);
            assert_eq!(board.keep(gone + at), 1, "{what} {at}");
            let left: Vec<_> = board.visible(120_000.0).into_iter().map(|m| (m.name, m.shape, m.moved)).collect();
            assert_eq!(left, [(None, circle().moved(Point::new(0.0, -90.0)), Point::new(0.0, 0.0))], "{what} {at}");
        }
        // With nothing else, what they went round is what stays. What nobody knows where it is does not come back.
        let (board, _) = board();
        let id = board.add(circle(), 0.0);
        goes(&board, id, (0.0, -90.0), true, 10.0);
        assert!(board.visible(gone).is_empty());
        board.ink(&[turn()], 7, gone + 100.0);
        assert_eq!(board.keep(gone + 200.0), 1);
        assert!(board.visible(120_000.0).iter().all(Mark::is_ink));
    }

    #[test]
    fn what_goes_along_its_way_again_and_again_is_painted_until_it_rests() {
        let (board, _) = board();
        board.add_named(Some("ball"), circle(), 0.0);
        board.keep(10.0);
        // It was there for long.
        let from = 100_000.0;
        assert!(board.glide("ball", &[Point::new(2400.0, 300.0)], 2_000.0, true, from));
        let shown = &board.snapshot(from)[0];
        assert!(shown.next_change(from + 2_500.0).is_some(), "also in its second lap");
        assert!(shown.next_change(from + REST_MS + 1.0).is_none());
        let at = |now: f64| shown.mark.placed(now).anchor();
        assert_ne!(at(from + 100.0), at(from + 600.0));
        assert_eq!(at(from + REST_MS + 100.0), at(from + REST_MS + 600.0), "where it is painted is where it is told to be");
    }

    #[test]
    fn a_mark_that_does_not_follow_any_more_is_seen() {
        let follows_not = Pen { follows: false, ..Pen::default() };
        for stops in [&(|b: &Board| b.set_pen(follows_not, 30.0)) as &dyn Fn(&Board), &|b| b.follow(Rect::new(0.0, 0.0, 100.0, 20.0), 30.0)] {
            let (board, _) = board();
            let id = board.add(circle(), 0.0);
            goes(&board, id, (0.0, -200.0), true, 20.0);
            stops(&board);
            assert!(board.stuck(40.0).is_empty() && !board.visible(40.0)[0].away);
        }
    }

    #[test]
    fn the_system_ends_with_what_there_is() {
        let mut wrong = 0;
        for round in 0..3_000_u32 {
            let (board, seen) = board();
            let id = board.add(circle(), 0.0);
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                s.spawn(|| {
                    start.wait();
                    for i in 1..30 {
                        board.went(&[Went { id, drawn_at: 0.0, moved: Point::new(f64::from(i), 0.0), grown: 1.0, is_away: false }], 1.0);
                    }
                });
                start.wait();
                (0..round % 400).for_each(|_| std::hint::spin_loop());
                board.clear(2.0);
            });
            wrong += usize::from(!seen.shows.lock().unwrap().last().unwrap().is_empty());
        }
        assert_eq!(wrong, 0, "times that a cleared mark was left");
    }

    #[test]
    fn a_follow_with_no_marks_still_counts_as_something_to_clear() {
        let (board, _) = board();
        board.follow(Rect::new(0.0, 0.0, 100.0, 20.0), 0.0);
        assert!(board.clear(1.0));
        assert!(!board.clear(2.0));
    }

    /// What it goes round comes closer, beside the edge: the mark is still of the monitor where it was drawn.
    #[test]
    fn a_mark_that_grows_stays_on_its_monitor() {
        let (board, _) = board();
        let (left, right) = (Rect::new(0.0, 0.0, 1920.0, 1080.0), Rect::new(1920.0, 0.0, 1920.0, 1080.0));
        let id = board.add(Shape::Box(Rect::new(1800.0, 500.0, 100.0, 60.0)), 0.0);
        board.went(&[Went { id, drawn_at: 0.0, moved: Point::new(0.0, 0.0), grown: 3.0, is_away: false }], 10.0);
        let marks = board.snapshot(20.0);
        assert!(marks[0].mark.shape.subject().middle().x > 1920.0, "{:?}", marks[0].mark.shape);
        assert_eq!((on_monitor(&marks, left).len(), on_monitor(&marks, right).len()), (1, 0));
    }

    /// They asked to keep what they had gone round, and later they go round something else.
    #[test]
    fn what_the_user_asked_to_keep_of_their_ink_stays() {
        let (board, _) = board();
        let turn = |x: f64| {
            let area = Rect::new(x, 260.0, 120.0, 80.0);
            Turn { pts: vec![Point::new(x, 260.0), Point::new(x + 120.0, 340.0)], area }
        };
        board.ink(&[turn(2000.0)], 7, 0.0);
        board.ink(&[turn(2200.0)], 8, 50.0);
        assert_eq!((board.visible(60.0).len(), board.keep(100.0)), (1, 1));
        board.ink(&[turn(2500.0)], 9, 60_000.0);
        assert_eq!(board.visible(60_010.0).len(), 2);
    }
}
