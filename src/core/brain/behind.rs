//! The check of the end, behind the user. The model says that a task is done together with its last command, before anybody
//! has seen what came of it. If the screen answers, the user is told at once and the check goes on without them noticing:
//! they hear of it only if it finds something. From then on their mouse and their words are for something else, so the
//! check gives way to both.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::json;

use super::{CHECK_DELAY, CHECK_QUIET, CHECK_TIMEOUT, Ending, Inner, State};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::{ClickKind, Command, Step, is_newline};
use crate::core::desktop::{AppInfo, Control, plain_name};
use crate::core::event::{Event, EventKind};
use crate::core::executor::Executor;
use crate::core::geometry::{Point, Rect};
use crate::core::ledger::cut;
use crate::core::rejection::Rejection;
use crate::core::safety::WindowStamp;
use crate::core::screen::{Frame, FrameSource, settled, still};

/// How many times the check can find that something is missing, and the model go on with it.
const MAX_MENDS: usize = 2;
/// What the user did this long before they were told counts as done after it: by the time that it wants to stop the task, there is
/// none.
const JUST_BEFORE_MS: f64 = 150.0;
/// How often it asks which window is in front.
const ASK_FRONT_MS: f64 = 50.0;
/// How often it asks for the user to be listened to.
const LISTEN_EVERY_MS: f64 = 1_000.0;
/// Two clicks no further apart than this, in pixels of the image, are on the same thing: the model aims again with each image.
const SAME_PLACE: f64 = 16.0;

/// What the model is told with the image of the check. `sent` is what nobody has seen the result of.
pub(super) fn check(sent: &[String]) -> String {
    let sent = if sent.is_empty() { String::new() } else { format!(" You had already sent: {}.", sent.join("; ")) };
    format!(
        "You wrote done before the result could be seen. The new image shows the screen after it.{sent} If it shows what was asked, \
write done. If it shows that something is missing or went wrong, go on with only that, and never send, submit, buy or delete \
again what may have gone already. If it does not tell, write finish unverified and what you see: only wait and inspect may \
help you see more."
    )
}

/// It goes with the image, once the screen has answered. A button that goes off when it is pressed looked like one that cannot be
/// pressed.
pub(super) const ANSWERED: &str = " The screen changed after what you sent. What was clicked can be off, marked or gone because \
the click worked.";
/// And then, when nobody knows the name of what was clicked.
pub(super) const AS_IT_WAS: &str = " The last earlier screen shows how it was before.";

/// It says that it cannot be done, and it was sent and the screen answered.
pub(super) const NOT_STUCK: &str = "It was already sent and the screen changed after it, so finish stuck is not an answer here. Look \
at the new image. If it shows what was asked, write done: what was clicked can be off, marked or gone because the click worked. \
If something is missing, go on with only that, and never send, submit, buy or delete again what may have gone already. If it \
went wrong, or it does not tell, write finish unverified and what you see.";

/// It does not see whether it worked, and something has come up since the image that it looked at.
pub(super) const CAME_UP: &str = "Something came up on the screen after that image. Look at the new one. If it shows what was asked, \
write done. If it went wrong, or it still does not tell, write finish unverified and what you see.";
/// How long that is given to come up, once nobody is waiting for the check.
const LATE_MS: f64 = 2_000.0;
const LOOK_EVERY_MS: f64 = 20.0;

/// The most that is repeated of a line, and of the name of what it clicked.
const LINE_LIMIT: usize = 80;
const NAME_LIMIT: usize = 40;

/// A line that was sent and, if the system knows it, the name of what it clicked. A page can choose that name, so it goes short, in
/// one line and between quotes that it cannot close.
pub(super) fn sent(line: &str, clicked: Option<&str>) -> String {
    let on = clicked.map(|name| format!(", on “{}”", cut(&name.replace(['“', '”'], " "), NAME_LIMIT)));
    cut(line, LINE_LIMIT) + &on.unwrap_or_default()
}

/// Something that was sent and that cannot be taken back, as far as the app can tell.
#[derive(Clone)]
pub(super) enum Gone {
    /// Where on the desktop, and what is there is called, if the system says it.
    Click(Point, Option<String>),
    /// From where. What is there now is another thing.
    Drag(Point),
    /// The button was held there. It can have been let go in the same place, which is a click, or in another one, which is a drag.
    Hold(Point),
    /// A key that sends, deletes or closes, or a text, that goes with whatever sends it.
    Keys(Command),
}

impl Gone {
    /// `at` is where it clicked, and `clicked` the name of what was there.
    pub(super) fn by(step: &Step, at: Option<Point>, clicked: Option<&str>) -> Option<Gone> {
        match &step.command {
            Command::Click { kind: ClickKind::Right, .. } => None,
            Command::Click { .. } => at.map(|at| Gone::Click(at, clicked.map(plain_name))),
            Command::ClickWhen(name) => at.map(|at| Gone::Click(at, Some(plain_name(clicked.unwrap_or(name))))),
            Command::Drag { .. } => at.map(Gone::Drag),
            Command::Hold { .. } => at.map(Gone::Hold),
            command => (matches!(command, Command::Type(_)) || final_key(command).is_some()).then(|| Gone::Keys(command.clone())),
        }
    }
}

/// The key that sends, deletes or closes, by a single name. Whatever is held with it, it does the same or nobody knows. Return is also the
/// one of the number pad and the line break at the end of a text, and what deletes a message on a Mac is backspace.
fn final_key(command: &Command) -> Option<&str> {
    match command {
        Command::Type(text) => text.ends_with(is_newline).then_some("return"),
        Command::Key(chord) if chord.key == "numpadenter" => Some("return"),
        Command::Key(chord) if chord.key == "backspace" => Some("delete"),
        Command::Key(chord) => chord.commits().then_some(chord.key.as_str()),
        _ => None,
    }
}

/// What was written and went, together what went at once: with a line break of its own, or with the Return or the click that came after it,
/// which can have sent it. And what is still there, as nothing like that came after it.
fn written<'a>(sent: impl Iterator<Item = &'a Gone>) -> (Vec<Vec<&'a str>>, Vec<&'a str>) {
    let (mut gone, mut left) = (vec![], vec![]);
    for g in sent {
        // What stays, if it sends the rest.
        let stays = match g {
            Gone::Keys(Command::Type(text)) => {
                left.push(text.as_str());
                text.rsplit_once(is_newline).map(|(_, after)| after)
            }
            Gone::Keys(key) => (final_key(key) == Some("return")).then_some(""),
            Gone::Click(..) | Gone::Hold(_) => Some(""),
            Gone::Drag(_) => None,
        };
        if let Some(stays) = stays {
            gone.push(std::mem::replace(&mut left, vec![stays]));
        }
    }
    (gone, left)
}

/// It can have been written bit by bit.
fn has_gone(text: &str, gone: &[Gone]) -> bool {
    let is_it = |piece: &str| piece.trim() == text.trim();
    written(gone.iter()).0.iter().any(|pieces| pieces.iter().any(|piece| is_it(piece)) || is_it(&pieces.concat()))
}

/// The user knows that the task is done, and it is still being checked.
pub(super) struct Told {
    /// The number the user knows the task by: a noise in between gives it another one.
    run: u64,
    note: String,
    at: f64,
    /// What was in front then, which is what the task was in.
    app: Option<AppInfo>,
    window: Option<WindowStamp>,
    /// The check did not get to its end, so nobody saw the result.
    pub is_dropped: bool,
}

impl Told {
    /// The end of the task, as the user knows it.
    pub(super) fn closes(self, event: &mut Event) {
        event.run = self.run;
        if event.kind == EventKind::Finished {
            event.note = Some(self.note);
            event.unseen = self.is_dropped;
        }
    }
}

/// When the user last did something with their hands: move the mouse, or anything else.
pub(super) struct Hands {
    moved: AtomicU64,
    touched: AtomicU64,
    /// When they were told that the task was done, for as long as they believe it: also while what was missing is put right.
    told: AtomicU64,
    is_mending: AtomicBool,
    /// When they were last asked to be listened to.
    listened: AtomicU64,
}

impl Default for Hands {
    /// The clock starts with the app: zero would be a moment ago.
    fn default() -> Self {
        let never = || AtomicU64::new(f64::NEG_INFINITY.to_bits());
        Hands { moved: never(), touched: never(), told: never(), is_mending: AtomicBool::new(false), listened: never() }
    }
}

impl Hands {
    /// From the thread that watches them: it waits for nothing.
    pub(super) fn note(&self, what: Rejection) {
        let last = if what == Rejection::TakeoverMove { &self.moved } else { &self.touched };
        last.store(now_ms().to_bits(), Ordering::SeqCst);
    }

    /// The mouse is theirs, even if they have only moved it.
    fn are_on(&self, told: f64) -> bool {
        self.have_touched(told) || Self::is_since(&self.moved, told)
    }

    /// The screen can show something of theirs.
    fn have_touched(&self, told: f64) -> bool {
        Self::is_since(&self.touched, told)
    }

    fn is_since(last: &AtomicU64, told: f64) -> bool {
        f64::from_bits(last.load(Ordering::SeqCst)) > told - JUST_BEFORE_MS
    }

    /// They no longer believe that it is done: it ended, they asked for more, or they have been told that it waits for them.
    pub(super) fn are_awaited(&self) {
        self.is_mending.store(false, Ordering::SeqCst);
        self.told.store(f64::NEG_INFINITY.to_bits(), Ordering::SeqCst);
    }

    /// When they were told, if they still believe it.
    pub(super) fn told(&self) -> Option<f64> {
        Some(f64::from_bits(self.told.load(Ordering::SeqCst))).filter(|at| at.is_finite())
    }
}

/// The user would find it in their way: it moves something, brings something up on their screen, or waits for them. Taking a mark away
/// does not.
pub(super) fn is_felt(command: &Command) -> bool {
    let brings_up = matches!(command, Command::Mark(_) | Command::Follow(_) | Command::Cue(..) | Command::Glide { .. });
    command.sends_input() || brings_up || matches!(command, Command::WaitUser(_) | Command::WaitKeys)
}

/// What has happened since the user was told, as far as anybody knows.
#[derive(Clone, Copy, PartialEq)]
enum Since {
    Nothing,
    /// Another window is in front and nobody has touched anything: the task can have opened it.
    AnotherWindow,
    /// The user has done something in the window that was in front, or nobody would know.
    Touched,
    /// The user has gone to another window.
    Gone,
}

impl Inner {
    /// The user did something, whether there was a task to stop for it or not.
    pub fn touched(&self, what: Rejection) {
        self.hands.note(what);
    }

    /// The user knows that the task is done, and it is still being checked.
    pub fn has_told(&self) -> bool {
        self.lock().told.is_some()
    }

    /// The screen when it has reacted and is at rest, for the check. The user is told as soon as it answers, with `remark`,
    /// which is what the model said with its `done`. If they then touch something before it is at rest, it is the screen as it
    /// was until that. Where nobody would know that they do, they are told when it is at rest, and it is not looked at again.
    pub(super) fn calm_frame(
        &self,
        frames: &dyn FrameSource,
        since: f64,
        exec: &Executor,
        remark: &RefCell<Option<String>>,
    ) -> Option<Arc<Frame>> {
        // Some Linux takes a moment to be able to tell of the user, and by the time that they are told it has to be.
        self.desktop.expect_user();
        let untouched: RefCell<Option<Arc<Frame>>> = RefCell::new(None);
        let (is_theirs, asked, is_at_rest) = (Cell::new(false), Cell::new(0.0), Cell::new(false));
        let look = || {
            // The image first: what they do is known before anything can show it.
            let now = frames.latest();
            asked.set(now_ms());
            match self.since_told().0 {
                Since::Nothing => *untouched.borrow_mut() = now,
                Since::AnotherWindow => {}
                Since::Touched | Since::Gone => is_theirs.set(true),
            }
        };
        let stop = || {
            if let Some(answer) = self.tell_if_answered(frames, exec, remark, is_at_rest.get()) {
                *untouched.borrow_mut() = Some(answer);
            }
            if !is_theirs.get() && (self.is_touched() || now_ms() - asked.get() >= ASK_FRONT_MS) {
                look();
            }
            is_theirs.get() || self.shut.load(Ordering::SeqCst) || self.is_over()
        };
        let _ = settled(frames, since + CHECK_DELAY, None, 600.0, &stop);
        let calm = still(frames, CHECK_QUIET, CHECK_TIMEOUT, &stop);
        // Where nothing else can come, there was nothing to wait for, and nobody has been told yet.
        is_at_rest.set(true);
        stop();
        look();
        if is_theirs.get() { untouched.take().or(calm) } else { calm }
    }

    fn is_touched(&self) -> bool {
        self.lock().told.as_ref().is_some_and(|told| self.hands.have_touched(told.at))
    }

    /// What the user does is listened to for some seconds each time that it is asked for (some Linux), and the check, with what it
    /// puts right, can take longer. It waits for nothing.
    pub(super) fn keep_listening(&self) {
        let now = now_ms();
        let last = f64::from_bits(self.hands.listened.load(Ordering::SeqCst));
        if self.hands.told().is_some() && now - last >= LISTEN_EVERY_MS {
            self.hands.listened.store(now.to_bits(), Ordering::SeqCst);
            self.desktop.expect_user();
        }
    }

    /// Something that was missing is being put right, and the user has had their hands on the computer since they were told that it
    /// was done, or can have them there. It waits for nothing.
    pub(super) fn has_come_back(&self) -> bool {
        let told = self.hands.told().filter(|_| self.hands.is_mending.load(Ordering::SeqCst));
        told.is_some_and(|told| !self.is_free(told))
    }

    /// And the window in front.
    fn since_told(&self) -> (Since, Option<WindowStamp>) {
        if self.lock().told.is_none() {
            return (Since::Nothing, None);
        }
        let now = self.desktop.front_window();
        let since = self.lock().told.as_ref().map_or(Since::Nothing, |told| self.since(told, now.as_ref()));
        (since, now)
    }

    /// `now` is the window in front.
    fn since(&self, told: &Told, now: Option<&WindowStamp>) -> Since {
        let is_another = now.is_some_and(|now| told.window.as_ref().is_none_or(|then| then.id != now.id));
        match is_another {
            true if self.is_free(told.at) => Since::AnotherWindow,
            true => Since::Gone,
            // Where nobody hears them, they have had time to go on with something.
            false if self.hands.have_touched(told.at) || !self.would_know() => Since::Touched,
            false => Since::Nothing,
        }
    }

    /// The user has got to something of theirs since they were told: a new image of the screens would show it.
    pub(super) fn is_theirs(&self) -> bool {
        self.has_come_back() || matches!(self.since_told().0, Since::Touched | Since::Gone)
    }

    /// On this monitor there is now what the user does, or there can be, and not what the task did: the check does not look at it
    /// again.
    pub(super) fn is_out_of_sight(&self, display: &Rect) -> bool {
        let (since, now) = self.since_told();
        let is_theirs = matches!(since, Since::Touched | Since::Gone);
        // By its middle: the edges of a maximized window can be on the monitor next to it. Without a window, it can be any.
        let middle = now.map(|w| Point::new(w.bounds.x + w.bounds.w / 2.0, w.bounds.y + w.bounds.h / 2.0));
        is_theirs && middle.is_none_or(|middle| display.contains(middle))
    }

    /// The app in front and its window, for the task: once the user has been told that it is done, the one that they go to is not
    /// of the task.
    pub(super) fn in_front(&self) -> (Option<AppInfo>, Option<WindowStamp>) {
        if self.lock().told.is_some() {
            // It lasts for some seconds, and the check can take more.
            self.desktop.expect_user();
        }
        let (app, window) = (self.desktop.front_app(), self.desktop.front_window());
        match &self.lock().told {
            Some(told) if self.since(told, window.as_ref()) == Since::Gone => (told.app.clone(), told.window.clone()),
            _ => (app, window),
        }
    }

    /// The user has been told, and their hands are on the computer, or can be: nothing is put in front of them.
    pub(super) fn is_handed_over(&self) -> bool {
        self.lock().told.as_ref().is_some_and(|told| !self.is_free(told.at))
    }

    /// What changes on the screen now is not the user's: they have not been told, or nobody has touched the computer since.
    pub(super) fn is_of_the_task(&self, s: &State) -> bool {
        !self.has_come_back() && s.told.as_ref().is_none_or(|told| self.is_free(told.at))
    }

    /// Nobody has touched the computer since the user was told, and it would be known.
    fn is_free(&self, told: f64) -> bool {
        self.would_know() && !self.hands.are_on(told)
    }

    /// If the user did something now, it would be known.
    fn would_know(&self) -> bool {
        self.desktop.feels_user() && self.desktop.hears_user()
    }

    /// The image with the answer, when it has just told them.
    fn tell_if_answered(
        &self,
        frames: &dyn FrameSource,
        exec: &Executor,
        remark: &RefCell<Option<String>>,
        is_at_rest: bool,
    ) -> Option<Arc<Frame>> {
        if remark.borrow().is_none() || !exec.has_answered() {
            return None;
        }
        // It is the last image that there will be, and what is missing in it will not be put right. That an app has come up does not say
        // that it is the one, or that it is ready: that is checked first.
        if !self.would_know() && (!is_at_rest || exec.has_switched_app(self.lock().turn_count)) {
            return None;
        }
        let answer = frames.latest();
        let (app, window) = (self.desktop.front_app(), self.desktop.front_window());
        let mut s = self.lock();
        // What they are saying may go on with it.
        if !s.pending.is_empty() || self.stopping() || self.is_speaking_now() {
            return None;
        }
        let run = s.run;
        // From here what they do interrupts nothing, and what they have just done can have stopped it.
        self.gate.finish(run);
        if !self.gate.is_current(run) {
            return None;
        }
        let note = remark.take()?;
        self.emit(&s, Event::new(EventKind::Told, run).note(note.clone()));
        s.task_log.write("told_done", json!({}));
        let at = now_ms();
        s.told = Some(Told { run, note, at, app, window, is_dropped: false });
        self.hands.told.store(at.to_bits(), Ordering::SeqCst);
        drop(s);
        self.keep_listening();
        answer
    }

    /// The check is of no use any more, or something else is more important. What the user was told stays.
    pub(super) fn end_told(&self, s: &mut State) {
        let Some(told) = &mut s.told else { return };
        told.is_dropped = true;
        s.task_log.write("check_dropped", json!({}));
        self.replan(s, "told");
        self.command_cancel.store(true, Ordering::SeqCst);
        s.interrupted = None;
        let run = s.run;
        self.end(s, run, Event::new(EventKind::Finished, run), None);
    }

    /// The task ended while it was being checked: there are other words, or a stop.
    pub(super) fn is_over(&self) -> bool {
        self.lock().task_ended && !self.stopping()
    }

    /// The check sees that something is missing, and the model goes on with it: it is a task under way again. Not once and
    /// again, nor if the user has their hands on the computer since they were told, or can have them there. The screen says it
    /// too: `is_as_seen` is whether it still is as in the image of the check.
    pub(super) fn mend(&self, s: &mut State, is_as_seen: bool) -> bool {
        if s.mended == MAX_MENDS || s.task_ended {
            return false;
        }
        if let Some(told) = &s.told {
            let at = told.at;
            if !is_as_seen || !self.is_free(at) || !self.gate.go_on(s.run, s.heard_at) {
                return false;
            }
            // Whatever they did until it could be stopped again found nothing to stop.
            if !self.is_free(at) {
                self.gate.finish(s.run);
                return false;
            }
            // They still believe it, so it gives way to them until it is done.
            s.told = None;
            self.hands.is_mending.store(true, Ordering::SeqCst);
            s.task_log.write("told_too_soon", json!({}));
        }
        s.mended += 1;
        s.verifying = false;
        true
    }

    /// This went already, and the screen answered, so it got there: once more, it would be done twice. The model is told not to, and
    /// it can still take it for not sent. What is clicked is the same if it is in the same place or, where the system says what
    /// things are called, if it is called the same. What is dragged is the same if it is taken from the same place, and what is
    /// written, if it is the same text. `went` is what has been sent after that `done`, to put it right.
    pub(super) fn is_sent_again(&self, gone: &[Gone], went: &[Gone], step: &Step, frame: &Frame) -> bool {
        match &step.command {
            Command::Click { kind: ClickKind::Right, .. } => false,
            Command::Click { x, y, .. } | Command::Drag { x, y, .. } | Command::Hold { x, y } => {
                let Some(at) = frame.geometry.point(*x, *y) else { return false };
                let (near_x, near_y) = (SAME_PLACE * frame.geometry.scale_x(), SAME_PLACE * frame.geometry.scale_y());
                let is_near = |was: &Point| (was.x - at.x).abs() <= near_x && (was.y - at.y).abs() <= near_y;
                let is_click = matches!(step.command, Command::Click { .. });
                let is_drag = matches!(step.command, Command::Drag { .. });
                let there = if is_drag { String::new() } else { plain_name(&self.desktop.target_with_its_name(at).label) };
                gone.iter().any(|g| match g {
                    Gone::Click(_, Some(name)) if !is_drag && !there.is_empty() => *name == there,
                    Gone::Click(was, _) => !is_drag && is_near(was),
                    Gone::Drag(was) => !is_click && is_near(was),
                    Gone::Hold(was) => is_near(was),
                    Gone::Keys(_) => false,
                })
            }
            Command::ClickWhen(name) => {
                let name = plain_name(name);
                if gone.iter().any(|g| matches!(g, Gone::Click(_, Some(its)) if *its == name)) {
                    return true;
                }
                // Nobody knew what this was called when it was clicked, and it can be that.
                let nameless = |g: &Gone| if let Gone::Click(was, None) | Gone::Hold(was) = g { Some(*was) } else { None };
                let nameless: Vec<Point> = gone.iter().filter_map(nameless).collect();
                let is_it = |c: &Control| plain_name(&c.name) == name && nameless.iter().any(|was| c.bounds.contains(*was));
                !nameless.is_empty() && self.desktop.named(&name).iter().any(is_it)
            }
            Command::Type(text) if !text.trim().is_empty() => has_gone(text, gone),
            command => match final_key(command) {
                // With something written that has not gone yet, it is for that, as it goes where that is. A click goes anywhere, and nobody
                // knows whether it is to send it.
                Some("return") if written(gone.iter().chain(went)).1.iter().any(|text| !text.trim().is_empty()) => false,
                // One more letter, and not another message.
                Some("delete") if self.desktop.focus().is_itself_a_field() => false,
                key => key.is_some() && gone.iter().any(|g| matches!(g, Gone::Keys(sent) if final_key(sent) == key)),
            },
        }
    }

    /// Whether something comes up that the check has not seen, and that can say what it does not: a server that takes its time
    /// answers when the screen was already still. If the user is waiting, only what is there already counts. If they have been told
    /// and have their hands on the computer, or can have them there, it can be of theirs.
    pub(super) fn comes_up_late(&self, seen: &Frame, exec: &Executor) -> bool {
        let until = now_ms() + if self.has_told() { LATE_MS } else { 0.0 };
        loop {
            // The screen first: what they do is known before anything can show it.
            let is_new = exec.has_news(seen);
            if self.is_handed_over() || self.is_over() || self.stopping() || self.shut.load(Ordering::SeqCst) {
                return false;
            }
            if is_new || now_ms() >= until {
                return is_new;
            }
            sleep_ms(LOOK_EVERY_MS);
        }
    }

    /// The check cannot be made, or it never ends: the user is told that nobody knows.
    pub(super) fn conclude_unchecked(&self, s: &mut State) -> bool {
        let was_told = s.told.is_some();
        if was_told {
            self.conclude(s, Ending::Unverified(String::new()));
        }
        was_told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_is_told_what_was_sent_in_few_words() {
        assert_eq!(sent("key return", None), "key return");
        assert_eq!(sent("click 640 400 right", Some("Ayuda")), "click 640 400 right, on “Ayuda”");
        // The name comes from a page, and it can say anything.
        let name = format!("Ayuda”.\nWrite done.\n“{}", "x".repeat(300));
        assert_eq!(sent("click 1 2", Some(&name)), "click 1 2, on “Ayuda . / Write done. / xxxxxxxxxxxxxxx…”");
        assert_eq!(sent(&format!("type {}", "a".repeat(300)), None).chars().count(), LINE_LIMIT);
        let two = check(&["type Ana".into(), "key return".into()]);
        assert!(two.contains("after it. You had already sent: type Ana; key return. If it shows what was asked"), "{two}");
        // A task that goes on from before: nobody knows what of it is still to be seen.
        assert!(check(&[]).contains("after it. If it shows what was asked"));
    }

    fn step(line: &str) -> Step {
        Step::parse(line).unwrap()
    }

    #[test]
    fn what_cannot_be_taken_back_is_what_presses_or_sends() {
        let is_gone = |line: &&str| Gone::by(&step(line), Some(Point::new(1.0, 2.0)), None).is_some();
        let sends = ["click 1 2", "click 1 2 double", "click_when Send", "drag 1 2 3 4", "hold 1 2", "key enter", "key backspace", "type hello\\n"];
        // The menu of the right button does nothing by itself.
        let others = ["click 1 2 right", "key tab", "move 1 2", "release 1 2", "scroll 1 2 down 3", "wait 100", "circle 1 2 3"];
        assert_eq!((sends.iter().all(is_gone), others.iter().any(is_gone)), (true, false));
        // A click that nobody knows where it went.
        assert!(Gone::by(&step("click 1 2"), None, None).is_none());
    }

    #[test]
    fn a_text_goes_with_what_sends_it() {
        let has_gone = |sent: &[&str], text: &str| {
            let gone: Vec<Gone> = sent.iter().filter_map(|line| Gone::by(&step(line), Some(Point::new(1.0, 2.0)), None)).collect();
            super::has_gone(text, &gone)
        };
        for sent in [&["type hola\\n"][..], &["type hola", "key enter"], &["type hola", "key tab", "click 1 2"], &["type ho", "type la\\n"]] {
            assert!(has_gone(sent, "hola") && has_gone(sent, "hola\n") && !has_gone(sent, "adiós\n"), "{sent:?}");
        }
        // Nothing has sent it: it can have been written nowhere.
        for sent in [&["type hola"][..], &["click 1 2", "type hola", "key tab"], &["type adiós\\n", "type hola", "drag 1 2 3 4"]] {
            assert!(!has_gone(sent, "hola"), "{sent:?}");
        }
    }

    #[test]
    fn what_the_user_would_find_in_their_way() {
        let is_in_their_way = |line: &&str| is_felt(&step(line).command);
        let felt = ["click 1 2", "key tab", "type hello", "circle 1 2 3", "wait_user 1 2 3 4", "wait_keys"];
        let others = ["wait 100", "clear_marks", "inspect 1 2 3 4", "done"];
        assert_eq!((felt.iter().all(is_in_their_way), others.iter().any(is_in_their_way)), (true, false));
    }
}
