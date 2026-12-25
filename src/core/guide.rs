//! The line to track: in the region the model gave, the column that changes from one capture to the next is the
//! moving line (a video or music editor playhead, a progress bar). Its speed reveals when it reaches each word and
//! each signal. And where the system does not say where the user clicked (sway), the expected region changing says
//! it. Where the captures have the marks, it also sees that what a step marks has gone. Here we only look and draw: we never
//! send input.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use super::clock::{now_ms, sleep_ms};
use super::geometry::{Point, Rect};
use super::marks::{Board, Cover};
use super::screen::{Bgra, Frame, FrameSource, capture_at, still};

/// A pixel changed if any channel moved more than this.
const CHANGED: u8 = 28;
/// The line crosses at least this part of the region.
const COVER: f64 = 0.5;
/// More columns changing at once than this is not a line, it is another screen (or the view moved).
const SCENE_PART: usize = 5;
/// A blob wider than this is not a line (a pointer, a menu).
const MAX_LINE: usize = 40;
/// How far back to look for speed, and what is required.
const SPEED_WINDOW_MS: f64 = 500.0;
const SPEED_SPAN_MS: f64 = 40.0;
/// Without moving for this long, the line is stopped.
const STILL_MS: f64 = 200.0;
/// What is anticipated: how long the layer takes to paint and the compositor to show it.
const LEAD_MS: f64 = 25.0;
/// When starting to move, what is looked at behind where it was (the first word is usually right there).
const START_SLACK: f64 = 6.0;
/// After restarting, what is looked at behind where it reappeared.
const RESTART_SLACK: f64 = 48.0;
/// How often to look.
const LOOK_MS: f64 = 4.0;
/// How often to ask to keep listening to user clicks while waiting.
const KEEP_CLICKS_MS: f64 = 3_000.0;
/// What is waited for the screen to change after a click with no target.
const CLICK_WAIT_MS: f64 = 2_000.0;
/// The part of the screen that must change (about 400 pixels at 1080p): with less, nothing visible happened.
const CLICK_CHANGE: f64 = 0.000_2;
/// The part of a target that has to change for it to be gone. When the pointer is on a button, it changes less than that.
const REPLACED: f64 = 0.08;
/// Or the part of what is written on it. Another label in its place takes away more than that nearly always, unless there is an icon
/// beside it that stays, and the same one, a pixel away or in another color, nothing. In fewer columns than those, it is a caret.
const REWRITTEN: f64 = 0.25;
const LETTERS: usize = 5;
/// How often the screen is looked at while a step is awaited and nothing says that it was done. Whoever looks makes the capture read
/// all of it, also for each step of a mark that moves. What changes besides the marks it reads by itself.
pub const SELDOM_MS: f64 = 500.0;
/// When a target seems to be gone, how long until it is looked at again, at least, and how many of its points are.
const TARGET_AGAIN_MS: f64 = 100.0;
const TARGET_POINTS: f64 = 10_000.0;
/// What a mark paints takes a while to come out in a capture, and nobody says how long: one that moves can be there as it was at
/// any of these moments before it.
const PAINTED_LOOKS: u32 = 12;
const PAINTED_EVERY_MS: f64 = 25.0;
/// With less than this of the page seen through a mark, nobody can say what is under it.
const LEAST_SEEN: f64 = 0.25;
/// Distance between the two pre-click captures.
const STIRRING_MS: f64 = 300.0;
/// After the click of a step: how long to wait for something to change, how long without changes is the end of it, and the
/// most that takes. A click is heard when the button goes down and most apps act when it comes up, some 100 ms later.
const STEP_CHANGE_MS: f64 = 1_000.0;
const STEP_QUIET_MS: f64 = 250.0;
const STEP_CALM_MS: f64 = 1_500.0;

/// A BGRA crop of the tracked region.
pub struct Band<'a> {
    pub width: usize,
    pub height: usize,
    pub data: &'a [u8],
}

/// What was seen when looking at another capture. The x, in region pixels, of the front edge of the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    Nothing,
    /// Moved from `from` to `to`.
    Moved { from: f64, to: f64 },
    /// Jumped backward: playback restarted.
    Restarted { at: f64 },
    /// Changed too much: it is not the line.
    Changed,
}

/// Tracks a vertical line moving to the right.
#[derive(Default)]
pub struct LineTracker {
    previous: Vec<u8>,
    size: (usize, usize),
    /// (capture time, front edge).
    samples: VecDeque<(f64, f64)>,
}

impl LineTracker {
    /// Another capture of the region, taken at `t`. `ignore`, in region pixels, are the pixels of the own marks.
    pub fn feed(&mut self, band: &Band, ignore: &[Rect], t: f64) -> Seen {
        let (w, h) = (band.width, band.height);
        if self.size != (w, h) || self.previous.len() != band.data.len() {
            self.size = (w, h);
            self.previous = band.data.to_vec();
            self.samples.clear();
            return Seen::Nothing;
        }
        let clusters = changed_columns(&self.previous, band.data, w, h, ignore);
        self.previous.copy_from_slice(band.data);
        let Some(clusters) = clusters else {
            self.samples.clear();
            return Seen::Changed;
        };
        if clusters.is_empty() {
            return Seen::Nothing;
        }
        let last = self.samples.back().map(|s| s.1);
        let (from, to, restarted) = match last {
            None => {
                // The first time, the previous site (on the left) and the new one are seen.
                let first = clusters[0];
                let lead = clusters[clusters.len() - 1];
                let from = if clusters.len() > 1 { first.1 } else { first.0 };
                (from, lead.1, false)
            }
            Some(last) => {
                // What ends where the line was is the gap it left.
                let moved: Vec<(f64, f64)> = clusters.iter().copied().filter(|c| c.1 > last + 0.5 || c.1 < last - 4.0).collect();
                match moved.iter().find(|c| c.1 > last + 0.5) {
                    Some(ahead) => (last, ahead.1, false),
                    None => match moved.last() {
                        Some(behind) => (behind.1, behind.1, true),
                        None => return Seen::Nothing,
                    },
                }
            }
        };
        if restarted {
            self.samples.clear();
        }
        self.samples.push_back((t, to));
        while self.samples.front().is_some_and(|s| s.0 < t - SPEED_WINDOW_MS) {
            self.samples.pop_front();
        }
        if restarted { Seen::Restarted { at: to } } else { Seen::Moved { from, to } }
    }

    /// Pixels per millisecond, or None if stopped or unknown.
    pub fn velocity(&self, now: f64) -> Option<f64> {
        let &(t_last, _) = self.samples.back()?;
        if now - t_last > STILL_MS {
            return None;
        }
        let used: Vec<(f64, f64)> = self.samples.iter().copied().filter(|s| s.0 >= t_last - SPEED_WINDOW_MS).collect();
        if used.len() < 3 || t_last - used[0].0 < SPEED_SPAN_MS {
            return None;
        }
        let n = used.len() as f64;
        let (mt, mx) = (used.iter().map(|s| s.0).sum::<f64>() / n, used.iter().map(|s| s.1).sum::<f64>() / n);
        let den: f64 = used.iter().map(|s| (s.0 - mt) * (s.0 - mt)).sum();
        if den <= 0.0 {
            return None;
        }
        let v = used.iter().map(|s| (s.0 - mt) * (s.1 - mx)).sum::<f64>() / den;
        (v > 0.005).then_some(v)
    }

    /// Where the edge will be at `at`.
    pub fn position(&self, at: f64) -> Option<f64> {
        let &(t_last, x_last) = self.samples.back()?;
        Some(match self.velocity(at.min(now_ms().max(t_last))) {
            Some(v) => x_last + v * (at - t_last).clamp(0.0, STILL_MS),
            None => x_last,
        })
    }
}

/// Column bumps that changed (from their left edge to the right), left to right. None if it changed too much to be a
/// line.
fn changed_columns(before: &[u8], after: &[u8], w: usize, h: usize, ignore: &[Rect]) -> Option<Vec<(f64, f64)>> {
    let mut masked = vec![false; w * h];
    for r in ignore {
        let x0 = r.x.floor().max(0.0) as usize;
        let y0 = r.y.floor().max(0.0) as usize;
        let x1 = (r.max_x().ceil().max(0.0) as usize).min(w);
        let y1 = (r.max_y().ceil().max(0.0) as usize).min(h);
        for y in y0..y1 {
            masked[y * w + x0.min(x1)..y * w + x1].fill(true);
        }
    }
    let mut cover = vec![0.0f64; w];
    for (x, c) in cover.iter_mut().enumerate() {
        let (mut seen, mut changed) = (0usize, 0usize);
        for y in 0..h {
            if masked[y * w + x] {
                continue;
            }
            seen += 1;
            let i = (y * w + x) * 4;
            let delta = (0..3).map(|k| before[i + k].abs_diff(after[i + k])).max().unwrap_or(0);
            if delta > CHANGED {
                changed += 1;
            }
        }
        if seen * 4 >= h && seen > 0 {
            *c = changed as f64 / seen as f64;
        }
    }
    let top = cover.iter().copied().fold(0.0, f64::max);
    if top < COVER {
        return Some(Vec::new());
    }
    let need = (top * 0.7).max(COVER);
    let columns: Vec<usize> = (0..w).filter(|&x| cover[x] >= need).collect();
    if columns.len() > (w / SCENE_PART).max(MAX_LINE * 2) {
        return None;
    }
    let mut clusters: Vec<(usize, usize)> = Vec::new();
    for x in columns {
        match clusters.last_mut() {
            Some(c) if x <= c.1 + 1 => c.1 = x + 1,
            _ => clusters.push((x, x + 1)),
        }
    }
    Some(clusters.into_iter().filter(|c| c.1 - c.0 <= MAX_LINE).map(|c| (c.0 as f64, c.1 as f64)).collect())
}

/// The `area` (of the desktop) cropped from the capture, how many capture pixels make up one desktop unit, and the
/// desktop x of its column 0.
pub(super) fn crop(frame: &Frame, area: Rect) -> Option<(super::screen::Bgra, f64, f64, f64)> {
    let source = frame.original.as_deref().unwrap_or(&frame.image);
    let display = frame.geometry.display;
    let inside = area.intersection(&display)?;
    let k = source.width as f64 / display.w.max(1.0);
    let x = ((inside.x - display.x) * k).floor().max(0.0);
    let y = ((inside.y - display.y) * k).floor().max(0.0);
    let (w, h) = ((inside.w * k).round(), (inside.h * k).round());
    if w < 8.0 || h < 4.0 {
        return None;
    }
    let cut = source.crop(x as u32, y as u32, w as u32, h as u32);
    Some((cut, k, display.x + x / k, display.y + y / k))
}

/// Where the marks paint, on the desktop: what is not looked at. What just left is remembered for a while.
#[derive(Default)]
struct Masks(VecDeque<(f64, Rect)>);

impl Masks {
    fn add(&mut self, now: f64, rects: impl IntoIterator<Item = Rect>) {
        while self.0.front().is_some_and(|m| m.0 < now - 1_000.0) {
            self.0.pop_front();
        }
        self.0.extend(rects.into_iter().map(|r| (now, r.inset(-6.0))));
    }

    fn in_band(&self, k: f64, x0: f64, y0: f64) -> Vec<Rect> {
        self.0.iter().map(|(_, r)| Rect::new((r.x - x0) * k, (r.y - y0) * k, r.w * k, r.h * k)).collect()
    }
}

/// The x of what the line just lit up.
pub type Reached = Box<dyn Fn(&[f64]) + Send>;

/// The screen from just before a click, to see if the click did anything.
#[derive(Default)]
pub struct BeforeClick(VecDeque<Arc<Frame>>);

impl BeforeClick {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Another capture, still without a click.
    pub fn keep(&mut self, frame: Arc<Frame>) {
        // The step is on another monitor now: those of the one before say nothing about it.
        if self.0.back().is_some_and(|b| b.geometry.display != frame.geometry.display) {
            self.0.clear();
        }
        if self.0.back().is_none_or(|b| b.id != frame.id) {
            self.0.push_back(frame);
        }
        // Before that: the last one and one from a while ago, to know what was already moving.
        while self.0.len() > 2 && self.0.back().is_some_and(|b| b.captured_at - self.0[1].captured_at >= STIRRING_MS) {
            self.0.pop_front();
        }
    }

    /// `after` has something new, apart from what was already moving and from the marks (`ignore`, on the desktop).
    fn changed(&self, after: &Frame, ignore: &[Rect]) -> bool {
        let Some(before) = self.0.back() else { return false };
        let older = self.0.front().filter(|o| o.id != before.id);
        changed_part(older.map(|o| &**o), before, after, ignore) >= CLICK_CHANGE
    }

    /// Waits until a click at `clicked` changes something. Looking at once would show the model the screen from before,
    /// and it would ask for the same step again. False if nothing changed in time; `stop` ends the wait.
    pub fn wait_change(&self, frames: &dyn FrameSource, clicked: f64, ignore: &[Rect], stop: &dyn Fn() -> bool) -> bool {
        let mut last = 0;
        while now_ms() < clicked + STEP_CHANGE_MS && !stop() {
            if let Some(frame) = frames.latest().filter(|f| f.id != last && f.captured_at > clicked) {
                last = frame.id;
                if self.changed(&frame, ignore) {
                    return true;
                }
            }
            sleep_ms(10.0);
        }
        false
    }
}

/// What there was in the first area is not in the other one, where it should be by now: the button of a step went away.
pub fn replaced((before, was): (&Frame, Rect), after: (&Frame, Rect)) -> bool {
    is_gone(was, |at| color_at(before, at), after, &[])
}

/// The same where the captures have the marks: only what is seen among them, and through them, counts. `page` says how the page was at
/// a point of the first area, if anybody knows. What is `painted` is on the second image.
fn is_gone(was: Rect, page: impl Fn(Point) -> Option<[u8; 3]>, (after, is): (&Frame, Rect), painted: &[Cover]) -> bool {
    let apart = (was.w * was.h / TARGET_POINTS).sqrt().max(1.0);
    let along = |most: f64| (0..(most / apart).round() as u32).map(move |i| (i, (f64::from(i) + 0.5) * apart));
    let is_seen = |at: Point| painted.iter().all(|c| c.seen(at).is_some_and(|part| part >= LEAST_SEEN));
    let (mut all, mut rows) = (0, Vec::new());
    for (_, y) in along(was.h) {
        let mut row = Vec::new();
        for (column, x) in along(was.w) {
            let at = Point::new(is.x + x, is.y + y);
            all += 1;
            row.extend(page(Point::new(was.x + x, was.y + y)).filter(|_| is_seen(at)).map(|page| Spot { column, at, page }));
        }
        rows.push(row);
    }
    // As the page was, or on its way from that to how a mark over it makes it look: one can come out little by little.
    let shows = |at: Point, page: [u8; 3]| {
        color_at(after, at).is_some_and(|color| {
            let is_it = |over: [u8; 3]| {
                (0..3).all(|c| {
                    let (least, most) = (page[c].min(over[c]), page[c].max(over[c]));
                    (least.saturating_sub(CHANGED)..=most.saturating_add(CHANGED)).contains(&color[c])
                })
            };
            is_it(page) || painted.iter().any(|c| is_it(c.over(at, page)))
        })
    };
    let changed = rows.iter().flatten().filter(|s| !shows(s.at, s.page)).count();
    let pixel = after.geometry.display.w / f64::from(after.original.as_deref().unwrap_or(&after.image).width);
    changed > 0 && (changed as f64 >= REPLACED * f64::from(all) || is_rewritten(&rows, pixel, shows))
}

/// A point of what a step waits for: in which column of it, where it should be by now, and how it was.
struct Spot {
    column: u32,
    at: Point,
    page: [u8; 3],
}

/// What is written in a button is little of all of it. If it says something else, or another row of a menu has come to its place, much
/// of that is not there, and the ground is seen instead. `shows` says if that is what is seen at a point by now.
fn is_rewritten(rows: &[Vec<Spot>], pixel: f64, shows: impl Fn(Point, [u8; 3]) -> bool) -> bool {
    let mut written: BTreeMap<u32, Vec<(&Spot, [u8; 3])>> = BTreeMap::new();
    for row in rows {
        // The button has its ground, and the page beside it, which can be marked too, another one.
        let mut colors = BTreeMap::new();
        row.iter().for_each(|s| *colors.entry(s.page).or_insert(0) += 1);
        let Some((ground, _)) = colors.into_iter().max_by_key(|(_, count)| *count) else { continue };
        for spot in row.iter().filter(|s| (0..3).any(|c| s.page[c].abs_diff(ground[c]) > CHANGED)) {
            written.entry(spot.column).or_default().push((spot, ground));
        }
    }
    // A column that is like that from top to bottom is its border, or that page.
    written.retain(|_, spots| spots.len() * 2 <= rows.len());
    if written.len() < LETTERS {
        return false;
    }
    let all = written.values().map(Vec::len).sum::<usize>();
    // A page that has moved does not always stop at a whole number of pixels.
    let near = [-pixel, 0.0, pixel];
    near.iter().flat_map(|y| near.map(|x| (x, *y))).all(|(x, y)| {
        let gone = written.values().flatten().filter(|(spot, ground)| {
            let at = Point::new(spot.at.x + x, spot.at.y + y);
            !shows(at, spot.page) && shows(at, *ground)
        });
        gone.count() as f64 >= REWRITTEN * all as f64
    })
}

/// What a step waits for a click on, as it was before the user did anything.
struct Before {
    image: Arc<Bgra>,
    display: Rect,
    area: Rect,
    /// What the marks can have painted on it in that image. If they had been still for a while (`is_still`), it is just that.
    painted: Vec<Cover>,
    is_still: bool,
}

impl Before {
    /// What was at a point. None if what is painted there does not let anybody know.
    fn page(&self, at: Point) -> Option<[u8; 3]> {
        let color = color_in(&self.image, &self.display, at)?;
        match &self.painted[..] {
            [paint] if self.is_still => paint.seen(at).filter(|part| *part >= LEAST_SEEN).map(|_| paint.under(at, color)),
            all => all.iter().all(|c| c.seen(at) == Some(1.0)).then_some(color),
        }
    }
}

/// The blue, green and red that a capture has at a point of the desktop.
fn color_at(frame: &Frame, at: Point) -> Option<[u8; 3]> {
    color_in(frame.original.as_deref().unwrap_or(&frame.image), &frame.geometry.display, at)
}

/// The same in an image of a monitor.
fn color_in(image: &Bgra, display: &Rect, at: Point) -> Option<[u8; 3]> {
    if !display.contains(at) {
        return None;
    }
    let x = ((at.x - display.x) * f64::from(image.width) / display.w) as usize;
    let y = ((at.y - display.y) * f64::from(image.height) / display.h) as usize;
    let from = (y * image.width as usize + x) * 4;
    image.data.get(from..from + 3)?.try_into().ok()
}

/// What the marks can have painted on an area of a capture: as they were then and, if they looked another way, a little before.
fn painted_on(board: &Board, frame: &Frame, area: Rect) -> Vec<Cover> {
    let display = frame.geometry.display;
    let moment = |i: u32| frame.captured_at - f64::from(i) * PAINTED_EVERY_MS;
    let looks = if board.were_still(moment(PAINTED_LOOKS), moment(0), display) { 1 } else { PAINTED_LOOKS };
    (0..looks).filter_map(|i| board.cover_in(moment(i), display, area, f64::INFINITY)).collect()
}

/// The steps that the user does some other way: they press Return instead of the button, and it goes away. Where the captures have
/// the marks, one that beats, that advances or that is still being drawn is never twice the same: that is not the button.
#[derive(Default)]
struct Instead {
    /// Which step is awaited, and what it waits for a click on.
    step: Option<(f64, Before)>,
    /// What was looked at last, since when it seems to be gone, and from when on it can be looked at again.
    looked: Option<(u64, Rect)>,
    gone_at: Option<f64>,
    next: f64,
}

impl Instead {
    fn look(&mut self, board: &Board, frames: &Arc<dyn FrameSource>, now: f64) {
        let Some(target) = board.target(now) else {
            *self = Instead::default();
            return;
        };
        let is_new = self.step.as_ref().is_none_or(|(since, _)| *since != target.since);
        // Whoever looks at the screen makes the capture work, and until they do something there is nothing to see.
        if !is_new && !(target.is_worked && now >= self.next) {
            return;
        }
        let Some(frames) = watched(frames, Some(target.area)) else { return };
        // Asked before taking the image, which is at least as new. Without the marks, for the time that a capture takes, nothing is
        // as it was.
        let current = frames.checked_at();
        let Some(frame) = frames.latest().filter(|f| !board.were_aside(current.max(f.captured_at))) else { return };
        if is_new {
            let before = match target.seen.as_deref() {
                // They may have done it before it was asked for, or while its mark is being drawn: this one is from before all that.
                Some((seen, area)) => Before {
                    image: seen.image.clone(),
                    display: seen.display,
                    area: *area,
                    painted: seen.cover.iter().cloned().collect(),
                    is_still: false,
                },
                None => {
                    let painted = painted_on(board, &frame, target.area);
                    Before {
                        image: frame.original.clone().unwrap_or_else(|| Arc::new(frame.image.clone())),
                        display: frame.geometry.display,
                        area: target.area,
                        is_still: painted.len() == 1,
                        painted,
                    }
                }
            };
            *self = Instead { step: Some((target.since, before)), ..Instead::default() };
        }
        let look = (frame.id, target.area);
        let is_known = self.looked == Some(look) && self.gone_at.is_none();
        let Some((since, before)) = self.step.as_ref().filter(|_| target.is_worked && !is_known) else { return };
        let began = now_ms();
        let painted = painted_on(board, &frame, target.area);
        let is_gone = is_gone(before.area, |at| before.page(at), (&frame, target.area), &painted);
        // Twice, and the second time on the screen of after the first one: a mark that has just been taken away can still be in a
        // capture, and the next one can take a while.
        if is_gone && self.gone_at.is_some_and(|at| current.max(frame.captured_at) > at) {
            board.target_gone(*since);
        }
        (self.looked, self.gone_at) = (Some(look), is_gone.then(|| self.gone_at.unwrap_or(now)));
        // A big one takes its time, and this is not all that there is to do.
        self.next = now + ((now_ms() - began) * 5.0).max(if is_gone { TARGET_AGAIN_MS } else { SELDOM_MS });
    }
}

/// After the change of a step: until the screen is still, so the model does not get a menu half open.
pub fn calm(frames: &dyn FrameSource, stop: &dyn Fn() -> bool) {
    still(frames, STEP_QUIET_MS, STEP_CALM_MS, stop);
}

/// The clicks whose place the system does not say: the expected area changing tells they were there.
#[derive(Default)]
struct Clicks {
    before: BeforeClick,
    /// From when on the screen is looked at again, if there is no click.
    next: f64,
}

impl Clicks {
    fn look(&mut self, board: &Board, frames: &Arc<dyn FrameSource>, now: f64) {
        let mut areas = board.click_areas();
        if areas.is_empty() {
            *self = Clicks::default();
            return;
        }
        let clicked = board.unseen_click();
        if clicked.is_none() && now < self.next {
            return;
        }
        self.next = now + SELDOM_MS;
        // Among several monitors, the one where the click is expected.
        let place = areas.iter().flatten().next().copied().or_else(|| board.asked_from());
        let Some(frame) = watched(frames, place).and_then(|f| f.latest()) else { return };
        areas.retain(|area| area.is_none_or(|a| a.intersection(&frame.geometry.display).is_some()));
        let Some(t) = clicked else {
            self.before.keep(frame);
            return;
        };
        if now - t > CLICK_WAIT_MS {
            board.forget_click();
            return;
        }
        if frame.captured_at <= t {
            // Nobody had looked at this one: the page may have changed a moment before the click.
            self.before.keep(frame);
        } else if self.before.changed(&frame, &board.occupied(now, frame.geometry.display)) {
            self.before = BeforeClick::default();
            for area in areas {
                board.confirm_click(area, now);
            }
        }
    }
}

/// The capture where `area` is, among several monitors. With no area, the usual one.
fn watched(frames: &Arc<dyn FrameSource>, area: Option<Rect>) -> Option<Arc<dyn FrameSource>> {
    area.map_or_else(|| Some(frames.clone()), |a| capture_at(frames, a))
}

/// The part of the screen that changed since `before`, excluding what was already moving (between `older` and
/// `before`) and where the marks paint (`ignore`, on the desktop). One pixel out of four is looked at.
fn changed_part(older: Option<&Frame>, before: &Frame, after: &Frame, ignore: &[Rect]) -> f64 {
    fn pixels(f: &Frame) -> &super::screen::Bgra {
        f.original.as_deref().unwrap_or(&f.image)
    }
    let (a, b) = (pixels(before), pixels(after));
    if (a.width, a.height) != (b.width, b.height) {
        return 1.0;
    }
    let o = older.map(pixels).filter(|o| (o.width, o.height) == (a.width, a.height));
    let display = after.geometry.display;
    let k = a.width as f64 / display.w.max(1.0);
    let skip: Vec<Rect> = ignore.iter().map(|r| Rect::new((r.x - display.x) * k, (r.y - display.y) * k, r.w * k, r.h * k)).collect();
    let (w, h) = (a.width as usize, a.height as usize);
    let differs = |p: &[u8], q: &[u8], i: usize| (0..3).any(|c| p[i + c].abs_diff(q[i + c]) > CHANGED);
    let (mut seen, mut changed) = (0usize, 0usize);
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let i = (y * w + x) * 4;
            if o.as_ref().is_some_and(|o| differs(&o.data, &a.data, i)) {
                continue;
            }
            seen += 1;
            if differs(&a.data, &b.data, i) && !skip.iter().any(|r| r.contains(Point::new(x as f64, y as f64))) {
                changed += 1;
            }
        }
    }
    changed as f64 / seen.max(1) as f64
}

/// Watches the guide while there is something to follow or a pending signal. If there is already a watcher, it does
/// nothing. `probe`: the system does not say where the pointer is. `keep` asks to keep listening to clicks.
pub fn watch(board: Arc<Board>, frames: Arc<dyn FrameSource>, probe: bool, keep: Box<dyn Fn() + Send>, reached: Reached) {
    if !board.claim_watch() {
        return;
    }
    let spawned = std::thread::Builder::new().name("guia".into()).spawn(move || loop {
        run(&board, &frames, probe, &*keep, &*reached);
        board.release_watch();
        // Something arrived just as it was leaving: it is followed, if no one else took it.
        if board.guide_state(now_ms()).is_none() || !board.claim_watch() {
            return;
        }
    });
    if let Err(e) = spawned {
        eprintln!("guide: {e}");
    }
}

fn run(board: &Board, frames: &Arc<dyn FrameSource>, probe: bool, keep: &dyn Fn(), reached: &dyn Fn(&[f64])) {
    let mut clicks = Clicks::default();
    let mut instead = Instead::default();
    let mut kept = f64::NEG_INFINITY;
    let mut tracker = LineTracker::default();
    let mut masks = Masks::default();
    let mut generation = None;
    // How far it has been looked at, in desktop x.
    let mut reach: Option<f64> = None;
    let mut last_frame = 0;
    loop {
        let now = now_ms();
        let Some(state) = board.guide_state(now) else { return };
        if generation != Some(state.generation) {
            generation = Some(state.generation);
            tracker = LineTracker::default();
            reach = None;
        }
        board.tick(now);
        let mut wait = board.next_timed().map_or(50.0, |at| (at - now).clamp(1.0, 50.0));
        if board.expects_user() {
            if now - kept >= KEEP_CLICKS_MS {
                keep();
                kept = now;
            }
            instead.look(board, frames, now);
            if probe {
                clicks.look(board, frames, now);
                wait = wait.min(20.0);
            }
        }
        if let Some(area) = state.follow
            && let Some(frames) = watched(frames, Some(area))
        {
            wait = wait.min(LOOK_MS);
            if let Some(frame) = frames.latest().filter(|f| f.id != last_frame) {
                last_frame = frame.id;
                if let Some((cut, k, x0, y0)) = crop(&frame, area) {
                    masks.add(frame.captured_at, board.occupied(now, frame.geometry.display));
                    let band = Band { width: cut.width as usize, height: cut.height as usize, data: &cut.data };
                    let to_desktop = |x: f64| x0 + x / k;
                    match tracker.feed(&band, &masks.in_band(k, x0, y0), frame.captured_at) {
                        Seen::Moved { from, .. } => {
                            reach.get_or_insert_with(|| to_desktop(from) - START_SLACK);
                        }
                        Seen::Restarted { at } => {
                            board.rearm(now);
                            reach = Some(to_desktop(at) - RESTART_SLACK);
                        }
                        Seen::Nothing | Seen::Changed => {}
                    }
                    if let (Some(x), Some(from)) = (tracker.position(now_ms() + LEAD_MS), reach) {
                        let x = to_desktop(x);
                        if x > from {
                            let hit = board.crossed(from, x, now_ms());
                            if !hit.is_empty() {
                                reached(&hit);
                            }
                            reach = Some(x);
                        }
                    }
                }
            } else if let (Some(x), Some(from), Some((k, x0))) = (tracker.position(now + LEAD_MS), reach, scale_of(&*frames, area)) {
                // Between captures, with the speed.
                let x = x0 + x / k;
                if x > from {
                    let hit = board.crossed(from, x, now);
                    if !hit.is_empty() {
                        reached(&hit);
                    }
                    reach = Some(x);
                }
            }
        }
        sleep_ms(wait);
    }
}

/// The scale and x origin of the area, as given by `crop`, without copying anything.
fn scale_of(frames: &dyn FrameSource, area: Rect) -> Option<(f64, f64)> {
    let frame = frames.latest()?;
    let width = frame.original.as_deref().map_or(frame.image.width, |o| o.width);
    let display = frame.geometry.display;
    let inside = area.intersection(&display)?;
    let k = width as f64 / display.w.max(1.0);
    Some((k, display.x + ((inside.x - display.x) * k).floor().max(0.0) / k))
}

/// The position of a test line that leaves `x0` at `start` at `speed` px/ms.
#[cfg(test)]
pub(crate) fn test_line(x0: f64, speed: f64, start: f64, now: f64) -> f64 {
    x0 + (now - start).max(0.0) * speed
}

/// A test area of `w`×`h` gray with a 2 px green line whose leading edge is at `x`.
#[cfg(test)]
pub(crate) fn test_band(w: usize, h: usize, x: f64) -> Vec<u8> {
    let mut data = [60u8, 60, 60, 255].repeat(w * h);
    let right = x.round().clamp(2.0, w as f64) as usize;
    for y in 0..h {
        for col in right - 2..right {
            data[(y * w + col) * 4..(y * w + col) * 4 + 3].copy_from_slice(&[80, 220, 90]);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::*;
    use crate::core::commands::{Command, Step};
    use crate::core::marks::{COPIED_MS, Extra, Lit, MarksView, Progress, Shape, Shown, UserStep, WORKED_PAUSE_MS, Went};
    use crate::core::screen::Screen;
    use crate::core::screens::Monitor;
    use crate::overlay::{Canvas, Fonts, Where};

    const W: usize = 400;
    const H: usize = 40;

    fn feed(tracker: &mut LineTracker, x: f64, t: f64) -> Seen {
        let data = test_band(W, H, x);
        tracker.feed(&Band { width: W, height: H, data: &data }, &[], t)
    }

    #[test]
    fn a_moving_line_is_found_with_its_speed() {
        let t0 = now_ms() - 320.0;
        let mut tracker = LineTracker::default();
        assert_eq!(feed(&mut tracker, 20.0, t0), Seen::Nothing);
        // 100 px/s at 60 captures per second.
        for i in 1..=20 {
            let t = t0 + f64::from(i) * 16.0;
            let seen = feed(&mut tracker, test_line(20.0, 0.1, t0, t), t);
            assert!(matches!(seen, Seen::Moved { .. }), "{i}: {seen:?}");
        }
        let now = t0 + 320.0;
        let v = tracker.velocity(now).unwrap();
        assert!((v - 0.1).abs() < 0.01, "{v}");
        // Where it will be in 30 ms.
        let x = tracker.position(now + 30.0).unwrap();
        assert!((x - test_line(20.0, 0.1, t0, now + 30.0)).abs() <= 2.0, "{x}");
    }

    #[test]
    fn the_first_move_says_where_it_was() {
        let mut tracker = LineTracker::default();
        feed(&mut tracker, 100.0, 0.0);
        assert_eq!(feed(&mut tracker, 112.0, 16.0), Seen::Moved { from: 100.0, to: 112.0 });
        // Less than its width.
        assert_eq!(feed(&mut tracker, 113.0, 32.0), Seen::Moved { from: 112.0, to: 113.0 });
    }

    #[test]
    fn a_line_that_stops_has_no_speed_and_one_that_jumps_back_restarts() {
        let t0 = now_ms() - 1_000.0;
        let mut tracker = LineTracker::default();
        feed(&mut tracker, 200.0, t0);
        for i in 1..=10 {
            feed(&mut tracker, 200.0 + f64::from(i) * 3.0, t0 + f64::from(i) * 16.0);
        }
        assert_eq!(feed(&mut tracker, 230.0, t0 + 500.0), Seen::Nothing);
        assert_eq!(tracker.velocity(t0 + 500.0), None);
        assert_eq!(tracker.position(t0 + 600.0), Some(230.0));
        assert_eq!(feed(&mut tracker, 20.0, t0 + 516.0), Seen::Restarted { at: 20.0 });
        assert!(matches!(feed(&mut tracker, 26.0, t0 + 532.0), Seen::Moved { from, to } if from == 20.0 && to == 26.0));
    }

    #[test]
    fn another_screen_or_a_cursor_is_not_the_line_and_the_own_marks_are_not_looked_at() {
        let mut tracker = LineTracker::default();
        feed(&mut tracker, 100.0, 0.0);
        let flipped = vec![200u8; W * H * 4];
        assert_eq!(tracker.feed(&Band { width: W, height: H, data: &flipped }, &[], 16.0), Seen::Changed);
        // Something low (a pointer) does not cross the zone.
        let mut small = flipped.clone();
        for y in 0..10 {
            for x in 50..60 {
                small[(y * W + x) * 4..(y * W + x) * 4 + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        assert_eq!(tracker.feed(&Band { width: W, height: H, data: &small }, &[], 32.0), Seen::Nothing);
        // A word that lights up in its own layer does not count.
        let mut word = small.clone();
        for y in 0..H {
            for x in 300..330 {
                word[(y * W + x) * 4..(y * W + x) * 4 + 3].copy_from_slice(&[0, 200, 250]);
            }
        }
        let own = [Rect::new(300.0, 0.0, 30.0, H as f64)];
        assert_eq!(tracker.feed(&Band { width: W, height: H, data: &word }, &own, 48.0), Seen::Nothing);
    }

    /// The monitor of these tests.
    fn monitor() -> Rect {
        Rect::new(0.0, 0.0, W as f64, H as f64)
    }

    /// Another one, to its right.
    fn beside() -> Rect {
        Rect::new(W as f64, 0.0, W as f64, H as f64)
    }

    /// Two monitors, with the user on the first one.
    struct Two(Arc<dyn FrameSource>, Arc<dyn FrameSource>);

    impl FrameSource for Two {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.0.latest()
        }

        fn checked_at(&self) -> f64 {
            self.0.checked_at()
        }

        fn screens(&self) -> Vec<Screen> {
            let one = |frames: &Arc<dyn FrameSource>, rect: Rect| {
                let (width, height) = (rect.w as u32, rect.h as u32);
                let monitor = Monitor { id: format!("{}", rect.x), name: String::new(), rect, width, height, scale: 1.0 };
                Screen { monitor, frames: Some(frames.clone()) }
            };
            vec![one(&self.0, monitor()), one(&self.1, beside())]
        }
    }

    /// A screen with the line where it touches at each hour, like a real capture.
    struct Playing {
        display: Rect,
        x0: f64,
        speed: f64,
        start: f64,
        last: Mutex<Option<(u64, Arc<Frame>)>>,
    }

    impl FrameSource for Playing {
        fn latest(&self) -> Option<Arc<Frame>> {
            // A new capture every 16 ms.
            let tick = ((now_ms() - self.start) / 16.0).floor().max(0.0) as u64;
            let mut last = self.last.lock().unwrap();
            if last.as_ref().is_none_or(|l| l.0 != tick) {
                let at = self.start + tick as f64 * 16.0;
                let x = test_line(self.x0, self.speed, self.start, at);
                let data = test_band(W, H, x);
                let frame = Frame::from_image(Bgra::new(W as u32, H as u32, data), self.display, at);
                *last = Some((tick, Arc::new(frame)));
            }
            last.as_ref().map(|l| l.1.clone())
        }

        fn checked_at(&self) -> f64 {
            now_ms()
        }
    }

    struct Lights(Mutex<Vec<(u64, f64)>>);

    impl MarksView for Lights {
        fn show(&self, marks: Vec<Shown>) {
            let mut seen = self.0.lock().unwrap();
            for m in marks {
                if let Lit::Now(at) = m.mark.lit
                    && !seen.iter().any(|s| s.0 == m.mark.id)
                {
                    seen.push((m.mark.id, at));
                }
            }
        }
    }

    /// A gray screen whose box changes color starting from `at`.
    struct Button {
        display: Rect,
        at: std::sync::Mutex<f64>,
    }

    impl Button {
        fn at(at: f64) -> Button {
            Button { display: monitor(), at: at.into() }
        }
    }

    impl FrameSource for Button {
        fn latest(&self) -> Option<Arc<Frame>> {
            let now = now_ms();
            let mut data = [60u8, 60, 60, 255].repeat(W * H);
            if now >= *self.at.lock().unwrap() {
                for y in 10..30 {
                    for x in 100..180 {
                        data[(y * W + x) * 4..(y * W + x) * 4 + 3].copy_from_slice(&[200, 120, 40]);
                    }
                }
            }
            Some(Arc::new(Frame::from_image(Bgra::new(W as u32, H as u32, data), self.display, now)))
        }

        fn checked_at(&self) -> f64 {
            now_ms()
        }
    }

    #[test]
    fn without_the_pointer_a_click_is_where_something_changes() {
        let board = Board::new();
        let area = Rect::new(100.0, 10.0, 80.0, 20.0);
        board.await_user(UserStep::Click(Some(area)), now_ms(), now_ms());
        let button = Arc::new(Button::at(f64::INFINITY));
        watch(board.clone(), button.clone(), true, Box::new(|| {}), Box::new(|_| {}));
        sleep_ms(80.0);
        // Without a click, the change is not enough; with a click and no change, neither is it.
        assert!(board.user_clicked(None, now_ms()));
        sleep_ms(50.0);
        assert_eq!(board.user_done(now_ms()), Some(Progress::Pending));
        let changed = now_ms();
        *button.at.lock().unwrap() = changed;
        while board.user_done(now_ms()) != Some(Progress::Clicked) {
            assert!(now_ms() < changed + CLICK_WAIT_MS, "the click was not seen");
            sleep_ms(5.0);
        }
        board.end_walk();
    }

    /// A screen as the captures give it, with another image only when something changes, and how many times it was looked at.
    struct Looked {
        frame: Mutex<Arc<Frame>>,
        looks: AtomicU32,
    }

    impl FrameSource for Looked {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            Some(self.frame.lock().unwrap().clone())
        }

        fn checked_at(&self) -> f64 {
            0.0
        }
    }

    /// A step on that screen, where the system does not say where a click was.
    struct Somewhere {
        board: Arc<Board>,
        screen: Arc<Looked>,
        clicks: Clicks,
        now: f64,
    }

    impl Somewhere {
        fn new() -> Somewhere {
            let board = Board::new();
            board.await_user(UserStep::Click(Some(Rect::new(100.0, 10.0, 80.0, 20.0))), 0.0, 0.0);
            let screen = Arc::new(Looked { frame: Mutex::new(page(&[])), looks: 0.into() });
            Somewhere { board, screen, clicks: Clicks::default(), now: 0.0 }
        }

        /// Now there is this on it.
        fn shows(&self, spots: &[(usize, usize, usize, usize)]) {
            *self.screen.frame.lock().unwrap() = page_at(spots, self.now + 1.0);
        }

        fn is_clicked(&self) {
            assert!(self.board.user_clicked(None, self.now + 2.0));
        }

        /// The watcher goes round for a while. Returns how the step is then.
        fn after(&mut self, ms: f64) -> Option<Progress> {
            let (frames, until): (Arc<dyn FrameSource>, _) = (self.screen.clone(), self.now + ms);
            while self.now < until {
                self.now += 20.0;
                self.clicks.look(&self.board, &frames, self.now);
            }
            self.board.user_done(self.now)
        }
    }

    /// Whoever looks makes the capture read the whole screen, and a mark can beat for as long as the step lasts.
    #[test]
    fn until_they_do_something_a_guide_hardly_looks_at_the_screen() {
        let mut step = Somewhere::new();
        step.after(4.0 * SELDOM_MS);
        let looks = step.screen.looks.load(Ordering::SeqCst);
        assert!((1..=5).contains(&looks), "{looks}");
    }

    /// They turn the wheel until the button is there, and click on it.
    #[test]
    fn what_changed_right_before_a_click_is_not_what_it_did() {
        let mut step = Somewhere::new();
        step.after(100.0);
        step.shows(&[(100, 10, 80, 20)]);
        step.is_clicked();
        step.after(100.0);
        // The button was already there in the last image from before it. A menu was not.
        step.shows(&[(100, 10, 80, 20)]);
        assert_eq!(step.after(100.0), Some(Progress::Pending));
        step.shows(&[(100, 10, 80, 20), (200, 10, 60, 20)]);
        assert_eq!(step.after(40.0), Some(Progress::Clicked));
    }

    #[test]
    fn a_click_that_changes_nothing_is_forgotten() {
        let mut step = Somewhere::new();
        step.after(100.0);
        step.is_clicked();
        step.after(CLICK_WAIT_MS + 40.0);
        step.shows(&[(200, 10, 60, 20)]);
        assert_eq!((step.after(100.0), step.board.unseen_click()), (Some(Progress::Pending), None));
    }

    #[test]
    fn without_the_pointer_a_click_is_looked_for_on_the_monitor_of_its_area() {
        let board = Board::new();
        let area = Rect::new(W as f64 + 100.0, 10.0, 80.0, 20.0);
        board.await_user(UserStep::Click(Some(area)), now_ms(), now_ms());
        let (here, there) = (Arc::new(Button::at(f64::INFINITY)), Arc::new(Button { display: beside(), at: f64::INFINITY.into() }));
        watch(board.clone(), Arc::new(Two(here.clone(), there.clone())), true, Box::new(|| {}), Box::new(|_| {}));
        sleep_ms(80.0);
        assert!(board.user_clicked(None, now_ms()));
        // What changes on the other one is not that click.
        *here.at.lock().unwrap() = now_ms();
        sleep_ms(80.0);
        assert_eq!(board.user_done(now_ms()), Some(Progress::Pending));
        let changed = now_ms();
        *there.at.lock().unwrap() = changed;
        while board.user_done(now_ms()) != Some(Progress::Clicked) {
            assert!(now_ms() < changed + CLICK_WAIT_MS, "the click was not seen");
            sleep_ms(5.0);
        }
        board.end_walk();
    }

    #[test]
    fn the_images_from_before_a_click_are_all_of_one_monitor() {
        let mut before = BeforeClick::default();
        before.keep(Button::at(f64::INFINITY).latest().unwrap());
        // The step is on the other one now.
        before.keep(Button { display: beside(), at: f64::INFINITY.into() }.latest().unwrap());
        assert_eq!(before.0.iter().map(|f| f.geometry.display).collect::<Vec<_>>(), [beside()]);
    }

    #[test]
    fn the_result_of_a_step_is_the_screen_after_it_changes() {
        let clicked = now_ms();
        let frames = Button::at(clicked + 200.0);
        let mut before = BeforeClick::default();
        before.keep(frames.latest().unwrap());
        assert!(before.wait_change(&frames, clicked, &[], &|| false));
        calm(&frames, &|| false);
        let took = now_ms() - clicked;
        assert!((200.0 + STEP_QUIET_MS..1_200.0).contains(&took), "{took} ms");
        // What only the marks change does not count, and nothing is waited for ever.
        let clicked = now_ms();
        let frames = Button::at(clicked + 100.0);
        let mut before = BeforeClick::default();
        before.keep(frames.latest().unwrap());
        assert!(!before.wait_change(&frames, clicked, &[Rect::new(98.0, 8.0, 84.0, 24.0)], &|| false));
        assert!(now_ms() - clicked < STEP_CHANGE_MS + 300.0);
        // The task ended meanwhile.
        let clicked = now_ms();
        assert!(!before.wait_change(&frames, clicked, &[], &|| true));
        assert!(now_ms() - clicked < 100.0);
    }

    #[test]
    fn what_was_already_moving_does_not_count_as_what_the_click_did() {
        let frame = |spots: &[(usize, usize)]| {
            let mut data = [60u8, 60, 60, 255].repeat(W * H);
            for &(x0, y0) in spots {
                for y in y0..y0 + 10 {
                    for x in x0..x0 + 20 {
                        data[(y * W + x) * 4..(y * W + x) * 4 + 3].copy_from_slice(&[220, 220, 220]);
                    }
                }
            }
            Frame::from_image(Bgra::new(W as u32, H as u32, data), Rect::new(0.0, 0.0, W as f64, H as f64), 0.0)
        };
        // An announcement that was already changing at (0, 0); after the click, the same plus more.
        let (older, before) = (frame(&[]), frame(&[(0, 0)]));
        assert_eq!(changed_part(Some(&older), &before, &frame(&[]), &[]), 0.0);
        assert!(changed_part(Some(&older), &before, &frame(&[(100, 20)]), &[]) > CLICK_CHANGE);
        // What the own marks paint either.
        assert_eq!(changed_part(None, &older, &frame(&[(100, 20)]), &[Rect::new(98.0, 18.0, 24.0, 14.0)]), 0.0);
    }

    /// A white screen with `spots` of black: x, y, width and height.
    fn page(spots: &[(usize, usize, usize, usize)]) -> Arc<Frame> {
        page_at(spots, 0.0)
    }

    fn page_at(spots: &[(usize, usize, usize, usize)], at: f64) -> Arc<Frame> {
        let mut data = vec![255u8; W * H * 4];
        for &(x0, y0, w, h) in spots {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    data[(y * W + x) * 4..(y * W + x) * 4 + 3].copy_from_slice(&[20, 20, 20]);
                }
            }
        }
        Arc::new(Frame::from_image(Bgra::new(W as u32, H as u32, data), monitor(), at))
    }

    #[test]
    fn a_target_is_gone_when_its_place_shows_something_else() {
        let button = Rect::new(100.0, 8.0, 60.0, 24.0);
        let (face, label) = ((100, 8, 60, 24), (120, 16, 10, 4));
        let is_gone = |before: &Frame, after: &Frame| replaced((before, button), (after, button));
        assert!(!is_gone(&page(&[label]), &page(&[label])));
        // The pointer passes over it, and something opens beside it.
        assert!(!is_gone(&page(&[label]), &page(&[label, (100, 31, 60, 1), (200, 0, 100, 40)])));
        assert!(is_gone(&page(&[face]), &page(&[])));
        // The page has taken it somewhere else, and nobody has touched it.
        let there = Rect::new(40.0, 10.0, 60.4, 24.0);
        assert!(!replaced((&page(&[face]), button), (&page(&[(40, 10, 60, 24)]), there)));
        assert!(replaced((&page(&[face]), button), (&page(&[]), there)));
    }

    /// Regression case: Return opens another menu in the same place, or the button says something else, and a step that was done was
    /// still waited for. What is written there is little of all of it, and its border and what is beside it are marked too.
    #[test]
    fn another_label_in_the_same_place_is_something_else() {
        let target = Rect::new(20.0, 2.0, 360.0, 36.0);
        let (face, inside) = (Rect::new(28.0, 6.0, 344.0, 28.0), Rect::new(30.0, 8.0, 340.0, 24.0));
        let icon = Rect::new(36.0, 12.0, 14.0, 14.0);
        for (what, ink, faces) in [
            ("a row of a menu", 20, vec![]),
            ("a row with an icon that stays", 20, vec![(icon, 20)]),
            ("a button with a border", 20, vec![(face, 120), (inside, 255)]),
            ("a filled button", 250, vec![(face, 90)]),
        ] {
            // The strokes of its letters, each one at its distance from the one before, and `by` pixels away.
            let shows_in = |ink: u8, letters: &[u32], by: f64, line: f64| {
                let mut image = Bgra::filled(W as u32, H as u32, 255, 255, 255);
                faces.iter().for_each(|(rect, shade)| image.fill_rect(*rect, *shade, *shade, *shade));
                let mut x = 60.0 + by;
                for apart in letters {
                    x += f64::from(*apart);
                    image.fill_rect(Rect::new(x, 14.0 + by, 2.0, 12.0), ink, ink, ink);
                }
                image.fill_rect(Rect::new(60.0, 28.0, line, 1.0), ink, ink, ink);
                Frame::from_image(image, monitor(), 0.0)
            };
            let shows = |letters: &[u32], by: f64, line: f64| shows_in(ink, letters, by, line);
            let label = [5, 4, 7, 5, 6, 4, 8, 5, 4];
            let is_gone = |after: Frame| replaced((&shows(&label, 0.0, 0.0), target), (&after, target));
            assert!(is_gone(shows(&[4, 7, 5, 8, 4, 6, 5, 7, 5], 0.0, 0.0)), "{what}");
            for (why, after) in [
                ("nothing has changed", shows(&label, 0.0, 0.0)),
                ("the page has not stopped at a whole number of pixels", shows(&label, 1.0, 0.0)),
                ("the pointer is over it, and it has a line under it", shows(&label, 0.0, 50.0)),
                ("the pointer is over it, and its letters have another color", shows_in(170, &label, 0.0, 0.0)),
                ("a number changes in it", shows(&[5, 4, 7, 5, 6, 4, 8, 5, 6], 0.0, 0.0)),
                ("something is written after it", shows(&[5, 4, 7, 5, 6, 4, 8, 5, 4, 9, 5], 0.0, 0.0)),
            ] {
                assert!(!is_gone(after), "{what}: {why}");
            }
        }
        // The caret of an empty field comes and goes.
        assert!(!replaced((&page(&[(40, 10, 2, 18)]), target), (&page(&[]), target)));
    }

    /// A page with a button where the captures have the marks, as on Linux: as they were painted a moment before or, if nothing else
    /// moves, at once, and then the image counts as older than them.
    struct Page {
        fonts: Fonts,
        /// It is a row of a menu, with little written on it, and another one takes its place.
        is_row: bool,
        has_button: AtomicBool,
        last: Mutex<Option<Arc<Frame>>>,
        /// Until when the last image is what there is.
        checked: Mutex<f64>,
        is_still: bool,
        /// How many times it was looked at.
        looks: AtomicU32,
    }

    const PAGE: Rect = Rect::new(0.0, 0.0, 160.0, 80.0);
    const BUTTON: Rect = Rect::new(50.0, 30.0, 60.0, 20.0);

    impl Page {
        fn bare(&self) -> Bgra {
            let mut image = Bgra::filled(PAGE.w as u32, PAGE.h as u32, 235, 235, 235);
            let has_button = self.has_button.load(Ordering::SeqCst);
            if self.is_row {
                for x in if has_button { [5, 9, 13, 19, 23, 29, 35, 41] } else { [7, 11, 16, 21, 26, 32, 38, 44] } {
                    image.fill_rect(Rect::new(BUTTON.x + f64::from(x), BUTTON.y + 8.0, 1.0, 4.0), 40, 40, 40);
                }
            } else if has_button {
                image.fill_rect(BUTTON, 200, 90, 20);
            }
            image
        }

        fn capture(&self, board: &Board, now: f64) {
            let (painted, taken) = if self.is_still { (now, now + 1.0 - COPIED_MS) } else { (now - 60.0, now) };
            let mut image = self.bare();
            let mut marks = Canvas::new(PAGE.w as usize, PAGE.h as usize);
            let drawing = crate::overlay::plan(&board.snapshot(now), &self.fonts, painted, |_| Where { monitor: PAGE, pt: 1.0 });
            drawing.paint(&mut marks, &self.fonts, Point::new(0.0, 0.0), 1.0);
            for (page, mark) in image.data.chunks_exact_mut(4).zip(marks.px.chunks_exact(4)) {
                for c in 0..3 {
                    page[c] = (u32::from(mark[c]) + u32::from(page[c]) * (255 - u32::from(mark[3])) / 255).min(255) as u8;
                }
            }
            *self.checked.lock().unwrap() = now;
            let mut last = self.last.lock().unwrap();
            if !self.is_still || last.as_ref().is_none_or(|l| l.image != image) {
                *last = Some(Arc::new(Frame::from_image(image, PAGE, taken)));
            }
        }
    }

    impl FrameSource for Page {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            self.last.lock().unwrap().clone()
        }

        fn checked_at(&self) -> f64 {
            *self.checked.lock().unwrap()
        }
    }

    impl MarksView for Page {
        fn show(&self, _: Vec<Shown>) {}

        fn in_captures(&self) -> bool {
            true
        }

        fn occupied(&self, marks: &[Shown], monitor: Rect) -> Vec<Rect> {
            crate::overlay::mark_bounds(marks, &self.fonts, Where { monitor, pt: 1.0 })
        }

        fn cover(&self, marks: &[Shown], area: Rect, monitor: Rect, per: f64, now: f64) -> Option<Cover> {
            Some(crate::overlay::cover(marks, &self.fonts, Where { monitor, pt: 1.0 }, area, per, now))
        }
    }

    /// A step with a mark on the button, which is drawn at 0.
    #[derive(Clone, Copy, Default)]
    struct Marked {
        mark: &'static str,
        /// When the model asks for the click.
        asked: f64,
        /// The board has the image that the model saw.
        is_seen: bool,
        /// When the user turns the wheel, and when they press Return, which takes the button away a moment later.
        wheel: Option<f64>,
        key: Option<f64>,
        /// When its mark is taken away. The computer has a lot to do then, and no new image comes for a while.
        erased: Option<f64>,
        /// When it goes out of view with the page, and when it comes back.
        away: Option<(f64, f64)>,
        /// Nothing else moves.
        is_still: bool,
        is_row: bool,
    }

    impl Marked {
        /// When it is taken as done, if it is before `until`. None if this computer has no letters.
        fn done(self, until: f64) -> Option<Option<f64>> {
            let page = Arc::new(Page {
                fonts: Fonts::load().ok()?,
                is_row: self.is_row,
                has_button: true.into(),
                last: Mutex::default(),
                checked: Mutex::default(),
                is_still: self.is_still,
                looks: 0.into(),
            });
            let frames: Arc<dyn FrameSource> = page.clone();
            let board = Board::new();
            board.set_view(page.clone());
            let line = Step::parse(self.mark).unwrap();
            let Command::Mark(shape) = line.command else { panic!("{}", self.mark) };
            let seen = crate::core::marks::Seen { image: Arc::new(page.bare()), at: -900.0, display: PAGE, cover: None };
            board.drawing(0.0);
            let extra = Extra { style: line.style, seen: self.is_seen.then_some(seen), ..Extra::default() };
            let id = board.draw(Some("it"), shape, extra, 0.0);
            let is_away = |is_away: bool| Went { id, drawn_at: 0.0, moved: Point::new(0.0, 0.0), grown: 1.0, is_away };
            let mut instead = Instead::default();
            let (mut last, mut now) = (f64::NEG_INFINITY, 0.0);
            while now < until {
                let is_time = |at: Option<f64>| at.is_some_and(|at| at > last && at <= now);
                if is_time(self.wheel) {
                    board.user_worked(false, now);
                }
                if is_time(self.key) {
                    board.user_worked(true, now);
                }
                if is_time(self.key.map(|at| at + 80.0)) {
                    page.has_button.store(false, Ordering::SeqCst);
                }
                if is_time(Some(self.asked)) {
                    board.await_user(UserStep::Click(Some(BUTTON)), -900.0, now);
                }
                if is_time(self.erased) {
                    board.erase("it", now);
                }
                if is_time(self.away.map(|a| a.0)) {
                    board.went(&[is_away(true)], now);
                }
                if is_time(self.away.map(|a| a.1)) {
                    board.went(&[is_away(false)], now);
                }
                if self.erased.is_none_or(|at| !(at - 100.0..at + 400.0).contains(&now)) {
                    page.capture(&board, now);
                }
                instead.look(&board, &frames, now);
                if board.user_done(now) == Some(Progress::Typed) {
                    return Some(Some(now));
                }
                (last, now) = (now, now + 107.0);
            }
            // With the button there, nobody needs every image: this can last for minutes. The same one again costs nothing.
            let looks = page.looks.load(Ordering::SeqCst);
            assert!(self.is_still || f64::from(looks) <= until / SELDOM_MS + 2.0, "{looks}");
            Some(None)
        }
    }

    /// What moves is the mark: the button that they look for with the wheel is still there. And when Return takes it away, it is
    /// noticed whatever is over it.
    #[test]
    fn a_mark_that_moves_neither_does_its_step_nor_hides_that_it_is_done() {
        let marks = [
            ("box 50 30 60 20", true),
            ("box 50 30 60 20 anim=pulse", true),
            ("box 50 30 60 20 anim=march", true),
            ("circle 80 40 14 anim=march", true),
            // The whole button is under it: only who has the image that the model saw knows how it was.
            ("highlight 50 30 60 20 anim=pulse", false),
        ];
        for (mark, is_enough) in marks {
            for (is_seen, is_row) in [(true, false), (false, false), (true, true), (false, true)] {
                let looking = Marked { mark, asked: 40.0, is_seen, is_row, wheel: Some(200.0), ..Marked::default() };
                let Some(done) = looking.done(3_000.0) else { return };
                assert_eq!(done, None, "{mark}, {is_seen}, {is_row}: nobody has done it");
                let done = Marked { key: Some(1_000.0), ..looking }.done(4_000.0).unwrap();
                assert_eq!(done.is_some(), is_seen || is_enough, "{mark}, {is_seen}, {is_row}");
                assert!(done.is_none_or(|at| at >= 1_000.0 + WORKED_PAUSE_MS), "{mark}, {is_seen}, {is_row}: they may not have finished");
            }
        }
    }

    #[test]
    fn a_step_done_while_its_mark_is_still_being_drawn_or_before_it_is_asked_for_is_noticed() {
        let mark = "box 50 30 60 20 anim=draw time=5";
        let slow = Marked { mark, asked: 40.0, is_seen: true, key: Some(300.0), ..Marked::default() };
        let Some(done) = slow.done(4_000.0) else { return };
        assert!(done.is_some(), "it does not wait for the mark to be finished");
        assert!(Marked { is_seen: false, ..slow }.done(4_000.0).unwrap().is_some());
        // The line that asks for it comes when the button is not there any more.
        let early = Marked { mark: "box 50 30 60 20", asked: 700.0, is_seen: true, key: Some(200.0), ..Marked::default() };
        assert!(early.done(4_000.0).unwrap().is_some());
    }

    /// The last image still has it, and the board does not.
    #[test]
    fn a_mark_that_has_just_been_taken_away_does_not_do_its_step() {
        let mark = "highlight 50 30 60 20";
        let erased = Some(200.0 + WORKED_PAUSE_MS);
        let looking = Marked { mark, asked: 40.0, is_seen: true, wheel: Some(200.0), erased, ..Marked::default() };
        let Some(done) = looking.done(4_000.0) else { return };
        assert_eq!(done, None, "nobody has done it");
        assert!(Marked { key: Some(2_500.0), ..looking }.done(5_000.0).unwrap().is_some());
    }

    /// They look for the button with the wheel, and its mark comes back with it, all of it at once. Nothing else moves then, and the only
    /// image that has it says that it is from before.
    #[test]
    fn a_mark_that_comes_back_on_a_still_screen_does_not_do_its_step() {
        for mark in ["highlight 50 30 60 20", "box 50 30 60 20"] {
            let (away, is_still) = (Some((900.0, 1_500.0)), true);
            let looking = Marked { mark, asked: 40.0, is_seen: true, wheel: Some(900.0), away, is_still, ..Marked::default() };
            let Some(done) = looking.done(4_000.0) else { return };
            assert_eq!(done, None, "{mark}: nobody has done it");
            assert!(Marked { key: Some(2_500.0), ..looking }.done(5_000.0).unwrap().is_some(), "{mark}");
        }
    }

    /// They talk in the middle of a guide, and the model asks for the same step again without drawing anything.
    #[test]
    fn what_is_under_a_mark_that_was_there_already_is_known() {
        let looking = Marked { mark: "highlight 50 30 60 20", asked: 900.0, wheel: Some(1_000.0), ..Marked::default() };
        let Some(done) = looking.done(4_000.0) else { return };
        assert_eq!(done, None, "nobody has done it");
        assert!(Marked { key: Some(1_200.0), ..looking }.done(4_500.0).unwrap().is_some());
    }

    /// Each word lights when the line reaches it. The line plays on `display`.
    fn light_words_on(display: Rect, frames: impl FnOnce(Arc<Playing>) -> Arc<dyn FrameSource>) {
        let board = Board::new();
        let lights = Arc::new(Lights(Mutex::new(Vec::new())));
        board.set_view(lights.clone());
        let start = now_ms() + 100.0;
        let speed = 0.2;
        let targets = [60.0, 130.0, 200.0, 270.0];
        board.follow(display, now_ms());
        for x in targets {
            board.add(Shape::Word { at: Point::new(display.x + x, 20.0), text: "la".into() }, now_ms());
        }
        let playing = Arc::new(Playing { display, x0: 20.0, speed, start, last: Mutex::new(None) });
        watch(board.clone(), frames(playing), false, Box::new(|| {}), Box::new(|_| {}));
        sleep_ms(100.0 + (270.0 - 20.0) / speed + 200.0);
        let seen = lights.0.lock().unwrap().clone();
        assert_eq!(seen.len(), 4, "{seen:?}");
        let errors: Vec<f64> = targets.iter().zip(&seen).map(|(x, s)| s.1 - (start + (x - 20.0) / speed)).collect();
        assert!(errors.iter().all(|e| e.abs() < 100.0), "{errors:?}");
        board.clear(now_ms());
        sleep_ms(120.0);
        assert!(board.claim_watch(), "with the marks gone, the watcher stops");
        board.release_watch();
    }

    #[test]
    fn words_light_on_time_while_the_line_plays() {
        light_words_on(monitor(), |playing| playing);
    }

    #[test]
    fn the_line_is_followed_on_the_monitor_where_it_plays() {
        light_words_on(beside(), |playing| Arc::new(Two(Arc::new(Button::at(f64::INFINITY)), playing)));
    }
}
