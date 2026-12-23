//! What the brain does with the user's own context: when it searches, the two commands that a service can add, the answer
//! of a long job and what is told of each order.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::json;

use super::super::{Event, EventKind, Inner, Log, Said, State, conversation, has_new_words, now_ms, short, sleep_ms, wall_ms};
use super::{Job, MOST_JOBS, command, cut, one_line};
use crate::core::ledger::ActionState;

/// The answer of a job at most, like that of `answer`.
const ANSWER_CHARS: usize = 2_000;
/// While a question of the last order is on the screen, an answer waits this many times more: it would cover it.
const WITH_A_QUESTION: f64 = 10.0;

/// What came of `look_up` or `hand_over`.
pub struct Did {
    pub result: String,
    /// The reply ends there: the model has to see it before the rest.
    pub ends: bool,
    /// The user went on, so it was not done.
    pub was_cut: bool,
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
        cancel: &AtomicBool,
        log: &Log,
    ) -> Option<Did> {
        let context = &self.lessons.context;
        let (can_look_up, can_hand_over) = {
            let s = context.lock();
            (s.can_look_up, s.can_hand_over)
        };
        let did = |result: String, was_cut: bool| Some(Did { result, ends: true, was_cut });
        let has_moved_on = || {
            let s = self.lock();
            cancel.load(Ordering::SeqCst)
                || s.run != run
                || self.stopping()
                || self.is_speaking_now()
                || has_new_words(&s.pending)
                || !self.gate.is_current(run)
                || self.shut.load(Ordering::SeqCst)
        };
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
        {
            let mut s = context.lock();
            s.jobs += 1;
            if s.jobs > MOST_JOBS {
                return did(format!("hand_over: not done, {MOST_JOBS} jobs is the most in one order"), false);
            }
        }
        let (words, is_kept, action) = {
            let mut s = self.lock();
            let words: Vec<String> = s.ledger.instructions.iter().map(|w| one_line(w)).collect();
            (words, self.memory.is_enabled() && !s.draft.unsaved, s.ledger.queue(&format!("hand_over {job}")))
        };
        let given = self.give(job, words, is_kept, &has_moved_on);
        log.write("job_handed_over", json!({"length": job.chars().count(), "taken": given.as_ref().map(Result::is_ok)}));
        {
            let mut s = self.lock();
            let was_refused = matches!(given, Some(Err(_)));
            s.ledger.settle(action, if was_refused { ActionState::Refused } else { ActionState::Sent });
            // A pause meanwhile already set the order aside: when it goes on, it has to know.
            let ledger = s.ledger.clone();
            if let Some(kept) = s.interrupted.as_mut() {
                kept.0 = ledger;
            }
            if !was_refused {
                (s.acted, s.posted) = (true, true);
            }
        }
        match given {
            Some(Ok(())) => {
                let result = "hand_over: given; the user will see the answer when it is there".into();
                Some(Did { result, ends: false, was_cut: false })
            }
            Some(Err(why)) => did(format!("hand_over: not done, {why}"), false),
            None => did("hand_over: sent, but the user went on before it was known if it was taken".into(), true),
        }
    }

    /// Gives a job on a thread of its own, which then waits for the answer: a service that takes its time holds neither a
    /// stop nor the next words. The error says why it was not taken, for the model. None: `stop` came first.
    fn give(
        self: &Arc<Self>,
        job: &str,
        words: Vec<String>,
        is_kept: bool,
        stop: &dyn Fn() -> bool,
    ) -> Option<Result<(), String>> {
        let (tx, rx) = mpsc::channel();
        let (me, context, job) = (Arc::downgrade(self), self.lessons.context.clone(), job.to_string());
        let _ = std::thread::Builder::new().name("context-job".into()).spawn(move || {
            let (given, taken) = match context.hand_over(&job, &words) {
                Ok(taken) => (Ok(()), Some(taken)),
                Err(why) => (Err(why), None),
            };
            let _ = tx.send(given);
            drop(context);
            if let Some(job) = taken {
                Inner::follow(&me, &job, &words, is_kept);
            }
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(given) => return Some(given),
                Err(RecvTimeoutError::Timeout) if stop() => return None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Some(Err("it could not be sent".into())),
            }
        }
    }

    /// Waits for the answer of a job and shows it when nothing is running, unless the user made it forget what it was for.
    fn follow(me: &Weak<Inner>, job: &Job, words: &[String], is_kept: bool) {
        let is_over = || me.upgrade().is_none_or(|i| i.shut.load(Ordering::SeqCst) || i.lessons.context.is_forgotten(job));
        let Some(answer) = job.answer(&is_over) else { return };
        while !is_over() {
            if me.upgrade().is_none_or(|inner| inner.show_answer(&answer, words, is_kept)) {
                return;
            }
            sleep_ms(50.0);
        }
    }

    /// The answer of a job, as if an order had just ended with it, for the user and for the next order. False if it is not
    /// the moment: not over what the user is doing, nor before they have read the last one.
    fn show_answer(&self, answer: &str, words: &[String], is_kept: bool) -> bool {
        // With this, no order starts meanwhile.
        let s = self.lock();
        // The newest number that the gate gave: the capsule takes it even if the last order was left on hold, and the next
        // one gets a newer one.
        let ticket = self.gate.ticket();
        let is_busy = s.task_open || !s.pending.is_empty() || self.is_awaiting_speech() || self.gate.is_working();
        let quiet = self.options.reflect_quiet_ms * if s.asked_question.is_some() { WITH_A_QUESTION } else { 1.0 };
        if is_busy || !self.lessons.context.takes_turn(quiet) {
            return false;
        }
        // Only the words of the user go in quotes after a dash there, so it brings none of its own.
        let quoted = cut(answer, ANSWER_CHARS).replace(['"', '“', '”', '«', '»'], "'");
        let end = format!("the answer to what you had handed over came: \"{quoted}\"");
        let (at, asked) = (wall_ms(now_ms()), words.to_vec());
        let entry = conversation::Entry { at, asked, end, later: true, ..Default::default() };
        self.memory.conversation.add(entry, is_kept && self.memory.is_enabled());
        self.log.write("job_answered", json!({"length": answer.chars().count()}));
        (self.on_event)(Event::new(EventKind::Answered, ticket).note(short(answer, ANSWER_CHARS)));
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
