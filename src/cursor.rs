//! The custom cursor: the drop, which goes to the click target and touches it with its corner, with a ring on arrival. It is optional and disabled by
//! default. It only appears on Windows, where its window is excluded from captures. On Linux it would appear, and the
//! model would see it arrive exactly where it needs to verify the click.
//!
//! This is the system-independent part: the path, the ring, and the drawing. It never blocks the click: the flight
//! starts when the command is parsed, and it may arrive after the click.

use crate::companion::{
    self, AMBIENT_MS, BLUE, EASE_ENTRANCE, EASE_STATE, EXPRESSIVE_MS, Pose, STANDARD_MS, Shape, byte, ease, lerp, line, over,
};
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
/// The square drawn in points, centered on the tip.
pub const BOX: f64 = 48.0;

/// The ring: from this radius to the one below, in points, and its stroke.
const RING_FROM: f64 = 4.0;
const RING_TO: f64 = 20.0;
const RING_WIDTH: f64 = 2.0;
const RING_OPACITY: f64 = 0.9;
/// How wide the drop is, in points.
const ACROSS: f64 = 21.0;
/// The white around it, in points: it is seen on anything, and nobody takes it for the real pointer, which jumps to the spot on click.
const CASING: f64 = 1.5;

/// A cursor trip: where it starts, where it goes (in screen pixels), when it started, and whether it clicks there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub from: Point,
    pub to: Point,
    pub start: f64,
    pub press: bool,
}

/// The state at a moment: where the tip is, how visible the drop and the ring are (radius in points, opacity).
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
    let center = side as f64 / 2.0;
    let drop = Shape::new((ACROSS * scale) as f32);
    // From the tip to the middle of the drop.
    let middle = center - f64::from(drop.corner());
    let body = companion::draw(&Pose::pointing(), middle - ACROSS * scale / 1.48, middle - ACROSS * scale / 1.48, ACROSS * scale / 0.74);
    let blue = BLUE.map(|c| f32::from(c) / 255.0);
    let mut pixels = vec![0u8; side * side * 4];
    for (i, out) in pixels.chunks_exact_mut(4).enumerate() {
        let (col, row) = (i % side, i / side);
        let (x, y) = (col as f64 + 0.5 - center, row as f64 + 0.5 - center);
        let mut px = [0.0f32; 4];
        if let Some((radius, opacity)) = pose.ring {
            over(&mut px, blue, line((x.hypot(y) - radius * scale) as f32, (RING_WIDTH * scale) as f32) * opacity as f32);
        }
        // The drop is on top of the ring, with its white around.
        let (from_x, from_y) = (col as i32 - body.left, row as i32 - body.top);
        if (0..body.size as i32).contains(&from_x) && (0..body.size as i32).contains(&from_y) {
            let mut new = body.px[from_y as usize * body.size + from_x as usize];
            let far = drop.distance((col as f64 + 0.5 - middle) as f32, (row as f64 + 0.5 - middle) as f32);
            let width = (CASING * scale) as f32;
            over(&mut new, [1.0; 3], line(far - width / 2.0, width));
            let seen = pose.opacity as f32;
            for (v, n) in px.iter_mut().zip(new) {
                *v = n * seen + *v * (1.0 - new[3] * seen);
            }
        }
        out.copy_from_slice(&[px[2], px[1], px[0], px[3]].map(byte));
    }
    (side, pixels)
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
    fn the_drawing_is_the_drop_with_its_corner_in_the_middle() {
        let f = flight(true);
        let (side, px) = draw(&f.pose(f.arrival() + HOLD_MS / 2.0).unwrap(), 2.0);
        assert_eq!(side, 96);
        let at = |x: usize, y: usize| &px[(y * side + x) * 4..][..4];
        let center = side / 2;
        // Inside the drop (bottom right of the tip), opaque and blue, with white around.
        let [b, g, r, a] = at(center + 14, center + 14)[..] else { unreachable!() };
        assert_eq!((a, b > 220, b > g && g > r), (255, true, true), "{r} {g} {b}");
        let white = (0..center).map(|x| at(x + center, center + 22)).filter(|p| p[3] > 240).map(|p| p[2]).max();
        assert!(white > Some(235), "{white:?}");
        // The corner is on the target: nothing above and to the left of it but the white, and the whole drop fits.
        assert_eq!(at(center - 5, center - 5)[3], 0);
        assert!(at(center + 3, center + 3)[3] > 250);
        for i in 0..side {
            assert!(at(side - 1, i)[3] < 12 && at(i, side - 1)[3] < 12, "{i}");
        }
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
