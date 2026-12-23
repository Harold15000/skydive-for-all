//! What the brain does with the user's own context: when it searches, the two commands that a service can add, the answer
//! of a long job and what is told of each order.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde_json::json;

use super::super::{Event, EventKind, Inner, Log, Said, State, conversation, has_new_words, now_ms, short, sleep_ms, wall_ms};
use super::{Came, Handed, JobId, MOST_JOBS, Stage, command, one_line, quoted};
use crate::core::ledger::ActionState;
use crate::locale::ui;

/// The answer of a job at most, like that of `answer`.
const ANSWER_CHARS: usize = 2_000;
/// While a question of the last order is on the screen, an answer waits this many times more: it would cover it.
const WITH_A_QUESTION: f64 = 10.0;
/// The user deleted the file of the conversation if it is not there for this long. Other programs take one away and put it
/// back.
const DELETED_MS: f64 = 2_000.0;

/// What came of `look_up` or `hand_over`.
pub struct Did {
    pub result: String,
    /// The reply ends there: the model has to see it before the rest.
    pub ends: bool,
    /// The user went on, so it was not done.
    pub was_cut: bool,
}

/// What came of a job, for the user and for the next order.
struct News {
    id: JobId,
    what: &'static str,
    text: String,
    /// Those of the user in the order that gave it.
    words: Vec<String>,
    is_kept: bool,
    /// How many times the user had made it forget by then.
    since: u64,
}

impl Inner {
    /// The words so far, also the ones that the model does not have yet, go to the search.
    pub(in super::super) fn search_own(&self, s: &State) {
        let mut said = s.ledger.instructions.clone();
        for words in s.pending.iter().filter(|w| !w.is_continue()) {
            match (words.said, said.last_mut()) {
                (Said::More, Some(last)) => *last += &format!(" {}", words.text),
                (Said::Retold, Some(last)) => last.clone_from(&words.text),
                _ => said.push(words.text.clone()),
            }
        }
        self.lessons.context.hear(&said.join(" "));
    }

    /// Whether the line is one of the two commands that a service can add, as the model was told to write them.
    pub(in super::super) fn is_own(&self, line: &str) -> bool {
        let s = self.lessons.context.lock();
        let line = line.trim();
        (s.can_look_up && line.starts_with("look_up ")) || (s.can_hand_over && line.starts_with("hand_over "))
    }

    /// Runs `look_up` and `hand_over`, if the line is one of them and this order has it.
    pub(in super::super) fn own_command(
        self: &Arc<Self>,
        line: &str,
        run: u64,
        cancel: &Arc<AtomicBool>,
        log: &Log,
    ) -> Option<Did> {
        let context = &self.lessons.context;
        let (can_look_up, can_hand_over) = {
            let s = context.lock();
            (s.can_look_up, s.can_hand_over)
        };
        let did = |result: String, was_cut: bool| Some(Did { result, ends: true, was_cut });
        let has_moved_on = || self.has_moved_on(&self.lock(), run, cancel);
        if let Some(words) = command(line, "look_up").filter(|_| can_look_up) {
            if words.is_empty() {
                return did("look_up: not done, the words to search are missing".into(), false);
            }
            let result = context.look_up(words, &has_moved_on);
            return did(result, has_moved_on());
        }
        let job = command(line, "hand_over").filter(|_| can_hand_over)?;
        if job.is_empty() {
            return did("hand_over: not done, the job is missing".into(), false);
        }
        if self.lock().verifying {
            return did("hand_over: not run, only looking was allowed".into(), false);
        }
        // The user took control while this reply only drew: nothing of it is sent.
        if let Some(reason) = self.marks.reply_over() {
            self.take_over(reason);
            return did("hand_over: not done, the user took control first".into(), true);
        }
        // Like Enter, it is not undone: the end of the phrase can change everything. No limit while they talk.
        while self.gate.is_live(run) && !has_moved_on() {
            sleep_ms(10.0);
        }
        if has_moved_on() || !self.lock().pending.is_empty() {
            return did("hand_over: not done, the user went on first".into(), true);
        }
        let id = {
            let mut s = context.lock();
            if s.under_way.iter().any(|w| w.id.0 == s.order && w.job.eq_ignore_ascii_case(job)) {
                return did("hand_over: not done, that one was already given in this order".into(), false);
            }
            s.jobs += 1;
            if s.jobs > MOST_JOBS {
                return did(format!("hand_over: not done, {MOST_JOBS} jobs is the most in one order"), false);
            }
            (s.order, s.jobs)
        };
        let (words, is_kept, action) = {
            let mut s = self.lock();
            let words: Vec<String> = s.ledger.instructions.iter().map(|w| one_line(w)).collect();
            (words, self.memory.is_enabled() && !s.draft.unsaved, s.ledger.queue(&format!("hand_over {job}")))
        };
        let goes = {
            let (me, cancel, job) = (Arc::downgrade(self), cancel.clone(), job.to_string());
            move || me.upgrade().is_some_and(|i| i.lets_go(&job, id, action, run, &cancel))
        };
        let given = self.give(job, id, words, is_kept, goes, &has_moved_on);
        let was_refused = matches!(given, Some(Handed::Refused(_)));
        let has_gone = {
            let mut s = self.lock();
            let was_sent = s.ledger.actions.iter().any(|a| a.id == action && a.state == ActionState::Sent);
            let has_gone = was_sent && !was_refused;
            if has_gone {
                (s.acted, s.posted) = (true, true);
            } else {
                // One that has not gone yet does not go from here on.
                s.ledger.settle(action, if was_refused { ActionState::Refused } else { ActionState::Cancelled });
            }
            // A pause meanwhile already set the order aside: when it goes on, it has to know.
            let ledger = s.ledger.clone();
            if let Some(kept) = s.interrupted.as_mut() {
                kept.0 = ledger;
            }
            has_gone
        };
        let is_taken = if has_gone { given.as_ref().map(|g| matches!(g, Handed::Taken(_))) } else { Some(false) };
        log.write("job_handed_over", json!({"length": job.chars().count(), "taken": is_taken}));
        match given {
            Some(Handed::Taken(_)) => {
                let result = "hand_over: given; the user will see the answer when it is there".into();
                Some(Did { result, ends: false, was_cut: false })
            }
            Some(Handed::Refused(Some(why))) => {
                // Those words are not of this app: they go with what is found, which nothing is learned from.
                context.lock().found.push(format!("- [why the job was not taken] {why}"));
                did("hand_over: not done, they did not take it; why comes next".into(), false)
            }
            Some(Handed::Refused(None)) => {
                let why = "it does not answer now; do it here if it can be done, or tell the user";
                did(format!("hand_over: not done, {why}"), false)
            }
            Some(Handed::Unknown) => {
                let what = "it can be under way, so do not repeat it, neither there nor here; tell the user";
                did(format!("hand_over: sent, but it did not say that it took it; {what}"), false)
            }
            None if has_gone => {
                did("hand_over: sent, but the user went on before it was known if it was taken".into(), true)
            }
            None | Some(Handed::Dropped) => did("hand_over: not done, the user went on first".into(), true),
        }
    }

    /// The user stopped, or said something else, since the reply of `run` started: nothing else of it counts.
    fn has_moved_on(&self, s: &State, run: u64, cancel: &AtomicBool) -> bool {
        cancel.load(Ordering::SeqCst)
            || s.run != run
            || self.stopping()
            || self.is_speaking_now()
            || has_new_words(&s.pending)
            || !self.gate.is_current(run)
            || self.shut.load(Ordering::SeqCst)
    }

    /// There is a connection with the service, and the job is the next thing in it. Whether it still goes: if so, from here
    /// on it has gone, whatever comes of it.
    pub(super) fn lets_go(&self, job: &str, id: JobId, action: usize, run: u64, cancel: &AtomicBool) -> bool {
        let mut s = self.lock();
        let is_waiting = s.ledger.actions.iter().any(|a| a.id == action && a.state == ActionState::Queued);
        let goes = is_waiting && !self.has_moved_on(&s, run, cancel);
        if goes {
            s.ledger.settle(action, ActionState::Sent);
            self.lessons.context.goes_out(id, job);
        }
        goes
    }

    /// Gives a job on a thread of its own, which then waits for the answer: a service that takes its time holds neither a
    /// stop nor the next words. None: `stop` came first, and then the user is told if it was not taken.
    fn give(
        self: &Arc<Self>,
        job: &str,
        id: JobId,
        words: Vec<String>,
        is_kept: bool,
        goes: impl Fn() -> bool + Send + 'static,
        stop: &dyn Fn() -> bool,
    ) -> Option<Handed> {
        // What is sent here is either taken or comes back: nobody loses it when the wait ends.
        let (tx, rx) = mpsc::sync_channel(0);
        let (me, context, job) = (Arc::downgrade(self), self.lessons.context.clone(), job.to_string());
        let since = context.lock().forgets;
        let _ = std::thread::Builder::new().name("context-job".into()).spawn(move || {
            let handed = context.hand_over(&job, &words, &goes);
            context.settle(
                id,
                match &handed {
                    Handed::Taken(_) => Some(Stage::Taken),
                    Handed::Unknown => Some(Stage::Unknown),
                    Handed::Refused(_) | Handed::Dropped => None,
                },
            );
            drop(context);
            let missing_since = Cell::new(None);
            let is_over = || {
                let Some(i) = me.upgrade() else { return true };
                if !i.lessons.context.is_wiped() {
                    missing_since.set(None);
                } else if missing_since.get().is_none() {
                    missing_since.set(Some(now_ms()));
                }
                i.shut.load(Ordering::SeqCst)
                    || i.lessons.context.lock().forgets != since
                    || missing_since.get().is_some_and(|at| now_ms() - at > DELETED_MS)
            };
            // Also one that is given up on: if the file comes back, it is not under way for ever.
            let ends = || {
                if let Some(i) = me.upgrade() {
                    i.lessons.context.settle(id, None);
                }
            };
            let taken = if let Handed::Taken(job) = &handed { Some(job.clone()) } else { None };
            let (what, text) = match (tx.send(handed), taken) {
                (_, Some(taken)) => match taken.answer(&is_over) {
                    Some(Came::Answer(text)) => ("the answer to what you had handed over came", text),
                    Some(Came::Nothing) => {
                        let how = ui().text("it ended without an answer", "ha terminado sin contestar nada");
                        ("what you had handed over ended without an answer", format!("{job}: {how}"))
                    }
                    Some(Came::Late) => {
                        let how = ui().text("no answer has come", "no ha llegado ninguna respuesta");
                        ("no answer came to what you had handed over", format!("{job}: {how}"))
                    }
                    None => return ends(),
                },
                (Err(mpsc::SendError(Handed::Refused(why))), None) => {
                    let why = why.unwrap_or_else(|| ui().text("nobody took it", "nadie lo ha cogido").into());
                    ("what you had handed over was not taken", format!("{job}: {why}"))
                }
                (Err(mpsc::SendError(Handed::Unknown)), None) => {
                    let how = ui().text("nobody said that they took it", "nadie ha dicho que lo haya cogido");
                    ("nobody knows if what you had handed over was taken, so do not repeat it", format!("{job}: {how}"))
                }
                _ => return,
            };
            let news = News { id, what, text, words, is_kept, since };
            while !is_over() && !me.upgrade().is_none_or(|i| i.show_news(&news)) {
                sleep_ms(50.0);
            }
            ends();
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(given) => return Some(given),
                Err(RecvTimeoutError::Timeout) if stop() => return None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Some(Handed::Refused(None)),
            }
        }
    }

    /// Tells what came of a job, as if an order had just ended with it. False if it is not the moment: not over what the
    /// user is doing, nor before they have read the last one, nor if they made it forget.
    fn show_news(&self, news: &News) -> bool {
        // With this, no order starts meanwhile.
        let s = self.lock();
        let context = &self.lessons.context;
        let ticket = self.gate.ticket();
        let is_busy = s.task_open || !s.pending.is_empty() || self.is_awaiting_speech() || self.gate.is_working();
        let quiet = self.options.reflect_quiet_ms * if s.asked_question.is_some() { WITH_A_QUESTION } else { 1.0 };
        if is_busy || context.has_forgotten(news.since) || !context.takes_turn(quiet) {
            return false;
        }
        // A number of its own: with that of an order that was left on hold, the capsule does not take it. None: the user
        // has just started to speak.
        let Some(ticket) = self.gate.advance_from(ticket, false, false, false) else { return false };
        context.settle(news.id, None);
        // Only the words of the user go in quotes after a dash there, so it brings none of its own.
        let end = format!("{}: \"{}\"", news.what, quoted(&news.text, ANSWER_CHARS));
        let (at, asked) = (wall_ms(now_ms()), news.words.clone());
        let entry = conversation::Entry { at, asked, end, later: true, ..Default::default() };
        self.memory.conversation.add(entry, news.is_kept && self.memory.is_enabled());
        self.log.write("job_answered", json!({"length": news.text.chars().count()}));
        (self.on_event)(Event::new(EventKind::Answered, ticket).note(short(&news.text, ANSWER_CHARS)));
        true
    }

    /// An order ended: what the service is told of it. Nothing with the memory off, nor of what the user made it forget.
    pub(in super::super) fn tell_own(&self, s: &State, entry: &conversation::Entry, outcome: &str) {
        let line = (self.memory.is_enabled() && !s.draft.unsaved).then(|| {
            json!({
                "at_ms": entry.at.round(),
                "seconds": ((now_ms() - s.draft.started) / 100.0).round() / 10.0,
                "asked": entry.asked,
                "app": entry.app,
                "sent": entry.sent,
                "outcome": outcome,
                "end": entry.end,
            })
        });
        self.lessons.context.ended(line);
    }
}
