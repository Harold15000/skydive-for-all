//! `click_when`: a click on something that the model has not seen yet, as soon as it comes up. The model says what it is by its
//! name, and accessibility says where. Nothing that only looks like it will do: it has to be one single control with exactly that
//! name, which was not there before, in the window that the model saw.

use std::ops::Range;

use super::*;
use crate::core::desktop::{Control, PAGE_MS, plain_name};
use crate::core::named;
use crate::core::screen::{Bgra, settled};

/// The most that it waits for the screen to change.
const WAIT_MS: f64 = 2_000.0;
/// Accessibility can be a moment behind what is painted: if it does not find it, it is asked again after this.
const ASK_AGAIN_MS: f64 = 120.0;
/// On a Mac it is asked for this long, since Safari can say only once a second where what is new is.
const BEHIND_ON_A_MAC_MS: f64 = 1_200.0;
/// If the capture has said nothing for this long, its last image is only how the screen was.
const SILENT_MS: f64 = 150.0;
/// Then, the most that it waits for the capture to go on. And, if there is something new by then, for that to be at rest.
const MORE_MS: f64 = 1_000.0;
/// How many times a page is asked what is at a point, if what it says is not what should be there.
const PAGE_TIMES: usize = 5;
/// How alike what can be read in a control and a place of another image have to be for it to be the same one, from 0 to 1. Its left
/// half and its right one, each on its own: many words have half of another. Measured with the letters of a browser, in 24 kinds of
/// buttons, four sizes of letter and two of screen. Of the other words, 2 in 1,000 are as alike as this. Of the same ones, moved or
/// lit up, 1 in 1,000 is less: nearly all are links, with the line that they get under the pointer.
const SAME_PICTURE: f64 = 0.7;
/// How many of its pixels are compared, at most. They are more than those of a button.
const COMPARED: usize = 4_000;
/// The least contrast of something that can be seen.
const LEAST_CONTRAST: f64 = 3.0;
/// To look for it in a whole screen, first with this many of its pixels, that have to be this much alike: millions of places are
/// left out in some milliseconds, and in the few that remain all of it is compared.
const GLANCED: usize = 32;
const GLANCE: f32 = 0.5;
/// How much what is behind the letters changes from one pixel to the next, at most, and how different from it they are.
const SMOOTH: f64 = 4.0;
const READABLE: f64 = 24.0;
/// This near it is the same place, in pixels of the image that the model sees.
const NEAR: f64 = 2.0;
/// What is there to be clicked, as Windows calls it. A Mac has its own names for them (`named::CLICKABLE`). A text or an image with
/// that name can be anything.
const CLICKABLE: [&str; 9] =
    ["Button", "MenuItem", "Hyperlink", "SplitButton", "CheckBox", "RadioButton", "TabItem", "ListItem", "TreeItem"];

const NOT_THERE: &str = "not_there";
const COVERED: &str = "covered";

fn covered() -> Refusal {
    refuse(COVERED, "it is out of sight or something covers it; look at the new image", Rejection::NotThere)
}

fn is_clickable(role: &str) -> bool {
    CLICKABLE.contains(&role) || named::CLICKABLE.contains(&role)
}

/// Of what is at a point, from the inside out, this control is the first thing that can be clicked: an open folder has others in it,
/// and so can a card. What is written in it is part of it.
fn is_first(control: &[ElementRef], under: &Target) -> bool {
    let is_another = |e: &ElementRef| is_clickable(&e.role) && !e.role.ends_with("Text");
    under.lineage.iter().find(|e| control.contains(e) || is_another(e)).is_some_and(|first| control.contains(first))
}

/// What it is about to click, and what was read there, which can be something in it.
pub(super) struct Aim {
    control: Vec<ElementRef>,
    read: ElementRef,
}

impl Aim {
    /// What was read is there still. It can be that only the button was known until now, and that this is the text in it.
    pub(super) fn is_there(&self, now: &Target) -> bool {
        is_first(&self.control, now) && now.lineage.contains(&self.read)
    }
}

/// The control, which some menus give as two, and where it is, with the image and the windows that say so.
struct Found {
    control: Vec<ElementRef>,
    at: Point,
    frame: Arc<Frame>,
    windows: Vec<WindowStamp>,
    role: String,
    /// It was there when the `click_when` before this one clicked, and that one can bring another one.
    is_doubtful: bool,
}

/// The last `click_when` that clicked.
pub(super) struct Clicked {
    turn: usize,
    name: String,
    role: String,
    /// The image it was in.
    frame: Arc<Frame>,
}

fn centre(place: &Rect) -> Point {
    Point::new(place.x + place.w / 2.0, place.y + place.h / 2.0)
}

/// The screen as it was captured, and how many of its pixels there are in each one of the image that the model sees. In that one a
/// letter that moves by a pixel of the screen is drawn with other greys, and then it is no more alike than another letter.
fn screen(frame: &Frame) -> (&Bgra, f64) {
    let screen = frame.original.as_deref().unwrap_or(&frame.image);
    (screen, f64::from(screen.width) / f64::from(frame.image.width))
}

fn size(screen: &Bgra) -> (i64, i64) {
    (i64::from(screen.width), i64::from(screen.height))
}

fn brightness(screen: &Bgra, x: i64, y: i64) -> f64 {
    let i = (y as usize * screen.width as usize + x as usize) * 4;
    f64::from(screen.data[i..i + 3].iter().map(|c| u32::from(*c)).sum::<u32>()) / 3.0
}

/// Where what can be read in a control is: what stands out from the colour behind it. Its edge, its round ends and the ring of the
/// one that has the keyboard are left out, since they are the same in all the buttons of a page and weigh more than the letters.
fn label(screen: &Bgra, columns: &Range<i64>, rows: &Range<i64>) -> Option<(Range<i64>, Range<i64>)> {
    let (wide, high) = ((columns.end - columns.start) as usize, (rows.end - rows.start) as usize);
    let levels: Vec<f64> = rows.clone().flat_map(|y| columns.clone().map(move |x| brightness(screen, x, y))).collect();
    // How far from the line that goes along its middle: 1 is its edge, if it has round ends as so many buttons. There and beyond there
    // can be its shadow, and a ring inside it is never in the inner half.
    let round = wide.min(high) as f64 / 2.0;
    let from_middle = |i: usize| {
        let missing = |at: usize, long: usize| (round - (at as f64 + 0.5).min((long - at) as f64 - 0.5)).max(0.0);
        missing(i % wide, wide).hypot(missing(i / wide, high)) / round
    };
    let is_inner = |i: usize| from_middle(i) <= 0.5;
    // Behind the letters there is one colour, or one that changes little by little. Of all the patches like that, it is the one that
    // takes most of the middle.
    let mut patches = vec![0; levels.len()];
    let mut behind = (0, 0);
    for first in (0..levels.len()).filter(|i| is_inner(*i)) {
        if patches[first] > 0 {
            continue;
        }
        let patch = first + 1;
        let (mut inner, mut next) = (0, vec![first]);
        patches[first] = patch;
        while let Some(i) = next.pop() {
            inner += usize::from(is_inner(i));
            let (x, y) = (i % wide, i / wide);
            let beside = [(x > 0).then(|| i - 1), (x + 1 < wide).then(|| i + 1), (y > 0).then(|| i - wide), (y + 1 < high).then(|| i + wide)];
            for other in beside.into_iter().flatten() {
                if patches[other] == 0 && (levels[other] - levels[i]).abs() <= SMOOTH {
                    patches[other] = patch;
                    next.push(other);
                }
            }
        }
        behind = behind.max((inner, patch));
    }
    let is_behind = |i: &usize| patches[*i] == behind.1;
    let colour = (0..levels.len()).filter(is_behind).map(|i| levels[i]).sum::<f64>() / (0..levels.len()).filter(is_behind).count() as f64;
    let (mut left, mut top, mut right, mut bottom) = (wide, high, 0, 0);
    for y in 0..high {
        // The letters have that colour on both sides, but in a link there is no room beside them.
        let row = y * wide..(y + 1) * wide;
        let (first, last) = (row.clone().find(is_behind), row.clone().rfind(is_behind));
        let is_between = |i: usize| first.is_some_and(|first| first < i) && last.is_some_and(|last| i < last);
        let is_letter = |i: &usize| {
            let stands_out = !is_behind(i) && (levels[*i] - colour).abs() > READABLE;
            stands_out && (is_inner(*i) || is_between(*i) && from_middle(*i) <= 0.9)
        };
        for i in row.filter(is_letter) {
            (left, top, right, bottom) = (left.min(i % wide), top.min(y), right.max(i % wide + 1), bottom.max(y + 1));
        }
    }
    let there = |from: i64, start: usize, end: usize| from + start as i64..from + end as i64;
    (left < right).then(|| (there(columns.start, left, right), there(rows.start, top, bottom)))
}

/// Some of the pixels of a control.
struct Part {
    /// Where each one is, from the corner, and how much brighter than the mean of all.
    pixels: Vec<(i64, i64, f64)>,
    /// The sum of the squares of those differences.
    spread: f64,
}

impl Part {
    /// None if there is nothing to be seen in them.
    fn of(mut pixels: Vec<(i64, i64, f64)>) -> Option<Part> {
        let mean = pixels.iter().map(|p| p.2).sum::<f64>() / pixels.len().max(1) as f64;
        pixels.iter_mut().for_each(|p| p.2 -= mean);
        let spread = pixels.iter().map(|p| p.2 * p.2).sum::<f64>();
        let is_plain = spread <= LEAST_CONTRAST * LEAST_CONTRAST * pixels.len() as f64;
        (!is_plain).then_some(Part { pixels, spread })
    }

    /// How alike that place is, up to 1. Less than 0 is the same with the light parts dark.
    fn alike(&self, screen: &Bgra, left: i64, top: i64) -> f64 {
        let (mut sum, mut squares, mut product) = (0.0, 0.0, 0.0);
        for (x, y, difference) in &self.pixels {
            let there = brightness(screen, left + x, top + y);
            sum += there;
            squares += there * there;
            product += there * difference;
        }
        let spread = squares - sum * sum / self.pixels.len() as f64;
        if spread > 0.0 { product / (spread * self.spread).sqrt() } else { 0.0 }
    }
}

/// What tells a control from the others: what can be read in it.
struct Picture {
    /// The size of the screen that it is in, and its own.
    screen: (i64, i64),
    size: (i64, i64),
    corner: (i64, i64),
    /// How many pixels of the screen there are in one of the image that the model sees.
    scale: f64,
    /// Its left half and its right one. If one has nothing in it, only the other.
    halves: Vec<Part>,
    /// Some of all its shades, to look for it.
    glanced: Vec<(usize, usize, f32)>,
}

impl Picture {
    /// What can be read in a control or, if there is nothing to read, all of it. None if there is nothing to be seen there.
    fn of(frame: &Frame, place: Rect) -> Option<Picture> {
        let (screen, scale) = screen(frame);
        let (width, height) = size(screen);
        let within = |from: f64, to: f64, end: i64| ((from * scale).round() as i64).max(0)..((to * scale).round() as i64).min(end);
        let (columns, rows) = (within(place.x, place.max_x(), width), within(place.y, place.max_y(), height));
        if columns.is_empty() || rows.is_empty() {
            return None;
        }
        let name = label(screen, &columns, &rows).and_then(|(columns, rows)| Picture::cut(screen, scale, columns, rows));
        name.or_else(|| Picture::cut(screen, scale, columns, rows))
    }

    fn cut(screen: &Bgra, scale: f64, columns: Range<i64>, rows: Range<i64>) -> Option<Picture> {
        let (corner, wide, high) = ((columns.start, rows.start), columns.end - columns.start, rows.end - rows.start);
        let step = (1..).find(|s| (wide * high) as usize / (s * s) <= COMPARED).unwrap_or(1);
        let row = |y| columns.clone().step_by(step).map(move |x| (x - corner.0, y - corner.1, brightness(screen, x, y)));
        let pixels: Vec<(i64, i64, f64)> = rows.step_by(step).flat_map(row).collect();
        let (left, right) = pixels.iter().partition(|p| 2 * p.0 < wide);
        let all = Part::of(pixels)?;
        // As many of the letters as of what is behind them, however little they fill.
        let some = |is_light: bool| {
            let shade: Vec<_> = all.pixels.iter().filter(|p| (p.2 > 0.0) == is_light).collect();
            let step = shade.len().div_ceil(GLANCED / 2).max(1);
            shade.into_iter().step_by(step).map(|p| (p.0 as usize, p.1 as usize, p.2 as f32))
        };
        let glanced = some(true).chain(some(false)).collect();
        let mut halves: Vec<Part> = [left, right].into_iter().filter_map(Part::of).collect();
        if halves.is_empty() {
            halves.push(all);
        }
        Some(Picture { screen: size(screen), size: (wide, high), corner, scale, halves, glanced })
    }

    /// Whether another image has it, there or anywhere in its row or its column: a page that makes room for something moves the
    /// rest.
    fn is_in(&self, other: &Frame) -> bool {
        let near = |at: i64| at - self.near()..at + self.near() + 1;
        let is_there = |columns, rows| !self.places_in(other, columns, rows).is_empty();
        is_there(near(self.corner.0), 0..self.screen.1) || is_there(0..self.screen.0, near(self.corner.1))
    }

    fn near(&self) -> i64 {
        (NEAR * self.scale).round() as i64
    }

    /// The places of another image that have it, with its corner in these columns and these rows.
    fn places_in(&self, other: &Frame, columns: Range<i64>, rows: Range<i64>) -> Vec<(i64, i64)> {
        let (other, _) = screen(other);
        let columns = columns.start.max(0)..columns.end.min(self.screen.0 - self.size.0 + 1);
        let rows = rows.start.max(0)..rows.end.min(self.screen.1 - self.size.1 + 1);
        if size(other) != self.screen || columns.is_empty() || rows.is_empty() {
            return vec![];
        }
        let across = (columns.end - columns.start) as usize;
        let wide = across + self.size.0 as usize - 1;
        let mut grey = Vec::with_capacity(wide * (rows.end - rows.start + self.size.1) as usize);
        for y in rows.start..rows.end + self.size.1 - 1 {
            let from = (y * self.screen.0 + columns.start) as usize * 4;
            grey.extend(other.data[from..from + wide * 4].chunks_exact(4).map(|p| f32::from(u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]))));
        }
        let count = self.glanced.len() as f32;
        let mean = self.glanced.iter().map(|p| p.2).sum::<f32>() / count;
        let own = self.glanced.iter().map(|p| (p.2 - mean).powi(2)).sum::<f32>();
        let mut found = vec![];
        for (row, top) in rows.enumerate() {
            // Of each place of this row: the sum of its pixels, that of their squares, and that of their products with these ones.
            let (mut sums, mut squares, mut products) = (vec![0.0_f32; across], vec![0.0_f32; across], vec![0.0_f32; across]);
            for (x, y, difference) in &self.glanced {
                let from = (row + y) * wide + x;
                let difference = difference - mean;
                let sums = sums.iter_mut().zip(&mut squares).zip(&mut products);
                for (((sum, square), product), there) in sums.zip(&grey[from..from + across]) {
                    *sum += there;
                    *square += there * there;
                    *product += there * difference;
                }
            }
            for (left, ((sum, square), product)) in (columns.start..).zip(sums.iter().zip(&squares).zip(&products)) {
                let spread = square - sum * sum / count;
                let is_alike = spread > 0.0 && product * product >= GLANCE * GLANCE * spread * own;
                if is_alike && self.is_at(other, left, top) {
                    found.push((left, top));
                }
            }
        }
        found
    }

    /// Whether the page brought it here from another place of an earlier image. If what was in that place goes on there, this is
    /// another one with the same name. So it is if that was clicked: it is what brought this one. `was_clicked` is told how far that
    /// place is, in the image that the model sees.
    fn has_moved(&self, earlier: &Frame, now: &Frame, was_clicked: &dyn Fn(f64, f64) -> bool) -> bool {
        // A big one, among several.
        let hands = if self.screen.0 * self.screen.1 >= 1 << 20 { 4 } else { 1 };
        let part = (self.screen.1 + hands - 1) / hands;
        let places: Vec<(i64, i64)> = std::thread::scope(|scope| {
            let look = |i: i64| scope.spawn(move || self.places_in(earlier, 0..self.screen.0, i * part..(i + 1) * part));
            let looking: Vec<_> = (0..hands).map(look).collect();
            looking.into_iter().flat_map(|hand| hand.join().unwrap()).collect()
        });
        places.into_iter().any(|(x, y)| {
            let (right, down) = ((x - self.corner.0) as f64 / self.scale, (y - self.corner.1) as f64 / self.scale);
            !(self.is_at(screen(now).0, x, y) || was_clicked(right, down))
        })
    }

    /// Both halves have to be alike, and in the same way. The colours do not count, since a button lights up.
    fn is_at(&self, screen: &Bgra, left: i64, top: i64) -> bool {
        let mut alike = self.halves.iter().map(|half| half.alike(screen, left, top));
        alike.next().is_some_and(|first| first.abs() >= SAME_PICTURE && alike.all(|other| other * first.signum() >= SAME_PICTURE))
    }
}

impl Executor {
    /// Waits for what has this name to come up after `seen`, and clicks it.
    pub(super) fn click_when(&mut self, step: &Step, name: &str, seen: &Arc<Frame>, ctx: &StepContext) -> Result<Outcome, Refusal> {
        let then = ctx.around.in_front.as_ref().map(|w| w.id);
        let mut deadline = now_ms() + WAIT_MS;
        let mut end = deadline + MORE_MS;
        let mut since = seen.clone();
        let mut has_caught_up = false;
        let found = 'again: loop {
            self.early_wakes = 0;
            self.wait((deadline - now_ms()).max(0.0) as u32, &since, ctx.around.in_front.as_ref())?;
            let at_rest = self.latest(seen);
            let mut found = self.came_up(name, seen, then, ctx);
            let is_missing = |found: &Result<Found, Refusal>| found.as_ref().is_err_and(|refusal| refusal.code == NOT_THERE);
            let behind = now_ms() + if self.os == Os::Mac { BEHIND_ON_A_MAC_MS } else { ASK_AGAIN_MS };
            while self.woke_early && is_missing(&found) && now_ms() < behind {
                sleep_ms(ASK_AGAIN_MS);
                self.user()?;
                // Something else is coming up, and that has to be at rest too: it can be a menu on its way to its place.
                if let Some(before) = at_rest.as_ref().filter(|before| now_ms() < end && self.has_moved_on(before)) {
                    (since, deadline) = (before.clone(), deadline.max(end.min(now_ms() + MORE_MS)));
                    continue 'again;
                }
                found = self.came_up(name, seen, then, ctx);
                // Only the button has lit up so far: there is nothing new to know of.
                if self.is_only_lit() {
                    break;
                }
            }
            // What was clicked lights up at once, and what it brings can take a while.
            let is_to_come = self.woke_early && is_missing(&found) && self.is_only_lit();
            let can_wait = is_to_come || found.as_ref().is_ok_and(|found| found.is_doubtful);
            if let Some(latest) = self.latest(seen).filter(|_| can_wait && now_ms() < deadline) {
                since = latest;
                continue;
            }
            if has_caught_up || !is_missing(&found) {
                break found;
            }
            // Only if the last image is from now is it known that nothing came up.
            has_caught_up = true;
            let Some(last) = self.catch_up(seen)? else { break found };
            deadline = now_ms() + if self.has_moved_on(&last) { MORE_MS } else { CALM_LEAST_MS };
            (since, end) = (last, deadline);
        };
        (self.woke_early, self.early_wakes) = (false, 0);
        let mut found = found?;
        let known = self.expected(ctx).windows;
        let outcome = match self.click_on(&found, step, ctx) {
            // Nothing has been sent: it was on its way to its place, or the page had more to paint.
            Err(refusal) if ["stale", COVERED].contains(&&*refusal.code) && self.posted.is_none() => {
                self.looked_again = Some(refusal.clone());
                found = self.look_once_more(&found, name, seen, then, ctx)?.ok_or(refusal)?;
                self.click_on(&found, step, ctx)?
            }
            outcome => outcome?,
        };
        let Found { at, frame, role, .. } = found;
        // But it has not seen it. What it writes later in this reply is for the image and the windows that it did see.
        if let Some(keyboard) = self.keyboard.as_mut() {
            (keyboard.frame, keyboard.windows) = (seen.clone(), known);
        }
        (self.found_at, self.unseen_click) = (Some(at), Some(ctx.turn));
        self.came_up = Some(Clicked { turn: ctx.turn, name: plain_name(name), role, frame });
        Ok(outcome)
    }

    /// From here on it is a click like any other one, with all its checks, by a model that has seen the image it was found in.
    fn click_on(&mut self, found: &Found, step: &Step, ctx: &StepContext) -> Result<Outcome, Refusal> {
        let Point { x, y } = found.frame.geometry.to_image(found.at);
        let click = Step { name: "click".into(), command: Command::Click { x, y, kind: ClickKind::Left }, ..step.clone() };
        // Those checks take a moment, and the page can move it in the meantime.
        self.aimed_at = Some(self.aim_at(found)?);
        let windows = Arc::new(found.windows.clone());
        let outcome = self.run(&click, &StepContext { frame: found.frame.clone(), windows, ..ctx.clone() });
        self.aimed_at = None;
        outcome
    }

    /// The same thing in a newer image, once everything is at rest.
    fn look_once_more(&mut self, found: &Found, name: &str, seen: &Frame, then: Option<u64>, ctx: &StepContext) -> Result<Option<Found>, Refusal> {
        let latest = self.capture(seen).and_then(|c| still(&*c, CALM_LEAST_MS, MORE_MS, &|| self.user().is_err()));
        self.user()?;
        if latest.is_none_or(|latest| latest.id == found.frame.id) {
            return Ok(None);
        }
        Ok(self.came_up(name, seen, then, ctx).ok().filter(|again| found.is_doubtful || !again.is_doubtful))
    }

    /// Something is different now, apart from what moves on its own.
    fn has_moved_on(&self, before: &Frame) -> bool {
        self.latest(before).is_some_and(|now| self.moving_since(before).changed_still(before, &now) >= MATERIAL_CELLS)
    }

    /// If the capture has said nothing for a while, waits for it to go on. If it does, the last image there was until then.
    fn catch_up(&mut self, seen: &Frame) -> Result<Option<Arc<Frame>>, Refusal> {
        let Some(capture) = self.capture(seen) else { return Ok(None) };
        let (now, last) = (now_ms(), capture.latest());
        let silent_for = now - capture.checked_at();
        if silent_for <= SILENT_MS {
            return Ok(None);
        }
        settled(&*capture, now, None, MORE_MS, &|| self.user().is_err());
        self.user()?;
        let has_ended = capture.checked_at() >= now;
        self.silence = Some((silent_for, has_ended));
        Ok(last.filter(|_| has_ended))
    }

    /// What has this name and was not in `seen`, if there is no doubt. `then` is the window that was in front.
    fn came_up(&mut self, name: &str, seen: &Frame, then: Option<u64>, ctx: &StepContext) -> Result<Found, Refusal> {
        let doubt = |code: &str, message: &str| refuse(code, message, Rejection::NotThere);
        let Some(window) = self.desktop.front_window().filter(|w| then == Some(w.id)) else {
            let message = "another window came to the front; look at the new image";
            return Err(refuse("window_changed", message, Rejection::WindowChanged));
        };
        if let Some(app) = self.blocked_name(window.pid) {
            return Err(refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(Some(app)));
        }
        let is_the_same_screen = |f: &Arc<Frame>| f.geometry == seen.geometry && size(screen(f).0) == size(screen(seen).0);
        let Some(frame) = self.latest(seen) else { return Err(self.without_image()) };
        if !is_the_same_screen(&frame) {
            return Err(Rejection::StreamStalled.into());
        }
        let wanted = plain_name(name);
        let is_it = |c: &Control| {
            plain_name(&c.name) == wanted && c.is_enabled && is_clickable(&c.element.role) && !c.bounds.is_empty()
        };
        let mut named = if wanted.is_empty() { Vec::new() } else { self.desktop.named(name) };
        named.retain(is_it);
        // The entry of a list and the link in it are the same thing.
        let is_around = |i: usize| named[i + 1..].iter().any(|inner| named[i].bounds.holds(&inner.bounds));
        let inner = (0..named.len()).filter(|i| !is_around(*i)).map(|i| &named[i]);
        // A menu can hang from two windows, and each of its entries is then found twice in the same place, maybe as two of them.
        let is_same = |c: &Control, element: &ElementRef| named.iter().any(|twin| twin.bounds == c.bounds && twin.element == *element);
        // What was there already is not what it waits for, wherever it is now: neither what the model saw nor what this reply has
        // clicked, or what that is in. It can still be there while the next thing comes, and the page can take it anywhere. Nor the
        // other entries of a menu when one has been clicked: that one brings something else.
        let before = self.came_up.as_ref().filter(|c| c.turn == ctx.turn);
        let earlier = before.filter(|c| c.name == wanted || c.role.ends_with("MenuItem")).map(|c| &*c.frame);
        let clicks = || self.clicks.iter().filter(|(turn, ..)| *turn == ctx.turn);
        let was_clicked = |c: &Control| clicks().any(|(_, at, under)| c.bounds.contains(*at) || under.iter().any(|e| is_same(c, e)));
        let in_image = |c: &Control| {
            let (from, to) = (Point::new(c.bounds.x, c.bounds.y), Point::new(c.bounds.max_x(), c.bounds.max_y()));
            let (from, to) = (frame.geometry.to_image(from), frame.geometry.to_image(to));
            Rect::new(from.x, from.y, to.x - from.x, to.y - from.y)
        };
        let is_new = |c: &&Control| {
            match Picture::of(&frame, in_image(c)) {
                Some(p) => !was_clicked(c) && !p.is_in(seen) && earlier.is_none_or(|e| !p.is_in(e)),
                // It is not painted yet. If it is out of the screen, that is told below.
                None => !frame.geometry.display.contains(centre(&c.bounds)),
            }
        };
        let new: Vec<&Control> = inner.filter(is_new).collect();
        let control = match new[..] {
            [one] => one,
            [] => return Err(doubt(NOT_THERE, "nothing with exactly that name came up; look at the new image")),
            _ => return Err(doubt("not_alone", "several things have that name; look at the new image")),
        };
        let place = in_image(control);
        let has_moved = |picture: Picture| {
            picture.has_moved(seen, &frame, &|right, down| {
                let there = Rect::new(place.x + right, place.y + down, place.w, place.h);
                // If nobody could say what was clicked, it can be this one.
                clicks().any(|(_, at, under)| !under.is_empty() && there.contains(frame.geometry.to_image(*at)))
            })
        };
        if Picture::of(&frame, place).is_some_and(has_moved) {
            return Err(doubt(NOT_THERE, "what has that name was there already; look at the new image"));
        }
        let at = centre(&control.bounds);
        // It is in that window or in a menu that it opened, and nothing covers it. Windows knows some menus by the kind of their
        // window. The others are windows that were not there, with entries of a menu in them: a notice has buttons.
        // On a Mac the menus have their own layer, and what is in the other ones can be seen through: the Dock can take up the
        // whole screen. If it does cover it, what is at the point says so later.
        let windows = self.desktop.windows();
        let is_see_through = |w: &WindowStamp| self.os == Os::Mac && w.layer > 0 && w.layer != MENU_LAYER;
        let over = windows.iter().find(|w| !w.is_own && !is_see_through(w) && w.bounds.contains(at));
        let was_there = |w: &WindowStamp| ctx.windows.iter().any(|b| b.id == w.id);
        let is_menu = |w: &WindowStamp| w.layer > 0 || control.element.role == "MenuItem" && !was_there(w);
        let is_there = over.is_some_and(|w| w.id == window.id || w.pid == window.pid && is_menu(w));
        if !is_there || !frame.geometry.display.contains(at) {
            return Err(covered());
        }
        // What it answers now does not count: see `aim_at`.
        self.desktop.target(at);
        // A box or an option leaves the rest as it was. A button of the same dialog too, or it brings another dialog.
        let brings = |c: &&Clicked| !["CheckBox", "RadioButton"].iter().any(|role| c.role.ends_with(role));
        let is_doubtful = before.filter(brings).is_some_and(|c| Picture::of(&frame, place).is_some_and(|p| p.is_in(&c.frame)));
        let twins = named.iter().filter(|twin| twin.bounds == control.bounds).map(|twin| twin.element.clone()).collect();
        Ok(Found { control: twins, at, role: control.element.role.clone(), is_doubtful, frame, windows })
    }

    /// What is at the point of what it has found, if nothing covers it. When a browser is asked, it answers at once with a guess, from
    /// where each thing is and not from which one is over which, and asks its page. What that one says is for the next question. The
    /// guess can be what is under a dialog, or a button that something covers.
    fn aim_at(&self, found: &Found) -> Result<Aim, Refusal> {
        for _ in 0..PAGE_TIMES {
            sleep_ms(PAGE_MS);
            self.user()?;
            let under = self.desktop.target(found.at);
            if let Some(read) = under.element.clone().filter(|_| is_first(&found.control, &under)) {
                return Ok(Aim { control: found.control.clone(), read });
            }
        }
        Err(covered())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::core::testkit::{DISPLAY, FakeDesktop, Frames, Recorder, Style, paint_button, paint_control};

    /// The window of an app (pid 7), and a model that sees it empty.
    struct Page {
        exec: Executor,
        sent: Arc<Recorder>,
        desktop: Arc<FakeDesktop>,
        frames: Arc<Frames>,
        ctx: StepContext,
    }

    impl Page {
        fn new() -> Page {
            let (sent, desktop, frames) = (Arc::new(Recorder::default()), Arc::new(FakeDesktop::notepad(7)), Arc::new(Frames::grey()));
            let gate = Arc::new(Gate::new());
            let run = gate.advance(false, false);
            gate.accept(run);
            let (windows, frame) = (Arc::new(desktop.windows()), frames.frame());
            let around = Around { in_front: desktop.front_window(), ..Around::default() };
            let ctx = StepContext { run, turn: 1, frame, windows, front: Some(7), focus: None, around };
            let exec = Executor::new(sent.clone(), gate, desktop.clone(), frames.clone(), Os::Windows);
            Page { exec, sent, desktop, frames, ctx }
        }

        /// The model writes this line.
        fn does(&mut self, line: &str) -> Outcome {
            self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
        }

        /// The model looks at the screen as it is now.
        fn is_seen(&mut self) {
            paint(&self.desktop, &self.frames, &[]);
            self.ctx.frame = self.frames.frame();
        }

        /// A window of this process over the one of the app, which keeps the keyboard.
        fn above(&self, pid: Pid, layer: i32) {
            let window = WindowStamp { id: 5, pid, bounds: Rect::new(10.0, 40.0, 200.0, 120.0), is_own: false, layer };
            self.desktop.windows.lock().unwrap().insert(0, window);
            *self.desktop.keyboard_on.lock().unwrap() = Some(1);
        }

        /// From now on the capture says nothing for this long: neither what changes nor that it goes on the same.
        fn goes_quiet(&mut self, ms: f64) {
            let (frames, last, since) = (self.frames.clone(), self.frames.frame(), now_ms());
            self.exec.frames = Arc::new(Quiet { frames, last, since, until: since + ms });
        }

        /// Where it has clicked.
        fn clicks(&self) -> Vec<Point> {
            let at = |action: &InputAction| if let InputAction::Click(at, 1) = action { Some(*at) } else { None };
            self.sent.0.lock().unwrap().iter().filter_map(at).collect()
        }
    }

    /// A capture that takes this long to say something again.
    struct Slow {
        frames: Arc<Frames>,
        every: f64,
    }

    impl FrameSource for Slow {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.frames.latest()
        }

        fn checked_at(&self) -> f64 {
            (now_ms() / self.every).floor() * self.every
        }
    }

    /// A capture that stops for a while. Until it goes on, all there is is its last image.
    struct Quiet {
        frames: Arc<Frames>,
        last: Arc<Frame>,
        since: f64,
        until: f64,
    }

    impl FrameSource for Quiet {
        fn latest(&self) -> Option<Arc<Frame>> {
            if now_ms() < self.until { Some(self.last.clone()) } else { self.frames.latest() }
        }

        fn checked_at(&self) -> f64 {
            if now_ms() < self.until { self.since } else { now_ms() }
        }
    }

    /// A capture that closes after so many looks and is back after another so many.
    struct Closing {
        frames: Arc<Frames>,
        looks: (usize, usize),
        looked: AtomicUsize,
    }

    impl FrameSource for Closing {
        fn latest(&self) -> Option<Arc<Frame>> {
            let looked = self.looked.fetch_add(1, Ordering::SeqCst);
            self.frames.latest().filter(|_| looked < self.looks.0 || looked >= self.looks.0 + self.looks.1)
        }

        fn checked_at(&self) -> f64 {
            now_ms()
        }
    }

    /// The screen shows its controls, and something over them in these places.
    fn paint(desktop: &FakeDesktop, frames: &Frames, places: &[Rect]) {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        for control in desktop.controls.lock().unwrap().iter() {
            paint_control(&mut image, &control.name, control.bounds);
        }
        for place in places {
            image.fill_rect(*place, 40, 40, 40);
        }
        sleep_ms(2.0);
        *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }

    /// The place of each entry of a menu.
    fn entry(index: usize) -> Rect {
        Rect::new(20.0, 60.0 + 24.0 * index as f64, 120.0, 20.0)
    }

    /// A menu comes up with these entries.
    fn open(desktop: &FakeDesktop, frames: &Frames, names: &[&str]) {
        for (index, name) in names.iter().enumerate() {
            desktop.puts("MenuItem", name, entry(index));
        }
        paint(desktop, frames, &[]);
    }

    /// The button that opens the menu, and the first two entries of it.
    const BUTTON: Point = Point::new(40.0, 10.0);
    const FIRST: Point = Point::new(80.0, 70.0);
    const SECOND: Point = Point::new(80.0, 94.0);

    #[test]
    fn it_clicks_what_comes_up_with_that_name() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let menu = std::thread::spawn(move || {
            sleep_ms(80.0);
            open(&desktop, &frames, &["Save", "Save as…", "Print"]);
        });
        let outcome = page.does("click_when Save as");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, SECOND]);
        menu.join().unwrap();
    }

    #[test]
    fn a_name_is_the_same_whatever_surrounds_it() {
        for shown in ["Save as…", "Save As...", "save as", " Save as ", "Save as\tCtrl+Shift+S"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown]);
            assert!(page.does("click_when \"Save as\"").ran(), "{shown:?}");
            assert_eq!(page.clicks(), [FIRST], "{shown:?}");
        }
    }

    /// The model copies the name as it sees it, or as it expects it.
    #[test]
    fn a_button_is_found_however_its_name_is_written() {
        for (written, shown) in [("Save as...", "Save as"), ("Save as…", "Save as..."), ("save as", "Save as…"), (" Save as. ", "Save as")] {
            let mut page = Page::new();
            page.desktop.puts("Button", shown, entry(0));
            paint(&page.desktop, &page.frames, &[]);
            let outcome = page.does(&format!("click_when \"{written}\""));
            assert!(outcome.ran(), "{written:?} {shown:?}: {outcome:?}");
        }
    }

    #[test]
    fn a_name_with_nothing_in_it_is_no_name() {
        for name in ["...", "…", "\"\""] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &["", "…"]);
            assert_eq!(page.does(&format!("click_when {name}")).code(), Some("not_there"), "{name}");
            assert!(page.clicks().is_empty(), "{name}");
        }
    }

    #[test]
    fn nothing_that_only_looks_like_it_is_clicked() {
        for shown in ["Save as template", "Save", "Save a copy as", "Don't save as", "Save-as"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown, "Print"]);
            let outcome = page.does("click_when Save as");
            assert_eq!(outcome.code(), Some("not_there"), "{shown:?}");
            assert_eq!(outcome.for_model(), "not done: nothing with exactly that name came up; look at the new image");
            assert!(page.clicks().is_empty(), "{shown:?}");
        }
    }

    #[test]
    fn of_two_it_clicks_none() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Open", "Rename", "Open"]);
        assert_eq!(page.does("click_when Open").code(), Some("not_alone"));
        assert!(page.clicks().is_empty());
    }

    /// The entry of a list and the link that it is made of have the same name.
    #[test]
    fn a_control_inside_another_one_with_its_name_is_the_same() {
        for inner in [Rect::new(24.0, 62.0, 60.0, 16.0), entry(0)] {
            let mut page = Page::new();
            page.desktop.puts("ListItem", "Open", entry(0));
            page.desktop.puts("Hyperlink", "Open", inner);
            paint(&page.desktop, &page.frames, &[]);
            assert!(page.does("click_when Open").ran());
            assert_eq!(page.clicks(), [Point::new(inner.x + inner.w / 2.0, inner.y + inner.h / 2.0)]);
        }
    }

    /// The menus of the Explorer hang from two windows, and each entry is found in both of them.
    #[test]
    fn an_entry_that_is_found_twice_in_the_same_place_is_one() {
        let menu = |names: &[&str]| {
            let page = Page::new();
            page.desktop.is_found_twice.store(true, Ordering::SeqCst);
            open(&page.desktop, &page.frames, names);
            page
        };
        let mut page = menu(&["Open", "Rename"]);
        let outcome = page.does("click_when Rename");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [SECOND]);

        let mut two = menu(&["Open", "Rename", "Open"]);
        assert_eq!(two.does("click_when Open").code(), Some("not_alone"));
        let mut covered = menu(&["Open", "Rename"]);
        covered.desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0));
        assert_eq!(covered.does("click_when Rename").code(), Some("covered"));
        for page in [two, covered] {
            assert!(page.clicks().is_empty());
        }
    }

    /// A page with a Save button, and a dialog with another one that has not come up yet. The page can move its own to make room
    /// for something else, and light it up.
    #[test]
    fn what_the_model_saw_is_not_what_it_waits_for() {
        let bigger = Rect::new(18.0, 126.0, 124.0, 2.0);
        for (now, over) in [(entry(0), Rect::new(200.0, 60.0, 150.0, 80.0)), (entry(3), bigger), (Rect::new(180.0, 60.0, 120.0, 20.0), bigger)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.is_seen();
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[over]);
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert!(page.clicks().is_empty(), "{now:?}");
        }
        // White on black.
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", entry(0));
        page.is_seen();
        let mut image = page.frames.frame().image.clone();
        image.data.iter_mut().for_each(|value| *value = 255 - *value);
        *page.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
        assert_eq!(page.does("click_when Save").code(), Some("not_there"));
        assert!(page.clicks().is_empty());
    }

    #[test]
    fn what_comes_up_is_told_apart_from_what_was_there_with_its_name() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", Rect::new(200.0, 10.0, 60.0, 20.0));
        page.is_seen();
        open(&page.desktop, &page.frames, &["Save"]);
        assert!(page.does("click_when Save").ran());
        assert_eq!(page.clicks(), [FIRST]);
    }

    /// A panel on the left and a notice on top push the page down and to the right at once.
    #[test]
    fn what_the_page_moves_has_not_come_up() {
        for now in [Rect::new(180.0, 132.0, 120.0, 20.0), Rect::new(60.0, 100.0, 120.0, 20.0), Rect::new(25.0, 65.0, 120.0, 20.0)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.is_seen();
            assert!(page.does("click 40 10").ran());
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[Rect::new(300.0, 160.0, 60.0, 30.0)]);
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON], "{now:?}");
        }
    }

    /// With an edge, and its name in the middle, as buttons have it.
    #[test]
    fn what_gets_bigger_has_not_come_up() {
        let shown = |place: Rect| {
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            image.fill_rect(place, 90, 90, 90);
            image.fill_rect(Rect::new(place.x + 2.0, place.y + 2.0, place.w - 4.0, place.h - 4.0), 230, 230, 230);
            let middle = centre(&place);
            paint_control(&mut image, "Save", Rect::new(middle.x - 14.0, middle.y - 8.0, 28.0, 16.0));
            sleep_ms(2.0);
            Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
        };
        // In the third one its name does not move.
        for (x, y, w, h) in [(20.0, 60.0, 260.0, 20.0), (20.0, 60.0, 120.0, 32.0), (0.0, 54.0, 160.0, 32.0), (100.0, 130.0, 260.0, 40.0)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.ctx.frame = shown(entry(0));
            *page.frames.0.lock().unwrap() = Some(page.ctx.frame.clone());
            assert!(page.does("click 40 10").ran());
            let now = Rect::new(x, y, w, h);
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            *page.frames.0.lock().unwrap() = Some(shown(now));
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON], "{now:?}");
        }
    }

    const PLAIN: Style = Style { fill: 245, ink: 40, edge: (1.0, 150), is_round: false, has_ring: false, has_icon: false };
    const STYLES: [Style; 7] = [
        PLAIN,
        Style { edge: (4.0, 20), ..PLAIN },
        Style { edge: (1.0, 90), is_round: true, ..PLAIN },
        // White letters on a colour, with no edge, and a dark page.
        Style { fill: 90, ink: 255, edge: (0.0, 0), is_round: true, ..PLAIN },
        Style { fill: 20, ink: 235, edge: (1.0, 70), ..PLAIN },
        Style { has_icon: true, ..PLAIN },
        Style { fill: 90, ink: 255, edge: (0.0, 0), is_round: true, has_icon: true, ..PLAIN },
    ];

    impl Page {
        /// The page shows these buttons, and only these.
        fn shows(&mut self, buttons: &[(&str, Rect, Style)]) {
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            self.desktop.controls.lock().unwrap().clear();
            for (name, place, style) in buttons {
                self.desktop.puts("Button", name, *place);
                paint_button(&mut image, name, *place, *style);
            }
            *self.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
        }

        /// Where it finds something new with this name, when the page showed `before` and now shows other buttons.
        fn finds(name: &str, before: &[(&str, Rect, Style)], now: &[(&str, Rect, Style)]) -> Result<Point, String> {
            let mut page = Page::new();
            page.shows(before);
            page.ctx.frame = page.frames.frame();
            page.shows(now);
            let in_front = page.ctx.around.in_front.as_ref().map(|w| w.id);
            page.exec.came_up(name, &page.ctx.frame, in_front, &page.ctx).map(|found| found.at).map_err(|refusal| refusal.code)
        }
    }

    const LEFT: Rect = Rect::new(20.0, 20.0, 100.0, 24.0);
    const RIGHT: Rect = Rect::new(140.0, 20.0, 100.0, 24.0);

    /// A notice pushes the page down and has another button like those of the page. Only the word is different.
    #[test]
    fn a_button_like_the_others_with_another_word_is_new() {
        let down = |place: Rect| Rect { y: place.y + 45.0, ..place };
        for style in STYLES {
            for (name, other) in [("Continue", "Repeated"), ("Sign up", "Sign in"), ("Save as", "Save")] {
                for place in [LEFT, RIGHT] {
                    let found = Page::finds(name, &[(other, place, style)], &[(name, LEFT, style), (other, down(place), style)]);
                    assert_eq!(found, Ok(centre(&LEFT)), "{name} where {other} was, or in its row: {place:?} {style:?}");
                }
            }
        }
    }

    /// The page moves it, and it lights up, gets the keyboard or starts to work in the meantime.
    #[test]
    fn a_button_that_moves_is_the_same_whatever_it_looks_like() {
        let places = [LEFT, RIGHT, Rect::new(20.0, 90.0, 100.0, 24.0), Rect::new(33.0, 61.0, 100.0, 24.0), Rect::new(150.0, 90.0, 140.0, 30.0)];
        for style in STYLES {
            let towards = |from: u8, to: u8| ((u16::from(from) * 2 + u16::from(to)) / 3) as u8;
            let lit = Style { fill: towards(style.fill, style.ink), ..style };
            let off = Style { ink: towards(style.fill, style.ink), ..style };
            for (before, now) in [(style, style), (style, lit), (lit, style), (off, style), (style, Style { has_ring: true, ..style })] {
                for (name, place) in ["Continue", "OK"].into_iter().flat_map(|name| places.map(|place| (name, place))) {
                    let found = Page::finds(name, &[(name, LEFT, before)], &[(name, place, now)]);
                    assert_eq!(found, Err("not_there".into()), "{name} {place:?} {before:?} {now:?}");
                }
            }
        }
    }

    /// Its letters are so faint that nothing stands out: all of it is looked at.
    #[test]
    fn a_button_with_nothing_to_read_is_compared_whole() {
        let faint = Style { ink: PLAIN.fill - 15, ..PLAIN };
        let now = [("Continue", LEFT, faint)];
        assert_eq!(Page::finds("Continue", &[], &now), Ok(centre(&LEFT)));
        for was in [LEFT, RIGHT, Rect::new(33.0, 61.0, 100.0, 24.0)] {
            assert_eq!(Page::finds("Continue", &[("Continue", was, faint)], &now), Err("not_there".into()), "{was:?}");
        }
    }

    /// A list gets one more row, or a bar one more button. It can be any of them, and the last one was there before.
    #[test]
    fn one_more_like_those_that_were_there_is_not_told_apart() {
        let row = |index: usize| Rect::new(200.0, 20.0 + 30.0 * index as f64, 60.0, 20.0);
        let in_a_bar = |index: usize| Rect::new(20.0 + 80.0 * index as f64, 20.0, 60.0, 20.0);
        for place in [row as fn(usize) -> Rect, in_a_bar] {
            let these = |count: usize| (0..count).map(|index| ("Delete", place(index), PLAIN)).collect::<Vec<_>>();
            assert_eq!(Page::finds("Delete", &these(3), &these(4)), Err("not_there".into()), "{:?}", place(3));
        }
    }

    /// The model sees the screen smaller, and there a letter that moves by one pixel of the screen is drawn with other greys.
    #[test]
    fn one_pixel_of_the_screen_does_not_make_it_another_one() {
        let shown = |place: Rect| {
            let mut screen = Bgra::filled(600, 300, 200, 200, 200);
            paint_button(&mut screen, "Continue", place, PLAIN);
            sleep_ms(2.0);
            let mut frame = Frame::from_image(screen.scaled(400, 200), DISPLAY, now_ms());
            frame.original = Some(Arc::new(screen));
            Arc::new(frame)
        };
        let place = |right: f64, down: f64| Rect::new(60.0 + right, 60.0 + down, 90.0, 24.0);
        for (right, down) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (100.0, 0.0), (0.0, 100.0), (100.0, 100.0)] {
            let mut page = Page::new();
            page.ctx.frame = shown(place(0.0, 0.0));
            let now = place(right, down);
            page.desktop.puts("Button", "Continue", Rect::new(now.x / 1.5, now.y / 1.5, now.w / 1.5, now.h / 1.5));
            *page.frames.0.lock().unwrap() = Some(shown(now));
            assert_eq!(page.does("click_when Continue").code(), Some("not_there"), "{right} {down}");
            assert!(page.clicks().is_empty(), "{right} {down}");
        }
    }

    /// Delete, in a menu that closes or in the page, and the button of the dialog that asks whether to do it.
    #[test]
    fn what_was_clicked_can_bring_another_one_with_its_name() {
        for (role, closes) in [("MenuItem", true), ("Button", false)] {
            let mut page = Page::new();
            page.desktop.puts(role, "Delete", entry(0));
            page.is_seen();
            assert!(page.does("click 80 70").ran());
            if closes {
                page.desktop.controls.lock().unwrap().clear();
            }
            page.desktop.puts("Button", "Delete", Rect::new(200.0, 140.0, 80.0, 24.0));
            paint(&page.desktop, &page.frames, &[]);
            let outcome = page.does("click_when Delete");
            assert!(outcome.ran(), "{role}: {outcome:?}");
            assert_eq!(page.clicks(), [FIRST, Point::new(240.0, 152.0)], "{role}");
        }
    }

    /// Many pages make their buttons again whenever something changes. For the system it is another one, and it is the one that was
    /// clicked: in the same place, with a bar that says how far it has got, or a little further down.
    #[test]
    fn a_button_that_the_page_makes_again_was_clicked_already() {
        let is_made_again = |page: &Page, now: Rect, over: &[Rect]| {
            page.desktop.controls.lock().unwrap().clear();
            page.desktop.puts("Text", "Page 2", Rect::new(300.0, 10.0, 60.0, 20.0));
            page.desktop.puts("Button", "Next", now);
            paint(&page.desktop, &page.frames, over);
        };
        let mut at_work = Page::new();
        at_work.desktop.puts("Button", "Next", entry(0));
        at_work.is_seen();
        assert!(at_work.does("click 80 70").ran());
        is_made_again(&at_work, entry(0), &[Rect::new(90.0, 62.0, 40.0, 16.0)]);

        let mut further_down = Page::new();
        assert!(further_down.does("click 40 10").ran());
        further_down.desktop.puts("Button", "Next", entry(0));
        paint(&further_down.desktop, &further_down.frames, &[]);
        assert!(further_down.does("click_when Next").ran());
        is_made_again(&further_down, entry(2), &[]);

        for (mut page, before) in [(at_work, vec![FIRST]), (further_down, vec![BUTTON, FIRST])] {
            assert_eq!(page.does("click_when Next").code(), Some("not_there"), "{before:?}");
            assert_eq!(page.clicks(), before);
        }
    }

    /// What one reply clicked in a menu says nothing of the next one, that opens it again for another entry.
    #[test]
    fn a_menu_that_opens_again_has_the_same_entries() {
        let mut page = Page::new();
        for line in ["click_when Copy", "click_when Paste"] {
            page.desktop.controls.lock().unwrap().clear();
            page.is_seen();
            page.ctx.turn += 1;
            assert!(page.does("click 40 10").ran());
            open(&page.desktop, &page.frames, &["Copy", "Paste"]);
            let outcome = page.does(line);
            assert!(outcome.ran(), "{line}: {outcome:?}");
        }
        assert_eq!(page.clicks(), [BUTTON, FIRST, BUTTON, SECOND]);
    }

    /// The monitor changes its resolution in the meantime. The images cannot be compared any more, and all of it would look new.
    #[test]
    fn nothing_is_clicked_on_a_screen_of_another_size() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", entry(0));
        page.is_seen();
        let seen = page.frames.frame().image.clone();
        sleep_ms(2.0);
        let mut now = Frame::from_image(seen.clone(), DISPLAY, now_ms());
        now.original = Some(Arc::new(seen.scaled(300, 150)));
        *page.frames.0.lock().unwrap() = Some(Arc::new(now));
        let outcome = page.does("click_when Save");
        assert!(page.clicks().is_empty(), "{outcome:?}");
        assert_eq!(outcome.code(), Some("streamStalled"));
    }

    /// Send is clicked, and what comes is an error: a notice on top pushes the page down, and the scroll bar, to the left. It is the
    /// same button, in another place.
    #[test]
    fn what_was_clicked_is_not_clicked_again_when_the_page_moves_it() {
        let send = ("Button", "Send", entry(0));
        let card = [("ListItem", "Report", Rect::new(20.0, 60.0, 200.0, 20.0)), ("Button", "Delete", Rect::new(150.0, 62.0, 60.0, 16.0))];
        let mut again = vec![];
        // What there is, whether the model has seen it, what the same reply does before, and what it waits for.
        for (controls, is_seen, clicks, name) in [
            (&[send][..], true, vec!["click 80 70"], "Send"),
            (&[send][..], true, vec!["click 80 70", "click 330 170"], "Send"),
            (&[send][..], false, vec!["click_when Send"], "Send"),
            (&card[..], true, vec!["click 180 70"], "Report"),
        ] {
            let mut page = Page::new();
            controls.iter().for_each(|(role, name, place)| page.desktop.puts(role, name, *place));
            if is_seen {
                page.is_seen();
            }
            paint(&page.desktop, &page.frames, &[]);
            for line in &clicks {
                let outcome = page.does(line);
                assert!(outcome.ran(), "{line}: {outcome:?}");
            }
            let before = page.clicks();
            for control in page.desktop.controls.lock().unwrap().iter_mut() {
                (control.bounds.x, control.bounds.y) = (control.bounds.x - 8.0, control.bounds.y + 40.0);
            }
            paint(&page.desktop, &page.frames, &[Rect::new(20.0, 50.0, 300.0, 30.0)]);
            let outcome = page.does(&format!("click_when {name}"));
            if outcome.code() != Some("not_there") || page.clicks() != before {
                again.push(format!("{name} after {clicks:?}: {:?}", page.clicks()));
            }
        }
        assert!(again.is_empty(), "{again:#?}");
    }

    /// Accessibility did not answer when it was clicked. What has its name now can be the same one.
    #[test]
    fn what_was_clicked_without_knowing_what_it_was_is_not_told_apart() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Send", entry(0));
        page.is_seen();
        let unknown = std::mem::take(&mut *page.desktop.controls.lock().unwrap());
        assert!(page.does("click 80 70").ran());
        *page.desktop.controls.lock().unwrap() = unknown;
        page.desktop.controls.lock().unwrap()[0].bounds = Rect::new(12.0, 100.0, 120.0, 20.0);
        paint(&page.desktop, &page.frames, &[Rect::new(20.0, 50.0, 300.0, 30.0)]);
        let outcome = page.does("click_when Send");
        assert_eq!(page.clicks(), [FIRST], "{outcome:?}");
        assert_eq!(outcome.code(), Some("not_there"));
    }

    /// Accessibility is ahead of what is painted.
    #[test]
    fn what_cannot_be_seen_yet_has_not_come_up() {
        let mut page = Page::new();
        paint(&page.desktop, &page.frames, &[Rect::new(10.0, 50.0, 200.0, 120.0)]);
        page.desktop.puts("MenuItem", "Save", entry(0));
        assert_eq!(page.does("click_when Save").code(), Some("not_there"));
        assert!(page.clicks().is_empty());
    }

    /// The pages of an installer: each one has a Next button in the same place. The one that was clicked is there until the next
    /// page comes, and it can look like something else in the meantime, or move.
    #[test]
    fn what_was_just_clicked_is_not_what_comes_up() {
        let busy = Rect::new(20.0, 70.0, 120.0, 10.0);
        let mut page = Page::new();
        page.desktop.puts("Button", "Next", entry(0));
        page.is_seen();
        assert!(page.does("click 80 70").ran());
        paint(&page.desktop, &page.frames, &[busy]);
        assert_eq!(page.does("click_when Next").code(), Some("not_there"));
        assert_eq!(page.clicks(), [FIRST]);

        for (now, over) in [(entry(0), busy), (entry(3), Rect::new(20.0, 60.0, 120.0, 40.0))] {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            open(&page.desktop, &page.frames, &["Next"]);
            assert!(page.does("click_when Next").ran());
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[over]);
            assert_eq!(page.does("click_when Next").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON, FIRST], "{now:?}");
        }
    }

    /// Two things of the same dialog, which came up together and stay there. A button can bring something else, so it waits for that as
    /// long as it can.
    #[test]
    fn one_after_the_other() {
        for (role, waits) in [("CheckBox", false), ("RadioButton", false), ("Button", true)] {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            page.desktop.puts(role, "Bold", entry(0));
            page.desktop.puts(role, "Italic", entry(1));
            paint(&page.desktop, &page.frames, &[]);
            assert!(page.does("click_when Bold").ran());
            let start = now_ms();
            let outcome = page.does("click_when Italic");
            let took = now_ms() - start;
            assert!(outcome.ran(), "{role}: {outcome:?}");
            assert_eq!(page.clicks(), [BUTTON, FIRST, SECOND], "{role}");
            assert_eq!(took >= 0.9 * WAIT_MS, waits, "{role}: {took:.0} ms");
        }
    }

    /// Beside Save as there is a Save, over the original. What Save as brings has another one, and it can take a while.
    #[test]
    fn an_entry_of_the_menu_before_is_not_that_of_the_next_one() {
        let next = Rect::new(200.0, 130.0, 120.0, 20.0);
        let after = |role: &'static str, comes_up: bool| {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            page.desktop.puts(role, "Save as", entry(0));
            page.desktop.puts(role, "Save", entry(1));
            paint(&page.desktop, &page.frames, &[]);
            assert!(page.does("click_when Save as").ran());
            let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
            let coming = std::thread::spawn(move || {
                sleep_ms(400.0);
                if comes_up {
                    desktop.puts(role, "Save", next);
                    paint(&desktop, &frames, &[]);
                }
            });
            let outcome = page.does("click_when Save");
            coming.join().unwrap();
            (outcome.code().map(str::to_string), page.clicks()[2..].to_vec())
        };
        // One entry of a menu brings something else than the others. With a button it cannot tell which one it is.
        let told = [("MenuItem", true), ("MenuItem", false), ("Button", true)].map(|(role, comes_up)| after(role, comes_up));
        let refused = |code: &str| (Some(code.to_string()), vec![]);
        assert_eq!(told, [(None, vec![centre(&next)]), refused("not_there"), refused("not_alone")]);
    }

    /// The button lights up at once, or the whole row of a list, and what it brings takes its time.
    #[test]
    fn it_waits_while_only_what_was_clicked_has_changed() {
        let lit = Rect::new(0.0, 5.0, 400.0, 13.0);
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let menu = std::thread::spawn(move || {
            paint(&desktop, &frames, &[lit]);
            sleep_ms(900.0);
            open(&desktop, &frames, &["Continue"]);
        });
        let outcome = page.does("click_when Continue");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, FIRST]);
        menu.join().unwrap();
        // Something else came up: there is no more to wait for.
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        open(&page.desktop, &page.frames, &["Open", "Print"]);
        let start = now_ms();
        assert_eq!(page.does("click_when Continue").code(), Some("not_there"));
        assert!(now_ms() - start < 900.0, "{} ms", now_ms() - start);
    }

    /// Safari paints a button, and up to a second later accessibility says where it is.
    #[test]
    fn on_a_mac_it_waits_for_a_tree_that_is_behind_the_image() {
        let told = [Os::Mac, Os::Windows].map(|os| {
            let mut page = Page::new();
            page.exec.os = os;
            assert!(page.does("click 40 10").ran());
            let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
            let button = std::thread::spawn(move || {
                paint(&desktop, &frames, &[Rect::new(0.0, 5.0, 400.0, 13.0)]);
                sleep_ms(350.0);
                open(&FakeDesktop::notepad(7), &frames, &["December"]);
                sleep_ms(900.0);
                desktop.puts("MenuItem", "December", entry(0));
            });
            let outcome = page.does("click_when December");
            let clicks = page.clicks();
            button.join().unwrap();
            (outcome.code().map(str::to_string), clicks)
        });
        assert_eq!(told, [(None, vec![BUTTON, FIRST]), (Some("not_there".into()), vec![BUTTON])]);
    }

    /// While it goes on asking, what it waits for comes up at last, and it takes a moment to be in its place.
    #[test]
    fn what_comes_up_while_it_asks_again_has_to_be_at_rest() {
        let mut page = Page::new();
        page.exec.os = Os::Mac;
        assert!(page.does("click 40 10").ran());
        // The other fake capture says that everything is at rest, always.
        page.goes_quiet(0.0);
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let panel = Rect::new(200.0, 60.0, 150.0, 80.0);
        let place = |step: i32| Rect::new(20.0, 60.0 + 24.0 * f64::from(step), 120.0, 20.0);
        let menu = std::thread::spawn(move || {
            paint(&desktop, &frames, &[panel]);
            sleep_ms(450.0);
            desktop.puts("MenuItem", "December", place(0));
            for step in 0..=4 {
                desktop.controls.lock().unwrap()[0].bounds = place(step);
                paint(&desktop, &frames, &[panel]);
                sleep_ms(60.0);
            }
        });
        let outcome = page.does("click_when December");
        menu.join().unwrap();
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, centre(&place(4))]);
    }

    /// Seen on a Mac: no more images came for a second and a half, and the button was on the screen by then.
    #[test]
    fn what_came_up_while_the_capture_said_nothing_is_found_when_it_goes_on() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        page.goes_quiet(WAIT_MS + 300.0);
        open(&page.desktop, &page.frames, &["December"]);
        let outcome = page.does("click_when December");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, FIRST]);
        // For the log.
        let (silent_for, has_ended) = page.exec.silence.unwrap();
        assert!(has_ended && silent_for >= WAIT_MS, "{silent_for} ms");
        page.does("click 300 170");
        assert_eq!(page.exec.silence, None);
    }

    /// As any other command, it does not know what there is without an image, and there is another one in a moment.
    #[test]
    fn an_image_that_is_lost_while_it_looks_is_waited_for() {
        let starts_again = |looks: usize| {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &["December"]);
            page.exec.frames = Arc::new(Closing { frames: page.frames.clone(), looks: (looks, 1), looked: AtomicUsize::new(0) });
            let outcome = page.does("click_when December");
            assert!(outcome.ran(), "lost after {looks} looks: {outcome:?}");
            assert_eq!(page.clicks(), [FIRST], "lost after {looks} looks");
            page.exec.started_again
        };
        let again: usize = std::thread::scope(|scope| {
            let parts: Vec<_> = (0..6).map(|part| scope.spawn(move || (part..48).step_by(6).filter(|looks| starts_again(*looks)).count())).collect();
            parts.into_iter().map(|part| part.join().unwrap()).sum()
        });
        assert!(again > 0);
    }

    /// The first image after that can be of a menu on its way to its place.
    #[test]
    fn what_is_still_moving_when_the_capture_goes_on_has_to_be_at_rest() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        page.goes_quiet(WAIT_MS + 300.0);
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let place = |step: i32| Rect::new(20.0, 60.0 + 24.0 * f64::from(step), 120.0, 20.0);
        let menu = std::thread::spawn(move || {
            sleep_ms(WAIT_MS + 260.0);
            desktop.puts("MenuItem", "December", place(0));
            for step in 0..=4 {
                desktop.controls.lock().unwrap()[0].bounds = place(step);
                paint(&desktop, &frames, &[]);
                sleep_ms(90.0);
            }
        });
        let outcome = page.does("click_when December");
        menu.join().unwrap();
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, centre(&place(4))]);
    }

    /// There is nothing to wait for if what is on the last image says no already.
    #[test]
    fn only_what_is_missing_can_come_with_the_next_image() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        open(&page.desktop, &page.frames, &["Open", "Copy", "Open"]);
        page.goes_quiet(60_000.0);
        let start = now_ms();
        assert_eq!(page.does("click_when Open").code(), Some("not_alone"));
        assert!(now_ms() - start < 1_500.0, "{} ms", now_ms() - start);
        assert_eq!(page.exec.silence, None);
    }

    /// A page that never rests, on a Mac, with a capture that keeps up and with one that does not.
    fn on_a_page_that_never_rests(every: f64) {
        let mut page = Page::new();
        page.exec.os = Os::Mac;
        assert!(page.does("click 40 10").ran());
        page.exec.frames = Arc::new(Slow { frames: page.frames.clone(), every });
        let start = now_ms();
        // Without a limit it would never end.
        page.exec.check_user = Box::new(move || if now_ms() < start + 9_000.0 { Ok(()) } else { Err(Rejection::TakeoverKey.into()) });
        let (desktop, frames) = (Arc::downgrade(&page.desktop), page.frames.clone());
        let painter = std::thread::spawn(move || {
            for step in 0.. {
                let Some(desktop) = desktop.upgrade() else { return };
                paint(&desktop, &frames, &[Rect::new(40.0 * f64::from(step % 9), 60.0, 60.0, 80.0)]);
                drop(desktop);
                sleep_ms(80.0);
            }
        });
        assert_eq!(page.does("click_when December").code(), Some("not_there"));
        let took = now_ms() - start;
        assert!(took < 8_000.0, "{took} ms");
        assert_eq!(page.clicks(), [BUTTON]);
        drop(page);
        painter.join().unwrap();
    }

    #[test]
    fn it_does_not_wait_for_ever_for_a_page_that_never_rests() {
        on_a_page_that_never_rests(1.0);
    }

    #[test]
    fn it_does_not_wait_for_ever_for_a_slow_capture() {
        on_a_page_that_never_rests(400.0);
    }

    /// What it has not seen is not clicked, whatever accessibility says. And it does not wait for ever.
    #[test]
    fn nothing_is_clicked_while_the_capture_says_nothing() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        page.goes_quiet(60_000.0);
        open(&page.desktop, &page.frames, &["December"]);
        let start = now_ms();
        assert_eq!(page.does("click_when December").code(), Some("not_there"));
        assert!(now_ms() - start < WAIT_MS + 1_500.0, "{} ms", now_ms() - start);
        assert_eq!(page.clicks(), [BUTTON]);
        assert!(page.exec.silence.is_some_and(|(_, has_ended)| !has_ended));
    }

    /// The capture goes on, and the screen is as it was, or only a clock is not: there is no more to wait for.
    #[test]
    fn it_ends_as_soon_as_the_capture_says_that_nothing_has_come_up() {
        for clock in [None, Some(Rect::new(380.0, 0.0, 12.0, 6.0))] {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            page.goes_quiet(WAIT_MS + 300.0);
            if let Some(clock) = clock {
                paint(&page.desktop, &page.frames, &[clock]);
            }
            let start = now_ms();
            assert_eq!(page.does("click_when December").code(), Some("not_there"));
            let took = now_ms() - start;
            assert!((WAIT_MS + 290.0..WAIT_MS + 800.0).contains(&took), "{clock:?}: {took} ms");
        }
    }

    /// Esc, or the mouse, while it waits for the capture.
    #[test]
    fn the_user_ends_the_wait_for_the_capture() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        page.goes_quiet(WAIT_MS + 900.0);
        open(&page.desktop, &page.frames, &["December"]);
        let stop = now_ms() + WAIT_MS + 200.0;
        page.exec.check_user = Box::new(move || if now_ms() < stop { Ok(()) } else { Err(Rejection::TakeoverKey.into()) });
        assert_eq!(page.does("click_when December").code(), Some("takeoverKey"));
        assert!(now_ms() < stop + 400.0, "{} ms", now_ms() - stop);
        assert_eq!(page.clicks(), [BUTTON]);
    }

    #[test]
    fn it_has_to_work_and_to_be_in_sight() {
        let mut off = Page::new();
        open(&off.desktop, &off.frames, &["Next"]);
        off.desktop.controls.lock().unwrap()[0].is_enabled = false;
        assert_eq!(off.does("click_when Next").code(), Some("not_there"));

        let mut heading = Page::new();
        heading.desktop.puts("Text", "Next", entry(0));
        paint(&heading.desktop, &heading.frames, &[]);
        assert_eq!(heading.does("click_when Next").code(), Some("not_there"));

        let mut covered = Page::new();
        open(&covered.desktop, &covered.frames, &["Next"]);
        covered.desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0));
        assert_eq!(covered.does("click_when Next").code(), Some("covered"));

        // On the monitor below, that the model has not seen: the window takes up both.
        let mut away = Page::new();
        away.desktop.windows.lock().unwrap()[0].bounds = Rect::new(0.0, 0.0, 400.0, 600.0);
        (away.ctx.windows, away.ctx.around.in_front) = (Arc::new(away.desktop.windows()), away.desktop.front_window());
        away.desktop.puts("Button", "Next", Rect::new(20.0, 400.0, 120.0, 20.0));
        paint(&away.desktop, &away.frames, &[entry(0)]);
        assert_eq!(away.does("click_when Next").code(), Some("covered"));

        for page in [off, heading, covered, away] {
            assert!(page.clicks().is_empty());
        }
        // One that has no place is not another one with that name.
        let mut nowhere = Page::new();
        nowhere.desktop.puts("Button", "Next", Rect::new(-1.0, -1.0, 0.0, 0.0));
        open(&nowhere.desktop, &nowhere.frames, &["Next"]);
        assert!(nowhere.does("click_when Next").ran());
        assert_eq!(nowhere.clicks(), [FIRST]);
    }

    /// The capsule steps aside, as for any other click.
    #[test]
    fn the_capsule_does_not_cover_it() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Next"]);
        let over = WindowStamp { id: 9, pid: 1, bounds: entry(0), is_own: true, layer: 1 };
        page.desktop.windows.lock().unwrap().insert(0, over);
        let in_front = page.ctx.around.in_front.as_ref().map(|w| w.id);
        let found = page.exec.came_up("Next", &page.ctx.frame, in_front, &page.ctx).map(|found| found.at);
        assert!(found.as_ref().is_ok_and(|at| *at == FIRST), "{found:?}");
    }

    /// An open folder of a tree takes up all that is in it, and the card of a list, its buttons: in the middle there can be another
    /// one, with another name.
    #[test]
    fn it_does_not_click_another_control_that_is_in_the_middle() {
        let (folder, card) = (("TreeItem", "Photos", Rect::new(20.0, 60.0, 120.0, 68.0)), ("ListItem", "Report", Rect::new(20.0, 60.0, 200.0, 40.0)));
        let middle = Rect::new(90.0, 70.0, 60.0, 20.0);
        let mut wrong = vec![];
        for ((role, name, place), inner, is_clicked) in [
            (folder, vec![("TreeItem", "Summer", Rect::new(30.0, 84.0, 110.0, 20.0)), ("TreeItem", "Winter", Rect::new(30.0, 108.0, 110.0, 20.0))], false),
            (card, vec![("Button", "Delete", middle)], false),
            (card, vec![("Button", "Delete", Rect::new(180.0, 62.0, 36.0, 12.0))], true),
            // What is written in it is part of it.
            (card, vec![("Text", "Today", middle)], true),
            (card, vec![("AXStaticText", "Today", middle)], true),
            // It clicks the link that is in it with the same name, and not what covers that link.
            (card, vec![("Hyperlink", "Report", middle)], true),
            (card, vec![("Hyperlink", "Report", middle), ("Pane", "Moved", Rect::new(80.0, 66.0, 80.0, 28.0))], false),
        ] {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            page.desktop.puts(role, name, place);
            inner.iter().for_each(|(role, name, place)| page.desktop.puts(role, name, *place));
            paint(&page.desktop, &page.frames, &[]);
            let outcome = page.does(&format!("click_when {name}"));
            let expected = if is_clicked { vec![BUTTON, centre(&place)] } else { vec![BUTTON] };
            if outcome.code() != (!is_clicked).then_some("covered") || page.clicks() != expected {
                wrong.push(format!("{name} with {inner:?}: {outcome:?}, and it clicked {:?}", page.exec.clicked));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A browser answers at once with a guess of what is at a point, from where each thing is, and asks its page. What that one says is
    /// for the next question: the text in the button, or what is over it. The more it guesses, the longer the page takes.
    #[test]
    fn what_a_browser_guesses_is_not_what_is_there() {
        type Things = [(&'static str, &'static str, Rect)];
        let written = Rect::new(60.0, 64.0, 40.0, 12.0);
        let button: &Things = &[("Button", "Next", entry(0)), ("Text", "Next", written)];
        let dialog: &Things = &[("Hyperlink", "News", Rect::new(0.0, 50.0, 300.0, 60.0)), ("Button", "Next", entry(0)), ("Text", "Next", written)];
        let covered: &Things = &[("Button", "Next", entry(0)), ("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0))];
        let card: &Things = &[("ListItem", "Next", Rect::new(20.0, 60.0, 200.0, 40.0)), ("Button", "Delete", Rect::new(90.0, 70.0, 60.0, 20.0))];
        let mut wrong = vec![];
        for (what, things, guess, times, code) in [
            ("the button, without what is written in it", button, "Button-0", 1, None),
            ("the same, for longer", button, "Button-0", 2, None),
            ("what is behind the dialog", dialog, "Hyperlink-0", 1, None),
            ("the same, for longer", dialog, "Hyperlink-0", 3, None),
            // Some pages never say it.
            ("the same, always", dialog, "Hyperlink-0", 99, Some("covered")),
            ("the button, and something covers it", covered, "Button-0", 1, Some("covered")),
            ("the same, until it is about to be clicked", covered, "Button-0", 2, Some("stale")),
            ("the card, and there is another button in it", card, "ListItem-0", 1, Some("covered")),
            ("the same, until it is about to be clicked", card, "ListItem-0", 2, Some("stale")),
        ] {
            let mut page = Page::new();
            things.iter().for_each(|(role, name, place)| page.desktop.puts(role, name, *place));
            paint(&page.desktop, &page.frames, &[]);
            *page.desktop.guesses.lock().unwrap() = vec![guess.into(); times];
            let outcome = page.does("click_when Next");
            let clicks = if code.is_none() { vec![FIRST] } else { vec![] };
            if outcome.code() != code || page.clicks() != clicks {
                wrong.push(format!("{what}, {times} times: {outcome:?}, and it clicked at {:?}", page.clicks()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// So it is known again, and the model is told what it clicked by the name that it asked for, not by what is written in it.
    #[test]
    fn what_it_has_clicked_is_called_by_its_name() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Send", entry(0));
        page.desktop.puts("Text", ">>", Rect::new(74.0, 64.0, 12.0, 12.0));
        paint(&page.desktop, &page.frames, &[]);
        assert!(page.does("click_when Send").ran());
        assert_eq!(page.exec.clicked.as_deref(), Some("Send"));
    }

    /// All of this is time before the click. It is asked when it finds it, once more for what the page says and, as for any click,
    /// just before it goes out.
    #[test]
    fn a_page_that_has_said_it_is_not_asked_any_more() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Next", entry(0));
        paint(&page.desktop, &page.frames, &[]);
        page.desktop.is_browser.store(true, Ordering::SeqCst);
        *page.desktop.guesses.lock().unwrap() = vec!["Button-0".into(); 10];
        assert!(page.does("click_when Next").ran());
        assert_eq!(page.desktop.guesses.lock().unwrap().len(), 7);
    }

    /// The page takes it to another place while it is asked. Nothing has been sent, so it is looked for again where it is now.
    #[test]
    fn what_moves_while_the_page_is_asked_is_looked_for_again() {
        let mut page = Page::new();
        page.goes_quiet(0.0);
        open(&page.desktop, &page.frames, &["Rename", "Delete"]);
        *page.desktop.guesses.lock().unwrap() = vec!["MenuItem-0".into()];
        let (desktop, frames, has_moved) = (page.desktop.clone(), page.frames.clone(), AtomicBool::new(false));
        page.exec.check_user = Box::new(move || {
            if desktop.guesses.lock().unwrap().is_empty() && !has_moved.swap(true, Ordering::SeqCst) {
                change_places(&desktop);
                paint(&desktop, &frames, &[]);
            }
            Ok(())
        });
        let outcome = page.does("click_when Rename");
        assert!(outcome.ran(), "{outcome:?}");
        // For the log: why it had to look again.
        assert_eq!((page.clicks(), page.exec.looked_again.map(|refusal| refusal.code)), (vec![SECOND], Some(COVERED.into())));
    }

    /// Esc, or the mouse, while the page does not say it.
    #[test]
    fn the_user_ends_the_wait_for_the_page() {
        let mut page = Page::new();
        page.desktop.puts("Hyperlink", "News", Rect::new(0.0, 50.0, 300.0, 60.0));
        page.desktop.puts("Button", "Next", entry(0));
        paint(&page.desktop, &page.frames, &[]);
        *page.desktop.guesses.lock().unwrap() = vec!["Hyperlink-0".into(); 99];
        let desktop = page.desktop.clone();
        let is_stopped = move || desktop.guesses.lock().unwrap().len() <= 97;
        page.exec.check_user = Box::new(move || if is_stopped() { Err(Rejection::TakeoverKey.into()) } else { Ok(()) });
        assert_eq!(page.does("click_when Next").code(), Some("takeoverKey"));
        assert_eq!((page.desktop.guesses.lock().unwrap().len(), page.clicks()), (97, vec![]));
    }

    /// The screen changes when the click is about to go out, this many times.
    struct Late {
        sent: Recorder,
        desktop: Arc<FakeDesktop>,
        frames: Arc<Frames>,
        /// Each command asks once for the keys that are held. From the second time on, it is the click of a `click_when`.
        asked: AtomicUsize,
        times: usize,
        change: fn(&Arc<FakeDesktop>, &Arc<Frames>),
    }

    impl Late {
        fn put_in(page: &mut Page, times: usize, change: fn(&Arc<FakeDesktop>, &Arc<Frames>)) -> Arc<Late> {
            let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
            let sink = Arc::new(Late { sent: Recorder::default(), desktop, frames, asked: AtomicUsize::new(0), times, change });
            page.exec.sink = sink.clone();
            sink
        }

        fn clicks(&self) -> Vec<Point> {
            let at = |action: &InputAction| if let InputAction::Click(at, 1) = action { Some(*at) } else { None };
            self.sent.0.lock().unwrap().iter().filter_map(at).collect()
        }
    }

    impl InputSink for Late {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            self.sent.perform(action)
        }

        fn keys_held(&self) -> bool {
            if (1..=self.times).contains(&self.asked.fetch_add(1, Ordering::SeqCst)) {
                (self.change)(&self.desktop, &self.frames);
            }
            false
        }
    }

    fn change_places(desktop: &FakeDesktop) {
        let mut controls = desktop.controls.lock().unwrap();
        (controls[0].bounds, controls[1].bounds) = (controls[1].bounds, controls[0].bounds);
    }

    /// Between finding it and clicking it, a page that is still loading moves it. There is no new image yet, but accessibility
    /// knows it already.
    #[test]
    fn what_it_clicks_is_still_what_it_found() {
        let changes: [(&str, fn(&Arc<FakeDesktop>, &Arc<Frames>)); 3] = [
            ("they change places", |desktop, _| change_places(desktop)),
            ("it closes", |desktop, _| desktop.controls.lock().unwrap().clear()),
            ("something covers it", |desktop, _| desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0))),
        ];
        let mut wrong = vec![];
        for (what, change) in changes {
            let mut page = Page::new();
            let sink = Late::put_in(&mut page, 1, change);
            open(&page.desktop, &page.frames, &["Rename", "Delete"]);
            let outcome = page.does("click_when Rename");
            let sent = sink.sent.0.lock().unwrap().len();
            if outcome.code() != Some("stale") || sent > 0 {
                wrong.push(format!("{what}: {outcome:?}, and it clicked {:?}", page.exec.clicked));
            }
            // The next click is for whatever is there.
            let next = page.does("click 300 170");
            assert!(next.ran(), "{what}: {next:?}");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// It is the same button, and by then something else is written in it.
    #[test]
    fn a_button_that_says_another_thing_by_then_is_not_clicked() {
        const WRITTEN: Rect = Rect::new(60.0, 64.0, 40.0, 12.0);
        let mut page = Page::new();
        let sink = Late::put_in(&mut page, 1, |desktop, _| {
            desktop.puts("Text", "Delete", WRITTEN);
            desktop.controls.lock().unwrap().remove(1);
        });
        page.desktop.puts("Button", "Archive", entry(0));
        page.desktop.puts("Text", "Archive", WRITTEN);
        paint(&page.desktop, &page.frames, &[]);
        let outcome = page.does("click_when Archive");
        assert_eq!((outcome.code(), sink.clicks()), (Some("stale"), vec![]));
    }

    /// The same, and it can be seen already. Nothing has been sent, so it is looked for again where it is now, and only once.
    #[test]
    fn what_has_moved_by_then_is_looked_for_again() {
        type Change = fn(&Arc<FakeDesktop>, &Arc<Frames>);
        let changes: [(&str, usize, Change, Option<&str>); 5] = [
            ("they change places", 1, |desktop, frames| {
                change_places(desktop);
                paint(desktop, frames, &[]);
            }, None),
            ("they change places all the time", 9, |desktop, frames| {
                change_places(desktop);
                paint(desktop, frames, &[]);
            }, Some("stale")),
            ("it closes", 1, |desktop, frames| {
                desktop.controls.lock().unwrap().clear();
                paint(desktop, frames, &[]);
            }, Some("stale")),
            ("something covers it", 1, |desktop, frames| {
                let cookies = Rect::new(60.0, 40.0, 200.0, 100.0);
                desktop.puts("Pane", "Cookies", cookies);
                paint(desktop, frames, &[cookies]);
            }, Some("covered")),
            // That is no change of the page: the model has to know of it.
            ("a notice of another app passes over it", 1, |desktop, frames| {
                desktop.windows.lock().unwrap().insert(0, WindowStamp { id: 9, pid: 9, bounds: DISPLAY, is_own: false, layer: 3 });
                paint(desktop, frames, &[]);
                let desktop = desktop.clone();
                std::thread::spawn(move || {
                    sleep_ms(60.0);
                    desktop.windows.lock().unwrap().retain(|w| w.id != 9);
                });
            }, Some("window_changed")),
        ];
        let mut wrong = vec![];
        for (what, times, change, code) in changes {
            let mut page = Page::new();
            page.goes_quiet(0.0);
            let sink = Late::put_in(&mut page, times, change);
            open(&page.desktop, &page.frames, &["Rename", "Delete"]);
            let outcome = page.does("click_when Rename");
            let clicks = if code.is_none() { vec![SECOND] } else { vec![] };
            // For the log: it was refused before, and not for the image but for what accessibility said.
            let looked_again = (code != Some("window_changed")).then_some(("stale", None));
            let first = page.exec.looked_again.as_ref().map(|refusal| (&*refusal.code, refusal.changed));
            if outcome.code() != code || sink.clicks() != clicks || first != looked_again {
                wrong.push(format!("{what}: {outcome:?}, it clicked at {:?}, and before that, {first:?}", sink.clicks()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// And by then it has to be at rest.
    #[test]
    fn what_goes_on_moving_is_not_clicked_on_its_way() {
        let mut page = Page::new();
        // The other fake capture says that everything is at rest, always.
        page.goes_quiet(0.0);
        let sink = Late::put_in(&mut page, 1, |desktop, frames| {
            let (desktop, frames) = (desktop.clone(), frames.clone());
            let step = move |step: i32| {
                desktop.controls.lock().unwrap()[0].bounds = Rect::new(20.0, 60.0 + 24.0 * f64::from(step), 120.0, 20.0);
                paint(&desktop, &frames, &[]);
                sleep_ms(60.0);
            };
            step(1);
            std::thread::spawn(move || (2..=4).for_each(step));
        });
        open(&page.desktop, &page.frames, &["Rename"]);
        let outcome = page.does("click_when Rename");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(sink.clicks(), [Point::new(80.0, 166.0)]);
    }

    /// Of two buttons of a dialog, the second one can be what the first one brings, with the same name. If what it finds the second
    /// time could be the one that was there, it is not clicked: this time it has not waited for the other one.
    #[test]
    fn what_could_have_been_there_before_is_not_clicked_instead() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Bold", entry(0));
        page.desktop.puts("Button", "Italic", entry(1));
        paint(&page.desktop, &page.frames, &[]);
        assert!(page.does("click_when Bold").ran());
        // With this over it, it is another one.
        paint(&page.desktop, &page.frames, &[Rect::new(50.0, 86.0, 60.0, 12.0)]);
        let sink = Late::put_in(&mut page, 1, |desktop, frames| paint(desktop, frames, &[]));
        let outcome = page.does("click_when Italic");
        assert_eq!((outcome.code(), sink.clicks()), (Some("stale"), vec![]));
        // For the log: how much had changed at the target.
        let first = page.exec.looked_again.clone();
        assert!(first.as_ref().and_then(|refusal| refusal.changed).is_some_and(|changed| changed > 0.1), "{first:?}");
        page.does("click 300 170");
        assert_eq!(page.exec.looked_again, None);
    }

    #[test]
    fn a_window_that_the_model_has_not_seen_is_left_alone() {
        // A dialog comes to the front.
        let mut dialog = Page::new();
        open(&dialog.desktop, &dialog.frames, &["Delete"]);
        dialog.desktop.bring(5, 7, "notepad", Rect::new(10.0, 40.0, 200.0, 120.0));
        assert_eq!(dialog.does("click_when Delete").code(), Some("window_changed"));

        // Another app shows a notice over the window, and the keyboard stays where it was.
        let mut notice = Page::new();
        open(&notice.desktop, &notice.frames, &["Delete"]);
        notice.above(8, 3);
        assert_eq!(notice.does("click_when Delete").code(), Some("covered"));

        for page in [dialog, notice] {
            assert!(page.clicks().is_empty());
        }
    }

    /// The menus of Windows are windows too. They belong to the one that opens them.
    #[test]
    fn a_menu_belongs_to_the_window_that_opens_it() {
        // Windows knows some of them by their kind. The ones of a browser are like any other window, but they do not take the
        // keyboard.
        for layer in [3, 0] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &["Open", "Rename"]);
            page.above(7, layer);
            let outcome = page.does("click_when Rename");
            assert!(outcome.ran(), "{layer}: {outcome:?}");
            assert_eq!(page.clicks(), [SECOND]);
        }
    }

    /// A browser asks whether to keep a password: the page can have a button with the same name.
    #[test]
    fn what_an_app_shows_over_its_window_is_not_a_menu() {
        let mut notice = Page::new();
        notice.desktop.puts("Button", "Save", entry(0));
        paint(&notice.desktop, &notice.frames, &[]);
        notice.above(7, 0);
        assert_eq!(notice.does("click_when Save").code(), Some("covered"));

        // Another window of the app, with its own menu, that was there when the model looked.
        let mut other = Page::new();
        other.above(7, 0);
        (other.ctx.windows, other.ctx.around.in_front) = (Arc::new(other.desktop.windows()), other.desktop.front_window());
        open(&other.desktop, &other.frames, &["Save"]);
        assert_eq!(other.does("click_when Save").code(), Some("covered"));

        for page in [notice, other] {
            assert!(page.clicks().is_empty());
        }
    }

    /// On a Mac some windows of the system are over everything and can be seen through: the one of the Dock can take up the whole
    /// screen. What really is at a point is told there by accessibility.
    #[test]
    fn what_can_be_seen_through_does_not_cover_it_on_a_mac() {
        // What comes up, the windows over the one of the app (whose they are and in which layer) and what is at the point.
        for (role, over, on_top, is_clicked) in [
            ("AXButton", vec![(9, 20)], None, true),
            ("AXMenuItem", vec![(9, 20), (7, MENU_LAYER)], None, true),
            // The Dock itself, or a panel that the app has over its window.
            ("AXButton", vec![(9, 20)], Some("AXDockItem"), false),
            ("AXButton", vec![(7, 3)], Some("AXGroup"), false),
            // A window or a menu of another app, and another window of this one.
            ("AXButton", vec![(8, 0)], None, false),
            ("AXButton", vec![(8, MENU_LAYER)], None, false),
            ("AXButton", vec![(7, 0)], None, false),
        ] {
            let mut page = Page::new();
            page.exec.os = Os::Mac;
            page.desktop.puts(role, "Rename", entry(0));
            paint(&page.desktop, &page.frames, &[]);
            for (index, (pid, layer)) in over.iter().enumerate() {
                let window = WindowStamp { id: 5 + index as u64, pid: *pid, bounds: DISPLAY, is_own: false, layer: *layer };
                page.desktop.windows.lock().unwrap().insert(0, window);
            }
            *page.desktop.keyboard_on.lock().unwrap() = Some(1);
            if let Some(role) = on_top {
                page.desktop.puts(role, "", Rect::new(60.0, 40.0, 200.0, 100.0));
            }
            let outcome = page.does("click_when Rename");
            assert_eq!(outcome.code(), (!is_clicked).then_some("covered"), "{role} {over:?} {on_top:?}: {outcome:?}");
            assert_eq!(page.clicks(), if is_clicked { vec![FIRST] } else { vec![] }, "{role} {over:?} {on_top:?}");
        }
    }

    #[test]
    fn nothing_is_typed_after_it_without_a_new_image() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        for line in ["type notes", "key return"] {
            let outcome = page.does(line);
            assert_eq!(outcome.code(), Some("unseen"), "{line}");
            assert_eq!(outcome.for_model(), "not done: you have not seen what click_when opened; look at the new image before you write");
        }
        // It clicks on something that it did see, and writes there.
        assert!(page.does("click 300 100").ran());
        assert!(page.does("type notes").ran());
        // With another image, it has seen it.
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        (page.ctx.turn, page.ctx.frame) = (2, page.frames.frame());
        assert!(page.does("type notes").ran());
    }

    /// Since the image that the model has, the page is another one or there is one more window. A text is held back for that after any
    /// click, and this one is no different.
    #[test]
    fn nothing_is_typed_on_a_screen_that_the_model_has_not_seen() {
        let types_after = |first: &str, is_another_page: bool| {
            let mut page = Page::new();
            page.desktop.puts("MenuItem", "New", entry(0));
            // All of it is different but for the place of the second click.
            let another = [Rect::new(0.0, 90.0, 260.0, 110.0), Rect::new(180.0, 0.0, 220.0, 60.0)];
            paint(&page.desktop, &page.frames, if is_another_page { &another } else { &[] });
            if !is_another_page {
                page.above(7, 3);
            }
            for line in [first, "click 330 120"] {
                let outcome = page.does(line);
                assert!(outcome.ran(), "{line}: {outcome:?}");
            }
            page.does("type hello").code().map(str::to_string)
        };
        let after = [true, false].map(|is_another_page| ["click 20 20", "click_when New"].map(|first| types_after(first, is_another_page)));
        assert_eq!(after, ["stale", "window_changed"].map(|code| [Some(code.to_string()), Some(code.to_string())]));
    }

    #[test]
    fn the_apps_that_are_off_limits_stay_so() {
        let mut page = Page::new();
        page.desktop.bring(1, 9, "keepassxc", DISPLAY);
        (page.ctx.front, page.ctx.windows) = (Some(9), Arc::new(page.desktop.windows()));
        open(&page.desktop, &page.frames, &["Copy password"]);
        // Nor does it say whether there is something with that name.
        for name in ["Copy password", "Delete"] {
            assert_eq!(page.does(&format!("click_when {name}")).code(), Some("blocked_app"), "{name}");
        }
        assert!(page.clicks().is_empty());
    }
}
