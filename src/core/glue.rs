//! What is drawn stays with what it is about: if the page scrolls, or its window moves, the mark goes too, and if that is no
//! longer in view, neither is the mark. Nobody is asked: each new image of the screen is compared here with the one where the
//! place was chosen (`print`).
//!
//! It costs nothing with nothing to follow: its thread sleeps, and the images are not even looked at. While there is something,
//! the capture stays open, and it only sends an image when the screen changes. While the model answers there may be something soon:
//! a small copy of some of the images is kept, for what has moved by then.

mod hunt;
pub mod known;
mod object;
mod plain;
pub mod print;
pub mod rows;
mod sheet;
#[cfg(test)]
mod turns;
mod window;

use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use super::clock::now_ms;
use super::geometry::{Point, Rect};
use super::marks::{Board, Cover, Follower, PAINTED_MS, Painted, Stuck, Taken, Went};
use super::screen::{Bgra, Eye, FrameSource, capture_at};
use super::style::Stick;
use hunt::{Hunt, Memory};
use plain::{Plain, Step, moved};
use print::{Before, By, Coats, ENOUGH, Glimpse, Place, Print, SURE, THROUGH};

/// How often the capture is asked to stay open.
const STAY_OPEN_MS: f64 = 4_000.0;
/// If something is nowhere for this long, it is no longer in view. Less if it was moving: it has gone out.
const GRACE_MS: f64 = 150.0;
const GRACE_MOVING_MS: f64 = 40.0;
/// A light that goes on and off is not off for longer.
const OFF_MS: f64 = 1_000.0;
/// It was moving if it did this long ago, and until then it is taken to go on as fast.
const MOVING_MS: f64 = 200.0;
/// What is in its place still changes if it did this long ago. If it goes on for longer than `VIDEO_MS`, and it has changed more
/// than a page does while it loads, it is a video: there it stays where it was drawn.
const QUIET_MS: f64 = 250.0;
const VIDEO_MS: f64 = 1_000.0;
const VIDEO_CHANGES: u32 = 6;
/// The whole screen is searched at most this often.
const SEARCH_MS: f64 = 200.0;
/// An image that has not been looked at for longer may not be the screen any more.
const FRESH_MS: f64 = 1_000.0;
/// What it is about, at least, in points: around the tip of an arrow.
const LEAST_CORE: f64 = 44.0;
/// Less than this part of how it usually looks there, and it may have gone somewhere else.
const SAME: f64 = 0.9;
/// And somewhere else, it has to be at least this part of it.
const ELSEWHERE: f64 = 0.7;
/// Half hidden, it can go on for this long without being sure of it.
const UNSURE_MS: f64 = 300.0;
/// What it is about is hidden if less than this of it is seen.
const HIDDEN: f64 = 0.2;
/// While what moves is only what the app draws, an image each time this passes is enough to see that something else does.
const GLANCE_MS: f64 = 33.0;
/// Unless something of what is followed moved this long ago.
const RECENT_MS: f64 = 500.0;
/// What moves by itself in a drawing can go this much out of where it is at rest.
const BEAT: f64 = 8.0;
/// How long the model can take to draw on an image that it has been given.
const ANSWER_MS: f64 = 20_000.0;
/// If there is no image of the monitor for this long, a mark on something that moves is shown where it was drawn.
const NO_IMAGE_MS: f64 = 500.0;
/// However slow the computer is, it is taken to look at an image in this long.
const LATE_MS: f64 = 300.0;
/// The first image of a monitor that was not being looked at comes in less than this, if it comes.
const SOON_MS: f64 = 2_000.0;
/// Whoever asks for a mark may do it before what it is for is on the screen: this long after it is drawn, what comes out where there
/// was nothing is what it is about. It is all there once it has not changed for a while.
const COMES_OUT_MS: f64 = 2_000.0;
const SETTLES_MS: f64 = 100.0;
/// Another program that asks for a mark counts with what it has just put on the screen, which the app sees up to this long after.
const ARRIVES_MS: f64 = 200.0;
/// If it has only just begun to go, the next image says whether it goes on. It comes in less than this.
const GOES_ON_MS: f64 = 100.0;

/// The newest image of a monitor.
struct Look {
    display: Rect,
    image: Arc<Bgra>,
    /// When it was on the screen.
    at: f64,
}

/// A monitor as its images have it: where it is on the desktop, and how many pixels it has.
type Monitor = (Rect, (u32, u32));

impl Look {
    fn monitor(&self) -> Monitor {
        (self.display, (self.image.width, self.image.height))
    }

    /// Pixels in a unit of the desktop.
    fn scale(&self) -> f64 {
        f64::from(self.image.width) / self.display.w.max(1.0)
    }
}

/// `was` is a monitor that `now` has taken the place of: it has another size, or it is somewhere else.
fn is_replaced(was: Monitor, now: Monitor) -> bool {
    was != now && was.0.intersection(&now.0).is_some()
}

/// The newest image of each monitor, and when the first one was taken since the last time: until then, the one before was on the screen.
type News = Vec<(Look, f64)>;

#[derive(Default)]
struct Inbox {
    looks: News,
    /// The marks have changed.
    is_poked: bool,
}

/// What follows the marks of a board.
pub struct Glue {
    inbox: Mutex<Inbox>,
    signal: Condvar,
    /// There is something to follow.
    is_on: AtomicBool,
    /// Until when each image counts: something that is followed is moving, or it is not known where it is.
    busy_until: AtomicU64,
    /// Until when the images are remembered: the model may draw on something that has moved since.
    expects_until: AtomicU64,
    board: Weak<Board>,
}

impl Glue {
    fn expects_until(&self) -> f64 {
        f64::from_bits(self.expects_until.load(Ordering::SeqCst))
    }

    fn expects(&self, now: f64) -> bool {
        now < self.expects_until()
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The images that have come since the last time, and whether the marks have changed. It waits for something, at most `ms`.
    fn wait(&self, ms: Option<f64>) -> (News, bool) {
        let mut inbox = self.lock();
        let until = ms.map(|ms| now_ms() + ms);
        while inbox.looks.is_empty() && !inbox.is_poked {
            let left = until.map_or(3_600_000.0, |u| u - now_ms());
            if left <= 0.0 {
                break;
            }
            let wait = Duration::from_micros((left * 1000.0) as u64);
            inbox = self.signal.wait_timeout(inbox, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
        (std::mem::take(&mut inbox.looks), std::mem::take(&mut inbox.is_poked))
    }
}

impl Eye for Glue {
    fn see(&self, image: &Arc<Bgra>, display: Rect, at: f64) {
        if !self.is_on.load(Ordering::SeqCst) && !self.expects(at) {
            return;
        }
        let mut inbox = self.lock();
        let first = inbox.looks.iter().find(|(l, _)| l.display == display).map_or(at, |(_, first)| *first);
        inbox.looks.retain(|(l, _)| l.display != display);
        inbox.looks.push((Look { display, image: image.clone(), at }, first));
        drop(inbox);
        self.signal.notify_all();
    }

    fn own(&self, display: Rect, at: f64) -> Vec<Rect> {
        self.board.upgrade().map_or_else(Vec::new, |b| b.moving(at, display).iter().map(|r| r.inset(-BEAT)).collect())
    }

    fn pause(&self, display: Rect, now: f64) -> f64 {
        let is_busy = now < f64::from_bits(self.busy_until.load(Ordering::SeqCst));
        let is_ours = || self.board.upgrade().is_some_and(|b| !b.moving(now, display).is_empty());
        if !is_busy && is_ours() { GLANCE_MS } else { 0.0 }
    }
}

impl Follower for Glue {
    fn poke(&self) {
        self.lock().is_poked = true;
        self.signal.notify_all();
    }

    fn expect(&self, on: bool) {
        let until = if on { now_ms() + ANSWER_MS } else { 0.0 };
        let had = f64::from_bits(self.expects_until.swap(until.to_bits(), Ordering::SeqCst));
        if !on && had != 0.0 {
            // What was remembered can go.
            self.poke();
        }
    }
}

/// From now on, the marks of `board` stay with what they are about.
pub fn start(board: &Arc<Board>, frames: Arc<dyn FrameSource>) {
    let glue = follower(board, &*frames);
    let board = Arc::downgrade(board);
    if let Err(e) = std::thread::Builder::new().name("glue".into()).spawn(move || run(&glue, &board, &frames)) {
        eprintln!("glue: {e}");
    }
}

/// Whoever is told when the marks change, and sees the images.
fn follower(board: &Arc<Board>, frames: &dyn FrameSource) -> Arc<Glue> {
    let glue = Arc::new(Glue {
        inbox: Mutex::default(),
        signal: Condvar::new(),
        is_on: AtomicBool::new(false),
        busy_until: AtomicU64::new(0f64.to_bits()),
        expects_until: AtomicU64::new(0f64.to_bits()),
        board: Arc::downgrade(board),
    });
    board.set_follower(glue.clone());
    let eye: Arc<dyn Eye> = glue.clone();
    frames.follow(&eye);
    glue
}

fn run(glue: &Glue, board: &Weak<Board>, frames: &Arc<dyn FrameSource>) {
    let mut followed = Followed::default();
    loop {
        let (news, _) = glue.wait(followed.rests(glue, now_ms()));
        let Some(board) = board.upgrade() else { return };
        followed.turn(glue, &board, frames, news, &now_ms);
    }
}

/// The marks that are followed, and what is known from one image to the next one.
#[derive(Default)]
struct Followed {
    held: Vec<Held>,
    /// The ones on something that moves by itself.
    hunts: Vec<Hunt>,
    memory: Memory,
    /// The ones that have come and still wait for an image of their monitor.
    come: Vec<Stuck>,
    /// The last image of each monitor, for a mark that comes when nothing moves.
    last: Vec<Look>,
    /// When the captures were last asked to stay open.
    asked: Option<f64>,
    /// How long after being on the screen the images are looked at, the slow ones above all.
    late: f64,
}

impl Followed {
    /// For how long there is nothing to do if nobody says anything. None: until then.
    fn rests(&self, glue: &Glue, now: f64) -> Option<f64> {
        // An image that does not come in a while is not about to: it says so when it does.
        let is_waiting = self.come.iter().any(|c| now - c.drawn_at < SOON_MS)
            || self.held.iter().any(|h| h.is_in_doubt(now) || h.is_missed())
            || self.hunts.iter().any(|h| h.is_in_doubt(now));
        let is_idle = self.held.is_empty() && self.hunts.is_empty() && self.come.is_empty();
        match () {
            () if is_waiting => Some(30.0),
            () if !is_idle => Some(1_000.0),
            // Nobody may say that the order is over.
            () if !self.memory.is_empty() => Some((glue.expects_until() - now).max(0.0) + 1.0),
            () => None,
        }
    }

    /// The images that have come, or the marks that have changed: where each one is now. `clock`: what time it is.
    fn turn(&mut self, glue: &Glue, board: &Board, frames: &Arc<dyn FrameSource>, news: News, clock: &dyn Fn() -> f64) {
        let Followed { held, hunts, memory, come, last, asked, late } = self;
        let now = clock();
        if glue.expects(now) {
            news.iter().for_each(|(look, _)| memory.keep(look));
        }
        // What was known in a monitor that is not as it was does not count: its marks come again, from where they are.
        for new in news.iter().map(|(look, _)| look.monitor()) {
            let of_held = held.iter().filter(|h| is_replaced(h.monitor(), new)).map(Held::news);
            let old: Vec<Went> = of_held.chain(hunts.iter().filter(|h| is_replaced(h.monitor(), new)).map(Hunt::news)).collect();
            if !old.is_empty() {
                board.settle(&old, now);
            }
            held.retain(|h| !is_replaced(h.monitor(), new));
            hunts.retain(|h| !is_replaced(h.monitor(), new));
            last.retain(|l| !is_replaced(l.monitor(), new));
        }
        let stuck = board.stuck(now);
        if stuck.is_empty() {
            glue.is_on.store(false, Ordering::SeqCst);
            (*held, *hunts, *come, *last, *asked) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None);
            if !glue.expects(now) {
                memory.forget();
            }
            return;
        }
        glue.is_on.store(true, Ordering::SeqCst);
        held.retain(|h| stuck.iter().any(|s| h.is_of(s)));
        hunts.retain(|h| stuck.iter().any(|s| h.is_of(s)));
        come.retain(|c| stuck.iter().any(|s| c.is_as(s)));
        for mark in stuck {
            let is_known = held.iter().any(|h| h.is_of(&mark)) || hunts.iter().any(|h| h.is_of(&mark));
            if !is_known && !come.iter().any(|c| c.is_as(&mark)) {
                come.push(mark);
                *asked = None;
            }
        }
        if asked.is_none_or(|at| now - at >= STAY_OPEN_MS) {
            *asked = Some(now);
            let known = held.iter().map(|h| h.display).chain(hunts.iter().map(|h| h.display));
            for area in known.chain(come.iter().map(|s| s.subject)) {
                if let Some(capture) = capture_at(frames, grown(area)) {
                    capture.wake();
                }
            }
        }
        for hunt in hunts.iter_mut().filter(|h| h.is_unsure() && !news.iter().any(|(look, _)| look.display == h.display)) {
            let (at, display) = (now, hunt.display);
            hunt.look_again(last.iter().find(|l| l.display == display), at, &|area, most| board.cover_in(at, display, area, most));
        }
        // On a still screen no other image comes: what the marks hid while they moved is looked for in the last one when they rest.
        let at = now - *late;
        for last in last.iter().filter(|l| l.at < at && !news.iter().any(|(look, _)| look.display == l.display)) {
            let is_missed = held.iter().any(|h| h.display == last.display && h.is_missed());
            if is_missed && board.were_still(at - PAINTED_MS, at, last.display) {
                let look = Look { display: last.display, image: last.image.clone(), at };
                see(held, &look, Some(last), &through(board, &look, vec![Taken { at, until: at }]), &|| worn(board, &look));
            }
        }
        for (look, first) in news {
            let before = last.iter().position(|l| l.display == look.display).map(|i| last.swap_remove(i));
            last.retain(|l| l.display.intersection(&look.display).is_none());
            let was = before.iter().map(|b| Taken { at: b.at, until: first });
            let taken = was.chain([Taken { at: look.at, until: look.at }]).collect();
            see(held, &look, before.as_ref(), &through(board, &look, taken), &|| worn(board, &look));
            for hunt in hunts.iter_mut().filter(|h| h.display == look.display) {
                if let Some(before) = &before {
                    hunt.rest(before, look.at, &|area, most| board.cover_in(before.at, look.display, area, most));
                }
                hunt.look(&look, &|area, most| board.cover_in(look.at, look.display, area, most));
            }
            *late = (clock() - look.at).max(0.9 * *late).clamp(0.0, LATE_MS);
            last.push(look);
        }
        let mut covers: Vec<(Rect, Option<Cover>)> = Vec::new();
        let mut covered = |display: Rect| {
            covers.iter().position(|c| c.0 == display).unwrap_or_else(|| {
                covers.push((display, board.cover(now, display)));
                covers.len() - 1
            });
            covers.iter().find(|c| c.0 == display).and_then(|c| c.1.clone())
        };
        for mark in std::mem::take(come) {
            let is_hunt = mark.stick == Stick::Object;
            let Some(look) = newest(last, &mark, frames, now) else {
                if is_hunt && now - mark.drawn_at >= NO_IMAGE_MS {
                    let still = Went { id: mark.id, drawn_at: mark.drawn_at, moved: Point::new(0.0, 0.0), grown: 1.0, is_away: false };
                    board.went(&[still], now);
                }
                come.push(mark);
                continue;
            };
            if is_hunt {
                hunts.push(Hunt::new(mark, look, memory, &|area, most| board.cover_in(look.at, look.display, area, most)));
                continue;
            }
            let cover = covered(look.display);
            held.push(Held::new(mark, look, cover.as_ref(), &|image| board.painted(&[image], look.display), held));
        }
        let (now, late) = (clock(), *late);
        for look in last.iter() {
            let is_there = |display: Rect| display == look.display;
            let seen = through(board, look, vec![Taken { at: look.at, until: now }]);
            held.iter_mut().filter(|h| is_there(h.display)).for_each(|h| h.rest(look, now - late, &seen));
            let covers = |area: Rect, most: f64| board.cover_in(now, look.display, area, most);
            hunts.iter_mut().filter(|h| is_there(h.display)).for_each(|h| h.rest(look, now - late, &covers));
        }
        if !glue.expects(now) && come.iter().all(|c| now - c.drawn_at >= SOON_MS) {
            memory.forget();
        }
        held.iter_mut().for_each(|h| h.decide(now, late));
        if hunts.iter().any(|h| h.is_on(now)) || held.iter().any(|h| h.is_in_doubt(now) || now - h.moved_at < RECENT_MS) {
            glue.busy_until.store((now + RECENT_MS).to_bits(), Ordering::SeqCst);
        }
        let news: Vec<Went> = held.iter().map(Held::news).chain(hunts.iter().map(Hunt::news)).collect();
        board.followed(&news, held.iter().filter(|h| h.is_elsewhere(now)).map(|h| (h.id, h.drawn_at)).collect(), now);
    }
}

/// A point is an area too.
fn grown(area: Rect) -> Rect {
    Rect::new(area.x, area.y, area.w.max(1.0), area.h.max(1.0))
}

/// The screen as it is now where a mark is. None if there is still no image of it: the one of a capture that was closed is old.
fn newest<'a>(last: &'a mut Vec<Look>, mark: &Stuck, frames: &Arc<dyn FrameSource>, now: f64) -> Option<&'a Look> {
    let middle = mark.subject.middle();
    let capture = capture_at(frames, grown(mark.subject));
    let is_now = |at: f64| at >= now - FRESH_MS;
    let is_open = capture.as_ref().is_some_and(|c| is_now(c.checked_at()));
    last.retain(|l| !l.display.contains(middle) || is_open || is_now(l.at));
    if !last.iter().any(|l| l.display.contains(middle)) {
        let frame = capture.filter(|_| is_open)?.latest()?;
        last.push(Look { display: frame.geometry.display, image: frame.original.clone()?, at: frame.captured_at });
    }
    last.iter().find(|l| l.display.contains(middle))
}

/// What the app has painted in an image that things are looked for in.
#[derive(Clone)]
struct Worn {
    /// Each way in which it may have been.
    coats: Rc<Coats>,
    /// The marks were moving.
    is_moving: bool,
}

/// The marks as they are in an image of a monitor: while they move, nobody knows how they were exactly then.
fn worn(board: &Board, look: &Look) -> Worn {
    let is_moving = !board.were_still(look.at - PAINTED_MS, look.at, look.display);
    Worn { coats: coats(board.painted(&[Taken { at: look.at, until: look.at }], look.display), look), is_moving }
}

fn coats(painted: Painted, look: &Look) -> Rc<Coats> {
    let (display, scale) = (look.display, look.scale());
    let at = move |x: i32, y: i32| Point::new(display.x + f64::from(x) / scale, display.y + f64::from(y) / scale);
    let seen = |one: Painted| -> Box<dyn Fn(i32, i32) -> Option<f64>> { Box::new(move |x, y| one.seen(at(x, y))) };
    painted.each().into_iter().map(seen).collect()
}

/// How much is seen of each pixel of some images of a monitor, one after another, through what the marks had painted in them, where that
/// comes out in the captures.
fn through<'a>(board: &'a Board, look: &Look, taken: Vec<Taken>) -> impl Fn(i32, i32) -> Option<f64> + 'a {
    let (painted, display, scale) = (OnceCell::new(), look.display, look.scale());
    move |x, y| {
        let painted: &Painted = painted.get_or_init(|| board.painted(&taken, display));
        painted.seen(Point::new(display.x + f64::from(x) / scale, display.y + f64::from(y) / scale))
    }
}

/// Nothing of the app is there: something can be known by what it shows.
fn is_bare(seen: Option<f64>) -> bool {
    seen == Some(1.0)
}

/// The last image of a monitor before another one, and what has happened between the two: it is slow to know, and the same for all.
struct Since<'a> {
    before: &'a Look,
    look: &'a Look,
    step: &'a OnceCell<Step>,
    looks: &'a Cell<usize>,
    guess: By,
    scale: f64,
    seen: print::Seen<'a>,
}

impl Since<'_> {
    fn step(&self) -> &Step {
        self.step.get_or_init(|| Step::between(&self.before.image, &self.look.image, self.guess, self.scale, self.seen))
    }

    fn takes_out(&self, place: Rect) -> bool {
        self.step().takes_out(place, &self.before.image, &self.look.image, self.seen)
    }

    /// What it was known by in the place of something that was `by` further, without what has stayed.
    fn left(&self, core: Rect, by: By) -> Option<Print> {
        Print::left(&self.before.image, &self.look.image, core, by, self.scale, self.seen)
    }
}

/// Where each one is in a new image of its monitor. `before`: the last one that was looked at. `seen`: how much is seen of each pixel
/// of the two through what the app had painted. `worn`: that, only in this one.
fn see(held: &mut [Held], look: &Look, before: Option<&Look>, seen: print::Seen, worn: &dyn Fn() -> Worn) {
    // One that has gone far shows the way to the ones that went with it.
    let mut ways: Vec<By> = Vec::new();
    // The whole screen, once: it is the slow one.
    let mut can_search = true;
    let (step, painted, looks) = (OnceCell::new(), OnceCell::new(), Cell::new(print::LOOKS));
    let mut were = vec![((0, 0), false); held.len()];
    for (h, were) in held.iter_mut().zip(&mut were).filter(|(h, _)| h.display == look.display) {
        if let Some(before) = before {
            h.rest(before, look.at, seen);
        }
        h.worn = painted.get_or_init(worn).clone();
        *were = (h.by, h.is_sure());
        let (was, guess, scale) = (h.by, h.way(look.at), h.sharp);
        let before = before.filter(|b| b.monitor() == look.monitor());
        let since = before.map(|before| Since { before, look, step: &step, looks: &looks, guess, scale, seen });
        h.look(look, since.as_ref(), &ways, &mut can_search, seen);
        if h.is_known() && h.lost.is_none() && h.by != was && !ways.contains(&h.by) {
            ways.push(h.by);
        }
    }
    // If nobody knows where the ones on nothing have gone, another one that was next to them and has gone too says it.
    for i in 0..held.len() {
        if held[i].plain.is_none() || !held[i].is_known() || held[i].display != look.display {
            continue;
        }
        let guides = guides(&held[i], were[i], held, &were);
        let of = |g: &Guide| held.iter().find(|h| h.is_as(g.of) && h.is_seen_by_itself() && ways.contains(&h.by));
        let best = guides.iter().find(|g| !g.is_on_another).filter(|_| !held[i].is_sure());
        let there = best.and_then(|g| of(g).map(|h| ((h.by.0 + g.apart.0, h.by.1 + g.apart.1), h.known_in())));
        held[i].guides = guides;
        if let Some((by, view)) = there {
            held[i].goes_to(by, view, look, seen);
        }
    }
}

/// Another mark, that is known by itself, and what it says of where one on nothing is.
#[derive(Clone, Copy)]
struct Guide {
    of: (u64, f64),
    /// How much further than it this one has gone.
    apart: By,
    /// One of the two has gone somewhere without the other one: it says nothing.
    is_on_another: bool,
}

/// The ones that there are after an image, the closest one first. `was`, `were`: how far they had gone until then, and if that was known.
fn guides(one: &Held, was: (By, bool), held: &[Held], were: &[(By, bool)]) -> Vec<Guide> {
    let far = |h: &Held| (h.place.x - one.place.x).abs() + (h.place.y - one.place.y).abs();
    let went = |from: By, to: By| (to.0 - from.0, to.1 - from.1);
    let is_sure = one.is_sure();
    let of = |(other, (from, was_sure)): (&Held, &(By, bool))| {
        let last = one.guides.iter().find(|g| other.is_as(g.of)).copied();
        if !other.is_seen_by_itself() {
            return last;
        }
        let (goes, its) = (went(was.0, one.by), went(*from, other.by));
        let is_on_another = match was.1 && *was_sure {
            // There is always some pixel of difference.
            true if is_sure && ((goes.0 - its.0).abs() > 3 || (goes.1 - its.1).abs() > 3) => true,
            true if is_sure && its != (0, 0) => false,
            // This one has just gone nobody knows where.
            true if !is_sure && its == (0, 0) => true,
            _ => last.is_some_and(|g| g.is_on_another),
        };
        let apart = if is_sure { went(other.by, one.by) } else { last?.apart };
        Some(Guide { of: (other.id, other.drawn_at), apart, is_on_another })
    };
    let mut others: Vec<_> = held.iter().zip(were).filter(|(h, _)| h.display == one.display && h.plain.is_none()).collect();
    others.sort_by(|a, b| far(a.0).total_cmp(&far(b.0)));
    others.into_iter().filter_map(of).collect()
}

/// When something is not where it was, nor anywhere.
struct Lost {
    since: f64,
    was_moving: bool,
    /// Its page was going somewhere, and has taken it out of view. Otherwise, there is something else in its place.
    is_out: bool,
    /// What there is in its place, and when it last changed.
    glimpse: Glimpse,
    changed_at: f64,
    changes: u32,
}

/// What has happened to what a mark is about since another program asked for it, while the screen that it counted with may not have come.
#[derive(Clone, Copy, Default)]
struct Fresh {
    /// In how many images it was somewhere else than in the one before.
    steps: u32,
    /// In one of them it was not there.
    is_gone: bool,
}

impl Fresh {
    /// What goes little by little was already there. What is somewhere else at once may have been put there just before.
    fn is_going(&self) -> bool {
        self.steps >= 2 && !self.is_gone
    }
}

/// Pixels of an image of `display` in a unit of the desktop, and the scale of the letters: a monitor twice as sharp has them twice as
/// big.
fn scales(image: &Bgra, display: Rect) -> (f64, f64) {
    let scale = f64::from(image.width) / display.w.max(1.0);
    (scale, (f64::from(image.height) / 1080.0).clamp(1.0, 3.0).max(scale))
}

/// What is looked at of an area of the desktop, in pixels of the image.
fn core_of(area: Rect, display: Rect, scale: f64) -> Rect {
    let (dx, dy) = (((LEAST_CORE - area.w) / 2.0).max(0.0), ((LEAST_CORE - area.h) / 2.0).max(0.0));
    let (x, y) = (area.x - dx - display.x, area.y - dy - display.y);
    Rect::new(x * scale, y * scale, (area.w + 2.0 * dx) * scale, (area.h + 2.0 * dy) * scale)
}

/// A mark, and what it is about.
struct Held {
    id: u64,
    drawn_at: f64,
    fresh: Option<Fresh>,
    display: Rect,
    /// How many pixels the images of its monitor have.
    pixels: (u32, u32),
    /// When the image was on the screen where it was chosen: what it has gone counts from there.
    since: f64,
    /// With nothing to know it by, the other ones, the closest one first.
    guides: Vec<Guide>,
    /// What it is about, where it was, on the desktop.
    place: Rect,
    /// Pixels of the image in a unit of the desktop.
    scale: f64,
    /// Where what it is about was in the image where it was chosen, and the scale of the letters there.
    core: Rect,
    sharp: f64,
    print: Option<Print>,
    /// There is nothing in the place itself: it goes with what goes around it.
    plain: Option<Plain>,
    /// When what it is about last came out, if it was drawn before.
    came_at: Option<f64>,
    /// How far it has gone, in pixels of the image.
    by: By,
    /// Pixels per millisecond.
    speed: (f64, f64),
    seen_at: f64,
    moved_at: f64,
    /// How much of it is usually seen where it is, and when it was last sure that it was there.
    usual: f64,
    sure_at: f64,
    /// Where what it is about was last seen, besides what is around it. If it has gone on without it, it is behind something.
    bare_at: By,
    is_hidden: bool,
    /// It looks another way and nothing has gone from there: where there is another one like it, it is not it.
    is_changed: bool,
    /// How much of what it is about was seen there in the last image: all of it, if there is too little to say.
    whole: f64,
    /// What the app had painted in the last image, and if that hid it.
    worn: Worn,
    is_blind: bool,
    lost: Option<Lost>,
    searched_at: f64,
    is_away: bool,
    /// It is over something that never stops changing.
    is_on_video: bool,
}

impl Held {
    /// `cover`: what the marks cover now, where they come out in the captures. `painted`: what they had painted in an image of the
    /// monitor.
    fn new(mark: Stuck, look: &Look, cover: Option<&Cover>, painted: &dyn Fn(Taken) -> Painted, others: &[Held]) -> Held {
        // Whoever has seen an image has chosen the place in it. The others count with the screen, and the image may be from before.
        let counts_on_screen = mark.is_outside || mark.seen.is_none();
        let mut held = Held::on(mark, look, cover, painted, others);
        held.fresh = (counts_on_screen && look.at < held.drawn_at + ARRIVES_MS).then(Fresh::default);
        held
    }

    /// On the image where its place was chosen, if there is one, and on this one.
    fn on(mark: Stuck, look: &Look, cover: Option<&Cover>, painted: &dyn Fn(Taken) -> Painted, others: &[Held]) -> Held {
        let display = look.display;
        let (scale, sharp) = scales(&look.image, display);
        let s = mark.subject;
        let core = core_of(s, display, scale);
        let on_desktop = |x: i32, y: i32| Point::new(display.x + f64::from(x) / scale, display.y + f64::from(y) / scale);
        // The marks do not hide it now: it will be seen, if it is still there.
        let is_in_view = |x: i32, y: i32| cover.is_none_or(|c| c.seen(on_desktop(x, y)).is_some_and(|k| k >= THROUGH));
        // Each one was the last image when the mark was drawn, or it has come later. It can still have the ones that have just gone.
        let as_drawn = |at: f64| painted(Taken { at, until: mark.drawn_at.max(at) });
        let last = as_drawn(look.at);
        let in_look = |x: i32, y: i32| last.seen(on_desktop(x, y)).filter(|_| is_in_view(x, y));
        let mut held = Held {
            id: mark.id,
            drawn_at: mark.drawn_at,
            fresh: None,
            display,
            pixels: look.monitor().1,
            since: look.at,
            guides: Vec::new(),
            place: s,
            scale,
            core,
            sharp,
            print: None,
            plain: None,
            came_at: None,
            by: (0, 0),
            speed: (0.0, 0.0),
            seen_at: look.at,
            moved_at: f64::NEG_INFINITY,
            usual: 1.0,
            sure_at: look.at,
            bare_at: (0, 0),
            is_hidden: false,
            is_changed: false,
            whole: 1.0,
            worn: Worn { coats: coats(last.clone(), look), is_moving: false },
            is_blind: false,
            lost: None,
            searched_at: f64::NEG_INFINITY,
            is_away: false,
            is_on_video: false,
        };
        // Where it was chosen, and where it is now: the page may have moved while the model answered.
        let is_same_size = |image: &Bgra| (image.width, image.height) == held.pixels;
        let mut plain_since = None;
        if let Some(seen) = mark.seen.filter(|s| s.display == display && is_same_size(&s.image)) {
            // The one that the model has does not have the marks. Another one can have the ones of then.
            let then = seen.cover.as_ref().map(|cover| (cover, as_drawn(seen.at)));
            let is_as = |k: f64, other: Option<f64>| other.is_some_and(|other| (other - k).abs() < 0.02);
            let in_seen = |x: i32, y: i32| {
                let Some((cover, then)) = &then else { return Some(1.0) };
                let at = on_desktop(x, y);
                then.seen(at).filter(|k| is_as(*k, cover.seen(at)))
            };
            let in_both = |x: i32, y: i32| in_seen(x, y).filter(|k| is_as(*k, last.seen(on_desktop(x, y))));
            held.print = Print::take(&seen.image, core, sharp, &|x, y| in_seen(x, y).filter(|_| is_in_view(x, y)));
            if held.print.as_ref().is_none_or(|p| !p.has_core()) {
                let mut plain = Plain::new(&seen.image, core, sharp, &in_seen);
                let step = Step::between(&seen.image, &look.image, (0, 0), sharp, &in_both);
                if plain.step(&step, &seen.image, &look.image, look.at, &in_both) {
                    if plain.by() != (0, 0) {
                        let left = |x: i32, y: i32| in_both(x, y).filter(|_| is_in_view(x, y));
                        held.print = Print::left(&seen.image, &look.image, core, (0, 0), sharp, &left);
                    }
                    (held.since, held.plain) = (seen.at, Some(plain));
                    held.goes_along(look, &in_look);
                    held.comes_out(look, &in_look);
                    return held;
                }
            }
            if !held.print.as_ref().is_some_and(Print::has_core)
                && let Some(with) = others.iter().find(|h| h.display == display && h.since == seen.at && h.by != (0, 0) && h.is_sure())
            {
                // Another one that was drawn on the same image has gone, and nothing says that this one has not.
                (held.since, held.plain) = (seen.at, Some(Plain::new(&seen.image, core, sharp, &in_seen)));
                held.goes_to(with.by, with.known_in(), look, &in_look);
                return held;
            }
            let ways: Vec<By> = others.iter().filter(|h| h.display == display && h.lost.is_none()).map(|h| h.by).collect();
            let (coats, looks) = (&*held.worn.coats, Cell::new(print::LOOKS));
            let ways: Ways = (&ways, &|_| false, Some(Before { image: &seen.image, looks: &looks }));
            let place = held.print.as_ref().and_then(|p| find(p, (&look.image, coats), (0, 0), (0, 0), ways, 0.0, &mut true));
            if let Some(place) = place.filter(|p| p.like >= SURE) {
                held.since = seen.at;
                held.found(place, look);
                return held;
            }
            plain_since = held.print.is_none().then_some(seen.at);
        }
        // The screen is another one already: it stays with what there is.
        held.stays(look, &in_look);
        if let (None, Some(at)) = (&held.print, plain_since) {
            held.since = at;
        }
        held
    }

    /// It is about what there is in its place in this image. `seen`: how much is seen of it through what the app had painted.
    fn stays(&mut self, look: &Look, seen: print::Seen) {
        self.print = Print::take(&look.image, self.core, self.sharp, seen);
        self.plain = self.print.as_ref().is_none_or(|p| !p.has_core()).then(|| Plain::new(&look.image, self.core, self.sharp, seen));
    }

    /// `last` was on the screen until then. If by then all that whoever asked for the mark counted with had come, it is about what
    /// there is in its place, unless it has seen it go.
    fn rest(&mut self, last: &Look, until: f64, seen: print::Seen) {
        let Some(fresh) = self.fresh.filter(|_| until >= self.drawn_at + ARRIVES_MS) else { return };
        if !fresh.is_going() && self.moved_at == last.at && until < last.at + GOES_ON_MS {
            return;
        }
        self.fresh = None;
        // What is around it does not say it: the frame of a browser and the desktop are always there.
        let coats = self.worn.coats.clone();
        let is_there = |print: &Print, least: f64| print.core_at(&last.image, &coats, (0, 0)).is_some_and(|like| like >= least);
        let is_as_it_was = self.lost.is_none() && self.by == (0, 0) && self.print.as_ref().is_some_and(|p| is_there(p, SAME));
        if fresh.is_going() || is_as_it_was {
            return;
        }
        let was = (self.print.take(), self.plain.take());
        (self.by, self.bare_at, self.speed, self.moved_at) = ((0, 0), (0, 0), (0.0, 0.0), f64::NEG_INFINITY);
        (self.since, self.seen_at, self.sure_at, self.usual, self.whole) = (last.at, last.at, last.at, 1.0, 1.0);
        (self.guides, self.lost, self.is_hidden, self.is_away, self.is_on_video) = (Vec::new(), None, false, false, false);
        self.stays(last, seen);
        if self.plain.is_some() && was.0.as_ref().is_some_and(|p| is_there(p, SURE)) {
            // With the mark itself over all of it, there is less to know it by than before.
            (self.print, self.plain) = was;
        }
        self.came_at = self.plain.is_none().then_some(last.at);
    }

    /// How far it goes from its last image to this time.
    fn way(&self, now: f64) -> By {
        let ahead = (now - self.seen_at).clamp(0.0, MOVING_MS);
        ((self.speed.0 * ahead).round() as i32, (self.speed.1 * ahead).round() as i32)
    }

    /// Something has just come out where it was drawn, and there was nothing: it is what it is about.
    fn comes_out(&mut self, look: &Look, seen: print::Seen) -> bool {
        let is_coming = self.came_at.is_some_and(|at| look.at - at < SETTLES_MS);
        let is_on_nothing = self.plain.as_ref().is_some_and(Plain::is_in_view);
        if look.at - self.drawn_at >= COMES_OUT_MS || self.by != (0, 0) || !is_coming && !is_on_nothing {
            return false;
        }
        // It is all there, also if it has gone somewhere else already.
        let is_the_same = |p: &Print| p.near(&look.image, None, &self.worn.coats, (0, 0), (0, 0)).is_some_and(|place| place.like >= SAME);
        if is_coming && self.print.as_ref().is_some_and(is_the_same) {
            return false;
        }
        let print = Print::take(&look.image, self.core, self.sharp, seen);
        let Some(print) = print.filter(Print::has_core) else {
            self.plain.iter_mut().for_each(|p| p.comes_out(&look.image, seen));
            return false;
        };
        (self.print, self.plain, self.came_at) = (Some(print), None, Some(look.at));
        self.found(Place { by: (0, 0), like: 1.0 }, look);
        true
    }

    /// It is where its place says.
    fn goes_along(&mut self, look: &Look, seen: print::Seen) {
        let Some(plain) = &mut self.plain else { return };
        plain.look_for_little(&look.image, look.at, seen);
        let (by, is_seen) = (plain.by(), plain.is_seen());
        self.found(Place { by, like: 1.0 }, look);
        self.is_away = !is_seen;
    }

    /// Another one, that is known by what there is in that part of the image, says that it is there.
    fn goes_to(&mut self, by: By, view: Option<Rect>, look: &Look, seen: print::Seen) {
        if let Some(plain) = &mut self.plain {
            plain.found(by, view, &look.image, look.at, seen);
        }
        self.goes_along(look, seen);
    }

    /// The part of the image where what it is known by is.
    fn known_in(&self) -> Option<Rect> {
        self.print.as_ref().and_then(|p| p.area(self.by))
    }

    /// What it is about says where it is, and it is seen.
    fn is_seen_by_itself(&self) -> bool {
        self.is_known() && self.plain.is_none() && self.print.is_some() && self.lost.is_none() && !self.is_away
    }

    /// It is known what it is about.
    fn is_known(&self) -> bool {
        self.fresh.is_none_or(|f| f.is_going())
    }

    /// It is known where it is, or that it is out of view.
    fn is_sure(&self) -> bool {
        self.lost.is_none() && self.plain.as_ref().is_none_or(Plain::is_sure)
    }

    fn monitor(&self) -> Monitor {
        (self.display, self.pixels)
    }

    fn is_of(&self, mark: &Stuck) -> bool {
        self.is_as((mark.id, mark.drawn_at))
    }

    /// It is that one, and not another one that has taken its name.
    fn is_as(&self, (id, drawn_at): (u64, f64)) -> bool {
        (self.id, self.drawn_at) == (id, drawn_at)
    }

    /// Whether it is still to be decided what it is about, or if it is in view.
    fn is_in_doubt(&self, now: f64) -> bool {
        self.fresh.is_some() && now - self.drawn_at < SOON_MS || self.lost.is_some() && !self.is_away && !self.is_on_video
    }

    /// Its place says nothing now of what it is about: that has gone out of view with its page, or nobody knows where it is.
    fn is_elsewhere(&self, now: f64) -> bool {
        let is_past = self.plain.as_ref().is_some_and(|p| !p.is_in_view());
        let is_out = self.is_hidden || is_past || self.lost.as_ref().is_some_and(|lost| lost.is_out);
        self.is_away && is_out || self.is_blind || self.is_in_doubt(now)
    }

    /// The marks that were moving did not let it be seen in the last image.
    fn is_missed(&self) -> bool {
        self.worn.is_moving && (self.lost.is_some() || self.is_blind)
    }

    fn found(&mut self, place: Place, look: &Look) {
        let at = look.at;
        if place.by != self.by {
            let ms = at - self.seen_at;
            let went = |to: i32, from: i32| f64::from(to - from) / ms;
            let is_known = self.lost.is_none() && ms > 0.0 && ms < MOVING_MS;
            self.speed = if is_known { (went(place.by.0, self.by.0), went(place.by.1, self.by.1)) } else { (0.0, 0.0) };
            (self.by, self.moved_at) = (place.by, at);
        } else if at - self.moved_at > 50.0 {
            self.speed = (0.0, 0.0);
        }
        self.seen_at = at;
        if place.like >= SURE {
            // It gets used to a change, such as a menu over a part of it.
            self.usual = if place.like > self.usual { place.like } else { self.usual * 0.9 + place.like * 0.1 };
            self.sure_at = at;
        }
        (self.lost, self.is_on_video, self.is_changed) = (None, false, false);
        if let Some(print) = &mut self.print {
            print.is_seen(&look.image, &self.worn.coats, place.by);
        }
        let core = self.print.as_ref().and_then(|p| p.core_at(&look.image, &self.worn.coats, self.by));
        self.whole = core.unwrap_or(1.0);
        self.is_hidden = match core {
            Some(core) if core < HIDDEN => self.by != self.bare_at,
            Some(_) => {
                self.bare_at = self.by;
                false
            }
            None => false,
        };
        self.is_away = self.is_hidden;
    }

    fn look(&mut self, look: &Look, since: Option<&Since>, ways: &[By], can_search: &mut bool, seen: print::Seen) {
        // Nobody may have said what there was in between.
        self.fresh = self.fresh.filter(|_| look.at < self.drawn_at + ARRIVES_MS + GOES_ON_MS);
        let Some(Fresh { steps, is_gone }) = self.fresh else { return self.follow(look, since, ways, can_search, seen) };
        let was = self.by;
        self.follow(look, since, &[], &mut false, seen);
        let is_there = self.lost.is_none() && self.whole >= SURE;
        self.fresh = Some(Fresh { steps: steps + u32::from(self.by != was), is_gone: is_gone || !is_there });
    }

    fn follow(&mut self, look: &Look, since: Option<&Since>, ways: &[By], can_search: &mut bool, seen: print::Seen) {
        if let (Some(plain), Some(since), None) = (&mut self.plain, since, &self.lost) {
            let is_there = plain.step(since.step(), &since.before.image, &look.image, look.at, seen);
            if is_there {
                if plain.by() != (0, 0) && (self.by == (0, 0) || self.print.is_none()) {
                    // If it gets lost, what goes with it says where it is.
                    self.print = since.left(self.core, self.by).map(|print| print.instead_of(self.print.as_ref()));
                }
                self.goes_along(look, seen);
            }
            let is_early = self.by == (0, 0) && look.at - self.drawn_at < COMES_OUT_MS;
            let is_covered = self.plain.as_ref().is_some_and(|p| p.is_in_view() && !p.is_seen());
            if self.comes_out(look, seen) || is_there && !(is_early && is_covered) {
                return;
            }
            if is_early {
                // There is another page, or something else over that one, and it was drawn for this.
                self.plain = Some(Plain::new(&look.image, self.core, self.sharp, seen));
                return self.goes_along(look, seen);
            }
            let left = match self.plain.as_ref().and_then(|p| p.was_known_by(look.at)) {
                Some(print) => print.and_then(|print| print.gone(&look.image, self.by, seen)),
                None => since.left(self.core, self.by),
            };
            if let Some(print) = left {
                (self.print, self.usual) = (Some(print.instead_of(self.print.as_ref())), 1.0);
            } else if self.by == (0, 0) {
                return self.goes_along(look, seen);
            }
            self.is_away |= self.print.is_none();
        } else if self.comes_out(look, seen) {
            return;
        }
        // With the app itself over all of it, nobody knows: it stays.
        let coats = &*self.worn.coats;
        self.is_blind = self.print.as_ref().is_some_and(|p| p.is_blind(coats, self.by));
        let Some(print) = self.print.as_ref().filter(|_| !self.is_blind) else { return };
        let way = self.way(look.at);
        let guess = (self.by.0 + way.0, self.by.1 + way.1);
        // In the first image too: there may be no other one.
        let can_all = *can_search && look.at - self.searched_at >= SEARCH_MS;
        let mut may_search = can_all;
        let has_gone = |by: By| {
            let is_it = |way: By| (self.by.0 + way.0 - by.0).abs().max((self.by.1 + way.1 - by.1).abs()) <= 1;
            since.is_some_and(|s| s.step().ways().any(is_it))
        };
        let before = since.map(|s| Before { image: &s.before.image, looks: s.looks });
        let mut place = find(print, (&look.image, coats), self.by, guess, (ways, &has_gone, before), self.usual, &mut may_search);
        if can_all && !may_search {
            (self.searched_at, *can_search) = (look.at, false);
        }
        // Nothing has gone from there to that one: it is the one of another row. What has changed is what is around it, as in a row that is
        // lit under the pointer, or how it looks itself, and then nobody knows.
        let is_another = |p: Place| (p.by.0 - self.by.0).abs().max((p.by.1 - self.by.1).abs()) > 1;
        // The page has gone another way, and it is all there: the closest one is the one of another row.
        let is_astray = |p: Place| self.lost.is_none() && is_another(p) && !has_gone(p.by);
        if let Some(since) = since.filter(|_| place.is_some_and(is_astray)) {
            let is_it = |by: &By| {
                let is_whole = print.core_at(&look.image, coats, *by).is_some_and(|like| like >= print::WHOLE);
                is_whole && print.can_go(&look.image, coats, *by, &[self.by, (0, 0)])
            };
            // Where all the rows are as far apart, a page can also look as if it had gone to the next one: then, less of what is around is there.
            let share = |by: By| print.share(&look.image, coats, by);
            let is_as_near = |by: &By| place.is_none_or(|p| share(*by) >= share(p.by) - 0.05);
            let gone = since.step().ways().map(|way| (self.by.0 + way.0, self.by.1 + way.1)).find(is_it).filter(is_as_near);
            place = gone.map(|by| Place { by, like: 1.0 }).or(place);
        }
        if let Some(other) = place.filter(|p| (self.lost.is_none() || self.is_changed) && is_another(*p)) {
            let is_whole = print.core_at(&look.image, coats, self.by).is_some_and(|like| like >= print::WHOLE);
            if (is_whole || print.is_still(&look.image, coats, self.by)) && !has_gone(other.by) {
                let was = before.map(|before| before.image);
                let by = || print.with_its_row((&look.image, coats), was, self.by, &has_gone).unwrap_or(self.by);
                place = is_whole.then(|| Place { by: by(), like: 1.0 });
                self.is_changed = !is_whole;
            }
        }
        // What is around it may stay when it goes, as what is always over a page does: then, what it is about says where it is. It has to
        // have been all there in the last image, that is where it is known from: one half way to another page is of no use.
        let is_in = |by: By, least: f64| print.core_at(&look.image, coats, by).map(|like| like >= least);
        let was_seen = self.lost.is_none() && since.is_none_or(|s| self.seen_at >= s.before.at);
        if was_seen && self.whole >= SAME && !place.is_some_and(|p| is_in(p.by, SURE) != Some(false)) {
            let is_all_in = |by: &By| is_in(*by, SAME) == Some(true);
            let left = || since.and_then(|s| s.left(self.core, self.by)).map(|print| print.instead_of(self.print.as_ref()));
            if is_all_in(&self.by) {
                return self.found(Place { by: self.by, like: 1.0 }, look);
            }
            let ways: Vec<By> = since.into_iter().flat_map(|s| s.step().ways()).collect();
            let further = |way: &By| (self.by.0 + way.0, self.by.1 + way.1);
            // In a page of cards, the button of the next one can seem to be this one: then, what was around it has gone nowhere. Unless it
            // is a film that has just begun, and all the rest goes the same way.
            let all: Vec<By> = ways.iter().map(further).chain([self.by, (0, 0)]).collect();
            let is_the_way = |way: By| since.is_some_and(|s| s.step().is_the_way(way, moved(self.core, self.by)));
            let goes = |way: &&By| print.can_go(&look.image, coats, further(way), &all) || is_the_way(**way);
            if let Some(by) = ways.iter().filter(|way| is_all_in(&further(way))).find(goes).map(further) {
                self.print = left().or(self.print.take());
                return self.found(Place { by, like: 1.0 }, look);
            }
            let has_gone = place.is_none_or(|p| p.by == self.by) && is_in(self.by, HIDDEN) == Some(false);
            if has_gone
                && since.is_some_and(|s| s.step().takes(moved(self.core, self.by)))
                && let Some(print) = left()
            {
                (self.print, self.usual, place) = (Some(print), 1.0, None);
            }
        }
        let Some(print) = &self.print else { return };
        let is_going = look.at - self.sure_at < UNSURE_MS;
        let is_it = |p: &Place| p.like >= SURE || self.lost.is_none() && (p.by == self.by || is_going);
        if let Some(place) = place.filter(is_it) {
            let view = print.area(place.by);
            self.found(place, look);
            if let Some(plain) = &mut self.plain {
                plain.found(place.by, view, &look.image, look.at, seen);
                self.is_away = !plain.is_seen();
            }
            return;
        }
        let glimpse = print.glimpse(&look.image, &self.worn.coats, self.by);
        match &mut self.lost {
            None => {
                let was_moving = look.at - self.moved_at < MOVING_MS;
                let is_out = was_moving || since.is_some_and(|s| s.takes_out(moved(self.core, self.by)));
                self.lost = Some(Lost { since: look.at, was_moving, is_out, glimpse, changed_at: look.at, changes: 0 });
                self.print.iter_mut().for_each(|print| print.is_out = is_out);
            }
            Some(lost) if lost.glimpse.is_another(&glimpse) => {
                (lost.glimpse, lost.changed_at, lost.changes) = (glimpse, look.at, lost.changes + 1);
            }
            Some(lost) if glimpse.known() > 2 * lost.glimpse.known() => lost.glimpse = glimpse,
            Some(_) => {}
        }
    }

    /// Something that is nowhere is out of view, unless what is in its place is moving pictures. `late`: how long after being on the
    /// screen the images are looked at.
    fn decide(&mut self, now: f64, late: f64) {
        self.is_away |= self.plain.as_ref().and_then(Plain::missing).is_some_and(|since| now - since >= OFF_MS);
        let Some(lost) = &self.lost else { return };
        if self.is_away || self.is_on_video {
            return;
        }
        // A slow computer looks at few images: it takes some of them to know.
        let is_busy = lost.changes >= 2 && now - lost.changed_at < QUIET_MS.max(3.0 * late);
        if lost.was_moving {
            self.is_away = now - lost.since >= GRACE_MOVING_MS;
        } else if !is_busy {
            self.is_away = now - lost.since >= GRACE_MS.max(4.0 * late);
        } else if now - lost.since >= VIDEO_MS.max(10.0 * late) {
            self.is_on_video = lost.changes >= VIDEO_CHANGES;
            self.is_away = !self.is_on_video;
        }
    }

    fn news(&self) -> Went {
        // Until then, it stays where it was drawn.
        let (by, is_away) = if self.is_known() { (self.by, self.is_away) } else { ((0, 0), false) };
        let moved = Point::new(f64::from(by.0) / self.scale, f64::from(by.1) / self.scale);
        Went { id: self.id, drawn_at: self.drawn_at, moved, grown: 1.0, is_away }
    }
}

/// Where others have gone, if something that was where it was has gone to a place, and the image before this one.
type Ways<'a> = (&'a [By], &'a dyn Fn(By) -> bool, Option<Before<'a>>);

/// Where it is now, in an image with what the app has painted in it: where it was, where it was going, where others have gone, or
/// somewhere else. `usual`: how much of it is seen when it is there, or zero if nobody knows yet. `can_search`: also in the whole screen;
/// if it does, it says so by leaving it as false.
fn find(print: &Print, seen: (&Bgra, &Coats), last: By, guess: By, ways: Ways, usual: f64, can_search: &mut bool) -> Option<Place> {
    let ((image, coats), (ways, has_gone, before)) = (seen, ways);
    let is_same = |p: &Place| p.like >= SURE && p.like >= SAME * usual && usual > 0.0;
    let here = print.close(image, coats, last, 1).filter(|p| print.can_be(image, coats, p.by));
    // There is one in its place, but it may be the one of another row.
    let of_its_row = |place: Place| {
        let is_here = place.by == last && place.like >= SURE;
        let by = is_here.then(|| print.with_its_row(seen, before.map(|before| before.image), last, has_gone)).flatten();
        by.map_or(place, |by| Place { by, like: 1.0 })
    };
    if here.as_ref().is_some_and(is_same) {
        return here.map(of_its_row);
    }
    // Where it was going it can be half hidden already, and where it was, it may have changed; anywhere else, it has to look like
    // it.
    let mut places: Vec<Place> = here.into_iter().filter(|p| p.like >= SURE || p.by == last && p.like >= ENOUGH).collect();
    if guess != last {
        places.extend(print.close(image, coats, guess, 3).filter(|p| p.like >= ENOUGH));
    }
    let sure = SURE.max(ELSEWHERE * usual);
    for way in ways {
        places.extend(print.close(image, coats, *way, 2).filter(|p| p.like >= sure));
    }
    let best = |places: &[Place]| places.iter().copied().max_by(|a, b| a.like.total_cmp(&b.like));
    places.retain(|p| print.can_be(image, coats, p.by));
    if let Some(place) = best(&places).filter(is_same) {
        return Some(place);
    }
    places.extend(print.near(image, before, coats, last, guess).filter(|p| p.like >= sure));
    if places.is_empty() && std::mem::replace(can_search, false) {
        places.extend(print.anywhere(image, before, coats, last, guess).filter(|p| p.like >= sure));
    }
    best(&places).map(of_its_row)
}

#[cfg(test)]
mod tests {
    use super::object::tests::{around, scene};
    use super::print::tests::page;
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::marks::{Extra, MarksView, Seen, Shape, Shown};
    use crate::core::screen::Frame;
    use crate::core::style::{Stick, Style};
    use crate::overlay::{self, Canvas, Fonts, Where, mark_bounds, plan};

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);

    /// A screen whose images the test gives.
    #[derive(Default)]
    struct Screen {
        latest: Mutex<Option<Arc<Frame>>>,
        eye: Mutex<Option<Weak<dyn Eye>>>,
    }

    impl Screen {
        fn show(&self, image: Bgra) {
            let frame = Arc::new(Frame::from_capture(image, DISPLAY, now_ms()));
            *self.latest.lock().unwrap() = Some(frame.clone());
            let eye = self.eye.lock().unwrap().clone();
            if let (Some(eye), Some(image)) = (eye.and_then(|e| e.upgrade()), &frame.original) {
                eye.see(image, DISPLAY, frame.captured_at);
            }
        }

        fn seen(&self) -> Seen {
            let frame = self.latest.lock().unwrap().clone().unwrap();
            Seen { image: frame.original.clone().unwrap(), at: frame.captured_at, display: DISPLAY, cover: None }
        }
    }

    impl FrameSource for Screen {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.latest.lock().unwrap().clone()
        }

        fn checked_at(&self) -> f64 {
            now_ms()
        }

        fn follow(&self, eye: &Arc<dyn Eye>) {
            *self.eye.lock().unwrap() = Some(Arc::downgrade(eye));
        }
    }

    /// An image that comes after a while.
    fn see(held: &mut [Held], look: &Look) {
        see_after(held, look, None);
    }

    /// An image, and the one before, with nothing of the app in them.
    pub(super) fn see_after(held: &mut [Held], look: &Look, before: Option<&Look>) {
        super::see(held, look, before, &all_bare, &|| Worn { coats: coats(Painted::default(), look), is_moving: false });
    }

    /// The app has not painted anything on the screen.
    pub(super) fn all_bare(_: i32, _: i32) -> Option<f64> {
        Some(1.0)
    }

    pub(super) fn hold(mark: Stuck, look: &Look, others: &[Held]) -> Held {
        Held::new(mark, look, None, &|_| Painted::default(), others)
    }

    fn begin() -> (Arc<Board>, Arc<Screen>) {
        let (board, screen) = (Board::new(), Arc::new(Screen::default()));
        start(&board, screen.clone());
        (board, screen)
    }

    fn circle(board: &Board, screen: &Screen, style: Style) -> u64 {
        let shape = Shape::Circle { center: Point::new(460.0, 315.0), r: 40.0 };
        board.draw(None, shape, Extra { style, seen: Some(screen.seen()), ..Extra::default() }, now_ms())
    }

    /// How far the mark is from where it was drawn once it is as expected, or after a while.
    fn after_a_while(board: &Board, id: u64, is_done: impl Fn(Point, bool) -> bool) -> (Point, bool) {
        let until = now_ms() + 10_000.0;
        loop {
            let mark = board.visible(now_ms()).into_iter().find(|m| m.id == id).unwrap();
            if is_done(mark.moved, mark.away) || now_ms() > until {
                return (mark.moved, mark.away);
            }
            sleep_ms(2.0);
        }
    }

    #[test]
    fn a_mark_goes_with_the_page_and_hides_with_it() {
        let (board, screen) = begin();
        screen.show(page(1280, 720, 1000, 1));
        let id = circle(&board, &screen, Style::default());
        let up = |y: f64| move |by: Point, away: bool| by == Point::new(0.0, y) && !away;
        for from in [1003, 1060, 1180, 940] {
            screen.show(page(1280, 720, from, 1));
            let y = f64::from(1000 - from);
            assert!(up(y)(after_a_while(&board, id, up(y)).0, false), "{from}");
        }
        // Out of the screen, and back.
        screen.show(page(1280, 720, 1700, 1));
        assert!(after_a_while(&board, id, |_, away| away).1);
        screen.show(page(1280, 720, 1040, 1));
        assert_eq!(after_a_while(&board, id, up(-40.0)), (Point::new(0.0, -40.0), false));
        // Another page is not it.
        screen.show(page(1280, 720, 0, 5));
        assert!(after_a_while(&board, id, |_, away| away).1);
    }

    #[test]
    fn it_is_drawn_where_the_page_is_now_and_not_where_the_model_saw_it() {
        let (board, screen) = begin();
        screen.show(page(1280, 720, 1000, 1));
        let seen = screen.seen();
        screen.show(page(1280, 720, 1130, 1));
        let shape = Shape::Circle { center: Point::new(460.0, 315.0), r: 40.0 };
        let id = board.draw(None, shape, Extra { seen: Some(seen), ..Extra::default() }, now_ms());
        assert_eq!(after_a_while(&board, id, |by, _| by.y == -130.0), (Point::new(0.0, -130.0), false));
    }

    #[test]
    fn it_does_not_follow_what_it_was_not_asked_to() {
        let (board, screen) = begin();
        screen.show(page(1280, 720, 1000, 1));
        let draw = |shape: Shape, stick: Option<Stick>| {
            let style = Style { stick, ..Style::default() };
            board.draw(None, shape, Extra { style, seen: Some(screen.seen()), ..Extra::default() }, now_ms())
        };
        let still = draw(Shape::Box(Rect::new(420.0, 275.0, 80.0, 80.0)), Some(Stick::Screen));
        let card = draw(Shape::Card { at: Point::new(200.0, 200.0), text: "A card\\nof the app".into() }, None);
        let goes = circle(&board, &screen, Style::default());
        screen.show(page(1280, 720, 1090, 1));
        assert_eq!(after_a_while(&board, goes, |by, _| by.y == -90.0).0, Point::new(0.0, -90.0));
        for id in [still, card] {
            assert_eq!(after_a_while(&board, id, |_, _| true), (Point::new(0.0, 0.0), false));
        }
    }

    /// How often there is another image, and how long after it has been looked at: a quick computer, a loaded one, and one so slow
    /// that it looks at few of them.
    const COMPUTERS: [(f64, f64); 3] = [(33.0, 8.0), (60.0, 55.0), (260.0, 250.0)];

    /// The same page, and a mark on it that has been looked at once.
    fn still(late: f64) -> [Held; 1] {
        let subject = Rect::new(420.0, 275.0, 80.0, 80.0);
        let mark = Stuck { id: 1, drawn_at: 0.0, subject, anchor: Point::new(460.0, 315.0), stick: Stick::Page, is_outside: false, seen: None };
        let look = Look { display: DISPLAY, image: Arc::new(page(1280, 720, 0, 1)), at: 0.0 };
        let mut held = [hold(mark, &look, &[])];
        see(&mut held, &Look { at: 500.0, ..look });
        held[0].decide(500.0 + late, late);
        assert!(held[0].lost.is_none());
        held
    }

    fn others(count: u32) -> Vec<Arc<Bgra>> {
        (10..10 + count).map(|seed| Arc::new(page(1280, 720, 0, seed))).collect()
    }

    #[test]
    fn on_a_video_it_stays_where_it_was_drawn() {
        let images = others(8);
        for (every, late) in COMPUTERS {
            let mut held = still(late);
            let mut at = 1_000.0;
            let mut last = Look { display: DISPLAY, image: Arc::new(page(1280, 720, 0, 1)), at: 0.0 };
            for image in images.iter().cycle().take((1_200.0 / every) as usize + 12) {
                let look = Look { display: DISPLAY, image: image.clone(), at };
                see_after(&mut held, &look, Some(&last));
                held[0].decide(at + late, late);
                assert!(!held[0].is_away, "an image each {every} ms, after {} ms", at - 1_000.0);
                (at, last) = (at + every, look);
            }
            // It stops: it was not a page.
            held[0].decide(at + 5_000.0, late);
            assert_eq!((held[0].is_away, held[0].by), (false, (0, 0)), "an image each {every} ms");
        }
    }

    #[test]
    fn a_page_that_changes_a_few_times_while_it_loads_is_not_a_video() {
        let images = others(4);
        for (every, late) in COMPUTERS {
            let mut held = still(late);
            let last = images.len() - 1;
            // How long it takes to be gone once the page is whole.
            let mut gone = None;
            for i in 0..60 {
                let at = 1_000.0 + every * i as f64;
                see(&mut held, &Look { display: DISPLAY, image: images[i.min(last)].clone(), at });
                held[0].decide(at + late, late);
                if held[0].is_away {
                    gone = Some(at + late - (1_000.0 + every * last as f64));
                    break;
                }
            }
            let gone = gone.unwrap_or_else(|| panic!("an image each {every} ms: it is still there"));
            assert!(gone <= 300.0 + 5.0 * late, "an image each {every} ms: {gone:.0} ms");
        }
    }

    #[test]
    fn it_may_sleep_once_it_is_known_to_be_a_video() {
        let mut held = still(8.0);
        let mut at = 1_000.0;
        for image in others(8).iter().cycle().take(48) {
            see(&mut held, &Look { display: DISPLAY, image: image.clone(), at });
            held[0].decide(at + 8.0, 8.0);
            at += 33.0;
        }
        assert!(!held[0].is_away && !held[0].is_in_doubt(10_000.0));
    }

    #[test]
    fn once_the_video_is_over_it_hides_with_its_page_again() {
        let mut held = still(8.0);
        let mut show = |image: &Arc<Bgra>, at: f64| {
            see(&mut held, &Look { display: DISPLAY, image: image.clone(), at });
            held[0].decide(at + 8.0, 8.0);
            (held[0].is_on_video, held[0].is_away)
        };
        let video = others(8);
        let last = video.iter().cycle().take(48).enumerate().map(|(i, image)| show(image, 1_000.0 + 33.0 * i as f64)).last();
        assert_eq!(last, Some((true, false)));
        // It closes, and there is the page. Later, the user goes to another one.
        assert_eq!(show(&Arc::new(page(1280, 720, 0, 1)), 2_700.0), (false, false));
        show(&video[0], 3_300.0);
        held[0].decide(4_000.0, 8.0);
        assert!(held[0].is_away);
    }

    /// A page in a browser: its frame, and what there is around it, stay as they are.
    fn in_a_browser(what: &Bgra) -> Bgra {
        let mut image = page(1280, 720, 0, 9);
        image.fill_rect(Rect::new(72.0, 52.0, 1116.0, 616.0), 90, 90, 95);
        for y in 60..660 {
            let line = (y * 1280 + 80) * 4..(y * 1280 + 1180) * 4;
            image.data[line.clone()].copy_from_slice(&what.data[line]);
        }
        image
    }

    /// A page with a few words and nothing else, scrolled that far.
    fn alone(from: i32) -> Bgra {
        let mut image = Bgra::filled(1280, 720, 250, 250, 250);
        let place = Rect::new(430.0, 290.0 - f64::from(from), 60.0, 40.0);
        super::print::tests::paint(&mut image, place, (390, 290 - from), 5);
        image
    }

    /// A page with a button with nothing written on it.
    fn a_button(from: i32) -> Bgra {
        let mut image = Bgra::filled(1280, 720, 250, 250, 250);
        image.fill_rect(Rect::new(430.0, 300.0 - f64::from(from), 60.0, 30.0), 200, 120, 40);
        image
    }

    /// The same words right below what is always over the page, and next to what is always beside it. There are more of them further down.
    fn below_a_bar(from: i32) -> Bgra {
        let mut image = alone(from);
        super::print::tests::paint(&mut image, Rect::new(430.0, 500.0 - f64::from(from), 300.0, 80.0), (390, -from), 6);
        super::print::tests::paint(&mut image, Rect::new(80.0, 60.0, 1100.0, 200.0), (80, 0), 7);
        super::print::tests::paint(&mut image, Rect::new(80.0, 260.0, 320.0, 400.0), (80, 0), 8);
        image
    }

    /// A mark that another program asks for when the app still has the first one of `images`, and all that comes later, as `run`
    /// does it: when each one was on the screen. Returns where it was after each one, and if it was seen.
    fn asked_for_on(images: &[(f64, Bgra)], late: f64) -> Vec<(Point, bool)> {
        let subject = Rect::new(420.0, 275.0, 80.0, 80.0);
        let looks: Vec<Look> = images.iter().map(|(at, i)| Look { display: DISPLAY, image: Arc::new(i.clone()), at: *at }).collect();
        let seen = Some(Seen { image: looks[0].image.clone(), at: looks[0].at, display: DISPLAY, cover: None });
        let mark = Stuck { id: 1, drawn_at: 0.0, subject, anchor: subject.middle(), stick: Stick::Page, is_outside: true, seen };
        let mut held = [hold(mark, &looks[0], &[])];
        let mut out = Vec::new();
        for (i, look) in looks.iter().enumerate() {
            if i > 0 {
                see_after(&mut held, look, Some(&looks[i - 1]));
            }
            // Until the next one it is asked every 30 ms.
            let next = looks.get(i + 1).map_or(look.at + 1_000.0, |l| l.at);
            for now in (0..).map(|n| look.at + late + 30.0 * f64::from(n)).take_while(|now| *now < next + late) {
                held[0].rest(look, now - late, &all_bare);
                held[0].decide(now, late);
            }
            let news = held[0].news();
            out.push((news.moved, !news.is_away));
        }
        out
    }

    /// Whoever asks for a mark as soon as the page changes, or before, counts with a page that the app has not seen yet.
    #[test]
    fn a_mark_that_is_asked_for_as_the_page_changes_goes_with_the_new_page() {
        let new = |from: i32| page(1280, 720, from, 1);
        let blank = || Bgra::filled(1280, 720, 250, 250, 250);
        let befores = [
            ("another page", page(1280, 720, 0, 5)),
            ("the same one, further down", new(1700)),
            ("a bit further", new(1040)),
            ("nothing", blank()),
            ("a few words", alone(0)),
        ];
        let as_it_is = |image: &Bgra| image.clone();
        for (name, before) in befores {
            for (place, of) in [("alone", &as_it_is as &dyn Fn(&Bgra) -> Bgra), ("in a browser", &in_a_browser)] {
                for (shown_at, late) in [(20.0, 55.0), (140.0, 8.0)] {
                    let images = [(-30.0, of(&before)), (shown_at, of(&new(1000))), (700.0, of(&new(1060))), (1_400.0, of(&new(900)))];
                    let went = asked_for_on(&images, late);
                    let to = |y: f64| (Point::new(0.0, y), true);
                    assert_eq!(went, [to(0.0), to(0.0), to(-60.0), to(100.0)], "{name}, {place}, on the screen after {shown_at} ms");
                }
            }
        }
    }

    /// What is around a page, or always over it, does not go with it, and it may be all that there is around a thing. Scrolled 2,000, the
    /// thing is out of the page.
    #[test]
    fn what_stays_does_not_hold_what_goes() {
        type Page = fn(i32) -> Bgra;
        let ways: [&[i32]; 3] = [&[9, 25, 60, 130, 40], &[-90, -40, 30], &[2_000, 40, 2_000, 0]];
        for (name, of) in [("words", alone as Page), ("a button", a_button), ("words below a bar", below_a_bar)] {
            for way in ways {
                let look = |from: i32, at: f64| Look { display: DISPLAY, image: Arc::new(in_a_browser(&of(from))), at };
                let mut last = look(0, 0.0);
                let subject = Rect::new(420.0, 275.0, 80.0, 80.0);
                let seen = Some(Seen { image: last.image.clone(), at: 0.0, display: DISPLAY, cover: None });
                let (anchor, stick) = (subject.middle(), Stick::Page);
                let mark = Stuck { id: 1, drawn_at: 0.0, subject, anchor, stick, is_outside: false, seen };
                let mut held = [hold(mark, &last, &[])];
                for from in way {
                    let new = look(*from, last.at + 1_000.0);
                    see_after(&mut held, &new, Some(&last));
                    held[0].decide(new.at + 500.0, 8.0);
                    let news = held[0].news();
                    let is_out = *from == 2_000 || *from >= 60 && name == "words below a bar";
                    // The side of a plain thing looks the same a pixel further.
                    let most = if name == "a button" { 1.0 } else { 0.0 };
                    let off = news.moved.x.abs().max((news.moved.y + f64::from(*from)).abs());
                    assert!(news.is_away == is_out && (is_out || off <= most), "{name}, {way:?}, scrolled {from}: {news:?}");
                    last = new;
                }
            }
        }
    }

    /// One page turns into another one little by little, and the other way round: half way it is none of the two.
    #[test]
    fn a_page_that_fades_away_is_known_when_it_comes_back() {
        let mixed = |a: &Bgra, b: &Bgra, part: i32| {
            let of = |(a, b): (&u8, &u8)| (i32::from(*a) + (i32::from(*b) - i32::from(*a)) * part / 100) as u8;
            Bgra::new(1280, 720, a.data.iter().zip(&b.data).map(of).collect())
        };
        let page_of = |from: i32| page(1280, 720, from, 1);
        for (name, before, after, by) in [
            ("words", alone(0), alone(30), 30.0),
            ("words below a bar", below_a_bar(0), below_a_bar(0), 0.0),
            ("a page", page_of(0), page_of(30), 30.0),
        ] {
            let (first, back, other) = (in_a_browser(&before), in_a_browser(&after), in_a_browser(&page(1280, 720, 0, 5)));
            let mut images: Vec<Bgra> = [20, 40, 90, 95, 100].map(|part| mixed(&first, &other, part)).into();
            images.extend([20, 40, 60, 80, 100].map(|part| mixed(&other, &back, part)));
            let mut last = Look { display: DISPLAY, image: Arc::new(first), at: 0.0 };
            let subject = Rect::new(420.0, 275.0, 80.0, 80.0);
            let seen = Some(Seen { image: last.image.clone(), at: 0.0, display: DISPLAY, cover: None });
            let anchor = subject.middle();
            let mark = Stuck { id: 1, drawn_at: 0.0, subject, anchor, stick: Stick::Page, is_outside: false, seen };
            let mut held = [hold(mark, &last, &[])];
            let mut went = Vec::new();
            for (i, image) in images.into_iter().enumerate() {
                let look = Look { display: DISPLAY, image: Arc::new(image), at: 1_000.0 + 40.0 * i as f64 + if i > 4 { 1_000.0 } else { 0.0 } };
                see_after(&mut held, &look, Some(&last));
                held[0].decide(look.at + if i == 4 { 900.0 } else { 8.0 }, 8.0);
                went.push((held[0].news().moved, held[0].news().is_away));
                last = look;
            }
            assert!(went[4].1, "{name}: {went:?}");
            assert_eq!(went[9], (Point::new(0.0, -by), false), "{name}: {went:?}");
        }
    }

    #[test]
    fn a_page_that_comes_out_in_pieces_is_the_one_it_is_about() {
        let half = |rows: u32| {
            let (mut image, whole) = (Bgra::filled(1280, 720, 250, 250, 250), page(1280, 720, 1000, 1));
            let till = (rows * 1280 * 4) as usize;
            image.data[..till].copy_from_slice(&whole.data[..till]);
            image
        };
        let parts = [(60.0, half(200)), (110.0, half(330)), (190.0, half(500)), (240.0, half(720)), (900.0, page(1280, 720, 1060, 1))];
        let as_it_is = |image: &Bgra| image.clone();
        for of in [&as_it_is as &dyn Fn(&Bgra) -> Bgra, &in_a_browser] {
            let images: Vec<_> = [(-30.0, page(1280, 720, 0, 5))].iter().chain(&parts).map(|(at, image)| (*at, of(image))).collect();
            assert_eq!(asked_for_on(&images, 8.0).last(), Some(&(Point::new(0.0, -60.0), true)));
        }
    }

    /// The page may be on its way already when it is asked for, or go right after.
    #[test]
    fn a_mark_on_a_page_that_is_going_goes_with_it_from_the_beginning() {
        let dense = |from: i32| page(1280, 720, 1000 + from, 1);
        let sparse = |from: i32| in_a_browser(&alone(from));
        let dense: &dyn Fn(i32) -> Bgra = &dense;
        for (from, every, of) in [(0.0, 16.0, dense), (0.0, 33.0, &sparse), (90.0, 16.0, dense), (170.0, 16.0, dense), (170.0, 16.0, &sparse)] {
            let mut images = vec![(-10.0, of(0))];
            images.extend((1..=20).map(|i| (from + every * f64::from(i), of(7 * i))));
            let went = asked_for_on(&images, 8.0);
            assert!(went.iter().all(|(_, is_seen)| *is_seen), "{went:?}");
            assert_eq!(went.last(), Some(&(Point::new(0.0, -140.0), true)), "from {from} ms, each {every}: {went:?}");
            assert!(went.windows(2).all(|w| w[1].0.y <= w[0].0.y), "it does not go back: {went:?}");
        }
    }

    /// What was there goes away later: nobody meant what is there now. And it comes back with it.
    #[test]
    fn a_mark_that_another_program_asks_for_hides_with_what_there_was_then() {
        let (old, new) = (page(1280, 720, 0, 5), |from: i32| page(1280, 720, from, 1));
        let as_it_is = |image: &Bgra| image.clone();
        let befores = [new(1000), page(1280, 720, 0, 7), Bgra::filled(1280, 720, 250, 250, 250)];
        for (i, before) in befores.into_iter().enumerate() {
            for of in [&as_it_is as &dyn Fn(&Bgra) -> Bgra, &in_a_browser] {
                let images = [(-10.0, of(&before)), (60.0, of(&new(1000))), (900.0, of(&old)), (1_800.0, of(&new(1060)))];
                let went = asked_for_on(&images, 8.0);
                assert_eq!(went[1..], [(Point::new(0.0, 0.0), true), (Point::new(0.0, 0.0), false), (Point::new(0.0, -60.0), true)], "{i}");
            }
        }
    }

    /// A mark that goes after a thing, and that another program asks for when the app still has the first one of `images`. Where the
    /// thing is, in pixels of the image, and whether it is seen, after each one of the others, each 33 ms from the first one.
    fn hunt_asked_for_on(images: &[Bgra], first_at: f64) -> Vec<(f64, bool)> {
        let look = |i: usize| Look { display: DISPLAY, image: Arc::new(images[i].clone()), at: if i == 0 { -30.0 } else { first_at + 33.0 * (i - 1) as f64 } };
        let (none, mut last) = (|_: Rect, _: f64| None, look(0));
        let seen = Some(Seen { image: last.image.clone(), at: last.at, display: DISPLAY, cover: None });
        let mark = Stuck { is_outside: true, seen, ..on_a_thing((150.0, 135.0, 50.0)) };
        let mut hunt = Hunt::new(mark, &last, &Memory::default(), &none);
        let mut out = Vec::new();
        for i in 1..images.len() {
            let new = look(i);
            hunt.rest(&last, new.at, &none);
            hunt.look(&new, &none);
            last = new;
            let news = hunt.news();
            out.push((150.0 + news.moved.x * 480.0 / DISPLAY.w, !news.is_away));
        }
        out
    }

    /// The same for one that goes after something: a car that comes out in the place of a page, of a road, of nothing, or of something
    /// that stands out more.
    #[test]
    fn a_thing_that_was_asked_for_as_the_page_changes_is_followed() {
        let x = |i: i32| 150.0 + 4.0 * f64::from((i - 12).max(0));
        let blank = Bgra::filled(480, 270, 250, 250, 250);
        let mut button = page(480, 270, 0, 5);
        button.fill_rect(around((150.0, 135.0, 50.0)), 30, 30, 220);
        for (name, before) in [("a page", page(480, 270, 0, 5)), ("a road", scene(480, 270, None)), ("nothing", blank), ("a button", button)] {
            // The box of whoever marks it is as big as the car, or bigger.
            for wide in [50.0, 32.0] {
                let mut images = vec![before.clone()];
                images.extend((0..40).map(|i| scene(480, 270, Some((x(i), 135.0, wide)))));
                let went = hunt_asked_for_on(&images, 60.0);
                assert!(went.iter().all(|w| w.1), "{name}, {wide}: {went:?}");
                assert!((went[39].0 - x(39)).abs() < 5.0, "{name}, {wide}: {went:?}");
            }
        }
    }

    /// It was there when it was asked for, and it goes slowly: it is followed from where it was then.
    #[test]
    fn a_thing_that_was_going_when_it_was_asked_for_is_the_same_one() {
        let x = |i: i32| 150.0 + 1.5 * f64::from(i);
        let images: Vec<Bgra> = (0..30).map(|i| scene(480, 270, Some((x(i), 135.0, 50.0)))).collect();
        let went = hunt_asked_for_on(&images, 5.0);
        assert!(went.iter().zip(1..).all(|(w, i)| w.1 && (w.0 - x(i)).abs() < 5.0), "{went:?}");
    }

    /// It was there when it was asked for, going, and it is soon behind something: the road is not what was marked.
    #[test]
    fn a_thing_that_hides_right_after_it_is_asked_for_comes_back() {
        let x = |i: i32| 150.0 + 5.0 * f64::from(i);
        let images: Vec<Bgra> = (0..40).map(|i| scene(480, 270, (!(4..20).contains(&i)).then_some((x(i), 135.0, 50.0)))).collect();
        let went = hunt_asked_for_on(&images, 5.0);
        assert!(went[8..18].iter().all(|w| !w.1), "{went:?}");
        assert!(went[38].1 && (went[38].0 - x(39)).abs() < 8.0, "{went:?}");
    }

    const DESK: Rect = Rect::new(0.0, 0.0, 1600.0, 900.0);

    /// A window over another one, with its corner there.
    fn desk(x: f64, y: f64) -> Bgra {
        let mut image = page(1600, 900, 0, 9);
        let window = Rect::new(x, y, 700.0, 500.0);
        image.fill_rect(window.inset(-2.0), 40, 40, 40);
        super::print::tests::paint(&mut image, window, (x as i32, y as i32), 3);
        image
    }

    /// A mark on that window, when its corner is at (100, 80).
    fn on_a_window() -> [Held; 1] {
        let subject = Rect::new(300.0, 200.0, 80.0, 24.0);
        let mark = Stuck { id: 1, drawn_at: 0.0, subject, anchor: subject.middle(), stick: Stick::Page, is_outside: false, seen: None };
        [hold(mark, &Look { display: DESK, image: Arc::new(desk(100.0, 80.0)), at: 0.0 }, &[])]
    }

    /// Without an animation, there is only one image, and nobody sends another one.
    #[test]
    fn a_window_that_jumps_takes_its_mark_in_the_first_image() {
        let mut held = on_a_window();
        see(&mut held, &Look { display: DESK, image: Arc::new(desk(803.0, 377.0)), at: 500.0 });
        assert_eq!((held[0].by, held[0].lost.is_none()), ((703, 297), true));
    }

    #[test]
    fn the_mark_of_a_window_that_is_dragged_does_not_blink() {
        for (every, late) in [(33.0, 8.0), (60.0, 55.0), (110.0, 100.0), (150.0, 140.0), (260.0, 250.0)] {
            let mut held = on_a_window();
            // A second and a half, starting and stopping softly.
            let times = (0..).map(|i| every * f64::from(i)).take_while(|t| *t < 1_500.0 + every);
            for t in times {
                let part = (t / 1_500.0f64).min(1.0);
                let part = part * part * (3.0 - 2.0 * part);
                let image = Arc::new(desk(100.0 + (600.0 * part).round(), 80.0 + (300.0 * part).round()));
                see(&mut held, &Look { display: DESK, image, at: 1_000.0 + t });
                // The next image is not known until then.
                held[0].decide(1_000.0 + t + every + late, late);
                assert!(!held[0].is_away, "an image each {every} ms, after {t} ms");
            }
            assert_eq!((held[0].by, held[0].lost.is_none()), ((600, 300), true));
        }
    }

    /// The user has gone on with something else there, and nobody saw it.
    #[test]
    fn the_last_image_of_a_capture_that_was_closed_is_not_the_screen() {
        struct Closed(Arc<Frame>);
        impl FrameSource for Closed {
            fn latest(&self) -> Option<Arc<Frame>> {
                Some(self.0.clone())
            }
            fn checked_at(&self) -> f64 {
                self.0.captured_at
            }
        }
        let now = now_ms();
        let is_known = |at: f64| {
            let frame = Arc::new(Frame::from_capture(page(1280, 720, 0, 7), DISPLAY, at));
            let mut last = vec![Look { display: DISPLAY, image: frame.original.clone().unwrap(), at }];
            let frames: Arc<dyn FrameSource> = Arc::new(Closed(frame));
            newest(&mut last, &plain(1, now), &frames, now).is_some()
        };
        assert_eq!([now - 100.0, now - 5_000.0].map(is_known), [true, false]);
    }

    /// A mark on a plain part of the page.
    fn plain(id: u64, at: f64) -> Stuck {
        let subject = Rect::new(800.0, 300.0, 60.0, 60.0);
        let image = Arc::new(Bgra::filled(1280, 720, 250, 250, 250));
        let seen = Seen { image, at, display: DISPLAY, cover: None };
        Stuck { id, drawn_at: at, subject, anchor: Point::new(800.0, 300.0), stick: Stick::Page, is_outside: false, seen: Some(seen) }
    }

    #[test]
    fn one_on_an_empty_page_is_seen_although_the_others_are_out_of_view() {
        let mut held: Vec<Held> = still(8.0).into_iter().collect();
        let blank = |at: f64| Look { display: DISPLAY, image: Arc::new(Bgra::filled(1280, 720, 250, 250, 250)), at };
        see(&mut held, &blank(600.0));
        held[0].decide(2_000.0, 8.0);
        assert!(held[0].is_away);
        held.push(hold(plain(2, 2_100.0), &blank(2_100.0), &held));
        see(&mut held, &blank(2_200.0));
        assert!(!held[1].is_away);
    }

    #[test]
    fn after_the_monitor_changes_the_marks_still_go_with_the_page() {
        let (board, screen) = begin();
        screen.show(page(1280, 720, 1000, 1));
        let first = circle(&board, &screen, Style::default());
        screen.show(page(1280, 720, 1010, 1));
        after_a_while(&board, first, |by, _| by.y == -10.0);
        // One that has just been asked for counts with the screen of a bit later.
        sleep_ms(ARRIVES_MS);
        // The same monitor, bigger.
        let big = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let show = |from: i32| {
            let frame = Arc::new(Frame::from_capture(page(1600, 900, from, 1), big, now_ms()));
            *screen.latest.lock().unwrap() = Some(frame.clone());
            let eye = screen.eye.lock().unwrap().clone().and_then(|e| e.upgrade()).unwrap();
            eye.see(frame.original.as_ref().unwrap(), big, frame.captured_at);
            Seen { image: frame.original.clone().unwrap(), at: frame.captured_at, display: big, cover: None }
        };
        let shape = Shape::Circle { center: Point::new(860.0, 415.0), r: 40.0 };
        let id = board.draw(None, shape, Extra { seen: Some(show(1000)), ..Extra::default() }, now_ms());
        sleep_ms(60.0);
        show(1060);
        assert_eq!(after_a_while(&board, id, |by, _| by.y == -60.0), (Point::new(0.0, -60.0), false));
        // The one from before goes with what there is now where it was.
        assert_eq!(after_a_while(&board, first, |by, _| by.y == -60.0), (Point::new(0.0, -60.0), false));
        assert_eq!(board.visible(now_ms())[0].shape, Shape::Circle { center: Point::new(460.0, 305.0), r: 40.0 });
        // One that was out of view is over: nobody can know when to show it.
        show(5_000);
        assert!(after_a_while(&board, first, |_, is_away| is_away).1);
        screen.show(page(1280, 720, 5_000, 1));
        until_gone(&board, first);
    }

    fn until_gone(board: &Board, id: u64) {
        let limit = now_ms() + 10_000.0;
        while board.visible(now_ms()).iter().any(|m| m.id == id) {
            assert!(now_ms() < limit, "it is still there");
            sleep_ms(2.0);
        }
    }

    #[test]
    fn a_thing_is_followed_from_where_it_was_when_the_monitor_changes() {
        let (board, screen) = begin();
        let thing = |i: u32| (120.0 + 5.0 * f64::from(i), 130.0, 50.0);
        screen.show(scene(480, 270, Some(thing(0))));
        let id = box_on(&board, screen.seen(), thing(0), &[]);
        for i in 1..=20 {
            screen.show(scene(480, 270, Some(thing(i))));
            sleep_ms(33.0);
        }
        until(&board, id, |m| is_around(m, thing(20))).unwrap();
        // The same, with other pixels.
        let small = scene(480, 270, Some(thing(20)));
        for _ in 0..3 {
            screen.show(small.scaled(320, 180));
            sleep_ms(33.0);
        }
        until(&board, id, |m| m.moved.x.abs() < 20.0 && is_around(m, thing(20))).unwrap();
    }

    #[test]
    fn a_smaller_image_of_the_same_monitor_does_not_stop_it() {
        let thing = (150.0, 180.0, 50.0);
        let ring = |area: Rect, _: f64| {
            let (across, down) = ((area.w as usize).max(1), (area.h as usize).max(1));
            let mut px = vec![0u8; across * down * 4];
            px[..across * 4].fill(255);
            Some(Cover { area, px, across })
        };
        struct Ring<F>(F);
        impl<F: Fn(Rect, f64) -> Option<Cover> + Send + Sync> MarksView for Ring<F> {
            fn show(&self, _: Vec<Shown>) {}
            fn in_captures(&self) -> bool {
                true
            }
            fn occupied(&self, _: &[Shown], monitor: Rect) -> Vec<Rect> {
                vec![monitor]
            }
            fn cover(&self, _: &[Shown], area: Rect, _: Rect, per: f64, _: f64) -> Option<Cover> {
                (self.0)(area, per)
            }
        }
        let (board, screen) = begin();
        board.set_view(Arc::new(Ring(ring)));
        screen.show(scene(480, 270, Some(thing)));
        let r = around(thing);
        let k = DISPLAY.w / 480.0;
        let style = Style { stick: Some(Stick::Object), ..Style::default() };
        let shape = Shape::Box(Rect::new(r.x * k, r.y * k, r.w * k, r.h * k));
        let first = board.draw(None, shape, Extra { style, seen: Some(screen.seen()), ..Extra::default() }, now_ms());
        for i in 1..=5 {
            sleep_ms(40.0);
            screen.show(scene(480, 270, Some((thing.0 + 3.0 * f64::from(i), thing.1, thing.2))));
        }
        assert!(after_a_while(&board, first, |by, _| by.x > 20.0).0.x > 20.0);
        screen.show(scene(240, 135, Some((75.0, 90.0, 25.0))));
        sleep_ms(60.0);
        board.clear(now_ms());
        // It is still there for the next one.
        screen.show(page(1280, 720, 1000, 1));
        let next = circle(&board, &screen, Style::default());
        sleep_ms(60.0);
        screen.show(page(1280, 720, 1060, 1));
        assert_eq!(after_a_while(&board, next, |by, _| by.y == -60.0), (Point::new(0.0, -60.0), false));
    }

    #[test]
    fn a_thing_half_out_of_the_screen_leaves_its_mark_where_it_was_drawn() {
        let (thing, display) = ((10.0, 130.0, 60.0), Rect::new(0.0, 0.0, 480.0, 270.0));
        let anchor = Point::new(10.0, 130.0);
        let mark = Stuck { id: 1, drawn_at: 0.0, subject: around(thing), anchor, stick: Stick::Object, is_outside: false, seen: None };
        let image = Arc::new(scene(480, 270, Some(thing)));
        let look = |at: f64| Look { display, image: image.clone(), at };
        let mut hunt = Hunt::new(mark, &look(0.0), &Memory::default(), &|_, _| None);
        assert!(hunt.news().moved.x.abs() < 0.01, "{:?}", hunt.news());
        (1..=5).for_each(|i| hunt.look(&look(33.0 * f64::from(i)), &|_, _| None));
        assert!(hunt.news().moved.x.abs() < 4.0, "{:?}", hunt.news());
    }

    /// A mark on a thing of the images of `scene`, and what covers a place: only its top edge, or all of it.
    fn on_a_thing(thing: (f64, f64, f64)) -> Stuck {
        let (k, r) = (DISPLAY.w / 480.0, around(thing));
        let subject = Rect::new(r.x * k, r.y * k, r.w * k, r.h * k);
        Stuck { id: 1, drawn_at: 0.0, subject, anchor: subject.middle(), stick: Stick::Object, is_outside: false, seen: None }
    }

    fn covered(area: Rect, is_all: bool) -> Option<Cover> {
        let mut px = vec![if is_all { 255 } else { 0 }; 16 * 16 * 4];
        px[..16 * 4].fill(255);
        Some(Cover { area, px, across: 16 })
    }

    /// Each move of a mark is one more image, and what it sees there must not keep the thread awake.
    #[test]
    fn a_thing_that_stands_still_lets_the_thread_sleep() {
        let thing = (150.0, 135.0, 50.0);
        let image = Arc::new(scene(480, 270, Some(thing)));
        let look = |at: f64| Look { display: DISPLAY, image: image.clone(), at };
        let edge = |area: Rect, _: f64| covered(area, false);
        let mut hunt = Hunt::new(on_a_thing(thing), &look(0.0), &Memory::default(), &edge);
        let mut places = Vec::new();
        for i in 1..=30 {
            hunt.look(&look(33.0 * f64::from(i)), &edge);
            assert!(!hunt.is_unsure(), "image {i}");
            places.push(hunt.news());
        }
        assert!(places[10..].iter().all(|p| *p == places[10]), "{:?}", &places[10..]);
    }

    /// What the marks hid in the last image may be the last thing that moves: nobody sends another one.
    #[test]
    fn what_the_marks_hid_is_looked_at_again_once_they_are_still() {
        let thing = |x: f64| (x, 135.0, 50.0);
        let look = |x: f64, at: f64| Look { display: DISPLAY, image: Arc::new(scene(480, 270, Some(thing(x)))), at };
        let hides = std::cell::Cell::new(false);
        let covers = |area: Rect, _: f64| covered(area, hides.get());
        let k = DISPLAY.w / 480.0;
        let mut hunt = Hunt::new(on_a_thing(thing(150.0)), &look(150.0, 0.0), &Memory::default(), &covers);
        hunt.look(&look(150.0, 16.0), &covers);
        let again = |hunt: &mut Hunt, last: &Look| {
            let mut times = 0;
            while hunt.is_unsure() && times < 20 {
                hunt.look_again(Some(last), last.at, &covers);
                times += 1;
            }
            times
        };
        hides.set(true);
        let last = look(158.0, 33.0);
        hunt.look(&last, &covers);
        assert!(hunt.news().moved.x.abs() < 1.0);
        hides.set(false);
        assert!(again(&mut hunt, &last) <= 3);
        assert!((hunt.news().moved.x - 8.0 * k).abs() < 5.0, "{:?}", hunt.news());
        // What they always hide is not looked at for ever.
        hides.set(true);
        let last = look(166.0, 66.0);
        hunt.look(&last, &covers);
        assert!((1..=3).contains(&again(&mut hunt, &last)));
        assert!((hunt.news().moved.x - 8.0 * k).abs() < 5.0, "{:?}", hunt.news());
    }

    /// What was behind something comes out in the last image, or a video stops right after a cut.
    #[test]
    fn a_thing_that_is_back_in_the_last_image_is_found() {
        let thing = (330.0, 190.0, 50.0);
        let image = |thing: Option<(f64, f64, f64)>| Arc::new(scene(480, 270, thing));
        let (first, without, last) = (image(Some((150.0, 130.0, 50.0))), image(None), image(Some(thing)));
        let look = |image: &Arc<Bgra>, at: f64| Look { display: DISPLAY, image: image.clone(), at };
        for more in 0..6 {
            let mut hunt = Hunt::new(on_a_thing((150.0, 130.0, 50.0)), &look(&first, 0.0), &Memory::default(), &|_, _| None);
            (1..=10).for_each(|i| hunt.look(&look(&first, 33.0 * f64::from(i)), &|_, _| None));
            let mut at = 330.0;
            let mut left = more;
            while !hunt.news().is_away || left > 0 {
                left -= u32::from(hunt.news().is_away);
                at += 33.0;
                hunt.look(&look(&without, at), &|_, _| None);
            }
            at += 33.0;
            let back = look(&last, at);
            hunt.look(&back, &|_, _| None);
            let mut looks = 0;
            while hunt.is_unsure() {
                (at, looks) = (at + 30.0, looks + 1);
                assert!(looks < 400, "it does not stop looking");
                hunt.look_again(Some(&back), at, &|_, _| None);
            }
            assert!(!hunt.news().is_away, "{more} images later");
        }
        // What is not there is not looked for forever.
        let mut hunt = Hunt::new(on_a_thing((150.0, 130.0, 50.0)), &look(&first, 0.0), &Memory::default(), &|_, _| None);
        (1..=20).for_each(|i| hunt.look(&look(&without, 33.0 * f64::from(i)), &|_, _| None));
        let looks = (1..).take_while(|i| {
            hunt.look_again(Some(&look(&without, 660.0)), 660.0 + 30.0 * f64::from(*i), &|_, _| None);
            hunt.is_unsure()
        });
        assert!(looks.take(400).count() < 400);
    }

    /// A system where what is drawn comes out in the captures.
    pub(super) struct Paper(pub(super) Fonts);

    impl Paper {
        const PLACE: Where = Where { monitor: DISPLAY, pt: 1.0 };

        /// `page`, with the marks over it as they are at `now`.
        pub(super) fn over(&self, mut page: Bgra, marks: &[Shown], now: f64) -> Bgra {
            let scale = f64::from(page.width) / DISPLAY.w;
            let mut canvas = Canvas::over(page.width as usize, page.height as usize, &mut page.data[..]);
            plan(marks, &self.0, now, |_| Paper::PLACE).paint(&mut canvas, &self.0, Point::new(0.0, 0.0), scale);
            page
        }
    }

    impl MarksView for Paper {
        fn show(&self, _: Vec<Shown>) {}

        fn in_captures(&self) -> bool {
            true
        }

        fn occupied(&self, marks: &[Shown], monitor: Rect) -> Vec<Rect> {
            mark_bounds(marks, &self.0, Where { monitor, pt: 1.0 })
        }

        fn cover(&self, marks: &[Shown], area: Rect, monitor: Rect, per: f64, now: f64) -> Option<Cover> {
            Some(overlay::cover(marks, &self.0, Where { monitor, pt: 1.0 }, area, per, now))
        }
    }

    /// Where the marks come out in the captures, the first thing that comes out there is the mark.
    #[test]
    fn a_mark_on_nothing_does_not_follow_itself() {
        let Ok(fonts) = Fonts::load() else { return };
        let paper = Arc::new(Paper(fonts));
        let blank = Bgra::filled(1280, 720, 250, 246, 240);
        for options in [&["color=red"][..], &["fill=soft", "width=8"], &["anim=pulse", "color=yellow"]] {
            for stick in [Stick::Object, Stick::Page] {
                // The time is not the one of a clock: the images are the same in a slow computer.
                let (board, start) = (Board::new(), 1_000.0);
                board.set_view(paper.clone());
                // The last image is from before it was drawn.
                let mut last = Look { display: DISPLAY, image: Arc::new(blank.clone()), at: start - 20.0 };
                let mut style = Style { stick: Some(stick), ..Style::default() };
                options.iter().for_each(|w| style.read(w));
                let shape = Shape::Box(Rect::new(560.0, 280.0, 160.0, 160.0));
                board.draw(None, shape, Extra { style, ..Extra::default() }, start);
                let seen = Seen { image: last.image.clone(), at: last.at, display: DISPLAY, cover: None };
                let mark = Stuck { seen: Some(seen), ..board.stuck(start).remove(0) };
                let covers = |at: f64| {
                    let board = &board;
                    move |area: Rect, most: f64| board.cover_in(at, DISPLAY, area, most)
                };
                let (mut hunts, mut held) = (Vec::new(), Vec::new());
                match stick {
                    Stick::Object => hunts.push(Hunt::new(mark, &last, &Memory::default(), &covers(last.at))),
                    _ => {
                        let painted = |image: Taken| board.painted(&[image], DISPLAY);
                        held.push(Held::new(mark, &last, board.cover(start, DISPLAY).as_ref(), &painted, &[]));
                    }
                }
                for i in 1..=90 {
                    let at = start + 33.0 * f64::from(i);
                    // It has the marks as they were one image before, or two.
                    let painted = at - if i % 2 == 0 { 16.0 } else { 33.0 };
                    let image = Arc::new(paper.over(blank.clone(), &board.snapshot(painted), painted));
                    let look = Look { image, at, ..last };
                    let taken = [last.at, look.at].map(|at| Taken { at, until: look.at });
                    super::see(&mut held, &look, Some(&last), &through(&board, &look, taken.to_vec()), &|| worn(&board, &look));
                    hunts.iter_mut().for_each(|h| h.look(&look, &covers(at)));
                    let news = held.iter().map(Held::news).chain(hunts.iter().map(Hunt::news)).collect::<Vec<_>>();
                    let is_still = |n: &Went| !n.is_away && n.moved == Point::new(0.0, 0.0) && n.grown == 1.0;
                    assert!(news.len() == 1 && news.iter().all(is_still), "{options:?} {stick:?}, image {i}: {news:?}");
                    board.went(&news, at);
                    last = look;
                }
            }
        }
    }

    /// The mark is around the thing: where it is, and how big, on the desktop.
    pub(super) fn is_around(mark: &crate::core::marks::Mark, thing: (f64, f64, f64)) -> bool {
        // The images are three times smaller than the desktop.
        let k = DISPLAY.w / 480.0;
        let (at, r) = (mark.placed(0.0).subject(), around(thing));
        let off = |a: f64, b: f64| (a - b * k).abs();
        let middle = off(at.x + at.w / 2.0, r.x + r.w / 2.0).hypot(off(at.y + at.h / 2.0, r.y + r.h / 2.0));
        !mark.away && middle < 14.0 && (at.w / (r.w * k) - 1.0).abs() < 0.2
    }

    fn until(board: &Board, id: u64, is_done: impl Fn(&crate::core::marks::Mark) -> bool) -> Result<(), String> {
        let limit = now_ms() + 15_000.0;
        loop {
            let mark = board.visible(now_ms()).into_iter().find(|m| m.id == id).unwrap();
            if is_done(&mark) {
                return Ok(());
            }
            if now_ms() > limit {
                return Err(format!("{:?} away: {} grown: {} moved: {:?}", mark.placed(0.0), mark.away, mark.grown, mark.moved));
            }
            sleep_ms(2.0);
        }
    }

    /// A box around a thing of the images of `scene`.
    fn box_on(board: &Board, seen: Seen, thing: (f64, f64, f64), options: &[&str]) -> u64 {
        let (k, r) = (DISPLAY.w / 480.0, around(thing));
        let mut style = Style { stick: Some(Stick::Object), ..Style::default() };
        options.iter().for_each(|w| style.read(w));
        let shape = Shape::Box(Rect::new(r.x * k, r.y * k, r.w * k, r.h * k));
        board.draw(None, shape, Extra { style, seen: Some(seen), ..Extra::default() }, now_ms())
    }

    #[test]
    fn with_nothing_to_follow_it_stays_where_it_was_drawn() {
        let (board, screen) = begin();
        // An empty page, and something that goes by near the mark.
        let page = |at: usize| {
            let mut data = [250, 250, 250, 255].repeat(480 * 270);
            for y in 84..92 {
                data[(y * 480 + at) * 4..(y * 480 + at + 12) * 4].fill(40);
            }
            Bgra::new(480, 270, data)
        };
        screen.show(page(180));
        let id = box_on(&board, screen.seen(), (240.0, 130.0, 60.0), &[]);
        for at in 0..12 {
            screen.show(page(190 + 8 * at));
            sleep_ms(30.0);
        }
        let (by, away) = after_a_while(&board, id, |_, away| !away);
        assert!(!away && by.x.abs() < 1.0 && by.y.abs() < 1.0, "{by:?} {away}");
    }

    /// Whoever asks for the mark may do it before what it is for is on the screen: the image of then has nothing there.
    #[test]
    fn what_comes_out_a_moment_after_its_mark_is_followed_too() {
        let (board, screen) = begin();
        let way = |i: u32| (150.0 + 5.0 * f64::from(i), 130.0, 50.0);
        screen.show(Bgra::filled(480, 270, 255, 255, 255));
        let id = box_on(&board, screen.seen(), way(0), &[]);
        until(&board, id, |m| !m.away).unwrap();
        for i in 0..=30 {
            screen.show(scene(480, 270, Some(way(i))));
            sleep_ms(33.0);
        }
        until(&board, id, |m| is_around(m, way(30))).unwrap();
        // It is that thing, and not whatever there is there: without it, there is no mark.
        for _ in 0..30 {
            screen.show(scene(480, 270, None));
            sleep_ms(33.0);
        }
        until(&board, id, |m| m.away).unwrap();
    }

    /// If nothing comes out, it is not waited for: what goes by there later is not what was marked.
    #[test]
    fn a_mark_on_nothing_does_not_go_with_what_passes_by_later() {
        let blank = Arc::new(Bgra::filled(480, 270, 255, 255, 255));
        let thing = |x: f64| (x, 135.0, 50.0);
        let look = |image: &Arc<Bgra>, at: f64| Look { display: DISPLAY, image: image.clone(), at };
        let mut hunt = Hunt::new(on_a_thing(thing(150.0)), &look(&blank, 0.0), &Memory::default(), &|_, _| None);
        let mut at = 0.0;
        while at < 5_000.0 {
            at += 100.0;
            hunt.look(&look(&blank, at), &|_, _| None);
        }
        for i in 0..20 {
            at += 33.0;
            hunt.look(&look(&Arc::new(scene(480, 270, Some(thing(100.0 + 8.0 * f64::from(i))))), at), &|_, _| None);
        }
        let news = hunt.news();
        assert!(!news.is_away && news.moved == Point::new(0.0, 0.0), "{news:?}");
    }

    #[test]
    fn a_mark_goes_with_a_thing_that_moves_by_itself() {
        let (board, screen) = begin();
        let way = |i: u32| (150.0 + 5.0 * f64::from(i), 130.0 + 20.0 * (f64::from(i) / 8.0).sin(), 48.0 + 0.3 * f64::from(i));
        screen.show(scene(480, 270, Some(way(0))));
        // The model is given that image, and while it thinks, the thing goes on.
        board.describe(&screen.latest().unwrap().geometry, now_ms());
        let seen = screen.seen();
        for i in 1..=20 {
            screen.show(scene(480, 270, Some(way(i))));
            sleep_ms(33.0);
        }
        let id = box_on(&board, seen, way(0), &[]);
        assert!(board.visible(now_ms()).iter().any(|m| m.id == id && m.away), "it is not where the model saw it");
        until(&board, id, |m| is_around(m, way(20))).unwrap();
        for i in 21..=40 {
            screen.show(scene(480, 270, Some(way(i))));
            sleep_ms(33.0);
        }
        until(&board, id, |m| is_around(m, way(40))).unwrap();
        // It goes away, and comes back somewhere else.
        let shown = |thing, is_done: &dyn Fn(&crate::core::marks::Mark) -> bool| {
            let image = scene(480, 270, thing);
            let limit = now_ms() + 15_000.0;
            while now_ms() < limit && !board.visible(now_ms()).iter().any(|m| m.id == id && is_done(m)) {
                screen.show(image.clone());
                sleep_ms(33.0);
            }
            until(&board, id, |m| is_done(m)).unwrap();
        };
        shown(None, &|m| m.away);
        let back = (130.0, 190.0, 60.0);
        shown(Some(back), &|m| is_around(m, back));
    }
}
