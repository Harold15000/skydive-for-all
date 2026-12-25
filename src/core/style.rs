//! How one drawing looks where it is not as the user has it in the settings, and how it moves: the options that a drawing command
//! can have between its numbers and its text (`circle 640 400 60 color=green fill=soft`). The model writes them once; the app
//! does the rest.

use super::geometry::{Geometry, Point};
use super::pen::{Pen, any_color};

/// What moves by itself is still after this long, however it was asked for: nobody needs it to call them any more, and each image
/// of it costs.
pub const REST_MS: f64 = 60_000.0;

/// What is inside a closed shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    /// Its colour, letting what is below show.
    Soft,
    /// Its colour.
    Solid,
    /// Another colour.
    Color([u8; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anim {
    /// It is drawn slowly, as by hand.
    Draw,
    /// It beats, to be noticed.
    Pulse,
    /// Its line advances, towards where it points.
    March,
}

/// What a drawing stays with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stick {
    /// With the page or the window it is on.
    Page,
    /// With its place on the monitor.
    Screen,
    /// With a thing that moves, such as somebody in a video.
    Object,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub color: Option<[u8; 3]>,
    /// In points.
    pub width: Option<f64>,
    pub fill: Option<Fill>,
    /// How tall the letters are, in the units of the shape: pixels of the image or, once drawn, of the desktop.
    pub size: Option<f64>,
    pub anim: Option<Anim>,
    /// What the animation takes, in milliseconds: the whole drawing, or each beat.
    pub time: Option<f64>,
    /// How long it stays, in milliseconds.
    pub stay: Option<f64>,
    pub stick: Option<Stick>,
}

/// A line can be thicker for one drawing than for all of them.
const MOST_WIDTH: f64 = 40.0;
/// Usual times, in milliseconds.
const DRAW_MS: f64 = 1_000.0;
const BEAT_MS: f64 = 1_100.0;
const MARCH_MS: f64 = 600.0;

/// How long the dashes of a line that advances are, and the gaps between them, for one of this width: their round ends take part of
/// the gaps.
pub fn dash(width: f64) -> (f64, f64) {
    ((2.4 * width).max(8.0), (2.6 * width).max(9.0))
}

/// The options, with every name they are understood by.
const KEYS: [(&str, &str); 14] = [
    ("color", "color"),
    ("colour", "color"),
    ("width", "width"),
    ("thickness", "width"),
    ("fill", "fill"),
    ("size", "size"),
    ("anim", "anim"),
    ("animation", "anim"),
    ("time", "time"),
    ("stay", "stay"),
    ("seconds", "stay"),
    ("stick", "stick"),
    ("follow", "stick"),
    ("track", "stick"),
];

/// Whether a word is one of the options, understood or not.
pub fn is_option(word: &str) -> bool {
    word.split_once('=').is_some_and(|(key, value)| !value.is_empty() && KEYS.iter().any(|(name, _)| name.eq_ignore_ascii_case(key)))
}

fn number(value: &str) -> Option<f64> {
    let value = value.trim_end_matches("px").trim_end_matches("pt").trim_end_matches('s');
    value.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

impl Style {
    /// Adds an option. One that is not understood changes nothing: the drawing comes out as usual.
    pub fn read(&mut self, word: &str) {
        let Some((key, value)) = word.split_once('=') else { return };
        let Some((_, key)) = KEYS.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)) else { return };
        let value = value.trim_matches(|c| ",;\"'".contains(c)).to_lowercase();
        let seconds = || number(&value).map(|s| (s * 1000.0).clamp(100.0, 3_600_000.0));
        match *key {
            "color" => self.color = any_color(&value).or(self.color),
            "width" => self.width = number(&value).map(|w| w.clamp(0.5, MOST_WIDTH)).or(self.width),
            "fill" => {
                self.fill = match value.as_str() {
                    "no" | "none" | "false" | "off" => None,
                    "soft" | "translucent" | "light" => Some(Fill::Soft),
                    "yes" | "solid" | "true" | "on" | "full" => Some(Fill::Solid),
                    _ => any_color(&value).map(Fill::Color).or(self.fill),
                }
            }
            "size" => self.size = number(&value).map(|s| s.clamp(4.0, 2000.0)).or(self.size),
            "anim" => {
                self.anim = match value.as_str() {
                    "draw" | "hand" | "handdrawn" => Some(Anim::Draw),
                    "pulse" | "beat" | "blink" => Some(Anim::Pulse),
                    "march" | "flow" | "advance" | "move" => Some(Anim::March),
                    _ => self.anim,
                }
            }
            "time" => self.time = seconds().map(|t| t.min(REST_MS)).or(self.time),
            "stay" => self.stay = seconds().or(self.stay),
            "stick" => {
                self.stick = match value.as_str() {
                    "page" | "yes" | "window" => Some(Stick::Page),
                    "screen" | "no" => Some(Stick::Screen),
                    "object" | "thing" | "video" => Some(Stick::Object),
                    _ => self.stick,
                }
            }
            _ => {}
        }
    }

    /// From the pixels of the image to the ones of the desktop.
    pub fn to_desktop(&self, g: &Geometry) -> Style {
        Style { size: self.size.map(|s| s * (g.scale_x() + g.scale_y()) / 2.0), ..self.clone() }
    }

    /// The pen that this drawing is made with: the one of the settings, with what it says of its own.
    pub fn pen(&self, usual: Pen) -> Pen {
        Pen { color: self.color.unwrap_or(usual.color), width: self.width.unwrap_or(usual.width), ..usual }
    }

    /// How long it takes to draw itself, if it says so.
    pub fn draws_in(&self) -> Option<f64> {
        match self.anim {
            Some(Anim::Draw) => Some(self.time.unwrap_or(DRAW_MS)),
            Some(_) => None,
            None => self.time,
        }
    }

    /// How long a beat takes, if it has one.
    pub fn beat(&self) -> Option<f64> {
        (self.anim == Some(Anim::Pulse)).then(|| self.time.unwrap_or(BEAT_MS).max(300.0))
    }

    /// How long the dashes of a line that advances take to go by.
    pub fn march(&self) -> Option<f64> {
        (self.anim == Some(Anim::March)).then(|| self.time.unwrap_or(MARCH_MS).max(100.0))
    }

    /// Never still.
    pub fn is_endless(&self) -> bool {
        matches!(self.anim, Some(Anim::Pulse | Anim::March))
    }

    /// As the model wrote it, for the list of what is on the screen.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        if let Some([r, g, b]) = self.color {
            out.push_str(&format!(" color={r:02x}{g:02x}{b:02x}"));
        }
        out
    }
}

/// A way along the screen that a drawing goes through.
#[derive(Clone, Debug, PartialEq)]
pub struct Glide {
    pub path: Vec<Point>,
    pub from: f64,
    pub ms: f64,
    /// Again from the start each time it gets to the end.
    pub repeats: bool,
}

impl Glide {
    /// When it stops. One that goes again and again, after a while too.
    pub fn until(&self) -> f64 {
        self.from + if self.repeats { REST_MS } else { self.ms }
    }

    /// How much of its path it has gone by `now`: all of it is 1, and more if it has started again.
    fn gone(&self, now: f64) -> f64 {
        let gone = ((now.min(self.until()) - self.from) / self.ms.max(1.0)).max(0.0);
        // Starting and stopping softly, unless it goes round and round.
        let softly = |t: f64| t * t * (3.0 - 2.0 * t);
        if self.repeats { gone } else { softly(gone.min(1.0)) }
    }

    /// Where it is at `now`, always at the same speed.
    pub fn at(&self, now: f64) -> Point {
        let gone = self.gone(now);
        along(&self.path, if self.repeats { gone.fract() } else { gone })
    }

    /// The line that it goes by between two moments, with the corners of its path.
    pub fn way(&self, from: f64, to: f64) -> Vec<Point> {
        let (first, last) = (self.gone(from), self.gone(to));
        if last - first >= 1.0 {
            return self.path.clone();
        }
        let all: f64 = self.path.windows(2).map(length).sum();
        let ends = self.path.windows(2).scan(0.0, |far, s| {
            *far += length(s);
            Some((*far / all, s[1]))
        });
        // Each one, and how much of the path there is up to it.
        let corners: Vec<(f64, Point)> = self.path.first().map(|p| (0.0, *p)).into_iter().chain(ends).collect();
        let mut way = vec![self.at(from)];
        for round in [first.floor(), first.floor() + 1.0] {
            way.extend(corners.iter().filter(|(at, _)| first < round + at && round + at <= last).map(|(_, p)| *p));
        }
        way.push(self.at(to));
        way.dedup();
        way
    }
}

fn length(s: &[Point]) -> f64 {
    (s[1].x - s[0].x).hypot(s[1].y - s[0].y)
}

/// The point at a fraction `t` of the length of a line.
pub fn along(path: &[Point], t: f64) -> Point {
    let Some(first) = path.first() else { return Point::new(0.0, 0.0) };
    let mut left = path.windows(2).map(length).sum::<f64>() * t.clamp(0.0, 1.0);
    for s in path.windows(2) {
        let len = length(s);
        if left <= len && len > 0.0 {
            let k = left / len;
            return Point::new(s[0].x + (s[1].x - s[0].x) * k, s[0].y + (s[1].y - s[0].y) * k);
        }
        left -= len;
    }
    *path.last().unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &str) -> Style {
        let mut style = Style::default();
        words.split(' ').for_each(|w| style.read(w));
        style
    }

    #[test]
    fn a_drawing_says_only_what_is_not_as_usual() {
        let style = read("color=green width=8 fill=soft size=40 anim=pulse time=2 stay=60 stick=object");
        assert_eq!(style.color, Some([25, 179, 91]));
        assert_eq!((style.width, style.size, style.time, style.stay), (Some(8.0), Some(40.0), Some(2000.0), Some(60_000.0)));
        assert_eq!((style.fill, style.anim, style.stick), (Some(Fill::Soft), Some(Anim::Pulse), Some(Stick::Object)));
        let usual = Pen { color: [1, 2, 3], width: 5.5, ..Pen::default() };
        assert_eq!(style.pen(usual), Pen { color: [25, 179, 91], width: 8.0, ..usual });
        assert_eq!(Style::default().pen(usual), usual);
    }

    #[test]
    fn an_option_that_is_not_understood_changes_nothing() {
        for wrong in ["color=nice", "width=thick", "fill=maybe", "size=-4", "anim=explode", "time=x", "stick=moon", "budget=3", "color=", "color"] {
            assert_eq!(read(wrong), Style::default(), "{wrong}");
        }
        assert!(is_option("color=nice") && is_option("Width=3") && !is_option("budget=3") && !is_option("color=") && !is_option("a"));
        assert_eq!(read("fill=yellow").fill, Some(Fill::Color([255, 196, 0])));
        assert_eq!(read("width=900").width, Some(MOST_WIDTH));
    }

    #[test]
    fn something_goes_along_its_way_and_stays_at_the_end_or_starts_again() {
        let path = vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0)];
        let once = Glide { path: path.clone(), from: 1000.0, ms: 2000.0, repeats: false };
        assert_eq!(once.at(0.0), Point::new(0.0, 0.0));
        assert_eq!(once.at(2000.0), Point::new(100.0, 0.0));
        assert_eq!((once.at(9000.0), once.until()), (Point::new(100.0, 100.0), 3000.0));
        let round = Glide { path, from: 1000.0, ms: 2000.0, repeats: true };
        assert_eq!(round.at(3500.0), Point::new(50.0, 0.0));
        // After a while it rests, wherever it is.
        assert_eq!((round.at(1000.0 + REST_MS + 500.0), round.at(1000.0 + REST_MS + 900.0)), (round.at(1000.0 + REST_MS), round.at(1000.0 + REST_MS)));
        // Between two moments it goes by the corners that there are.
        let (start, corner, end) = (Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0));
        assert_eq!(once.way(0.0, 9000.0), [start, corner, end]);
        assert_eq!(round.way(1500.0, 1900.0), [Point::new(50.0, 0.0), Point::new(90.0, 0.0)]);
        assert_eq!(round.way(1500.0, 2500.0), [Point::new(50.0, 0.0), corner, Point::new(100.0, 50.0)]);
        assert_eq!(round.way(2500.0, 3500.0), [Point::new(100.0, 50.0), end, start, Point::new(50.0, 0.0)]);
        // Also if it is back at the start right then.
        assert_eq!(round.way(2500.0, 3000.0), [Point::new(100.0, 50.0), end, start]);
        assert_eq!(round.way(1500.0, 8000.0), round.path);
        assert_eq!(along(&[Point::new(7.0, 7.0)], 0.5), Point::new(7.0, 7.0));
        assert_eq!(along(&[], 0.5), Point::new(0.0, 0.0));
    }
}
