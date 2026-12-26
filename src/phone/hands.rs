//! What is asked of the phone, one thing after another. Each gesture takes it a quarter of a second or more, and whoever asks for it
//! has the gate closed and cannot wait: here it stays written, and a thread does it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::json;

use super::is_own;
use super::link::{Link, Order, Trouble};
use crate::core::clock::now_ms;
use crate::core::executor::clusters;
use crate::core::log::Log;

/// How long a tap waits for the other one of a double tap, which comes right behind it: the phone only takes both as one gesture if they
/// go in the same order.
const OTHER_TAP_MS: f64 = 12.0;
/// The most letters in an order. Nothing stops one that has begun, and each one takes the phone a quarter of a second more than its
/// letters.
const MOST_LETTERS: usize = 64;
/// From when the phone has done something, the most that the capture takes to say that the screen is still. It gives up a bit before.
const SETTLES_MS: f64 = 1_500.0;
/// What the phone gets to do it.
pub const DONE_MS: f64 = 4_000.0;
/// And then to give a picture. One that is busy with an app that starts can take seconds, or say meanwhile that it cannot. With the time to
/// do it, less than what the core waits for a key to be up.
pub const PICTURED_MS: f64 = 5_000.0;
/// How long whoever asks for an image waits for it, at most. The phone gives one in less than a tenth of a second, and in a bit more than
/// half of one when an app goes away. If it takes longer, up to `PICTURED_MS`, they have to ask again.
pub const COMES_MS: f64 = 1_000.0;
/// Until the screen is still, a picture of this long ago is not of now. There are several each second, but if the app is busy with what it
/// has just opened the phone gives none meanwhile.
pub const OLD_MS: f64 = 400.0;
/// The phone says that it has written a fifth of a second after the last letter is there. A picture of this long before that has it too.
const WRITTEN_MS: f64 = 50.0;

/// The home screen, as iOS calls it. With a notice of the system over an app, it is what is in front too.
pub const HOME: &str = "com.apple.springboard";
/// In the place of an identifier: whichever there is behind the app that this runs in.
const ANY_OTHER: &str = "*";

/// The last thing that was asked for, of what has begun or will: what was forgotten before it began was not.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub at: f64,
    /// When the phone said that it was done, or why it was not. None: not yet.
    pub done: Option<f64>,
    /// What it brings to the front, an app or the home screen, by its identifier. The phone says that it is done before it comes.
    pub opens: Option<Arc<str>>,
    /// And there, it goes where a link leads.
    pub has_link: bool,
    /// It only writes, and what that changes is there as soon as it is done.
    pub is_text: bool,
    /// It touches the field that has the keyboard already, and iOS can bring the menu of the field.
    pub is_on_focus: bool,
}

impl Asked {
    /// Whether this app is there because of it.
    pub fn brings(&self, app: &str) -> bool {
        self.opens.as_ref().is_some_and(|id| if **id == *ANY_OTHER { !is_own(app) } else { id.eq_ignore_ascii_case(app) })
    }
}

/// Something that the phone did not do.
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    pub at: f64,
    pub trouble: Trouble,
    /// It was to write, and not to touch something.
    pub writes: bool,
    /// It was to go where a link leads. An image does not say that it is not that place.
    is_of_a_link: bool,
    /// There has been an image of the screen as it was left.
    is_shown: bool,
    /// The core had that image when it asked whether it can go on.
    is_seen: bool,
}

/// Something that waits for its turn, or that the phone is doing.
#[derive(Clone)]
struct Entry {
    order: Order,
    at: f64,
    /// It does not begin before.
    from: f64,
    is_on_focus: bool,
    /// Whoever asked for it does not want it any more. What the phone has begun ends all the same, and nobody has to know how.
    is_forgotten: bool,
}

impl Entry {
    fn new(order: Order, waits: f64) -> Entry {
        let at = now_ms();
        Entry { order, at, from: at + waits, is_on_focus: false, is_forgotten: false }
    }

    fn asked(&self, done: Option<f64>) -> Asked {
        let opens = match &self.order {
            Order::Home => Some(HOME.into()),
            Order::Open(id) | Order::Follow { id, .. } => Some(id.as_str().into()),
            Order::Away => Some(ANY_OTHER.into()),
            _ => None,
        };
        Asked { at: self.at, done, opens, has_link: self.follows(), is_text: self.is_text(), is_on_focus: self.is_on_focus }
    }

    fn follows(&self) -> bool {
        matches!(self.order, Order::Follow { .. })
    }

    /// It writes more in the same place, and leaves the keyboard there. Return can take it somewhere else.
    fn is_text(&self) -> bool {
        matches!(&self.order, Order::Type { text, .. } if !text.contains('\n'))
    }

    fn letters(&self) -> usize {
        if let Order::Type { text, .. } = &self.order { text.chars().count() } else { 0 }
    }

    /// As the core counts them, for which a Return or a tab of a text is one too.
    fn characters(&self) -> usize {
        match &self.order {
            Order::Type { text, .. } => clusters(text).len(),
            Order::Key { key, modifiers, .. } => usize::from(modifiers.is_empty() && matches!(key.as_str(), "return" | "tab")),
            _ => 0,
        }
    }

    /// Takes in the text that comes behind it, if both can go in one order.
    fn takes_in(&mut self, next: &Entry) -> bool {
        let fits = self.is_text() && next.is_text() && self.letters() + next.letters() <= MOST_LETTERS;
        match (&mut self.order, &next.order) {
            (Order::Type { text, into }, Order::Type { text: more, into: same }) if fits && into == same => {
                text.push_str(more);
                self.at = next.at;
                true
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Entry>,
    /// What the phone is doing now.
    doing: Option<Entry>,
    finished: Option<Asked>,
    failed: Option<Failed>,
    /// A link was left halfway, because it was not wanted any more. The app can be in front all the same, with what it had.
    has_left_link: bool,
    /// How many characters were not written since something was not done, and whether it is sure.
    lost: usize,
    is_unsure: bool,
    /// Nobody will ask for anything else.
    is_over: bool,
}

impl Queue {
    /// Whether there is something to do that is not text, or that is, unless `but_text`. Of text that there is no hurry for, there is
    /// never more waiting than what fits in an order: whoever writes a long one goes on as the phone does, and can be stopped.
    fn is_busy(&self, but_text: bool) -> bool {
        let letters: usize = self.waiting.iter().map(Entry::letters).sum();
        letters > MOST_LETTERS || self.doing.iter().chain(&self.waiting).any(|entry| !but_text || !entry.is_text())
    }

    /// Nothing of what waits is done any more.
    fn drop_waiting(&mut self) {
        self.lost += self.waiting.drain(..).map(|entry| entry.characters()).sum::<usize>();
    }

    fn end(&mut self, told: Result<(), Trouble>) {
        let Some(done) = self.doing.take() else { return };
        let at = now_ms();
        let mut finished = done.asked(Some(at));
        // Nobody has to wait for what is not coming.
        finished.opens.take_if(|_| told.is_err());
        self.finished = Some(finished);
        let Err(trouble) = told else { return };
        self.has_left_link |= done.is_forgotten && done.follows();
        // What the phone refuses it has not begun. Of the rest, nobody knows.
        let has_not_begun = !done.is_forgotten && matches!(trouble, Trouble::Refused { status: 400..500, .. });
        self.is_unsure |= done.characters() > 0 && !has_not_begun;
        // The core did not ask for the app to go away, and what comes behind does not count on it: whoever did sees whether it has to again.
        if !done.is_forgotten && done.order != Order::Away {
            self.lost = done.characters();
            // What was behind it counted on it.
            self.drop_waiting();
            let writes = matches!(done.order, Order::Type { .. } | Order::Key { .. });
            self.failed = Some(Failed { at, trouble, writes, is_of_a_link: done.follows(), is_shown: false, is_seen: false });
        }
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for something to change, this many ms at most.
    fn wait<'a>(&self, queue: MutexGuard<'a, Queue>, most: f64) -> MutexGuard<'a, Queue> {
        let most = Duration::from_secs_f64(most.max(0.0) / 1000.0);
        self.changed.wait_timeout(queue, most).map_or_else(|e| e.into_inner().0, |(queue, _)| queue)
    }
}

/// When something was, for more than one thread.
#[derive(Default)]
pub struct Moment(AtomicU64);

impl Moment {
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::SeqCst))
    }

    /// What it was before.
    pub fn set(&self, at: f64) -> f64 {
        f64::from_bits(self.0.swap(at.to_bits(), Ordering::SeqCst))
    }
}

pub struct Hands {
    shared: Arc<Shared>,
    /// When the last thing after which the screen has been seen still was asked for.
    settled: Moment,
    /// When the last picture that came was asked for.
    pictured: Moment,
    /// Until when it is worth waiting for a better one, since an app is still on its way.
    comes_by: Moment,
    /// When it was said that nothing that was asked for was wanted any more.
    forgotten: Moment,
    /// Since when somebody waits for a picture, to touch something.
    wanted: Moment,
    /// The phone is locked, or has gone away: it does not come back by itself.
    is_gone: AtomicBool,
}

impl Hands {
    pub fn start(link: Arc<Link>, log: Log) -> Arc<Hands> {
        let shared = Arc::new(Shared::default());
        let its_own = shared.clone();
        let _ = std::thread::Builder::new().name("phone-hands".into()).spawn(move || work(&its_own, &link, &log));
        let [settled, pictured, comes_by, forgotten, wanted] = Default::default();
        Arc::new(Hands { shared, settled, pictured, comes_by, forgotten, wanted, is_gone: AtomicBool::default() })
    }

    /// Adds it after the rest. It does not wait.
    pub fn put(&self, order: Order) {
        self.add(Entry::new(order, 0.0));
    }

    /// The same, with a tap that can be the first one of a double tap. `is_on_focus`: in the field that has the keyboard already.
    pub fn tap(&self, order: Order, is_on_focus: bool) {
        self.add(Entry { is_on_focus, ..Entry::new(order, OTHER_TAP_MS) });
    }

    /// The second tap of a double one. `both`, which is the two of them as one gesture, goes in the place of the first one if that has not
    /// begun.
    pub fn tap_again(&self, tap: Order, both: Order, is_on_focus: bool) {
        let mut queue = self.shared.queue();
        let first = queue.waiting.back_mut().filter(|first| first.order == tap);
        let Some(first) = first else {
            drop(queue);
            return self.add(Entry { is_on_focus, ..Entry::new(tap, 0.0) });
        };
        *first = Entry { is_on_focus, ..Entry::new(both, 0.0) };
        drop(queue);
        self.shared.changed.notify_all();
    }

    fn add(&self, entry: Entry) {
        let mut queue = self.shared.queue();
        // It counted on what has just gone wrong, and whoever asks for more is told so.
        if queue.failed.is_some() {
            queue.lost += entry.characters();
            return;
        }
        (queue.lost, queue.is_unsure) = (0, false);
        queue.has_left_link &= !entry.follows();
        if !queue.waiting.back_mut().is_some_and(|last| last.takes_in(&entry)) {
            queue.waiting.push_back(entry);
        }
        drop(queue);
        self.shared.changed.notify_all();
    }

    /// Nothing that has not begun begins any more. It does not wait: what is being done ends by itself.
    pub fn forget(&self) {
        self.forgotten.set(now_ms());
        let mut queue = self.shared.queue();
        queue.has_left_link |= queue.waiting.iter().any(Entry::follows);
        queue.drop_waiting();
        // Whoever asks for something from now on has nothing to do with it.
        queue.failed = None;
        if let Some(doing) = &mut queue.doing {
            doing.is_forgotten = true;
        }
        drop(queue);
        self.shared.changed.notify_all();
    }

    /// Whether what was asked for has been forgotten since `at`. Whoever waits for what it does has nothing to wait for any more.
    pub fn has_forgotten_since(&self, at: f64) -> bool {
        self.forgotten.get() >= at
    }

    /// Waits until everything has been done. `but_text`: text that is still being written does not count, since it leaves the
    /// keyboard where it is, unless there is a lot of it. False if it takes longer than `most` ms.
    pub fn rest(&self, but_text: bool, most: f64) -> bool {
        let until = now_ms() + most;
        let mut queue = self.shared.queue();
        while queue.is_busy(but_text) {
            let left = until - now_ms();
            if left <= 0.0 {
                return false;
            }
            queue = self.shared.wait(queue, left);
        }
        true
    }

    pub fn last(&self) -> Option<Asked> {
        let queue = self.shared.queue();
        queue.waiting.back().or(queue.doing.as_ref()).map(|entry| entry.asked(None)).or_else(|| queue.finished.clone())
    }

    /// Whether the app that this runs in is still going away from the front, or the one that was behind can still come, if nobody knows yet how the
    /// screen is since it was asked for. `seen_at`: of when the last image that somebody has had is.
    pub fn is_leaving(&self, seen_at: f64) -> bool {
        let last = self.last().filter(|last| last.at > seen_at && last.opens.as_deref() == Some(ANY_OTHER));
        last.is_some_and(|last| last.done.is_none_or(|done| now_ms() < done + PICTURED_MS))
    }

    /// Whether the app that this runs in was still leaving the front when this picture was asked for. If the one that was behind has to start again,
    /// until it is there what is seen is the home screen.
    pub fn is_on_the_way(&self, at: f64) -> bool {
        self.last().is_some_and(|last| last.opens.as_deref() == Some(ANY_OTHER) && last.done.is_none_or(|done| at < done))
    }

    /// What is shown is as it was when this picture was asked for. The capture says it. `comes_by`: the app that comes is not there yet, and
    /// it is worth waiting for it until then. Otherwise, 0.
    pub fn show(&self, at: f64, comes_by: f64) {
        self.comes_by.set(comes_by);
        self.pictured.set(at);
    }

    /// Until when an app that comes is waited for, if it is not there yet and nothing else was asked for since the last picture.
    pub fn comes_by(&self) -> Option<f64> {
        let until = self.comes_by.get();
        let is_last = || self.last().is_none_or(|last| last.at <= self.pictured_at());
        (now_ms() < until && is_last()).then_some(until)
    }

    /// Whether what was asked for last opens something, and there is no picture of now with it: if they take long, the one that there is can
    /// be too old.
    pub fn is_opening(&self) -> bool {
        let last = self.last().filter(|last| last.opens.is_some());
        last.is_some_and(|last| last.done.is_none_or(|done| done > self.pictured_at()) || self.comes_by().is_some())
    }

    /// When the picture that is shown was asked for. If it is of when the phone began to be busy with what was done last, and there is no
    /// other, it is as if there was none. Once the screen has had its time, that does not begin any more: it is taken as it is.
    pub fn pictured_at(&self) -> f64 {
        let at = self.pictured.get();
        let is_past = |last: Asked| {
            let of_afterwards = last.done.filter(|done| !last.is_text && *done <= at);
            of_afterwards.is_some_and(|done| at + OLD_MS < now_ms().min(done + SETTLES_MS))
        };
        if self.unsettled().is_some_and(is_past) { 0.0 } else { at }
    }

    /// Something is about to be touched, and a picture of how the screen is from then on is waited for. The next one is asked for right away.
    pub fn want_picture(&self, from: f64) {
        self.wanted.set(from);
    }

    /// Whether the picture that was asked for at `at` is too old for whoever waits for one.
    pub fn wants_newer(&self, at: f64) -> bool {
        self.wanted.get() > at
    }

    /// Whether the phone is locked or has gone away. The capture says it.
    pub fn lose(&self, is_gone: bool) {
        self.is_gone.store(is_gone, Ordering::SeqCst);
    }

    /// Until how long after there was none a picture can still come.
    pub fn patience(&self) -> f64 {
        if self.is_gone.load(Ordering::SeqCst) { COMES_MS } else { PICTURED_MS }
    }

    /// The screen shows already what this did, and is still. The capture says it.
    pub fn settle(&self, done: &Asked) {
        self.settled.set(done.at);
        if let Some(failed) = &mut self.shared.queue().failed {
            failed.is_shown |= done.done.is_some_and(|done| failed.at <= done);
        }
    }

    pub fn has_settled(&self, asked: &Asked) -> bool {
        self.settled.get() == asked.at
    }

    /// The last thing that was asked for, if it is not known that the screen shows it already.
    pub fn unsettled(&self) -> Option<Asked> {
        self.last().filter(|last| !self.has_settled(last))
    }

    /// Whether the screen can still change with the last thing that was asked for. If that was some text, one picture of afterwards is
    /// enough: nobody waits for the screen to be still each time that something is written. If it was not done, or nobody wants it any
    /// more, there is nothing to wait for.
    pub fn is_settling(&self) -> bool {
        let pictured = self.pictured_at();
        let is_seen = |last: &Asked| last.is_text && last.done.is_some_and(|done| done - WRITTEN_MS <= pictured);
        let Some(last) = self.unsettled().filter(|last| !is_seen(last) && !self.has_forgotten_since(last.at)) else { return false };
        let until = match last.done {
            None => last.at + DONE_MS,
            Some(done) if done > pictured => done + PICTURED_MS,
            Some(done) => (done + SETTLES_MS).max(self.comes_by().unwrap_or_default()),
        };
        now_ms() < until && self.shared.queue().failed.is_none()
    }

    /// How many of the last characters that were asked for are not written, since something was not done. None: they can be there or not, or they
    /// can still come.
    pub fn unwritten(&self) -> Option<usize> {
        let queue = self.shared.queue();
        let can_come = queue.doing.iter().chain(&queue.waiting).any(|entry| entry.characters() > 0);
        (!can_come && !queue.is_unsure).then_some(queue.lost)
    }

    /// The last thing that was not done, once.
    pub fn take_trouble(&self) -> Option<Failed> {
        self.shared.queue().failed.take()
    }

    /// Some, once, if the last thing was not done, and it is only that: the phone is there, and not locked. Or if a link was left halfway. With whether
    /// where it leads can come all the same: what the hand has asked the system for goes on when its time is over.
    pub fn take_refusal(&self) -> Option<bool> {
        let is_only_that = |failed: &mut Failed| matches!(failed.trouble, Trouble::Refused { status: 400 | 404 | 500 | 504, .. });
        let mut queue = self.shared.queue();
        let was_left = std::mem::take(&mut queue.has_left_link);
        let failed = queue.failed.take_if(is_only_that).map(|failed| matches!(failed.trouble, Trouble::Refused { status: 504, .. }));
        failed.or(was_left.then_some(true))
    }

    /// Whether the phone still has to say if it has followed a link.
    pub fn is_on_a_link(&self) -> bool {
        let queue = self.shared.queue();
        queue.doing.iter().chain(&queue.waiting).any(Entry::follows)
    }

    /// The core has the image that there is now.
    pub fn see_trouble(&self) {
        if let Some(failed) = &mut self.shared.queue().failed {
            failed.is_seen |= failed.is_shown;
        }
    }

    /// The core goes on with something else: what it saw that was not done is no news for it. A link is, until it is told.
    pub fn forget_seen_trouble(&self) {
        self.shared.queue().failed.take_if(|failed| failed.is_seen && !failed.is_of_a_link);
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.shared.queue().is_over = true;
        self.shared.changed.notify_all();
    }
}

/// Does what there is to do, until nobody can ask for more.
fn work(shared: &Shared, link: &Link, log: &Log) {
    const FOR_EVER: f64 = 60_000.0;
    let mut queue = shared.queue();
    while !queue.is_over {
        let now = now_ms();
        let left = queue.waiting.front().map_or(FOR_EVER, |first| first.from - now);
        if left > 0.0 {
            queue = shared.wait(queue, left);
            continue;
        }
        queue.doing = queue.waiting.pop_front();
        let Some(entry) = queue.doing.clone() else { continue };
        drop(queue);
        // Before some orders the phone is asked things, and by then nobody may want it any more.
        let told = link.order_if(&entry.order, || !shared.queue().doing.as_ref().is_some_and(|doing| doing.is_forgotten));
        note(log, &entry, now, &told);
        queue = shared.queue();
        queue.end(told);
        shared.changed.notify_all();
    }
}

/// What it was, and never where or what was written.
fn note(log: &Log, entry: &Entry, began: f64, told: &Result<(), Trouble>) {
    let what = match entry.order {
        Order::Touch { .. } => "touch",
        Order::Scroll(_) => "scroll",
        Order::Type { .. } => "type",
        Order::Key { .. } => "key",
        Order::Home => "home",
        Order::Open(_) => "open",
        Order::Follow { .. } => "follow",
        Order::Away => "away",
    };
    let status = match told {
        Ok(()) => Some(200),
        Err(Trouble::Refused { status, .. }) => Some(*status),
        Err(Trouble::Gone(_)) => None,
    };
    let round = |ms: f64| (ms * 10.0).round() / 10.0;
    let letters = Some(entry.letters()).filter(|n| *n > 0);
    let times = (round(began - entry.at), round(now_ms() - began));
    log.write("phone_order", json!({"what": what, "letters": letters, "waited_ms": times.0, "ms": times.1, "status": status}));
}

#[cfg(test)]
mod tests {
    use std::sync::Weak;

    use super::super::bench::{DONE, LONG, TITLE, element};
    use super::super::fake::{Fake, Item, NOTES, SETTINGS};
    use super::super::link::Element;
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::geometry::Point;

    /// A phone with a field and a button, that takes this long to say that something is done.
    fn phone(confirms_ms: f64) -> (Arc<Fake>, Arc<Link>, Arc<Hands>) {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE)]);
            phone.confirms_ms = confirms_ms;
        }
        let link = Link::with(&fake);
        let hands = Hands::start(link.clone(), Log::none());
        (fake, link, hands)
    }

    /// Fingers that touch the button once or twice.
    fn touch(times: usize) -> Order {
        let place = Point::new(320.0, 80.0);
        let finger = |n| vec![(place, 120.0 * n as f64), (place, 120.0 * n as f64 + 40.0)];
        Order::Touch { fingers: (0..times).map(finger).collect(), on: Some(element("Button", "Done", DONE)) }
    }

    fn text(text: &str, into: Option<&Element>) -> Order {
        Order::Type { text: text.into(), into: into.cloned() }
    }

    fn enter() -> Order {
        Order::Key { key: "return".into(), modifiers: vec![], into: None }
    }

    #[test]
    fn it_does_not_wait_and_the_phone_does_one_thing_after_another() {
        let (fake, _, hands) = phone(120.0);
        for app in [NOTES, SETTINGS, NOTES] {
            hands.put(Order::Open(app.into()));
        }
        assert!(!hands.rest(false, 20.0), "it is not done yet");
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.done(), ["open com.apple.mobilenotes", "open com.apple.Preferences", "open com.apple.mobilenotes"]);
        let orders = fake.orders();
        assert!(orders.windows(2).all(|two| two[1].came >= two[0].ended.unwrap()), "each one waits for the one before");
    }

    #[test]
    fn two_taps_that_come_together_are_one_gesture() {
        let (fake, _, hands) = phone(10.0);
        hands.tap(touch(1), false);
        hands.tap_again(touch(1), touch(2), false);
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.done(), ["double Done"]);
        // The first one has begun: there is one left to do, and not two.
        hands.tap(touch(1), false);
        assert!(fake.wait_for_orders(2));
        hands.tap_again(touch(1), touch(2), false);
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.done(), ["double Done", "tap Done", "tap Done"]);
        // What is before it is something else, whether or not the button is still there after that.
        hands.put(Order::Home);
        hands.tap_again(touch(1), touch(2), false);
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.orders().len(), 5);
    }

    #[test]
    fn a_long_text_goes_in_a_few_orders_and_whole() {
        let (fake, link, hands) = phone(60.0);
        fake.phone().item_mut("Title").takes_lines = true;
        fake.phone().keyboard_to("Title");
        let field = link.state().unwrap().focus.clone();
        let whole: String = (0..30).map(|n| format!("word{n:03} ")).collect();
        for piece in whole.as_bytes().chunks(8) {
            hands.put(text(std::str::from_utf8(piece).unwrap(), field.as_ref()));
        }
        hands.put(enter());
        hands.put(text("ñ", field.as_ref()));
        hands.put(text("!", field.as_ref()));
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.phone().item("Title").value, format!("{whole}\nñ!"));
        let lengths: Vec<usize> = fake.done().iter().filter_map(|done| Some(done.strip_prefix("type ")?.chars().count())).collect();
        assert!(lengths.iter().all(|n| *n <= MOST_LETTERS) && lengths.len() <= 6, "{lengths:?}");
        assert_eq!(fake.done()[lengths.len() - 1..], ["key return", "type ñ!"]);
    }

    #[test]
    fn text_for_two_places_never_goes_together() {
        let (fake, link, hands) = phone(60.0);
        fake.phone().keyboard_to("Title");
        let title = link.state().unwrap().focus.clone();
        let other = title.clone().map(|e| Element { id: "7".into(), label: "Other".into(), ..e });
        hands.put(text("one", title.as_ref()));
        assert!(fake.wait_for_orders(1));
        hands.put(text("two", title.as_ref()));
        hands.put(text("three", other.as_ref()));
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.phone().item("Title").value, "onetwo");
        let failed = hands.take_trouble().unwrap();
        assert!(failed.writes && matches!(failed.trouble, Trouble::Refused { status: 409, .. }), "{failed:?}");
    }

    #[test]
    fn what_is_forgotten_never_begins() {
        let (fake, _, hands) = phone(400.0);
        hands.put(Order::Home);
        assert!(fake.wait_for_orders(1));
        let first = hands.last().unwrap();
        for _ in 0..5 {
            hands.put(Order::Open(SETTINGS.into()));
        }
        assert!(hands.last().unwrap().at > first.at);
        hands.forget();
        assert_eq!(hands.last(), Some(first), "the last one is again the one that the phone is doing, and it does not wait for it");
        assert!(hands.rest(false, LONG));
        sleep_ms(60.0);
        assert_eq!((fake.done(), fake.orders().len()), (vec!["home".to_string()], 1));
        assert!(hands.last().unwrap().done.is_some());
        // Also a tap that was waiting for another one.
        hands.tap(touch(1), false);
        hands.forget();
        sleep_ms(60.0);
        assert_eq!(fake.orders().len(), 1);
    }

    /// Whoever comes afterwards can have asked for something by the time that the phone says that it could not do the last one of before.
    #[test]
    fn what_fails_once_it_has_been_forgotten_takes_nothing_with_it() {
        let (fake, link, hands) = phone(300.0);
        fake.phone().keyboard_to("Title");
        fake.phone().when_returned("Title", |phone| phone.hide_keyboard());
        let field = link.state().unwrap().focus.clone();
        hands.put(text("one\ntwo", field.as_ref()));
        assert!(fake.wait_for_orders(1));
        hands.forget();
        hands.put(touch(1));
        assert!(hands.rest(false, LONG));
        let told: Vec<_> = fake.orders().iter().map(|order| order.status).collect();
        assert_eq!((told, fake.done()), (vec![Some(409), Some(200)], vec!["tap Done".to_string()]));
        assert_eq!(hands.take_trouble(), None);
    }

    #[test]
    fn what_was_behind_something_that_failed_is_not_done() {
        let (fake, _, hands) = phone(60.0);
        fake.phone().refuse_next(409, "moved");
        hands.put(touch(1));
        hands.put(Order::Open(SETTINGS.into()));
        hands.put(Order::Home);
        assert!(hands.rest(false, LONG));
        assert_eq!((fake.done().len(), fake.orders().len()), (0, 1));
        let last = hands.last().unwrap();
        assert!(last.done.is_some() && last.opens.is_none(), "the last one is the one that failed: {last:?}");
        // Nor is what comes before anybody knows of it.
        hands.put(Order::Home);
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.orders().len(), 1);
        let failed = hands.take_trouble().unwrap();
        assert!(!failed.writes && Some(failed.at) == last.done);
        assert_eq!(hands.take_trouble(), None, "it is told once");
        // And the phone goes on with what comes later.
        hands.put(Order::Home);
        assert!(hands.rest(false, LONG));
        assert_eq!(fake.done(), ["home"]);

        fake.phone().refuse_next(500, "failed");
        hands.put(Order::Home);
        assert!(hands.rest(false, LONG));
        hands.forget();
        assert_eq!(hands.take_trouble(), None, "whoever comes afterwards has nothing to do with it");
    }

    #[test]
    fn a_text_that_is_being_written_keeps_nobody_waiting_and_a_return_does() {
        let (fake, link, hands) = phone(300.0);
        fake.phone().keyboard_to("Title");
        let field = link.state().unwrap().focus.clone();
        let from = now_ms();
        hands.put(text("milk", field.as_ref()));
        assert!(hands.rest(true, LONG));
        assert!(!hands.rest(false, 0.0), "it is still being written");
        hands.put(enter());
        hands.put(text("bread", field.as_ref()));
        assert!(hands.rest(true, LONG));
        assert!(now_ms() - from >= 580.0, "the return is behind the first text");
        assert!(!hands.rest(false, 0.0), "and before the second");
        // Another way to say it.
        hands.put(text("\n", field.as_ref()));
        assert!(!hands.rest(true, 0.0));
        assert!(hands.rest(false, LONG));
    }

    #[test]
    fn whoever_writes_a_long_text_goes_on_as_the_phone_does() {
        let (fake, link, hands) = phone(120.0);
        fake.phone().keyboard_to("Title");
        let field = link.state().unwrap().focus.clone();
        let from = now_ms();
        for _ in 0..60 {
            hands.put(text("12345678", field.as_ref()));
            assert!(hands.rest(true, LONG));
        }
        assert!(now_ms() - from > 500.0, "{}", now_ms() - from);
        // Of all that, what there is still to do is what fits in two orders.
        hands.forget();
        assert!(hands.rest(false, LONG));
        let written = fake.phone().item("Title").value.len();
        assert!((60 * 8 - 2 * MOST_LETTERS..60 * 8).contains(&written), "{written}");
    }

    #[test]
    fn the_last_thing_is_the_one_that_was_asked_for_last() {
        let (fake, _, hands) = phone(60.0);
        assert_eq!(hands.last(), None);
        hands.put(touch(1));
        assert!(fake.wait_for_orders(1));
        let first = hands.last().unwrap();
        assert_eq!((first.done, first.opens), (None, None));
        hands.put(Order::Home);
        let second = hands.last().unwrap();
        assert!(second.done.is_none() && second.opens.as_deref() == Some(HOME) && second.at >= first.at);
        assert!(hands.rest(false, LONG));
        let done = hands.last().unwrap();
        assert!(done.done.unwrap() - done.at >= 60.0);
        assert_eq!(Asked { done: None, ..done }, second);
        // One that the phone does not open is not on its way.
        fake.phone().refuse_next(500, "failed");
        hands.put(Order::Open(SETTINGS.into()));
        assert!(hands.rest(false, LONG));
        let failed = hands.last().unwrap();
        assert!(failed.at > done.at && failed.opens.is_none());
    }

    #[test]
    fn a_phone_that_goes_away_in_the_middle_is_told_and_what_was_left_is_not_done_when_it_comes_back() {
        let (fake, _, hands) = phone(600.0);
        hands.put(Order::Home);
        hands.put(Order::Open(SETTINGS.into()));
        assert!(fake.wait_for_orders(1));
        sleep_ms(30.0);
        fake.unplug();
        assert!(hands.rest(false, LONG));
        assert!(matches!(hands.take_trouble().unwrap().trouble, Trouble::Gone(_)));
        fake.phone().confirms_ms = 10.0;
        fake.plug();
        sleep_ms(60.0);
        assert_eq!(fake.orders().len(), 1);
        hands.put(Order::Open(NOTES.into()));
        assert!(hands.rest(false, LONG));
        assert_eq!((fake.orders().len(), hands.take_trouble()), (2, None));
    }

    #[test]
    fn its_thread_ends_when_nobody_can_ask_for_anything() {
        let (_fake, link, hands) = phone(10.0);
        hands.put(Order::Home);
        assert!(hands.rest(false, LONG));
        let link: Weak<Link> = {
            let weak = Arc::downgrade(&link);
            drop(link);
            weak
        };
        assert_eq!(link.strong_count(), 1);
        drop(hands);
        let from = now_ms();
        while link.strong_count() > 0 && now_ms() - from < LONG {
            sleep_ms(5.0);
        }
        assert_eq!(link.strong_count(), 0);
    }

    #[test]
    fn the_log_does_not_say_what_was_written() {
        let (fake, link, _) = phone(10.0);
        fake.phone().keyboard_to("Title");
        let (log, lines) = Log::memory();
        let hands = Hands::start(link, log);
        hands.put(text("a secret of mine", None));
        hands.put(Order::Open("com.example.none".into()));
        assert!(hands.rest(false, LONG));
        let lines = lines.lock().unwrap().clone();
        let about = |n: usize| (lines[n]["what"].as_str().unwrap(), lines[n]["letters"].as_u64(), lines[n]["status"].as_u64());
        assert_eq!((about(0), about(1)), (("type", Some(16), Some(200)), ("open", None, Some(404))));
        let all = format!("{lines:?}");
        assert!(!all.contains("secret") && !all.contains("com.example"), "{all}");
    }
}
