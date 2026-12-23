//! What the brain does with the user's own context: when it searches, the two commands that a service can add, the answer
//! of a long job and what is told of each order.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::super::{Event, EventKind, Inner, Log, Said, State, conversation, has_new_words, now_ms, short, sleep_ms, wall_ms};
use super::{Job, command, cut, one_line};
use crate::core::ledger::ActionState;

/// The answer of a job at most, like that of `answer`.
const ANSWER_CHARS: usize = 2_000;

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
        for words in &s.pending {
            match (words.said, said.last_mut()) {
                (Said::More, Some(last)) => *last += &format!(" {}", words.text),
                (Said::Retold, Some(last)) => last.clone_from(&words.text),
                _ => said.push(words.text.clone()),
            }
        }
        self.lessons.context.hear(&said.join(" "));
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
        };
        if let Some(words) = command(line, "look_up").filter(|_| can_look_up) {
            if words.is_empty() {
                return did("look_up: not done, the words to search are missing".into(), false);
            }
            let stop = || has_moved_on() || self.shut.load(Ordering::SeqCst);
            let result = context.look_up(words, &stop);
            return did(result, stop());
        }
        let job = command(line, "hand_over").filter(|_| can_hand_over)?;
        if job.is_empty() {
            return did("hand_over: not done, the job is missing".into(), false);
        }
        if self.lock().verifying {
            return did("hand_over: not run, only looking was allowed".into(), false);
        }
        // Like Enter, it is not undone: the end of the phrase can change everything.
        self.wait_while_live();
        if has_moved_on() {
            return did("hand_over: not done, the user went on first".into(), true);
        }
        let words: Vec<String> = self.lock().ledger.instructions.iter().map(|w| one_line(w)).collect();
        let given = context.hand_over(job, &words);
        log.write("job_handed_over", json!({"length": job.chars().count(), "taken": given.is_ok()}));
        match given {
            Ok(given) => {
                let mut s = self.lock();
                let action = s.ledger.queue(&format!("hand_over {job}"));
                s.ledger.settle(action, ActionState::Sent);
                s.acted = true;
                drop(s);
                self.follow(given, words);
                let result = "hand_over: given; the user will see the answer when it is there".into();
                Some(Did { result, ends: false, was_cut: false })
            }
            Err(why) => did(format!("hand_over: not done, {why}"), false),
        }
    }

    /// Waits for the answer of a job on its own thread, and shows it when nothing is running.
    fn follow(self: &Arc<Self>, job: Job, words: Vec<String>) {
        let me = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("context-job".into()).spawn(move || {
            let is_over = || me.upgrade().is_none_or(|inner| inner.shut.load(Ordering::SeqCst));
            let Some(answer) = job.answer(&is_over) else { return };
            while let Some(inner) = me.upgrade().filter(|inner| !inner.shut.load(Ordering::SeqCst)) {
                // Not over what the user is doing, nor before they have read the last answer.
                if !inner.is_busy() && inner.lessons.context.quiet_ms() > inner.options.reflect_quiet_ms {
                    return inner.show_answer(&answer, &words);
                }
                drop(inner);
                sleep_ms(50.0);
            }
        });
    }

    /// The answer of a job, as if an order had just ended with it. The next one knows of it, unless the user made it forget
    /// what the job was for.
    fn show_answer(&self, answer: &str, words: &[String]) {
        let conversation = &self.memory.conversation;
        let entries = conversation.export();
        let mut asked = entries.as_array().into_iter().flatten().filter_map(|e| e["asked"].as_array()).flatten();
        if asked.any(|w| w.as_str().map(one_line).as_ref() == words.last()) {
            let end = format!("the answer to what you had handed over came: \"{}\"", cut(answer, ANSWER_CHARS));
            let entry = conversation::Entry { at: wall_ms(now_ms()), asked: words.to_vec(), end, ..Default::default() };
            conversation.add(entry, self.memory.is_enabled());
        }
        self.log.write("job_answered", json!({"length": answer.chars().count()}));
        // The newest number that the gate gave: the capsule takes it even if the last order was left on hold, and the next
        // one gets a newer one.
        (self.on_event)(Event::new(EventKind::Answered, self.gate.ticket()).note(short(answer, ANSWER_CHARS)));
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
