//! What moves on its own on the screen: a video, a GIF, a carousel. Command guards compare the image the model saw
//! with the current one, and what moves on its own always changes without saying whether the screen is still the
//! same. The capture thread points, with each frame it publishes, which signature cells changed some pixel; the
//! guards ask which cells were moving on their own when the model looked and do not count them.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::geometry::{Geometry, Point, Rect};
use super::screen::{CHANNEL_THRESHOLD, Frame, PATCH_H, PATCH_W, SIGNATURE_CELLS, SIGNATURE_COLUMNS, SIGNATURE_ROWS};

/// Each cell's changes are grouped into intervals of this duration.
pub const BUCKET_MS: f64 = 250.0;
/// What is remembered.
const HISTORY_MS: f64 = 10_000.0;
/// What is looked at before the model's image.
pub const WINDOW_MS: f64 = 6_000.0;
/// After one of our actions, a cell that was still changing is due to the action, not on its own.
pub const ECHO_MS: f64 = 1_000.0;
/// Still: no changes in this duration before the action.
const QUIET_MS: f64 = 750.0;
/// Moves on its own: changed in at least two intervals before the model looked, and in three in total. A fade or a
/// page that loads once stays in one or two intervals.
const BEFORE: u8 = 2;
const TOTAL: u8 = 3;
/// The same as what `changed_cells` counts.
const CELL_THRESHOLD: i32 = 12;
/// Changes are looked at by pixels, as a click patch does: one of each `STEP` on each axis. By the cell average (the
/// signature) what changes it little was lost: the edge of a video that occupies half a cell, the video under the
/// shadow of a player's controls, a circle that spins without leaving its cell (on sway, the pause button, in the
/// corner of the player, came out «quiet» and changed).
const STEP: usize = 2;
/// A cell changed if at least as many of its samples changed.
const MIN_SAMPLES: u16 = 2;

const WORDS: usize = SIGNATURE_CELLS.div_ceil(64);

struct Bucket {
    start: f64,
    cells: [u64; WORDS],
}

#[derive(Default)]
struct Record {
    geometry: Option<Geometry>,
    /// The size of the `reference` image.
    size: (usize, usize),
    /// Each sample (blue, green, and red) as it was when it last changed: this also counts a slow change.
    reference: Vec<u8>,
    /// From oldest to newest; only the intervals with some change.
    buckets: VecDeque<Bucket>,
    /// Since when the capture has been looking without interruptions (`awake`). Before that, it is not known what was
    /// moving.
    since: f64,
}

/// What the capture is pointing at.
#[derive(Default)]
pub struct Motion(Mutex<Record>);

impl Motion {
    /// The capture looks again after being idle for a while (it stops after 15 s of no use): the previous state was
    /// not seen.
    pub fn awake(&self, at: f64) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).since = at;
    }

    /// A new frame from the capture.
    pub fn observe(&self, frame: &Frame) {
        let (w, h) = (frame.image.width as usize, frame.image.height as usize);
        if w == 0 || h == 0 || frame.image.data.len() < w * h * 4 {
            return;
        }
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let record = &mut *guard;
        if record.geometry != Some(frame.geometry) || record.size != (w, h) {
            record.geometry = Some(frame.geometry);
            record.size = (w, h);
            record.reference = samples(&frame.image.data, w, h);
            record.buckets.clear();
            record.since = frame.captured_at;
            return;
        }
        let start = bucket_of(frame.captured_at);
        let mut counts = vec![0u16; SIGNATURE_CELLS];
        let mut k = 0;
        for y in (0..h).step_by(STEP) {
            for x in (0..w).step_by(STEP) {
                let i = (y * w + x) * 4;
                let (now, then) = (&frame.image.data[i..i + 3], &mut record.reference[k..k + 3]);
                if (0..3).any(|c| (now[c] as i32 - then[c] as i32).abs() > CHANNEL_THRESHOLD) {
                    then.copy_from_slice(now);
                    let cell = cell_at(x, y, w, h);
                    counts[cell] = counts[cell].saturating_add(1);
                }
                k += 3;
            }
        }
        let mut cells = [0u64; WORDS];
        let mut any = false;
        for (c, n) in counts.iter().enumerate() {
            if *n >= MIN_SAMPLES {
                cells[c / 64] |= 1 << (c % 64);
                any = true;
            }
        }
        if any {
            let buckets = &mut record.buckets;
            // Frames arrive in order; any that do not go to their segment.
            match buckets.iter().rposition(|b| b.start <= start) {
                Some(i) if buckets[i].start == start => {
                    for (w, bits) in buckets[i].cells.iter_mut().zip(cells) {
                        *w |= bits;
                    }
                }
                Some(i) => buckets.insert(i + 1, Bucket { start, cells }),
                None => buckets.push_front(Bucket { start, cells }),
            }
        }
        while record.buckets.front().is_some_and(|b| b.start < frame.captured_at - HISTORY_MS) {
            record.buckets.pop_front();
        }
    }

    /// What the app itself moves in `frame`, which has just been observed, is not something that moves there. `own`: where, in
    /// desktop pixels.
    pub fn leave_out(&self, frame: &Frame, own: &[Rect]) {
        if own.is_empty() {
            return;
        }
        let mut record = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let start = bucket_of(frame.captured_at);
        let Some(bucket) = record.buckets.iter_mut().rev().find(|b| b.start == start) else { return };
        let display = frame.geometry.display;
        let (w, h) = (display.w / SIGNATURE_COLUMNS as f64, display.h / SIGNATURE_ROWS as f64);
        for c in 0..SIGNATURE_CELLS {
            let (column, row) = ((c % SIGNATURE_COLUMNS) as f64, (c / SIGNATURE_COLUMNS) as f64);
            let cell = Rect::new(display.x + column * w, display.y + row * h, w, h);
            if own.iter().any(|r| r.intersection(&cell).is_some()) {
                bucket.cells[c / 64] &= !(1 << (c % 64));
            }
        }
    }

    /// Cells that moved on their own between when `seen` (the image the model saw) was captured and `now`. `actions`:
    /// when we sent something. Changes after an action in a cell that was still do not count; in one that was already
    /// moving, they do (a video keeps moving even if a key is pressed).
    pub fn moving(&self, seen: &Frame, now: f64, actions: &[f64]) -> Moving {
        let record = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if record.geometry != Some(seen.geometry) || record.buckets.is_empty() {
            return Moving::none();
        }
        let from = seen.captured_at - WINDOW_MS;
        let echoes: Vec<(f64, [u64; WORDS])> = actions
            .iter()
            .filter(|a| **a + ECHO_MS > from && **a <= now)
            .map(|a| {
                let at = bucket_of(*a);
                let mut busy = [0u64; WORDS];
                for b in record.buckets.iter().filter(|b| b.start >= at - QUIET_MS && b.start < at) {
                    for (w, bits) in busy.iter_mut().zip(b.cells) {
                        *w |= bits;
                    }
                }
                (at, busy)
            })
            .collect();
        let mut before = vec![0u8; SIGNATURE_CELLS];
        let mut total = vec![0u8; SIGNATURE_CELLS];
        for b in record.buckets.iter().filter(|b| b.start + BUCKET_MS > from && b.start <= now) {
            let mut ignore = [0u64; WORDS];
            for (at, busy) in &echoes {
                if b.start >= *at && b.start < at + ECHO_MS {
                    for (w, bits) in ignore.iter_mut().zip(busy) {
                        *w |= !bits;
                    }
                }
            }
            for (w, (bits, skip)) in b.cells.iter().zip(ignore).enumerate() {
                let mut left = bits & !skip;
                while left != 0 {
                    let c = w * 64 + left.trailing_zeros() as usize;
                    left &= left - 1;
                    if c >= SIGNATURE_CELLS {
                        break;
                    }
                    total[c] = total[c].saturating_add(1);
                    if b.start <= seen.captured_at {
                        before[c] = before[c].saturating_add(1);
                    }
                }
            }
        }
        // The capture had just woken up and did not see the time before the model image: it is unknown what was
        // moving then. A cell moves on its own if it changed in three segments, even if they are later. Without this,
        // the first click of each task on a video was always `stale` (the capture stops after 15 s of no use).
        let blind = record.since > seen.captured_at - BEFORE as f64 * BUCKET_MS;
        let cells: Vec<bool> =
            before.iter().zip(&total).map(|(b, t)| (blind || *b >= BEFORE) && *t >= TOTAL).collect();
        if cells.iter().any(|m| *m) { Moving { cells } } else { Moving::none() }
    }
}

fn bucket_of(t: f64) -> f64 {
    (t / BUCKET_MS).floor() * BUCKET_MS
}

/// Samples of a BGRA image (blue, green, and red; one per `STEP` on each axis), in the order of `observe`.
fn samples(data: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w.div_ceil(STEP) * h.div_ceil(STEP) * 3);
    for y in (0..h).step_by(STEP) {
        for x in (0..w).step_by(STEP) {
            let i = (y * w + x) * 4;
            out.extend_from_slice(&data[i..i + 3]);
        }
    }
    out
}

/// Signature cells that move on their own. Empty: none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moving {
    cells: Vec<bool>,
}

impl Moving {
    pub fn none() -> Moving {
        Moving::default()
    }

    #[cfg(test)]
    pub fn from_cells(cells: Vec<bool>) -> Moving {
        Moving { cells }
    }

    /// The same, and also the cells that `other` says.
    pub fn and(&self, other: impl Fn(usize) -> bool) -> Moving {
        Moving { cells: (0..SIGNATURE_CELLS).map(|c| self.at(c) || other(c)).collect() }
    }

    pub fn count(&self) -> usize {
        self.cells.iter().filter(|m| **m).count()
    }

    pub fn at(&self, cell: usize) -> bool {
        self.cells.get(cell).copied().unwrap_or(false)
    }

    /// Cells that changed from `old` to `new`, excluding those that move on their own.
    pub fn changed_still(&self, old: &Frame, new: &Frame) -> usize {
        self.cells_changed(old, new).count()
    }

    /// Which ones.
    pub fn cells_changed<'a>(&'a self, old: &'a Frame, new: &'a Frame) -> impl Iterator<Item = usize> + 'a {
        let pairs = old.signature.iter().zip(new.signature.iter()).enumerate();
        pairs.filter(|(c, (a, b))| (**a as i32 - **b as i32).abs() > CELL_THRESHOLD && !self.at(*c)).map(|(c, _)| c)
    }

    /// The static part of the screen changed a lot: another page, or a dialog covering most of it.
    pub fn changed_much(&self, old: &Frame, new: &Frame) -> bool {
        self.changed_still(old, new) >= SIGNATURE_CELLS / 4
    }
}

/// The signature cell for a point in the model image, as computed by `signature`.
pub fn cell_at(x: usize, y: usize, width: usize, height: usize) -> usize {
    (y * SIGNATURE_ROWS / height.max(1)).min(SIGNATURE_ROWS - 1) * SIGNATURE_COLUMNS
        + (x * SIGNATURE_COLUMNS / width.max(1)).min(SIGNATURE_COLUMNS - 1)
}

/// The click patch, split between what moves on its own and what is static.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    /// Changed fraction of the whole patch, as in `changed_fraction`.
    pub all: f64,
    /// Changed fraction of the static part.
    pub still: f64,
    /// Which part of the patch is static.
    pub still_share: f64,
}

/// Like `changed_fraction`, with the static part separate. What is `hidden`, in pixels of the image, is no part of the patch.
pub fn patch(old: &Frame, new: &Frame, pixel: Point, moving: &Moving, hidden: &[Rect]) -> Option<Patch> {
    let (w, h) = (old.image.width as i64, old.image.height as i64);
    if w != new.image.width as i64 || h != new.image.height as i64 || w == 0 || h == 0 {
        return None;
    }
    if old.id == new.id {
        return Some(Patch { all: 0.0, still: 0.0, still_share: 1.0 });
    }
    let x0 = ((pixel.x - PATCH_W / 2.0).floor() as i64).max(0);
    let y0 = ((pixel.y - PATCH_H / 2.0).floor() as i64).max(0);
    let x1 = ((pixel.x + PATCH_W / 2.0).ceil() as i64).min(w);
    let y1 = ((pixel.y + PATCH_H / 2.0).ceil() as i64).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (a, b) = (&old.image.data, &new.image.data);
    let (mut seen, mut changed, mut still, mut still_changed) = (0u64, 0u64, 0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            if hidden.iter().any(|r| r.contains(Point::new(x as f64, y as f64))) {
                continue;
            }
            let i = ((y * w + x) * 4) as usize;
            let differs = (0..3).any(|k| (a[i + k] as i32 - b[i + k] as i32).abs() > CHANNEL_THRESHOLD);
            let quiet = !moving.at(cell_at(x as usize, y as usize, w as usize, h as usize));
            seen += 1;
            changed += differs as u64;
            still += quiet as u64;
            still_changed += (differs && quiet) as u64;
        }
    }
    if seen == 0 {
        // Nobody knows, so it is not the same.
        return Some(Patch { all: 1.0, still: 1.0, still_share: 1.0 });
    }
    let total = seen as f64;
    Some(Patch {
        all: changed as f64 / total,
        still: if still == 0 { 0.0 } else { still_changed as f64 / still as f64 },
        still_share: still as f64 / total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::screen::{Bgra, MAX_CHANGED_FRACTION};

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
    /// The left half of the screen, where the «video» goes.
    const VIDEO: Rect = Rect::new(0.0, 0.0, 640.0, 720.0);

    fn frame(at: f64, video: u8, page: u8) -> Frame {
        let mut img = Bgra::filled(1280, 720, page, page, page);
        img.fill_rect(VIDEO, video, video, video);
        Frame::from_image(img, DISPLAY, at)
    }

    /// A video that changes brightness every 100 ms between `from` and `to`, with the page static.
    fn play(motion: &Motion, from: f64, to: f64) {
        let mut t = from;
        let mut n = 0u8;
        while t <= to {
            motion.observe(&frame(t, if n % 2 == 0 { 40 } else { 160 }, 230));
            n = n.wrapping_add(1);
            t += 100.0;
        }
    }

    fn cell_of(x: usize, y: usize) -> usize {
        cell_at(x, y, 1280, 720)
    }

    #[test]
    fn a_video_moves_by_itself_and_the_page_does_not() {
        let motion = Motion::default();
        play(&motion, 0.0, 3000.0);
        let seen = frame(2000.0, 40, 230);
        let moving = motion.moving(&seen, 3000.0, &[]);
        assert!(moving.at(cell_of(320, 360)), "the video moves");
        assert!(!moving.at(cell_of(960, 360)), "the page does not");
        assert_eq!(moving.count(), SIGNATURE_CELLS / 2);
        // What changed in the video does not count; what changed in the page does.
        let now = frame(3000.0, 160, 230);
        assert_eq!(moving.changed_still(&seen, &now), 0);
        assert!(!moving.changed_much(&seen, &now));
        let other_page = frame(3000.0, 160, 20);
        assert_eq!(moving.changed_still(&seen, &other_page), SIGNATURE_CELLS / 2);
        assert!(moving.changed_much(&seen, &other_page), "another page still counts");
    }

    #[test]
    fn what_the_app_moves_itself_does_not_move_there() {
        let motion = Motion::default();
        // A mark that beats over a button, next to the video.
        let own = [Rect::new(900.0, 300.0, 120.0, 100.0)];
        let image = |t: f64, level: u8| {
            let mut img = Bgra::filled(1280, 720, 230, 230, 230);
            img.fill_rect(VIDEO, level, level, level);
            img.fill_rect(own[0], level, level, level);
            Frame::from_image(img, DISPLAY, t)
        };
        for i in 0..30u8 {
            let frame = image(f64::from(i) * 100.0, if i % 2 == 0 { 40 } else { 160 });
            motion.observe(&frame);
            motion.leave_out(&frame, &own);
        }
        let moving = motion.moving(&image(2000.0, 40), 3000.0, &[]);
        assert!(moving.at(cell_of(320, 360)), "the video moves");
        assert!(!moving.at(cell_of(960, 350)), "the button does not: if it changes, a click there has to know it");
        assert_eq!(moving.count(), SIGNATURE_CELLS / 2);
    }

    /// Regression test: the pause button, in the corner of the player, came out «static» and changed. Its cell had a
    /// bit of video, and the cell average barely moved. What changes in part of a cell moves it.
    #[test]
    fn what_moves_in_part_of_a_cell_moves() {
        let motion = Motion::default();
        // The video edge enters 2 px into the cell of column 32 (x 640-659).
        let edge = |at: f64, video: u8| {
            let mut img = Bgra::filled(1280, 720, 230, 230, 230);
            img.fill_rect(Rect::new(0.0, 0.0, 642.0, 720.0), video, video, video);
            Frame::from_image(img, DISPLAY, at)
        };
        let mut t = 0.0;
        let mut n = 0u8;
        while t <= 3000.0 {
            motion.observe(&edge(t, if n % 2 == 0 { 40 } else { 160 }));
            (t, n) = (t + 100.0, n.wrapping_add(1));
        }
        let seen = edge(2000.0, 40);
        let moving = motion.moving(&seen, 3000.0, &[]);
        assert!(moving.at(cell_of(650, 360)), "the cell with 2 px of video moves");
        assert!(!moving.at(cell_of(670, 360)), "not the one next to it");
        // The signature of that cell does not notice: by itself, the cell would remain static.
        let now = edge(3000.0, 160);
        let cell = cell_of(650, 360);
        assert!((seen.signature[cell] as i32 - now.signature[cell] as i32).abs() <= CELL_THRESHOLD);
        // And the patch of a click there no longer sees anything static changed.
        let p = patch(&seen, &now, Point::new(652.0, 360.0), &moving, &[]).unwrap();
        assert_eq!(p.still, 0.0, "{p:?}");
    }

    /// The capture stops after 15 s of no use. On return, the model image is freshly awake and there was no prior
    /// time to see it move (on sway, the first command of each task came out `stale`). Then what changes in three
    /// segments after counts; a one-time change does not.
    #[test]
    fn right_after_waking_up_what_keeps_moving_moves() {
        let motion = Motion::default();
        play(&motion, 0.0, 1000.0);
        motion.awake(21_000.0);
        play(&motion, 21_000.0, 21_800.0);
        let seen = frame(21_000.0, 40, 230);
        assert_eq!(motion.moving(&seen, 21_800.0, &[]).count(), SIGNATURE_CELLS / 2);
        // Same with the capture watching all the time: the video started after the model looked, and it counts.
        let watching = Motion::default();
        watching.observe(&frame(0.0, 40, 230));
        play(&watching, 21_000.0, 21_800.0);
        assert_eq!(watching.moving(&seen, 21_800.0, &[]), Moving::none());
        // Freshly awake, a change that lasts two segments (a menu opening) does not move on its own.
        let once = Motion::default();
        once.observe(&frame(0.0, 40, 230));
        once.awake(5000.0);
        once.observe(&frame(5100.0, 90, 230));
        once.observe(&frame(5300.0, 140, 230));
        assert_eq!(once.moving(&frame(5000.0, 40, 230), 6000.0, &[]), Moving::none());
    }

    /// What it costs to point a frame the size of the model with a video on half screen. With `cargo test --release
    /// -- --ignored observe_cost --nocapture`; in debug it is much slower.
    #[test]
    #[ignore]
    fn observe_cost() {
        let motion = Motion::default();
        let frames = [frame(0.0, 40, 230), frame(0.0, 160, 230)];
        motion.observe(&frames[0]);
        let started = std::time::Instant::now();
        let rounds = 400;
        for i in 0..rounds {
            motion.observe(&frames[(i + 1) % 2]);
        }
        let each = started.elapsed().as_secs_f64() * 1000.0 / rounds as f64;
        println!("observe: {each:.3} ms per frame of 1280x720");
    }

    #[test]
    fn a_change_that_happens_once_does_not_move() {
        let motion = Motion::default();
        motion.observe(&frame(0.0, 40, 230));
        // A 300 ms fade: many frames, but in two segments.
        for (i, v) in [60u8, 90, 120, 150].iter().enumerate() {
            motion.observe(&frame(1100.0 + 80.0 * i as f64, *v, 230));
        }
        let seen = frame(2000.0, 150, 230);
        assert_eq!(motion.moving(&seen, 3000.0, &[]), Moving::none());
    }

    #[test]
    fn what_changes_right_after_our_action_is_ours() {
        // The page was still and changes after our click (another page loads): it does not move on its own.
        let motion = Motion::default();
        motion.observe(&frame(0.0, 40, 230));
        let mut t = 1000.0;
        let mut v = 40u8;
        while t < 1900.0 {
            v = v.wrapping_add(30);
            motion.observe(&frame(t, v, 230));
            t += 100.0;
        }
        let seen = frame(2000.0, v, 230);
        assert_eq!(motion.moving(&seen, 2200.0, &[990.0]), Moving::none(), "it is the action");
        // Without the action, it would be an intrinsic movement.
        assert!(motion.moving(&seen, 2200.0, &[]).count() > 0);
    }

    #[test]
    fn a_video_keeps_moving_across_our_actions() {
        let motion = Motion::default();
        play(&motion, 0.0, 4000.0);
        let seen = frame(3000.0, 40, 230);
        // Keys every half second: the video was already moving before each one.
        let actions = [1000.0, 1500.0, 2000.0, 2500.0, 3000.0, 3500.0];
        assert_eq!(motion.moving(&seen, 4000.0, &actions).count(), SIGNATURE_CELLS / 2);
    }

    #[test]
    fn motion_that_starts_after_the_look_is_a_real_change() {
        // The model looked at a still page; then something starts moving (an ad, another page): that counts.
        let motion = Motion::default();
        motion.observe(&frame(0.0, 40, 230));
        let seen = frame(1000.0, 40, 230);
        play(&motion, 1500.0, 3000.0);
        assert_eq!(motion.moving(&seen, 3000.0, &[]), Moving::none());
    }

    #[test]
    fn another_monitor_forgets_what_moved() {
        let motion = Motion::default();
        play(&motion, 0.0, 3000.0);
        let other = Frame::from_image(Bgra::filled(1280, 720, 1, 1, 1), Rect::new(1280.0, 0.0, 1280.0, 720.0), 3100.0);
        motion.observe(&other);
        assert_eq!(motion.moving(&other, 3200.0, &[]), Moving::none());
        assert_eq!(motion.moving(&frame(2000.0, 40, 230), 3200.0, &[]), Moving::none());
    }

    #[test]
    fn the_patch_of_a_click_splits_what_moves() {
        let motion = Motion::default();
        play(&motion, 0.0, 3000.0);
        let seen = frame(2000.0, 40, 230);
        let moving = motion.moving(&seen, 3000.0, &[]);
        let now = frame(3000.0, 160, 230);
        // In the middle of the video: everything changed, nothing still.
        let p = patch(&seen, &now, Point::new(320.0, 360.0), &moving, &[]).unwrap();
        assert!(p.all > MAX_CHANGED_FRACTION && p.still_share == 0.0, "{p:?}");
        // At the edge: the part of the page did not change.
        let p = patch(&seen, &now, Point::new(640.0, 360.0), &moving, &[]).unwrap();
        assert!(p.all > MAX_CHANGED_FRACTION && p.still == 0.0 && p.still_share > 0.25, "{p:?}");
        // Without movement, the patch is the usual one.
        let p = patch(&seen, &now, Point::new(320.0, 360.0), &Moving::none(), &[]).unwrap();
        assert_eq!(p.all, p.still);
        assert_eq!(p.still_share, 1.0);
        // What is hidden is no part of it. If all of it is, nobody can say that it is the same.
        for (x, all) in [(640.0, 0.0), (320.0, 1.0)] {
            assert_eq!(patch(&seen, &now, Point::new(x, 360.0), &Moving::none(), &[VIDEO]).unwrap().all, all, "{x}");
        }
    }

    #[test]
    fn cells_are_those_of_the_signature() {
        // The same cell that `signature` uses for each corner and for the center.
        assert_eq!(cell_at(0, 0, 1280, 720), 0);
        assert_eq!(cell_at(1279, 719, 1280, 720), SIGNATURE_CELLS - 1);
        assert_eq!(cell_at(640, 360, 1280, 720), 20 * SIGNATURE_COLUMNS + 32);
    }
}
