//! The check of the end, behind the user. The model says that a task is done together with its last command, before anybody
//! has seen what came of it. If the screen answers, the user is told at once and the check goes on without them noticing:
//! they hear of it only if it finds something. From then on their mouse and their words are for something else, so the
//! check gives way to both.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::json;

use super::{CHECK_DELAY, CHECK_QUIET, CHECK_TIMEOUT, Ending, Inner, State};
use crate::core::event::{Event, EventKind};
use crate::core::executor::Executor;
use crate::core::rejection::Rejection;
use crate::core::screen::{Frame, FrameSource, settled, still};

/// How many times the check can find that something is missing, and the model go on with it.
const MAX_MENDS: usize = 2;

/// What the model is told with the image of the check.
pub(super) const CHECK: &str = "You wrote done before the result could be seen. The new image shows the screen after it. If it \
shows what was asked, write done. If it shows that something is missing or went wrong, go on with only that, and never \
send, submit, buy or delete again what may have gone already. If it does not tell, write finish unverified and what you \
see: only wait and inspect may help you see more.";

/// The user knows that the task is done, and it is still being checked.
pub(super) struct Told {
    /// The number the user knows the task by: a noise in between gives it another one.
    run: u64,
    note: String,
    /// The check did not get to its end, so nobody saw the result.
    pub is_dropped: bool,
}

impl Told {
    /// The end of the task, as the user knows it.
    pub(super) fn closes(self, event: &mut Event) {
        event.run = self.run;
        if event.kind == EventKind::Finished {
            event.note = Some(self.note);
        }
    }
}

/// What the user has done with their hands since they were told.
#[derive(Default)]
pub(super) struct Hands(AtomicU8);

impl Hands {
    const MOVED: u8 = 1;
    const TOUCHED: u8 = 2;

    /// From the thread that watches them: it waits for nothing.
    pub(super) fn note(&self, what: Rejection) {
        let how = if what == Rejection::TakeoverMove { Self::MOVED } else { Self::TOUCHED };
        self.0.fetch_max(how, Ordering::SeqCst);
    }

    fn forget(&self) {
        self.0.store(0, Ordering::SeqCst);
    }

    /// The mouse is theirs, even if they have only moved it.
    fn are_on(&self) -> bool {
        self.0.load(Ordering::SeqCst) > 0
    }

    /// The screen can show something of theirs.
    fn have_touched(&self) -> bool {
        self.0.load(Ordering::SeqCst) == Self::TOUCHED
    }
}

impl Inner {
    /// The user did something, whether there was a task to stop for it or not.
    pub fn touched(&self, what: Rejection) {
        self.hands.note(what);
    }

    /// The screen when it has reacted and is at rest, for the check. The user is told as soon as it answers, with `remark`,
    /// which is what the model said with its `done`. If they then touch something before it is at rest, it is the screen as it
    /// was until that.
    pub(super) fn calm_frame(
        &self,
        frames: &dyn FrameSource,
        since: f64,
        exec: &Executor,
        remark: &RefCell<Option<String>>,
    ) -> Option<Arc<Frame>> {
        let untouched: RefCell<Option<Arc<Frame>>> = RefCell::new(None);
        let is_touched = || self.lock().told.is_some() && self.hands.have_touched();
        let stop = || {
            self.tell_if_answered(exec, remark);
            // The image first: their hands are noted before anything can show what they did.
            let now = frames.latest();
            let is_touched = is_touched();
            if !is_touched {
                *untouched.borrow_mut() = now;
            }
            is_touched || self.shut.load(Ordering::SeqCst) || self.is_over()
        };
        let _ = settled(frames, since + CHECK_DELAY, None, 600.0, &stop);
        let calm = still(frames, CHECK_QUIET, CHECK_TIMEOUT, &stop);
        if is_touched() { untouched.take().or(calm) } else { calm }
    }

    fn tell_if_answered(&self, exec: &Executor, remark: &RefCell<Option<String>>) {
        if remark.borrow().is_none() || !exec.has_answered() {
            return;
        }
        let mut s = self.lock();
        // What they are saying may go on with it.
        if !s.pending.is_empty() || self.stopping() || self.is_speaking_now() || !self.gate.is_current(s.run) {
            return;
        }
        let Some(note) = remark.take() else { return };
        let run = s.run;
        self.emit(&s, Event::new(EventKind::Told, run).note(note.clone()));
        s.task_log.write("told_done", json!({}));
        s.told = Some(Told { run, note, is_dropped: false });
        self.hands.forget();
        // From here what they do interrupts nothing.
        self.gate.finish(run);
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
    /// again, nor if the user has their hands on the computer since they were told. Not all systems tell that, but the screen
    /// does: `is_as_seen` is whether it still is as in the image of the check.
    pub(super) fn mend(&self, s: &mut State, is_as_seen: bool) -> bool {
        if s.mended == MAX_MENDS || s.task_ended {
            return false;
        }
        if s.told.is_some() {
            if self.hands.are_on() || !is_as_seen || !self.gate.go_on(s.run, s.heard_at) {
                return false;
            }
            s.told = None;
            s.task_log.write("told_too_soon", json!({}));
        }
        s.mended += 1;
        s.verifying = false;
        true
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
