//! The screen of the phone, as if it was the only monitor of a computer. One picture is asked for after another, and before one is kept
//! anywhere, what must not be seen is out of it.
//!
//! The core takes for good an image of some time after what it did. In a phone that time is not always the same: a gesture is done a
//! quarter of a second later, and a change of page takes eight tenths. So here it is looked at: until the phone has said that it is done
//! and the screen is still, no image counts as one of afterwards. An app that opens takes longer, and until it is there and there is
//! something in it there is no image at all: with one of the page of before, or with an empty one, a request would be wasted.

use std::collections::HashSet;
use std::sync::Arc;

use super::hands::{Asked, COMES_MS, DONE_MS, HOME, Hands, Moment, OLD_MS};
use super::link::{Link, Look, Shot};
use super::{AWAY_MS, SETTLE_MS, guard, is_own, jpeg};
use crate::core::capture::{Capture, Shared, Trouble};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::motion::{BUCKET_MS, Motion};
use crate::core::screen::{Bgra, Eye, Frame, FrameSource, SIGNATURE_COLUMNS, SIGNATURE_ROWS, changed_cells};
use crate::core::screens::Monitor;

/// The only monitor.
pub const MONITOR: &str = "phone";

/// How long it goes on asking after the last time that somebody looked.
const IDLE_CLOSE_MS: f64 = 15_000.0;
/// The first one that asks for an image when there is none only waits this long: the core can have everything else held meanwhile, and a stop with it.
const GLANCE_MS: f64 = 100.0;
/// Whoever looks this soon after a gesture does not want to see what it does, but to go on: to write in the field that was touched.
const AT_ONCE_MS: f64 = 200.0;
/// From when a picture is asked for until the next one is: when somebody waits for it, and when nobody does or the phone gives none.
const SOON_MS: f64 = 40.0;
const CALM_MS: f64 = 100.0;
/// What a gesture has changed is still when the pictures are the same for this long.
const STILL_MS: f64 = 120.0;
/// And if nothing has changed this long after it was asked for, it is not going to.
const BEGINS_MS: f64 = 450.0;
/// The same, once an app that was opened is there: what it has inside comes a bit later.
const OPENED_MS: f64 = 300.0;
/// This long after it is there, whoever wants an image gets the one that there is.
const FADES_MS: f64 = 600.0;
/// With a link, the app shows first the page that it had, and this long after it is there it goes where the link leads, or a bit later.
const LEADS_MS: f64 = 1_000.0;
/// Until it is there, iOS shows an empty page in its place. This long after it is in front, empty is how it is.
const EMPTY_MS: f64 = 2_000.0;
/// And this long after the phone has said that it has opened one, it is taken as it is, in front or not, empty or not. The ones that were
/// closed took up to 3.7 s to come, and some still had nothing for 1.2 s more. The core waits for some six, and then the task ends.
const NEVER_COMES_MS: f64 = 5_000.0;
/// The menu of a field that has the keyboard, in a page, begins to come 550 ms after the phone has said that it has touched it, and up to 790
/// if it is busy. Meanwhile only the cursor blinks. In an app it is there at once.
const MENU_MS: f64 = 900.0;
/// This long after the phone has said that it is done, it is taken as it is: a video, or a clock, never ends.
const MOVES_MS: f64 = 1_300.0;
/// A page, a sheet or an app that takes the place of another is there this long after it began, at most. What still changes then moves by
/// itself, as a video does.
const PASSES_MS: f64 = 900.0;
/// After this long without a change, the next one is another thing. The cursor of a field blinks faster.
const QUIET_MS: f64 = 500.0;
/// More than what the core remembers of what has moved.
const MEMORY_MS: f64 = 10_000.0;
/// The core notes when it did something a little after the phone has said that it is done.
const NOTED_MS: f64 = 50.0;
/// An app that goes away can still be seen for this long after another one is in front.
const LEAVES_MS: f64 = 900.0;
/// An app that has just been opened can take a while to say its name. This much later, its identifier has to do.
const NAMELESS_MS: f64 = 1_500.0;
/// How much of the top of the phone is of the system, over any app: the hour, the battery and the island.
const BAR: f64 = 64.0;
const GREY: u8 = 128;

/// The capture of the phone. What goes wrong with it, in words for the user, is its `last_error`.
pub fn frames(link: Arc<Link>, hands: Arc<Hands>) -> Arc<Captures> {
    frames_for(link, hands, IDLE_CLOSE_MS)
}

fn frames_for(link: Arc<Link>, hands: Arc<Hands>, idle_ms: f64) -> Arc<Captures> {
    Arc::new(Captures::new(Box::new(Phone { link, hands, error: Trouble::default(), idle_ms })))
}

struct Phone {
    link: Arc<Link>,
    hands: Arc<Hands>,
    error: Trouble,
    idle_ms: f64,
}

impl Displays for Phone {
    /// As it is turned now: on its side, it is another monitor, with another capture.
    fn monitors(&self) -> Vec<Monitor> {
        if self.link.look().is_none() {
            // Nobody has found the phone yet. With no monitor there is no capture that could say why.
            let told = self.link.state();
            *self.error.lock().unwrap_or_else(|e| e.into_inner()) = told.err().map(|trouble| trouble.for_user());
        }
        self.link.look().map(monitor).into_iter().collect()
    }

    fn user_on(&self) -> Option<String> {
        Some(MONITOR.into())
    }

    fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
        let lost = Arc::new(Moment::default());
        lost.set(now_ms());
        let watch = Watch::new(self.link.clone(), self.hands.clone(), lost.clone());
        let capture = Capture::start(monitor.clone(), self.error.clone(), self.idle_ms, move |shared| watch.run(shared));
        let [looked_at, seen_at, asked_since] = Default::default();
        Arc::new(Screen { capture, hands: self.hands.clone(), lost, idle_ms: self.idle_ms, looked_at, seen_at, asked_since })
    }

    fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// In points, which is how the phone is told where to touch.
fn monitor(look: Look) -> Monitor {
    let (w, h) = look.size;
    let pixels = |side: f64| (side * look.scale).round() as u32;
    let rect = Rect::new(0.0, 0.0, w, h);
    Monitor { id: MONITOR.into(), name: "iPhone".into(), rect, width: pixels(w), height: pixels(h), scale: look.scale }
}

/// The capture, for someone who has just asked for something: what was known from before is not of afterwards.
struct Screen {
    capture: Capture,
    hands: Arc<Hands>,
    /// Since when there are no pictures, if that was after the last one.
    lost: Arc<Moment>,
    idle_ms: f64,
    /// When the last image was asked for, and of when the last one that was given is.
    looked_at: Moment,
    seen_at: Moment,
    /// Since when there was none, the last time that one was asked for and there was not.
    asked_since: Moment,
}

impl Screen {
    fn is_leaving(&self) -> bool {
        self.hands.is_leaving(self.seen_at.get())
    }

    /// Since when there is no image of how the screen is now, and until when it is worth waiting for it. None: there is one.
    fn lacks(&self) -> Option<(f64, f64)> {
        let (pictured, lost, patience) = (self.hands.pictured_at(), self.lost.get(), self.hands.patience());
        let is_leaving = self.is_leaving();
        // With nothing to see since this app was in front, there is nothing to go on with either.
        let is_past = |at: f64| is_leaving && lost > pictured || now_ms() - at > AT_ONCE_MS;
        let last = self.hands.last();
        let since = last.as_ref().and_then(|last| last.done).unwrap_or_default().max(lost);
        match last {
            // Half a text, or an icon half way.
            Some(Asked { at, done: None, .. }) if is_past(at) => Some((at, at + if is_leaving { AWAY_MS } else { DONE_MS })),
            Some(Asked { done: Some(done), .. }) if done > pictured && is_past(done) => Some((since, since + patience)),
            _ if lost > pictured => Some((lost, lost + patience)),
            _ => self.hands.comes_by().map(|until| (since, until)),
        }
    }
}

impl FrameSource for Screen {
    /// An image of before the last thing that was done is not of now: the model would choose in one app what is then touched in another.
    /// If that is all there is, or the phone gives no picture, the next one is waited for, and if it does not come there is no image.
    /// While the model thinks nobody looks, and after a while there are none either. Whoever stops it all ends the wait too.
    fn latest(&self) -> Option<Arc<Frame>> {
        let now = now_ms();
        if self.looked_at.set(now) + self.idle_ms < now {
            self.lost.set(now);
        }
        // This also has the pictures begin again.
        self.capture.latest();
        let mut lacks = self.lacks();
        if let Some((since, _)) = lacks {
            let most = if self.asked_since.set(since) == since { COMES_MS } else { GLANCE_MS };
            let mut from = now;
            while let Some((_, until)) = lacks
                && now_ms() < until.min(from + most)
                && !self.hands.has_forgotten_since(now)
            {
                sleep_ms(5.0);
                lacks = self.lacks();
                // Until this app is out of the way there is nothing to look at. The one that comes can have to start again, which takes seconds, and
                // the core has begun to count already how long it waits for its first image.
                if most == COMES_MS && self.is_leaving() {
                    from = now_ms();
                }
            }
        }
        let pictured = self.hands.pictured_at();
        // It is taken once it is known to be good. The other way round, one could come in between, and the one of before would pass for it.
        let image = self.capture.latest().filter(|_| lacks.is_none());
        self.looked_at.set(now_ms());
        if image.is_some() {
            self.seen_at.set(pictured);
        }
        image
    }

    fn checked_at(&self) -> f64 {
        let known = self.capture.checked_at();
        self.hands.unsettled().map_or(known, |last| known.min(last.at))
    }

    fn wake(&self) {
        self.capture.wake();
    }

    fn hold(&self, on: bool) {
        self.capture.hold(on);
    }

    fn follow(&self, eye: &Arc<dyn Eye>) {
        self.capture.follow(eye);
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        self.capture.motion()
    }
}

/// What is shown of a picture. While it is the same, nothing has changed on the screen.
#[derive(Clone, Debug, PartialEq)]
enum View {
    /// Only that there is something there: nobody has to know what, or when it changes.
    Grey,
    Open { hash: String, turn: u8, cover: Vec<Rect> },
}

/// What is shown now.
struct Shown {
    view: View,
    image: Arc<Bgra>,
    /// When the first picture of this page was asked for.
    since: f64,
}

/// The thread that asks for the pictures.
struct Watch {
    link: Arc<Link>,
    hands: Arc<Hands>,
    lost: Arc<Moment>,
    curtain: Curtain,
    /// Of the last picture that came: the same one does not come again.
    hash: Option<String>,
    shown: Option<Shown>,
    page: Page,
    front: Front,
    /// Since when there is something changing, and when it changed last.
    changes: (f64, f64),
}

impl Watch {
    fn new(link: Arc<Link>, hands: Arc<Hands>, lost: Arc<Moment>) -> Watch {
        let curtain = Curtain { link: link.clone(), cleared: HashSet::new(), nameless: None, hidden: None };
        Watch { link, hands, lost, curtain, hash: None, shown: None, page: Page::default(), front: Front::default(), changes: (0.0, 0.0) }
    }

    fn run(mut self, shared: &Shared) {
        while shared.rest() {
            shared.motion.awake(now_ms());
            // What changes from the beginning can have been doing it for long.
            self.changes = (f64::NEG_INFINITY, now_ms());
            while shared.is_wanted() {
                let asked = now_ms();
                let told = self.look(shared);
                let is_well = told.is_ok();
                if !is_well {
                    // What there was is no longer the screen, as far as anybody knows.
                    self.close(shared);
                }
                shared.set_error(told.err());
                self.pause(shared, asked, is_well);
            }
            // Whoever comes later wants the one of then.
            self.close(shared);
        }
    }

    /// Asks for one more picture. What is new in it is shown, and if nothing is, it is known to be so until now.
    fn look(&mut self, shared: &Shared) -> Result<(), String> {
        let (shot, view) = loop {
            let told = self.link.screen(self.hash.as_deref());
            self.hands.lose(told.as_ref().is_err_and(|trouble| !trouble.is_passing()));
            let shot = told.map_err(|trouble| trouble.for_user())?;
            // Of another size, it is for the capture that there will be of the phone as it is turned now.
            let is_of_another = !monitor(shot.look).is_as(&shared.monitor);
            let is_on_the_way = shot.app == HOME && shot.under.is_none() && self.hands.is_on_the_way(shot.asked_at);
            let view = if is_of_another || is_on_the_way { None } else { self.curtain.view(&shot) };
            let Some(view) = view else {
                self.close(shared);
                return Ok(());
            };
            // The same picture as the last one can have something else to cover. It has to come again.
            let is_missing = shot.jpeg.is_none() && view != View::Grey && !self.is_shown(&view);
            if !is_missing {
                break (shot, view);
            }
            self.hash = None;
        };
        let at = shot.asked_at;
        let is_grey = view == View::Grey;
        if !self.is_shown(&view) {
            let image = Arc::new(match &shot.jpeg {
                Some(jpeg) if !is_grey => painted(jpeg, &shot)?,
                _ => Bgra::filled(shared.monitor.width, shared.monitor.height, GREY, GREY, GREY),
            });
            let keyboard = shot.keyboard.filter(|_| !is_grey);
            shared.show_as(image.clone(), at, 0.0, |cells| self.page.see(cells, &shot, keyboard));
            let is_another_app = self.front.app != shot.app;
            let page = self.shown.as_ref().filter(|shown| !is_another_app && is_the_same_page(&shown.image, &image, shot.look));
            let since = page.map_or(at, |page| page.since);
            if self.shown.is_some() && is_another_app {
                // What moved in the one of before has nothing to do with this one.
                self.changes = (at, at);
                forget(&shared.motion, shared.monitor.rect, at, MEMORY_MS);
            } else if since == at && self.is_passing(at) {
                forget(&shared.motion, shared.monitor.rect, at, 0.0);
            }
            self.shown = Some(Shown { view, image, since });
        }
        // Nothing else is going to be seen of one that is hidden.
        self.front.see(&shot, self.page.is_empty && !is_grey);
        let known = self.known_until(&shot);
        self.hands.show(at, known.err().unwrap_or_default());
        if let Ok(until) = known {
            shared.checked(until);
        }
        self.hash = Some(shot.hash);
        Ok(())
    }

    fn is_shown(&self, view: &View) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.view == *view)
    }

    /// Whether what has just changed is a page that comes, and not something that moves by itself. On a computer it is there in an instant,
    /// and here it takes most of a second. Taken for a video, the core would not count it: it would touch what the model has not seen, or
    /// say that a task is done because nothing has changed.
    fn is_passing(&mut self, at: f64) -> bool {
        if at - self.changes.1 > QUIET_MS {
            self.changes.0 = at;
        }
        self.changes.1 = at;
        // An app that opens comes when it comes, and anything else, as soon as the finger is up.
        let is_opening = self.hands.unsettled().is_some_and(|last| last.opens.is_some());
        let is_ours = self.hands.last().is_some_and(|last| last.done.is_none_or(|done| at < done + PASSES_MS));
        is_opening || is_ours || at < self.changes.0 + PASSES_MS
    }

    /// There is nothing to show.
    fn close(&mut self, shared: &Shared) {
        if self.shown.take().is_some() {
            self.lost.set(now_ms());
        }
        shared.forget();
    }

    /// Until when what is shown is good, if this is the last picture that has come. Otherwise it is not known if it is of after the last
    /// thing that was asked of the phone, and what it says is until when it is worth waiting for that, if an app is on its way.
    fn known_until(&self, shot: &Shot) -> Result<f64, f64> {
        let at = shot.asked_at;
        let last = self.hands.last();
        let is_unsettled = last.as_ref().is_some_and(|last| !self.hands.has_settled(last));
        let opened_at = last.as_ref().filter(|last| is_unsettled && last.opens.is_some()).and_then(|last| last.done);
        // Whatever has brought it: a link or an icon opens an app too, and so does the person.
        let filled = self.front.filled(at, opened_at.map_or(f64::INFINITY, |done| done + NEVER_COMES_MS))?;
        let Some(last) = last else { return Ok(at) };
        if is_unsettled {
            let since = self.shown.as_ref().map_or(at, |shown| shown.since);
            let Some(done) = last.done.filter(|done| *done <= at) else { return Err(0.0) };
            if last.opens.is_some() {
                let there = if self.front.is_of(&last, shot) { filled.max(done) } else { done + NEVER_COMES_MS };
                if at < there {
                    return Err(there);
                }
                let (still, fades) = if last.has_link && since <= there { (LEADS_MS, MOVES_MS) } else { (OPENED_MS, FADES_MS) };
                if at - since.max(there) < still && at - there < MOVES_MS {
                    return Err(there + fades);
                }
            } else if last.is_on_focus && at < done + MENU_MS || !is_still(last.at, done, since, (at, shot.came_at)) {
                return Err(0.0);
            }
            self.hands.settle(&last);
        }
        // What the core gives the screen to react has passed already.
        Ok(at.max(last.done.unwrap_or(last.at) + SETTLE_MS + NOTED_MS))
    }

    /// Until the next picture is of use to somebody. What has just been done is looked at right away, but for an app that opens: the phone
    /// says that it has done it before the app comes, and what there would be is still the one of before. And so is what is about to be
    /// touched.
    fn pause(&self, shared: &Shared, asked: f64, is_well: bool) {
        const STEP_MS: f64 = 5.0;
        while shared.is_wanted() {
            let is_awaited = || shared.wants_news() || self.shown.is_none() || self.hands.unsettled().is_some();
            let is_done = || self.hands.last().is_some_and(|last| last.opens.is_none() && last.done.is_some_and(|done| done > asked));
            let waits = match () {
                () if !is_well => CALM_MS,
                () if is_done() || self.hands.wants_newer(asked) => 0.0,
                () if is_awaited() => SOON_MS,
                () => CALM_MS,
            };
            let left = asked + waits - now_ms();
            if left <= 0.0 {
                return;
            }
            sleep_ms(left.min(STEP_MS));
        }
    }
}

/// Nothing that has changed on this screen at that time, or this long before it, moves by itself.
fn forget(motion: &Motion, screen: Rect, at: f64, before: f64) {
    // Only when it is of, and where, is of use here.
    let mut then = Frame::from_capture(Bgra::filled(SIGNATURE_COLUMNS as u32, SIGNATURE_ROWS as u32, 0, 0, 0), screen, at);
    while then.captured_at >= at - before {
        motion.leave_out(&then, &[screen]);
        then.captured_at -= BUCKET_MS;
    }
}

/// The app in front, as the pictures show it.
#[derive(Default)]
struct Front {
    app: String,
    /// The first picture with it, and the first one with something in it too.
    came: f64,
    filled: Option<f64>,
}

impl Front {
    fn see(&mut self, shot: &Shot, is_empty: bool) {
        if self.app != shot.app {
            *self = Front { app: shot.app.clone(), came: shot.asked_at, filled: None };
        }
        if self.filled.is_none() && (!is_empty || self.app == HOME) {
            self.filled = Some(shot.asked_at);
        }
    }

    /// Since when there is something in it, or until when it is worth waiting for that, which is not after `most`. An app that was closed is
    /// empty for a while.
    fn filled(&self, at: f64, most: f64) -> Result<f64, f64> {
        let by = most.min(self.came + EMPTY_MS);
        self.filled.or((at >= by).then_some(by)).ok_or(by)
    }

    /// Whether it is the one that this opens, also with a notice of the system over it.
    fn is_of(&self, last: &Asked, shot: &Shot) -> bool {
        last.brings(&self.app) || shot.under.as_ref().is_some_and(|app| last.brings(app))
    }
}

/// Whether there is nothing in this signature but what iOS puts over any app: the hour and, at the bottom, the line that takes home.
fn is_empty(cells: &[u8], height: f64) -> bool {
    const LINE: f64 = 24.0;
    /// Between two that are the same colour.
    const SAME: u8 = 2;
    let row = |y: f64| y * SIGNATURE_ROWS as f64 / height;
    let (from, to) = (row(BAR).ceil() as usize, row(height - LINE).floor() as usize);
    let page = &cells[from * SIGNATURE_COLUMNS..to * SIGNATURE_COLUMNS];
    let (least, most) = page.iter().fold((u8::MAX, u8::MIN), |(least, most), cell| (least.min(*cell), most.max(*cell)));
    most.saturating_sub(least) <= SAME
}

/// Whether only what the system has at the top of the phone is different in these two pictures. It moves by itself while the page is still: the
/// island tells the time that a timer has left, or how a song goes, and what this same app is doing. Nobody has to wait for that.
fn is_the_same_page(a: &Bgra, b: &Bgra, look: Look) -> bool {
    if (a.width, a.height) != (b.width, b.height) {
        return false;
    }
    let (w, h) = (a.width as usize, a.height as usize);
    let bar = (BAR * a.width as f64 / look.size.0) as usize;
    // Where the top of the phone is, as it is turned.
    let (columns, rows) = match look.turn {
        2 => (0..w, 0..h.saturating_sub(bar)),
        3 => (bar.min(w)..w, 0..h),
        4 => (0..w.saturating_sub(bar), 0..h),
        _ => (0..w, bar.min(h)..h),
    };
    rows.map(|y| (y * w + columns.start) * 4..(y * w + columns.end) * 4).all(|row| a.data[row.clone()] == b.data[row])
}

/// The page of the app in front.
#[derive(Default)]
struct Page {
    /// The app, and the signature of its page the last time that it was seen whole.
    whole: Option<(String, Vec<u8>)>,
    is_empty: bool,
}

impl Page {
    /// `cells`: the signature of the picture that comes. The keyboard covers a third of the screen, and the core would take that for another
    /// page: what the model writes for a field that it has just touched would be held back. But what was there is still under it, so that is
    /// what is compared. Where the keyboard begins goes as it is: something has come up all the same.
    fn see(&mut self, cells: &mut [u8], shot: &Shot, keyboard: Option<Rect>) {
        self.is_empty = is_empty(cells, shot.look.size.1);
        let Some(keyboard) = keyboard else {
            self.whole = Some((shot.app.clone(), cells.to_vec()));
            return;
        };
        let Some((_, seen)) = self.whole.as_ref().filter(|(app, _)| *app == shot.app) else { return };
        let edge = keyboard.y * SIGNATURE_ROWS as f64 / shot.look.size.1;
        let rows = [edge.floor(), edge.ceil() + 1.0].map(|row| (row as usize).min(SIGNATURE_ROWS));
        let [above, under] = rows.map(|row| row * SIGNATURE_COLUMNS);
        // With a quarter of what can be seen of it changed, it is another page, and nobody knows what there is under the keyboard.
        if changed_cells(&cells[..above], &seen[..above]) < above / 4 {
            cells[under..].copy_from_slice(&seen[under..]);
        }
    }
}

/// Whether the screen shows already what was `asked` for, if it opens nothing, and the phone said then that it was `done`. The pictures
/// have been the same since `since`, until this one, that was asked for at `at` and came at `came`.
fn is_still(asked: f64, done: f64, since: f64, (at, came): (f64, f64)) -> bool {
    let is_quiet = if since > asked {
        at - since >= STILL_MS
    } else {
        // Nothing has changed, and it still can: what comes from the network begins later. Taken for the end, the model would do it again.
        at - asked >= BEGINS_MS
    };
    // One that takes long to come tells how it was: the phone is busy, and it can be with another page.
    let is_of_now = came - at < OLD_MS;
    (is_quiet && is_of_now) || at - done >= MOVES_MS
}

/// The picture as it is seen, with what must not be seen painted over.
fn painted(jpeg: &[u8], shot: &Shot) -> Result<Bgra, String> {
    let odd = |why: String| format!("the picture of the iPhone cannot be read ({why})");
    let mut image = jpeg::turned(jpeg::decode(jpeg).map_err(odd)?, shot.look.turn);
    let (x, y) = (f64::from(image.width) / shot.look.size.0, f64::from(image.height) / shot.look.size.1);
    // It has to be known where what is covered is.
    if (x / y - 1.0).abs() > 0.02 {
        return Err(odd("its size is another one".into()));
    }
    for cover in &shot.cover {
        // Whole pixels, with those that it only touches.
        let (left, top) = ((cover.x * x).floor(), (cover.y * y).floor());
        let (right, bottom) = ((cover.max_x() * x).ceil(), (cover.max_y() * y).ceil());
        image.fill_rect(Rect::new(left, top, right - left, bottom - top), GREY, GREY, GREY);
    }
    Ok(image)
}

/// What keeps the apps that are off limits from being seen.
struct Curtain {
    link: Arc<Link>,
    /// The identifiers of those that can be seen, as their names say.
    cleared: HashSet<String>,
    /// The one in front has not said its name yet, since then, and the phone has gone on saying so.
    nameless: Option<(String, f64)>,
    hidden: Option<Hidden>,
}

/// An app that is off limits is seen, or was in the last picture and could still be.
struct Hidden {
    /// The first picture with another one.
    left: Option<f64>,
}

impl Curtain {
    /// What can be shown of this picture. None: nothing for now, since it is not known what is in it.
    fn view(&mut self, shot: &Shot) -> Option<View> {
        let at = shot.asked_at;
        // The app that this runs in is no part of what the person was doing. It leaves, and then there is something to see.
        if is_own(&shot.app) || shot.under.as_deref().is_some_and(is_own) {
            return None;
        }
        // A notice of the system lets the one behind it be seen.
        let mut is_hidden = self.is_off_limits(&shot.app, at)?;
        if let Some(under) = &shot.under {
            is_hidden |= self.is_off_limits(under, at)?;
        }
        if is_hidden {
            self.hidden = Some(Hidden { left: None });
            return Some(View::Grey);
        }
        if let Some(hidden) = &mut self.hidden {
            if at < *hidden.left.get_or_insert(at) + LEAVES_MS {
                return None;
            }
            self.hidden = None;
        }
        Some(View::Open { hash: shot.hash.clone(), turn: shot.look.turn, cover: shot.cover.clone() })
    }

    /// None: it has not said its name yet. A picture only has its identifier, and there are some that are known by the name.
    fn is_off_limits(&mut self, id: &str, at: f64) -> Option<bool> {
        if guard::is_off_limits(id, "") {
            return Some(true);
        }
        // Those of Apple are known by their identifiers, but for the person, who can have put one off limits by its name.
        if self.cleared.contains(id) || id.starts_with("com.apple.") && !guard::goes_by_its_name(id) {
            return Some(false);
        }
        let Some(names) = self.names(id) else {
            self.nameless = None;
            return None;
        };
        if names.is_empty() {
            let (_, since) = self.nameless.take().filter(|(its, _)| its == id).unwrap_or_else(|| (id.to_string(), at));
            self.nameless = Some((id.to_string(), since));
            return (at - since >= NAMELESS_MS).then_some(false);
        }
        let is_one = names.iter().any(|name| guard::is_off_limits(id, name));
        if !is_one {
            self.cleared.insert(id.to_string());
        }
        Some(is_one)
    }

    /// What it says that it is called, and what it is called in the list of apps. None: the phone does not say what is in front, and that is
    /// not to have no name.
    fn names(&self, id: &str) -> Option<Vec<String>> {
        let state = self.link.state().ok()?;
        let told = [Some(&state.app), state.under.as_ref()].into_iter().flatten();
        let its_own = told.filter(|app| app.id == id).map(|app| app.name.clone());
        let listed = self.link.apps().unwrap_or_default().into_iter().find(|app| app.id == id).map(|app| app.name);
        Some(its_own.chain(listed).filter(|name| !name.is_empty()).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::bench::element;
    use super::super::fake::{self, Fake, HOME, Item, NOTES, PASSWORDS, REMINDERS, SECRET, SETTINGS, colour};
    use super::super::link::Order;
    use super::*;
    use crate::core::brain::CHECK_DELAY;
    use crate::core::geometry::Point;
    use crate::core::log::Log;
    use crate::core::motion::Moving;
    use crate::core::screen::{SIGNATURE_CELLS, settled, signature, still};

    const DONE: [f64; 4] = [300.0, 60.0, 80.0, 44.0];
    const TITLE: [f64; 4] = [16.0, 120.0, 370.0, 44.0];
    /// The most that the core waits for the image of after something that it did.
    const MOST_MS: f64 = SETTLE_MS + 600.0;

    /// Every image that has been shown.
    #[derive(Default)]
    struct Album(Mutex<Vec<Arc<Bgra>>>);

    impl Eye for Album {
        fn see(&self, image: &Arc<Bgra>, _: Rect, _: f64) {
            self.0.lock().unwrap().push(image.clone());
        }
    }

    struct Bench {
        fake: Arc<Fake>,
        hands: Arc<Hands>,
        frames: Arc<Captures>,
        album: Arc<Album>,
        /// The capture does not keep it.
        _eye: Arc<dyn Eye>,
    }

    /// Notes in front, with a field and a button.
    fn bench() -> Bench {
        bench_for(IDLE_CLOSE_MS)
    }

    fn bench_for(idle_ms: f64) -> Bench {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE)]);
        }
        let link = Link::with(&fake);
        link.state().unwrap();
        let hands = Hands::start(link.clone(), Log::none());
        let frames = frames_for(link, hands.clone(), idle_ms);
        let album = Arc::new(Album::default());
        let eye: Arc<dyn Eye> = album.clone();
        frames.follow(&eye);
        Bench { fake, hands, frames, album, _eye: eye }
    }

    impl Bench {
        /// An image of from now on, if there is one in this long.
        fn image_in(&self, ms: f64) -> Option<Arc<Frame>> {
            let now = now_ms();
            settled(&*self.frames, now, None, ms, &|| false).filter(|_| self.frames.checked_at() >= now)
        }

        fn image(&self) -> Arc<Frame> {
            self.image_in(5_000.0).expect("there is an image")
        }

        /// The image that the core would take after what it has just asked for, and how long it waits for it.
        fn image_after(&self) -> (Arc<Frame>, f64) {
            let asked = now_ms();
            let frame = settled(&*self.frames, asked + SETTLE_MS, None, 5_000.0, &|| false).unwrap();
            (frame, now_ms() - asked)
        }

        /// Waits until this is so.
        fn until(&self, is_so: impl Fn(&Bench) -> bool) {
            let from = now_ms();
            while !is_so(self) {
                assert!(now_ms() - from < 20_000.0, "it never happens");
                sleep_ms(5.0);
            }
        }

        /// Somebody goes on looking for this long.
        fn goes_on(&self, ms: f64) {
            let from = now_ms();
            while now_ms() - from < ms {
                self.frames.latest();
                sleep_ms(5.0);
            }
        }

        fn has_been_seen(&self, wanted: [u8; 3]) -> bool {
            self.album.0.lock().unwrap().iter().any(|image| has(image, wanted))
        }
    }

    /// Everything takes longer in a machine that is busy with something else, so that what has to be quick is so if it is once. It says
    /// whether it has been, and how long it has taken.
    fn once(is_quick: impl Fn() -> (bool, f64)) {
        let mut taken = Vec::new();
        for _ in 0..5 {
            let (is_quick, ms) = is_quick();
            if is_quick {
                return;
            }
            taken.push(ms);
        }
        panic!("it has taken {taken:?}");
    }

    fn is_alike(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 14)
    }

    fn pixel(image: &Bgra, x: f64, y: f64) -> [u8; 3] {
        let at = (y as usize * image.width as usize + x as usize) * 4;
        [image.data[at + 2], image.data[at + 1], image.data[at]]
    }

    fn has(image: &Bgra, wanted: [u8; 3]) -> bool {
        image.data.as_chunks::<4>().0.iter().any(|p| is_alike([p[2], p[1], p[0]], wanted))
    }

    fn original(frame: &Frame) -> &Bgra {
        frame.original.as_deref().unwrap()
    }

    /// The colour next to the corner of something: in the middle it has its name written.
    fn corner(frame: &Frame, [x, y, ..]: [f64; 4]) -> [u8; 3] {
        let image = original(frame);
        let scale = f64::from(image.width) / frame.geometry.display.w;
        pixel(image, (x + 4.0) * scale, (y + 4.0) * scale)
    }

    fn is_grey(image: &Bgra) -> bool {
        image.data.as_chunks::<4>().0.iter().all(|p| p[..3] == [GREY; 3])
    }

    fn tap([x, y, w, h]: [f64; 4]) -> Order {
        let p = Point::new(x + w / 2.0, y + h / 2.0);
        let known = [("Button", "Done", DONE), ("Edit", "Title", TITLE)].into_iter().find(|(.., place)| *place == [x, y, w, h]);
        let on = known.map(|(role, label, place)| element(role, label, place));
        Order::Touch { fingers: vec![vec![(p, 0.0), (p, 50.0)]], on }
    }

    #[test]
    fn the_phone_is_the_only_monitor() {
        let bench = bench();
        let frame = bench.image();
        assert_eq!(frame.geometry.display, Rect::new(0.0, 0.0, 402.0, 874.0));
        assert!(is_alike(corner(&frame, DONE), colour("Done")), "{:?}", corner(&frame, DONE));
        assert!(bench.frames.screens().is_empty(), "there is only one");
        let listed = bench.frames.listed();
        assert_eq!((listed.len(), listed[0].monitor.id.as_str(), listed[0].monitor.name.as_str()), (1, MONITOR, "iPhone"));
        assert_eq!(bench.frames.last_error(), None);
    }

    #[test]
    fn the_same_screen_is_the_same_image_and_does_not_come_again() {
        let bench = bench();
        let first = bench.image();
        let asked = bench.fake.asked("/v1/screen");
        sleep_ms(200.0);
        assert_eq!(bench.image().id, first.id);
        assert!(bench.fake.asked("/v1/screen") > asked);
        bench.fake.phone().item_mut("Title").value = "Milk".into();
        assert_ne!(bench.image().id, first.id);
        assert_eq!(bench.album.0.lock().unwrap().len(), 2);
    }

    /// The model can take longer to answer than the pictures last.
    #[test]
    fn whoever_looks_after_a_long_time_gets_the_screen_of_now() {
        once(|| {
            let bench = bench_for(100.0);
            let before = bench.image();
            sleep_ms(300.0);
            let asked = bench.fake.asked("/v1/screen");
            sleep_ms(200.0);
            assert_eq!(bench.fake.asked("/v1/screen"), asked, "nobody looks, and the phone rests");
            bench.fake.phone().item_mut("Title").value = "Milk".into();
            let now = now_ms();
            let Some(image) = bench.frames.latest().or_else(|| bench.frames.latest()) else { return (false, now_ms() - now) };
            assert!(image.id != before.id && image.captured_at >= now, "it is not the one of then");
            // Without a phone there is none, and that is soon known.
            sleep_ms(300.0);
            bench.fake.phone().is_locked = true;
            let [first, second, third] = [(); 3].map(|()| {
                let now = now_ms();
                assert!(bench.frames.latest().is_none());
                now_ms() - now
            });
            assert!(first + second >= COMES_MS - 10.0, "the second one waits for it: {first} {second}");
            // The first one holds nobody back, and by the third one it has been waited for already.
            let is_soon = first < GLANCE_MS + 100.0 && first + second < COMES_MS + 200.0 && third < 50.0;
            (is_soon, first + second + third)
        });
    }

    /// The model would choose in one app what is then touched in the next one.
    #[test]
    fn an_image_of_before_the_last_thing_that_was_done_is_not_of_now() {
        once(|| {
            let bench = bench();
            let before = bench.image();
            // One can be on its way, and it is of before.
            bench.fake.phone().pictures_ms = 300.0;
            bench.hands.put(Order::Open(REMINDERS.into()));
            assert!(bench.hands.rest(false, 2_000.0));
            let done = bench.hands.last().unwrap().done.unwrap();
            // Whoever goes on at once is not held back.
            let is_free = bench.frames.latest().is_some_and(|frame| frame.id == before.id);
            sleep_ms(AT_ONCE_MS);
            let now = now_ms();
            // The first one that asks is not held back for long either, and the next one waits for it.
            let [first, second] = [(); 2].map(|()| (bench.frames.latest(), now_ms() - now));
            let all = [&first.0, &second.0].into_iter().flatten();
            assert!(all.into_iter().all(|frame| frame.captured_at >= done), "it is of before");
            let has_come = second.0.is_some_and(|after| !is_alike(corner(&after, DONE), colour("Done")));
            (is_free && first.1 < GLANCE_MS + 100.0 && has_come, now_ms() - done)
        });
    }

    /// Nor is one of half a text.
    #[test]
    fn what_the_phone_is_doing_is_waited_for() {
        let bench = bench();
        bench.image();
        // Between what the first one that asks waits, and what the next one does.
        bench.fake.phone().confirms_ms = AT_ONCE_MS + 50.0 + GLANCE_MS + COMES_MS / 2.0;
        bench.fake.phone().when_touched("Done", |phone| phone.show(vec![Item::button("Later", TITLE)]));
        bench.hands.put(tap(DONE));
        sleep_ms(AT_ONCE_MS + 50.0);
        assert!(bench.frames.latest().is_none() && bench.hands.last().unwrap().done.is_none());
        let frame = bench.frames.latest().expect("it waits for one");
        assert!(is_alike(corner(&frame, TITLE), colour("Later")) && bench.hands.last().unwrap().done.is_some());
    }

    /// While an app goes away the system can say that it knows nothing.
    #[test]
    fn a_picture_that_does_not_come_is_waited_for() {
        let bench = bench();
        bench.image();
        bench.fake.phone().unanswered = vec!["/v1/screen"];
        bench.until(|b| b.frames.latest().is_none());
        bench.fake.phone().later(300.0, |phone| phone.unanswered.clear());
        assert!(bench.frames.latest().is_some_and(|frame| is_alike(corner(&frame, DONE), colour("Done"))));
    }

    /// One that is busy with an app that starts says so for seconds. The core gives up before, and asks more than once.
    #[test]
    fn a_phone_that_is_busy_is_waited_for_longer() {
        let bench = bench();
        bench.image();
        bench.fake.phone().start_for(COMES_MS + 800.0);
        bench.until(|b| b.frames.latest().is_none());
        let waits = [(); 3].map(|()| {
            let now = now_ms();
            (bench.frames.latest().is_some(), now_ms() - now)
        });
        assert!(waits.iter().any(|(is_there, _)| *is_there), "{waits:?}");
        assert!(waits.iter().all(|(_, waited)| *waited < COMES_MS + 200.0), "nobody is held for long: {waits:?}");
    }

    /// Only the first image after this app has gone from the front is waited for in one go. From then on, whoever asks can have everything else held.
    #[test]
    fn once_the_app_of_before_is_seen_nobody_is_held_for_long() {
        const BUSY_MS: f64 = COMES_MS + 1_500.0;
        let bench = bench();
        bench.image();
        // It is seen before it is still.
        bench.fake.phone().slide(60_000.0);
        bench.hands.put(Order::Away);
        assert!(bench.hands.rest(false, 2_000.0));
        sleep_ms(AT_ONCE_MS + 50.0);
        bench.until(|b| b.frames.latest().is_some());
        let from = now_ms();
        bench.fake.phone().start_for(BUSY_MS);
        while now_ms() < from + BUSY_MS {
            let now = now_ms();
            bench.frames.latest();
            assert!(now_ms() - now < COMES_MS + 200.0, "{} ms", now_ms() - now);
            sleep_ms(5.0);
        }
    }

    /// The page that a touch brings can keep the phone busy after the first picture of it, and that one is not of now any more.
    #[test]
    fn an_image_of_a_while_ago_is_not_of_now_if_the_phone_is_busy() {
        const BUSY_FROM_MS: f64 = 60.0;
        const BUSY_MS: f64 = OLD_MS + 300.0;
        once(|| {
            let bench = bench();
            let touched = Arc::new(Moment::default());
            let is_touched = touched.clone();
            bench.fake.phone().when_touched("Done", move |phone| {
                is_touched.set(now_ms());
                phone.show(vec![Item::text("Loading", TITLE)]);
                // One more picture of the same page, that comes when there is another.
                phone.later(BUSY_FROM_MS, |phone| phone.pictures_ms = BUSY_MS);
                phone.later(OLD_MS, |phone| {
                    phone.pictures_ms = 0.0;
                    phone.show(vec![Item::button("Later", TITLE)]);
                });
            });
            bench.image();
            bench.hands.put(tap(DONE));
            assert!(bench.hands.rest(false, 2_000.0));
            // By then, all that came at once is of too long ago, and the other one has not come yet.
            sleep_ms(touched.get() + BUSY_FROM_MS + OLD_MS + 60.0 - now_ms());
            let is_waited_for = bench.frames.latest().is_none();
            let is_later = bench.frames.latest().is_some_and(|frame| is_alike(corner(&frame, TITLE), colour("Later")));
            (is_waited_for && is_later, now_ms() - touched.get())
        });
    }

    /// One that takes long to come is of when the phone began to be busy, and by then there can be another page.
    #[test]
    fn a_picture_that_comes_late_does_not_tell_that_the_screen_is_still() {
        // It is asked for at 0 and done at 240, and since 250 the page is the same.
        let (done, since) = (240.0, 250.0);
        for (at, takes, is_enough) in [
            (since + STILL_MS, 30.0, true),
            (since + STILL_MS - 1.0, 30.0, false),
            (since + STILL_MS, OLD_MS, false),
            (since + STILL_MS + OLD_MS, OLD_MS, false),
            // One that never ends is taken as it is.
            (done + MOVES_MS, OLD_MS, true),
        ] {
            assert_eq!(is_still(0.0, done, since, (at, at + takes)), is_enough, "asked for at {at}, and it takes {takes}");
        }
    }

    /// The first picture of what a touch opens can take longer than the screen to be still.
    #[test]
    fn nothing_is_touched_without_a_picture_of_what_the_last_touch_did() {
        const LATE_MS: f64 = 1_900.0;
        let bench = bench();
        bench.image();
        bench.fake.phone().pictures_ms = LATE_MS;
        bench.hands.put(tap(DONE));
        assert!(bench.hands.rest(false, 2_000.0));
        let done = bench.hands.last().unwrap().done.unwrap();
        while bench.hands.is_settling() {
            sleep_ms(5.0);
        }
        assert!(bench.hands.pictured_at() >= done, "nobody has seen it yet, {} ms later", now_ms() - done);
        assert!(now_ms() - done < 2.0 * LATE_MS + 300.0);
    }

    #[test]
    fn whoever_stops_it_all_waits_for_nothing() {
        let bench = bench();
        bench.image();
        bench.fake.phone().pictures_ms = 60_000.0;
        bench.hands.put(tap(DONE));
        assert!(bench.hands.rest(false, 2_000.0));
        sleep_ms(AT_ONCE_MS + 50.0);
        assert!(bench.frames.latest().is_none() && bench.hands.is_settling());
        std::thread::scope(|all| {
            all.spawn(|| {
                sleep_ms(200.0);
                bench.hands.forget();
            });
            let now = now_ms();
            assert!(bench.frames.latest().is_none());
            assert!(now_ms() - now < 500.0, "{}", now_ms() - now);
        });
        assert!(!bench.hands.is_settling());
    }

    #[test]
    fn when_nobody_looks_the_phone_is_left_alone() {
        let bench = bench();
        bench.image();
        bench.frames.hold(true);
        sleep_ms(100.0);
        let asked = bench.fake.asked("/v1/screen");
        sleep_ms(300.0);
        assert_eq!(bench.fake.asked("/v1/screen"), asked);
        // The image of then is not kept for whoever comes later.
        bench.fake.phone().item_mut("Title").value = "Milk".into();
        bench.frames.hold(false);
        assert!(bench.frames.latest().is_none_or(|frame| has(original(&frame), [30, 30, 30])));
        assert!(has(original(&bench.image()), [30, 30, 30]));
    }

    #[test]
    fn a_turned_phone_is_seen_upright() {
        let bench = bench();
        let upright = bench.image();
        for turn in [3, 4, 2, 1] {
            bench.fake.phone().turn_to(turn);
            let place = bench.fake.phone().item("Done").frame;
            // It is known with the next picture, whoever asks for it.
            bench.until(|b| b.image_in(1_000.0).is_some_and(|frame| is_alike(corner(&frame, place), colour("Done"))));
            let frame = bench.image();
            let [w, h] = bench.fake.phone().turned();
            assert_eq!(frame.geometry.display, Rect::new(0.0, 0.0, w, h), "{turn}");
            assert_eq!(bench.frames.display(), frame.geometry.display);
        }
        assert_eq!(bench.image().image, upright.image);
    }

    #[test]
    fn an_app_that_is_off_limits_is_never_seen() {
        let bench = bench();
        bench.image();
        bench.fake.phone().open(PASSWORDS);
        bench.until(|b| b.frames.latest().is_some_and(|frame| is_grey(original(&frame))));
        assert_eq!(bench.image().geometry.display, Rect::new(0.0, 0.0, 402.0, 874.0));
        // Whatever moves in it.
        let id = bench.image().id;
        bench.fake.phone().show(vec![Item::button("Bank", DONE)]);
        sleep_ms(150.0);
        assert_eq!(bench.image().id, id);
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    /// The picture only says the identifier.
    #[test]
    fn nor_is_one_that_only_its_name_tells() {
        let bench = bench();
        {
            let mut phone = bench.fake.phone();
            phone.install("com.example.kxz", "Banco del Pueblo");
            phone.install("com.example.lists", "Lists");
            phone.open("com.example.kxz");
            phone.show(vec![Item::button("Bank", DONE)]);
        }
        assert!(is_grey(original(&bench.image())));
        bench.hands.put(Order::Open("com.example.lists".into()));
        bench.until(|b| b.frames.latest().is_some_and(|frame| !is_grey(original(&frame))));
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    /// Those of Apple are told by their identifiers, but the person only knows what is written under the icon.
    #[test]
    #[cfg(unix)]
    fn nor_is_one_of_apple_that_the_person_has_put_off_limits_by_its_name() {
        crate::ios::tests::alone("phone::capture::tests::nor_is_one_of_apple_that_the_person_has_put_off_limits_by_its_name", || {
            crate::phone::runs_in("com.example.own", "Own");
            crate::config::set_current(Arc::new(crate::config::Config::parse("blocked_apps = diario")));
            let bench = bench();
            assert!(!is_grey(original(&bench.image())));
            {
                let mut phone = bench.fake.phone();
                phone.install_untold("com.apple.journal", "Diario");
                phone.open("com.apple.journal");
                phone.show(vec![Item::button("Bank", DONE)]);
            }
            bench.until(|b| b.frames.latest().is_some_and(|frame| is_grey(original(&frame))));
            assert!(!bench.has_been_seen(colour("Bank")));
            // The icons can be seen.
            bench.fake.phone().open(HOME);
            bench.until(|b| b.frames.latest().is_some_and(|frame| !is_grey(original(&frame))));
        });
    }

    /// Its picture comes, and it is in no list. An app that starts can say nothing of itself for seconds.
    #[test]
    fn nor_is_one_that_nobody_tells_the_name_of() {
        let bench = bench();
        bench.image();
        {
            let mut phone = bench.fake.phone();
            phone.install_untold("com.example.wqp", "Banco del Pueblo");
            phone.open("com.example.wqp");
            phone.show(vec![Item::button("Bank", DONE)]);
            phone.failing = vec!["/v1/state"];
        }
        let from = now_ms();
        bench.until(|b| b.frames.latest().is_none());
        sleep_ms(from + NAMELESS_MS + 300.0 - now_ms());
        assert!(bench.frames.latest().is_none() && !bench.has_been_seen(colour("Bank")));
        bench.fake.phone().failing.clear();
        assert!(is_grey(original(&bench.image())) && !bench.has_been_seen(colour("Bank")));
    }

    /// It has none at first, and for most of the time that is waited for it the phone does not say what there is. It is another app than the one of
    /// the last test: the ones that are off limits are of the whole process.
    #[test]
    fn while_the_phone_says_nothing_nobody_knows_that_it_has_no_name() {
        let bench = bench();
        bench.image();
        {
            let mut phone = bench.fake.phone();
            phone.install_untold("com.example.jkd", "");
            phone.open("com.example.jkd");
            phone.show(vec![Item::button("Bank", DONE)]);
            phone.later(300.0, |phone| phone.failing = vec!["/v1/state"]);
            phone.later(NAMELESS_MS, |phone| phone.failing.clear());
            phone.later(NAMELESS_MS + 600.0, |phone| {
                let app = phone.apps.iter_mut().find(|app| app.id == "com.example.jkd");
                app.unwrap().name = "Banco del Pueblo".into();
            });
        }
        bench.until(|b| b.frames.latest().is_some_and(|frame| is_grey(original(&frame))));
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    #[test]
    fn one_that_goes_away_is_not_seen_while_it_goes() {
        let bench = bench();
        bench.fake.phone().open(PASSWORDS);
        bench.fake.phone().show(vec![Item::button("Bank", DONE)]);
        assert!(is_grey(original(&bench.image())));
        let from = now_ms();
        {
            // For a while, both can be seen.
            let mut phone = bench.fake.phone();
            phone.open(NOTES);
            phone.put(Item::button("Bank", [100.0, 300.0, 200.0, 200.0]));
            phone.later(LEAVES_MS - 200.0, |phone| phone.remove("Bank"));
        }
        // No image is better than one that is not of the app in front.
        bench.until(|b| b.frames.latest().is_none());
        let frame = bench.image();
        assert!(now_ms() - from >= LEAVES_MS - 50.0);
        assert!(is_alike(corner(&frame, DONE), colour("Done")));
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    #[test]
    fn a_notice_of_the_system_does_not_uncover_what_is_under_it() {
        let bench = bench();
        {
            let mut phone = bench.fake.phone();
            phone.open(PASSWORDS);
            phone.show(vec![Item::button("Bank", DONE)]);
        }
        assert!(is_grey(original(&bench.image())));
        // It is of another app, and what is seen behind is this one.
        bench.fake.phone().notice("Battery low", &["OK"]);
        sleep_ms(LEAVES_MS + 200.0);
        assert!(is_grey(original(&bench.image())));
        // The home screen has the same name.
        bench.hands.put(Order::Home);
        assert!(bench.hands.rest(false, 2_000.0));
        bench.fake.phone().dismiss();
        bench.until(|b| b.frames.latest().is_some_and(|frame| !is_grey(original(&frame))));
        assert_eq!(bench.fake.phone().app().id, HOME);
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    /// Nobody has looked yet when the notice comes up.
    #[test]
    fn what_is_behind_a_notice_is_hidden_from_the_first_picture_of_it() {
        let bench = bench();
        {
            let mut phone = bench.fake.phone();
            phone.open(PASSWORDS);
            phone.show(vec![Item::button("Bank", DONE)]);
            phone.notice("Battery low", &["OK"]);
        }
        assert!(is_grey(original(&bench.image())));
        // The person goes to the home screen by hand.
        {
            let mut phone = bench.fake.phone();
            phone.dismiss();
            phone.open(HOME);
        }
        bench.until(|b| b.frames.latest().is_some_and(|frame| !is_grey(original(&frame))));
        assert!(!bench.has_been_seen(colour("Bank")));
    }

    #[test]
    fn the_apps_switcher_has_pages_of_all_of_them_and_is_not_seen() {
        let bench = bench();
        assert!(!is_grey(original(&bench.image())));
        bench.fake.phone().is_switching = true;
        bench.until(|b| b.frames.latest().is_some_and(|frame| is_grey(original(&frame))));
        bench.fake.phone().is_switching = false;
        bench.until(|b| b.frames.latest().is_some_and(|frame| !is_grey(original(&frame))));
    }

    #[test]
    fn what_is_written_in_a_password_is_never_seen() {
        let bench = bench();
        {
            let mut phone = bench.fake.phone();
            // Its edges are not whole pixels.
            phone.scale = 1.5;
            phone.show(vec![Item::password("Password", [16.3, 120.7, 370.1, 44.3]), Item::button("Done", DONE)]);
            phone.keyboard_to("Password");
            phone.item_mut("Password").value = "secret".into();
        }
        // It is a phone with another screen.
        let link = Link::with(&bench.fake);
        link.state().unwrap();
        let bench = Bench { frames: frames(link, bench.hands.clone()), ..bench };
        bench.frames.follow(&bench._eye);
        for key in ["a", "7"] {
            let place = bench.fake.phone().at(20.0, 600.0)[0].frame;
            bench.fake.phone().item_mut("Password").value.push_str(key);
            bench.hands.put(tap(place));
            sleep_ms(100.0);
            let frame = bench.image();
            assert!(!has(original(&frame), SECRET));
            assert!(is_alike(corner(&frame, DONE), colour("Done")), "the rest is seen");
            assert_eq!(corner(&frame, [16.3, 120.7, 0.0, 0.0]), [GREY; 3]);
            assert_eq!(corner(&frame, [0.0, 568.0, 0.0, 0.0]), [GREY; 3]);
        }
        assert!(!bench.has_been_seen(SECRET));
    }

    #[test]
    fn a_password_that_takes_the_keyboard_is_covered_though_nothing_moves() {
        let bench = bench();
        {
            let mut phone = bench.fake.phone();
            // With a keyboard of metal, there is none on the screen.
            phone.keyboard = None;
            phone.show(vec![Item::password("Password", TITLE)]);
        }
        assert_ne!(corner(&bench.image(), TITLE), [GREY; 3]);
        bench.fake.phone().keyboard_to("Password");
        assert_eq!(corner(&bench.image(), TITLE), [GREY; 3]);
        bench.fake.phone().hide_keyboard();
        assert_ne!(corner(&bench.image(), TITLE), [GREY; 3]);
    }

    #[test]
    fn after_a_gesture_the_image_is_the_one_of_a_still_screen() {
        once(|| {
            let bench = bench();
            {
                let mut phone = bench.fake.phone();
                phone.confirms_ms = 100.0;
                phone.when_touched("Done", |phone| {
                    phone.slide(400.0);
                    phone.later(400.0, |phone| phone.show(vec![Item::button("Later", TITLE)]));
                });
            }
            bench.image();
            bench.hands.put(tap(DONE));
            let (frame, waited) = bench.image_after();
            assert!(is_alike(corner(&frame, TITLE), colour("Later")) && waited >= 450.0 + STILL_MS, "{waited}");
            (waited < MOST_MS - 50.0, waited)
        });
        // One that changes nothing is not waited for as long as the core would.
        let bench = bench();
        bench.image();
        once(|| {
            bench.hands.put(tap([10.0, 400.0, 10.0, 10.0]));
            let (_, waited) = bench.image_after();
            assert!(waited >= BEGINS_MS - 10.0, "{waited}");
            (waited < BEGINS_MS + 150.0, waited)
        });
    }

    /// Otherwise it would seem that the gesture did nothing, and it would be made again.
    #[test]
    fn what_takes_a_while_to_begin_is_waited_for() {
        once(|| {
            let bench = bench();
            {
                let mut phone = bench.fake.phone();
                phone.confirms_ms = 100.0;
                // A page that comes from the network: 150 ms after the phone has said that the finger is up.
                phone.when_touched("Done", |phone| phone.later(250.0, |phone| phone.show(vec![Item::button("Later", TITLE)])));
            }
            bench.image();
            bench.hands.put(tap(DONE));
            let (frame, waited) = bench.image_after();
            (is_alike(corner(&frame, TITLE), colour("Later")) && waited < MOST_MS, waited)
        });
    }

    /// In a page, iOS brings it half a second after the phone has said that the finger is up, or more. Meanwhile only the cursor blinks.
    #[test]
    fn the_menu_of_the_field_that_has_the_keyboard_is_waited_for() {
        const MENU: [f64; 4] = [16.0, 200.0, 200.0, 44.0];
        once(|| {
            let bench = bench();
            {
                let mut phone = bench.fake.phone();
                phone.confirms_ms = 100.0;
                phone.keyboard_to("Title");
                phone.when_touched("Title", |phone| {
                    phone.slide(50.0);
                    phone.later(750.0, |phone| drop(phone.put(Item::button("Select All", MENU))));
                });
            }
            bench.image();
            bench.hands.tap(tap(TITLE), true);
            let (frame, waited) = bench.image_after();
            (is_alike(corner(&frame, MENU), colour("Select All")) && waited < MOST_MS, waited)
        });
    }

    /// Before it says that a task is done, the core gives the screen longer than for a request. That a screen is still does not cut that.
    #[test]
    fn the_last_look_is_not_brought_forward() {
        let bench = bench();
        bench.image();
        bench.hands.put(tap(DONE));
        bench.until(|b| b.hands.last().unwrap().done.is_some() && b.hands.unsettled().is_none());
        let done = bench.hands.last().unwrap().done.unwrap();
        assert!(bench.frames.checked_at() < now_ms().max(done + CHECK_DELAY));
    }

    #[test]
    fn what_never_stops_moving_is_taken_as_it_is() {
        once(|| {
            let bench = bench();
            bench.fake.phone().when_touched("Done", |phone| phone.slide(60_000.0));
            bench.image();
            bench.hands.put(tap(DONE));
            let (_, waited) = bench.image_after();
            assert!(waited >= MOVES_MS, "{waited}");
            // And from then on, each picture is one of now: it is not waited for again.
            let is_soon = bench.image_in(MOVES_MS - 300.0).is_some();
            (is_soon && waited < MOVES_MS + 600.0, waited)
        });
    }

    /// Nor does the island, and the page is not taken for one that moves: it would be a second more after each touch.
    #[test]
    fn what_goes_on_at_the_top_of_the_phone_holds_nobody_back() {
        fn goes_on(phone: &mut fake::Phone) {
            phone.item_mut("Timer").value = format!("{:05}", now_ms() as u64 % 100_000);
            phone.later(15.0, goes_on);
        }
        once(|| {
            let bench = bench();
            {
                let mut phone = bench.fake.phone();
                phone.put(Item::text("Timer", [124.0, 14.0, 147.0, 37.0]));
                phone.when_touched("Done", |phone| {
                    phone.slide(200.0);
                    phone.later(200.0, |phone| drop(phone.put(Item::button("Later", TITLE))));
                });
                goes_on(&mut phone);
            }
            bench.image();
            bench.hands.put(tap(DONE));
            let (frame, waited) = bench.image_after();
            assert!(is_alike(corner(&frame, TITLE), colour("Later")) && waited >= 200.0 + STILL_MS, "{waited}");
            // But what it says is seen.
            bench.until(|b| b.frames.latest().is_some_and(|now| now.id != frame.id));
            (waited < MOVES_MS - 50.0, waited)
        });
    }

    #[test]
    fn the_top_of_the_phone_is_where_it_is_turned_to() {
        let (upright, on_its_side) = ((402.0, 874.0), (874.0, 402.0));
        let island = [124.0, 14.0, 147.0, 37.0];
        for (turn, size, moves) in [
            (1, upright, island),
            (2, upright, [131.0, 823.0, 147.0, 37.0]),
            (3, on_its_side, [14.0, 131.0, 37.0, 147.0]),
            (4, on_its_side, [823.0, 124.0, 37.0, 147.0]),
        ] {
            let look = Look { size, scale: 1.0, turn };
            let still = Bgra::filled(size.0 as u32, size.1 as u32, 90, 90, 90);
            let with = |[x, y, w, h]: [f64; 4]| {
                let mut image = still.clone();
                image.fill_rect(Rect::new(x, y, w, h), 91, 90, 90);
                image
            };
            assert!(is_the_same_page(&still, &with(moves), look), "turned {turn}");
            assert!(!is_the_same_page(&still, &with([200.0, 200.0, 1.0, 1.0]), look), "turned {turn}");
            // The other three sides are of the page.
            let sides = [[180.0, 14.0, 20.0, 20.0], [180.0, size.1 - 30.0, 20.0, 20.0], [14.0, 180.0, 20.0, 20.0], [size.0 - 30.0, 180.0, 20.0, 20.0]];
            assert_eq!(sides.iter().filter(|side| is_the_same_page(&still, &with(**side), look)).count(), 1, "turned {turn}");
        }
        let other = Bgra::filled(402, 875, 90, 90, 90);
        assert!(!is_the_same_page(&other, &Bgra::filled(402, 874, 90, 90, 90), Look { size: upright, scale: 1.0, turn: 1 }));
    }

    #[test]
    fn nothing_is_known_of_the_screen_until_the_phone_has_done_what_it_was_asked_for() {
        let bench = bench();
        bench.fake.phone().confirms_ms = 400.0;
        bench.image();
        bench.hands.put(tap(DONE));
        let first = bench.hands.last().unwrap();
        loop {
            let known = bench.frames.checked_at();
            if bench.hands.last().unwrap().done.is_some() {
                break;
            }
            assert!(known <= first.at);
            sleep_ms(5.0);
        }
        bench.until(|b| b.frames.checked_at() >= first.at + SETTLE_MS);
        // What is said of afterwards is only good until the next thing.
        bench.fake.phone().confirms_ms = 10.0;
        bench.hands.put(Order::Open(REMINDERS.into()));
        let second = bench.hands.last().unwrap();
        assert!(second.opens.is_some() && bench.frames.checked_at() <= second.at);
        let (frame, waited) = bench.image_after();
        assert!(waited >= OPENED_MS, "{waited}");
        assert!(!is_alike(corner(&frame, DONE), colour("Done")));
    }

    /// What the core looks at once the app that it has opened is in front, as `still` does it, and how long it takes to have it. The app was
    /// closed: when it comes, there is nothing in it.
    fn opened(bench: &Bench, id: &str) -> (Arc<Frame>, f64) {
        {
            let mut phone = bench.fake.phone();
            phone.open(id);
            phone.show(Vec::new());
            phone.open(NOTES);
        }
        bench.image();
        bench.hands.put(Order::Open(id.into()));
        let asked = now_ms();
        bench.until(|b| b.fake.phone().app().id == id);
        let _ = still(&*bench.frames, 120.0, 800.0, &|| false);
        bench.until(|b| b.frames.latest().is_some());
        (bench.frames.latest().unwrap(), now_ms() - asked)
    }

    /// iOS puts a page with nothing in it in the place of an app while it starts, and it is still.
    #[test]
    fn an_app_that_a_touch_opens_is_not_looked_at_while_it_is_empty_either() {
        once(|| {
            let bench = bench();
            bench.fake.phone().when_touched("Done", |phone| {
                phone.open(REMINDERS);
                phone.show(Vec::new());
                phone.later(1_000.0, |phone| phone.show(vec![Item::button("Later", TITLE)]));
            });
            bench.image();
            bench.hands.put(tap(DONE));
            let from = now_ms();
            let frame = settled(&*bench.frames, from + SETTLE_MS, None, 600.0, &|| false);
            let frame = frame.or_else(|| (0..3).find_map(|_| bench.frames.latest()));
            let is_later = frame.is_some_and(|frame| is_alike(corner(&frame, TITLE), colour("Later")));
            (is_later && now_ms() - from < EMPTY_MS - 50.0, now_ms() - from)
        });
    }

    /// The same, if it was opened by its name.
    #[test]
    fn an_app_that_starts_is_not_looked_at_while_it_is_empty() {
        for (comes, fills) in [(20.0, 700.0), (MOVES_MS + 300.0, 900.0)] {
            once(|| {
                let bench = bench();
                bench.fake.phone().opens_ms = comes;
                bench.fake.phone().later(comes + fills, |phone| {
                    assert_eq!(phone.app().id, REMINDERS);
                    phone.show(vec![Item::button("Later", TITLE)]);
                });
                let (frame, waited) = opened(&bench, REMINDERS);
                (is_alike(corner(&frame, TITLE), colour("Later")) && waited < comes + EMPTY_MS - 50.0, waited)
            });
        }
    }

    #[test]
    fn nor_is_the_one_of_before_taken_for_it() {
        let bench = bench();
        bench.fake.phone().opens_ms = MOVES_MS + 200.0;
        bench.image();
        bench.hands.put(Order::Open(SETTINGS.into()));
        sleep_ms(AT_ONCE_MS + 50.0);
        assert!(bench.frames.latest().is_none(), "it is the page of the one of before");
        assert!(bench.frames.checked_at() <= bench.hands.last().unwrap().at);
        bench.until(|b| b.frames.latest().is_some());
        assert!(!is_alike(corner(&bench.frames.latest().unwrap(), DONE), colour("Done")));
    }

    /// One that never has anything, whenever it comes, and one that never comes.
    #[test]
    fn what_is_opened_is_not_waited_for_for_ever() {
        for (comes, waits) in [(10.0, EMPTY_MS), (NEVER_COMES_MS - 500.0, NEVER_COMES_MS)] {
            let bench = bench();
            bench.fake.phone().opens_ms = comes;
            let (_, waited) = opened(&bench, REMINDERS);
            assert!((waits..waits + FADES_MS + 400.0).contains(&waited), "{comes}: {waited}");
        }
        let bench = bench();
        bench.fake.phone().opens_ms = 60_000.0;
        bench.image();
        bench.hands.put(Order::Open(SETTINGS.into()));
        let asked = now_ms();
        sleep_ms(AT_ONCE_MS + 50.0);
        bench.until(|b| b.frames.latest().is_some());
        let waited = now_ms() - asked;
        assert!((NEVER_COMES_MS..NEVER_COMES_MS + 600.0).contains(&waited), "{waited}");
    }

    /// The core does not count what moves by itself, as a video does. If it took a page that comes for that, nobody would see that it is
    /// another one.
    #[test]
    fn a_page_or_an_app_that_comes_does_not_move_by_itself() {
        let moving = |bench: &Bench, seen: &Frame| bench.frames.motion().unwrap().moving(seen, now_ms(), &[]).count();
        let passes = |phone: &mut fake::Phone| {
            phone.slide(700.0);
            phone.later(700.0, |phone| phone.show(vec![Item::button("Later", TITLE)]));
        };
        // What was touched brings it.
        let bench = bench();
        bench.fake.phone().when_touched("Done", passes);
        let before = bench.image();
        bench.hands.put(tap(DONE));
        let (after, _) = bench.image_after();
        assert_eq!((moving(&bench, &before), moving(&bench, &after)), (0, 0));
        // The person does, before they ask for something, and then something else changes.
        bench.goes_on(QUIET_MS + 100.0);
        passes(&mut bench.fake.phone());
        bench.goes_on(900.0);
        let seen = bench.image();
        bench.fake.phone().show(vec![Item::button("Done", TITLE)]);
        bench.image();
        assert_eq!(moving(&bench, &seen), 0);
        // An app that takes long, long after it was asked for.
        bench.fake.phone().opens_ms = 1_800.0;
        bench.fake.phone().later(1_800.0, passes);
        let before = bench.image();
        bench.hands.put(Order::Open(REMINDERS.into()));
        let (after, _) = bench.image_after();
        bench.goes_on(1_000.0);
        assert_eq!((moving(&bench, &before), moving(&bench, &after)), (0, 0));
    }

    /// Otherwise no click on it would go through: it is never as the model saw it.
    #[test]
    fn a_video_moves_by_itself_whatever_brought_it() {
        // It counts for whoever has seen it move for a while. In a machine that is busy with something else the first image can be too soon.
        let is_seen_to_move = |bench: &Bench| {
            let seen = bench.image();
            bench.goes_on(400.0);
            bench.frames.motion().unwrap().moving(&seen, now_ms(), &[]).count() > 0
        };
        // It was there already when somebody looked.
        let bench = bench();
        bench.fake.phone().slide(60_000.0);
        bench.until(is_seen_to_move);
        // And in the page that a touch opens.
        let bench = self::bench();
        bench.fake.phone().when_touched("Done", |phone| phone.slide(60_000.0));
        bench.image();
        bench.hands.put(tap(DONE));
        bench.until(is_seen_to_move);
    }

    /// And so it is with the first image that the model gets of it. With pictures that come when they have to, however busy this machine is.
    #[test]
    fn a_video_moves_by_itself_from_the_first_image_of_its_page() {
        let bench = bench();
        bench.hands.put(tap(DONE));
        assert!(bench.hands.rest(false, 5_000.0));
        let done = bench.hands.last().unwrap().done.unwrap();
        let screen = Rect::new(0.0, 0.0, 402.0, 874.0);
        let picture = |n: u32, at: f64| {
            let mut image = Bgra::filled(402, 874, 20, 20, 20);
            image.fill_rect(Rect::new(0.0, 200.0, 402.0, 300.0), if n % 2 == 0 { 220 } else { 20 }, 20, 20);
            Frame::from_capture(image, screen, at)
        };
        // Whoever has just begun to look gets the first one, and after a touch it is once what still moves is given up for something that ends.
        for (begins, seen) in [(false, 0.0), (true, MOVES_MS)] {
            let mut watch = Watch::new(Link::with(&bench.fake), bench.hands.clone(), Arc::default());
            let motion = Motion::default();
            let from = if begins { done } else { done + 60_000.0 };
            motion.awake(from);
            watch.changes = if begins { (0.0, 0.0) } else { (f64::NEG_INFINITY, from) };
            for n in 0..40 {
                let at = from + 50.0 * f64::from(n);
                motion.observe(&picture(n, at));
                if watch.is_passing(at) {
                    forget(&motion, screen, at, 0.0);
                }
            }
            let moving = motion.moving(&picture(0, from + seen), from + seen + 700.0, &[]).count();
            assert!(moving > 0, "after a touch: {begins}");
        }
    }

    #[test]
    fn a_page_is_empty_if_there_is_nothing_under_the_bar_of_the_hour() {
        let mut image = Bgra::filled(402, 874, 0, 0, 0);
        let mut is_empty = |x: f64, y: f64, w: f64, h: f64| {
            image.fill_rect(Rect::new(x, y, w, h), 90, 90, 90);
            super::is_empty(&signature(&image), 874.0)
        };
        assert!(is_empty(40.0, 24.0, 60.0, 16.0), "the hour");
        assert!(is_empty(130.0, 861.0, 140.0, 5.0), "the line of the bottom");
        assert!(!is_empty(180.0, 430.0, 40.0, 12.0), "some words");
    }

    /// The core holds back what is to be written if much of the screen changes after the click, and the keyboard is a third of it.
    #[test]
    fn the_keyboard_that_comes_up_is_not_another_page() {
        let bench = bench();
        let has_another_page = |a: &Frame, b: &Frame| Moving::none().changed_much(a, b);
        let whole = bench.image();
        bench.fake.phone().keyboard_to("Title");
        let typing = bench.image();
        assert!(changed_cells(&signature(&whole.image), &signature(&typing.image)) > SIGNATURE_CELLS / 4, "as it is seen, it would be one");
        assert!(!has_another_page(&whole, &typing));
        assert!(typing.differs_materially(&whole), "but something has come up");
        // What is above the keyboard is compared as always.
        bench.fake.phone().item_mut("Title").value = "A long enough title".into();
        let written = bench.image();
        assert!(written.differs_materially(&typing) && !has_another_page(&typing, &written));
        // And another page that comes with it is another page, though it is not a quarter of the screen that can be seen to change.
        {
            let mut phone = bench.fake.phone();
            phone.show(vec![Item::button("Send", [0.0, 60.0, 402.0, 110.0]), Item::field("Title", [16.0, 300.0, 370.0, 44.0])]);
            phone.keyboard_to("Title");
        }
        let other = bench.image();
        let above = |frame: &Frame| signature(&frame.image)[..SIGNATURE_COLUMNS * 25].to_vec();
        assert!(changed_cells(&above(&whole), &above(&other)) < SIGNATURE_CELLS / 4);
        assert!(has_another_page(&whole, &other) && has_another_page(&written, &other));
        // Once it is gone, what is compared is what there is.
        bench.fake.phone().hide_keyboard();
        let last = bench.image();
        assert_eq!(last.signature, signature(&last.image));
    }

    #[test]
    fn a_locked_phone_has_no_image_and_says_so() {
        let bench = bench();
        bench.image();
        bench.fake.phone().is_locked = true;
        bench.until(|b| b.frames.latest().is_none());
        bench.until(|b| b.frames.last_error().is_some());
        assert_eq!(bench.frames.last_error().unwrap(), crate::phone::link::LOCKED);
        assert_eq!(bench.frames.checked_at(), 0.0);
        bench.fake.phone().is_locked = false;
        assert!(is_alike(corner(&bench.image(), DONE), colour("Done")));
        bench.until(|b| b.frames.last_error().is_none());
    }

    #[test]
    fn a_cable_that_is_pulled_is_told_and_everything_goes_on_when_it_is_back() {
        let bench = bench();
        bench.image();
        bench.fake.unplug();
        bench.until(|b| b.frames.latest().is_none());
        bench.until(|b| b.frames.last_error().is_some());
        let error = bench.frames.last_error().unwrap();
        assert!(error.starts_with("the iPhone does not answer"), "{error}");
        bench.fake.phone().item_mut("Title").value = "Milk".into();
        bench.fake.plug();
        assert!(is_alike(corner(&bench.image(), DONE), colour("Done")));
        bench.until(|b| b.frames.last_error().is_none());
    }

    #[test]
    fn a_picture_that_cannot_be_read_is_not_shown() {
        let look = Look { size: (40.0, 80.0), scale: 1.0, turn: 1 };
        let cover = vec![Rect::new(1.5, 2.5, 10.0, 10.0)];
        let shot = Shot { jpeg: None, hash: "1".into(), look, app: NOTES.into(), under: None, cover, keyboard: None, asked_at: 1.0, came_at: 2.0 };
        assert!(painted(b"nothing", &shot).unwrap_err().starts_with("the picture of the iPhone cannot be read"));
        let jpeg = Bgra::filled(40, 80, 200, 200, 200).jpeg(90);
        let image = painted(&jpeg, &shot).unwrap();
        let is_covered = |x: u32, y: u32| pixel(&image, f64::from(x), f64::from(y)) == [GREY; 3];
        assert!([(1, 2), (11, 12)].iter().all(|(x, y)| is_covered(*x, *y)));
        assert!(![(0, 2), (1, 1), (12, 12), (11, 13)].iter().any(|(x, y)| is_covered(*x, *y)));
        // On its side, what it says to cover would be somewhere else.
        assert!(painted(&jpeg, &Shot { look: Look { turn: 3, ..look }, ..shot }).is_err());
    }
}
