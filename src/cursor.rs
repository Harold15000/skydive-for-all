//! The custom cursor: an arrow that moves to the click target, with a ring on arrival. It is optional and disabled by
//! default. It only appears on Windows, where its window is excluded from captures. On Linux it would appear, and the
//! model would see it arrive exactly where it needs to verify the click.
//!
//! This is the system-independent part: the path, the ring, and the drawing. It never blocks the click: the flight
//! starts when the command is parsed, and it may arrive after the click.

use crate::companion::{AMBIENT_MS, BG_PRIMARY, EASE_ENTRANCE, EASE_STATE, EXPRESSIVE_MS, FOCUS_RING, STANDARD_MS, ease, lerp};
use crate::core::geometry::Point;

/// The flight to the target (motion/duration/expressive, with the input curve).
pub const FLIGHT_MS: f64 = EXPRESSIVE_MS;
/// The ring expansion on arrival (expressive, with the state curve).
pub const RING_MS: f64 = EXPRESSIVE_MS;
/// The idle state at the target after arrival (ambient).
pub const HOLD_MS: f64 = AMBIENT_MS;
/// The time it takes to leave (standard).
pub const FADE_MS: f64 = STANDARD_MS;
/// A frame of the animation.
pub const FRAME_MS: f64 = 16.0;
/// The square drawn in points, centered on the arrow tip.
pub const BOX: f64 = 48.0;

/// The ring: from this radius to the one below, in points, and its stroke.
const RING_FROM: f64 = 4.0;
const RING_TO: f64 = 20.0;
const RING_WIDTH: f64 = 2.0;
const RING_OPACITY: f64 = 0.9;
/// The arrow, with the tip at (0, 0), in points. It is the standard pointer arrow.
const ARROW: [(f64, f64); 7] = [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.2, 19.8), (9.8, 18.7), (6.9, 12.2), (12.4, 12.2)];
/// The dark outline of the arrow, in points.
const OUTLINE: f64 = 1.25;
const SAMPLES: usize = 4;

/// A cursor trip: where it starts, where it goes (in screen pixels), when it started, and whether it clicks there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub from: Point,
    pub to: Point,
    pub start: f64,
    pub press: bool,
}

/// The state at a moment: where the tip is, how visible the arrow and ring are (radius in points, opacity).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorPose {
    pub at: Point,
    pub opacity: f64,
    pub ring: Option<(f64, f64)>,
}

impl Flight {
    pub fn arrival(&self) -> f64 {
        self.start + FLIGHT_MS
    }

    /// When it stops being visible.
    pub fn end(&self) -> f64 {
        self.arrival() + HOLD_MS + FADE_MS
    }

    /// What is visible at `now`; None if it has ended.
    pub fn pose(&self, now: f64) -> Option<CursorPose> {
        if now >= self.end() {
            return None;
        }
        let t = ((now - self.start) / FLIGHT_MS).clamp(0.0, 1.0);
        let k = ease(EASE_ENTRANCE, t);
        let at = Point::new(lerp(self.from.x, self.to.x, k), lerp(self.from.y, self.to.y, k));
        let gone = now - self.arrival() - HOLD_MS;
        let opacity = if gone > 0.0 { 1.0 - ease(EASE_STATE, gone / FADE_MS) } else { 1.0 };
        let since = now - self.arrival();
        let ring = (self.press && (0.0..RING_MS).contains(&since)).then(|| {
            let k = ease(EASE_STATE, since / RING_MS);
            (lerp(RING_FROM, RING_TO, k), RING_OPACITY * (1.0 - k))
        });
        Some(CursorPose { at, opacity, ring })
    }

    /// Time until the visible state changes (ms): one frame while flying, growing the ring, or leaving; the rest of
    /// the wait in place, which is static. None if it is done.
    pub fn next_change(&self, now: f64) -> Option<f64> {
        let still_from = self.arrival() + if self.press { RING_MS } else { 0.0 };
        let fade_from = self.arrival() + HOLD_MS;
        if now >= self.end() {
            None
        } else if now >= still_from && now < fade_from {
            Some((fade_from - now).max(1.0))
        } else {
            Some(FRAME_MS)
        }
    }

    /// A new trip starts from where the cursor is now, if visible; otherwise, from `pointer` (the real pointer).
    pub fn next(previous: Option<&Flight>, pointer: Option<Point>, to: Point, press: bool, now: f64) -> Flight {
        let from = previous.and_then(|f| f.pose(now)).map(|p| p.at).or(pointer).unwrap_or(to);
        Flight { from, to, start: now, press }
    }
}

/// Commands that press where they go: with a ring on arrival.
pub fn presses(verb: &str) -> bool {
    matches!(verb, "click" | "double_click" | "right_click" | "drag" | "hold")
}

/// The drawing: a `side` × `side` pixel square in premultiplied BGRA, top to bottom, with the tip in the center.
/// `scale`: pixels per point.
pub fn draw(pose: &CursorPose, scale: f64) -> (usize, Vec<u8>) {
    let side = (BOX * scale).round().max(1.0) as usize;
    let mut pixels = vec![0u8; side * side * 4];
    let center = side as f64 / 2.0;
    let step = 1.0 / SAMPLES as f64;
    let total = (SAMPLES * SAMPLES) as f64;
    // Sample only where something can be: the arrow box with its border, and the ring crown. One pixel of margin (in
    // points).
    let margin = OUTLINE + 1.0 / scale;
    let (left, right) = ARROW.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let (top, bottom) = ARROW.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.1), b.max(p.1)));
    for row in 0..side {
        for column in 0..side {
            let (x, y) = ((column as f64 + 0.5 - center) / scale, (row as f64 + 0.5 - center) / scale);
            let near_arrow = x >= left - margin && x <= right + margin && y >= top - margin && y <= bottom + margin;
            let near_ring =
                pose.ring.is_some_and(|(r, _)| ((x * x + y * y).sqrt() - r).abs() <= RING_WIDTH / 2.0 + 1.0 / scale);
            if !near_arrow && !near_ring {
                continue;
            }
            // How much of each thing covers this pixel: the arrow, its border, and the ring.
            let (mut fill, mut edge, mut ring) = (0.0, 0.0, 0.0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (column as f64 + (sx as f64 + 0.5) * step - center) / scale;
                    let y = (row as f64 + (sy as f64 + 0.5) * step - center) / scale;
                    if near_ring
                        && let Some((radius, _)) = pose.ring
                        && ((x * x + y * y).sqrt() - radius).abs() <= RING_WIDTH / 2.0
                    {
                        ring += 1.0;
                    }
                    if !near_arrow {
                        continue;
                    }
                    if inside(x, y) {
                        fill += 1.0;
                    } else if distance(x, y) <= OUTLINE {
                        edge += 1.0;
                    }
                }
            }
            let ring_alpha = pose.ring.map_or(0.0, |(_, o)| o) * ring / total;
            let (fill, edge) = (pose.opacity * fill / total, pose.opacity * edge / total);
            // The arrow is on top of the ring.
            let mut color = [0.0f64; 3];
            let mut alpha = 0.0;
            // Blue, not white: it does not get confused with the real pointer, which jumps to the spot on click.
            for (c, a) in [(FOCUS_RING, ring_alpha), (BG_PRIMARY, edge), (FOCUS_RING, fill)] {
                for i in 0..3 {
                    color[i] = f64::from(c[i]) * a + color[i] * (1.0 - a);
                }
                alpha = a + alpha * (1.0 - a);
            }
            let at = (row * side + column) * 4;
            pixels[at] = color[2].round() as u8;
            pixels[at + 1] = color[1].round() as u8;
            pixels[at + 2] = color[0].round() as u8;
            pixels[at + 3] = (alpha * 255.0).round() as u8;
        }
    }
    (side, pixels)
}

fn inside(x: f64, y: f64) -> bool {
    // Even-odd: the arrow is not convex.
    let mut odd = false;
    for k in 0..ARROW.len() {
        let (ax, ay) = ARROW[k];
        let (bx, by) = ARROW[(k + 1) % ARROW.len()];
        if (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay) {
            odd = !odd;
        }
    }
    odd
}

/// The distance to the arrow border.
fn distance(x: f64, y: f64) -> f64 {
    let mut best = f64::INFINITY;
    for k in 0..ARROW.len() {
        let (ax, ay) = ARROW[k];
        let (bx, by) = ARROW[(k + 1) % ARROW.len()];
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        best = best.min((x - ax - t * dx).hypot(y - ay - t * dy));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flight(press: bool) -> Flight {
        Flight { from: Point::new(100.0, 100.0), to: Point::new(500.0, 300.0), start: 1000.0, press }
    }

    #[test]
    fn it_flies_to_the_click_and_goes_away() {
        let f = flight(true);
        assert_eq!(f.pose(1000.0).unwrap().at, Point::new(100.0, 100.0));
        let half = f.pose(1000.0 + FLIGHT_MS / 2.0).unwrap().at;
        // The entry curve arrives fast and brakes at the end.
        assert!(half.x > 300.0 && half.x < 500.0, "{half:?}");
        let there = f.pose(f.arrival()).unwrap();
        assert_eq!((there.at, there.opacity), (Point::new(500.0, 300.0), 1.0));
        assert!(f.pose(f.arrival() + HOLD_MS + FADE_MS / 2.0).unwrap().opacity < 1.0);
        assert_eq!(f.pose(f.end()), None);
    }

    #[test]
    fn the_ring_is_only_for_presses_and_only_on_arrival() {
        let f = flight(true);
        assert_eq!(f.pose(f.arrival() - 1.0).unwrap().ring, None);
        let (r0, o0) = f.pose(f.arrival()).unwrap().ring.unwrap();
        let (r1, o1) = f.pose(f.arrival() + RING_MS / 2.0).unwrap().ring.unwrap();
        assert!(r1 > r0 && o1 < o0, "{r0} {o0} {r1} {o1}");
        assert_eq!(f.pose(f.arrival() + RING_MS).unwrap().ring, None);
        assert_eq!(flight(false).pose(flight(false).arrival()).unwrap().ring, None);
        assert!(presses("double_click") && presses("drag") && !presses("scroll") && !presses("move"));
    }

    #[test]
    fn it_only_wakes_up_when_something_changes() {
        let f = flight(true);
        assert_eq!(f.next_change(f.start), Some(FRAME_MS));
        assert_eq!(f.next_change(f.arrival() + RING_MS / 2.0), Some(FRAME_MS));
        // Static in place: sleeps until it starts to leave.
        assert_eq!(f.next_change(f.arrival() + RING_MS), Some(HOLD_MS - RING_MS));
        assert_eq!(f.next_change(f.arrival() + HOLD_MS + 1.0), Some(FRAME_MS));
        assert_eq!(f.next_change(f.end()), None);
        let slide = flight(false);
        assert_eq!(slide.next_change(slide.arrival()), Some(HOLD_MS));
    }

    #[test]
    fn a_new_flight_leaves_from_where_the_cursor_is() {
        let f = flight(true);
        let now = 1000.0 + FLIGHT_MS / 2.0;
        let mid = f.pose(now).unwrap().at;
        let next = Flight::next(Some(&f), Some(Point::new(0.0, 0.0)), Point::new(10.0, 10.0), false, now);
        assert_eq!((next.from, next.start), (mid, now));
        // If no longer visible, it leaves the real pointer; without a pointer, it appears in place.
        let later = Flight::next(Some(&f), Some(Point::new(7.0, 8.0)), Point::new(10.0, 10.0), false, f.end());
        assert_eq!(later.from, Point::new(7.0, 8.0));
        assert_eq!(Flight::next(None, None, Point::new(10.0, 10.0), true, 0.0).from, Point::new(10.0, 10.0));
    }

    #[test]
    fn the_drawing_is_an_arrow_with_its_tip_in_the_middle() {
        let f = flight(true);
        let (side, px) = draw(&f.pose(f.arrival() + HOLD_MS / 2.0).unwrap(), 2.0);
        assert_eq!(side, 96);
        let alpha = |x: usize, y: usize| px[(y * side + x) * 4 + 3];
        let center = side / 2;
        // Inside the arrow (bottom right of the tip), opaque and in the focus/ring blue.
        let body = (center + 6, center + 20);
        assert_eq!(alpha(body.0, body.1), 255);
        let at = (body.1 * side + body.0) * 4;
        assert_eq!([px[at + 2], px[at + 1], px[at]], FOCUS_RING);
        // Nothing above and to the left of the tip.
        assert_eq!(alpha(center - 10, center - 10), 0);
        // Premultiplied: no channel exceeds its alpha.
        for p in px.chunks(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        }
        // With the ring, there is ring color at its radius.
        let (_, ringed) = draw(&f.pose(f.arrival() + RING_MS / 3.0).unwrap(), 2.0);
        let (radius, _) = f.pose(f.arrival() + RING_MS / 3.0).unwrap().ring.unwrap();
        let x = center - (radius * 2.0).round() as usize;
        assert!(ringed[(center * side + x) * 4 + 3] > 0);
    }

    /// A sheet to inspect it: the flight and the ring, on white and on dark, at scale 2. Requested with
    /// `CURSOR_MUESTRA=fichero.jpg cargo test sample_sheet -- --ignored`.
    #[test]
    #[ignore]
    fn sample_sheet() {
        let Ok(path) = std::env::var("CURSOR_MUESTRA") else { return };
        let f = flight(true);
        let moments = [0.3, 0.7, 1.0, 1.08, 1.2, 1.5, 4.0, 4.3].map(|k| f.start + k * FLIGHT_MS);
        let poses: Vec<CursorPose> = moments.iter().filter_map(|t| f.pose(*t)).collect();
        let scale = 2.0;
        let side = (BOX * scale).round() as usize;
        let (w, h) = (side * poses.len(), side * 2);
        let mut rgb = vec![0u8; w * h * 3];
        for (row, bg) in [(0usize, 250.0), (1, 40.0)] {
            for (k, pose) in poses.iter().enumerate() {
                // Each frame with the tip in the center: drawn in place, without the flight.
                let (_, px) = draw(&CursorPose { at: Point::new(0.0, 0.0), ..*pose }, scale);
                for y in 0..side {
                    for x in 0..side {
                        let p = &px[(y * side + x) * 4..][..4];
                        let o = ((row * side + y) * w + k * side + x) * 3;
                        let a = f64::from(p[3]) / 255.0;
                        // Premultiplied BGRA over the background, to RGB.
                        for c in 0..3 {
                            rgb[o + c] = (f64::from(p[2 - c]) + bg * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
        jpeg_encoder::Encoder::new_file(&path, 95)
            .unwrap()
            .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
            .unwrap();
    }
}
