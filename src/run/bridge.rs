//! Bridges the input watcher and voice to the brain. Port of `LiveBridge` and `HeldSpeech` from OVC (MIT, commit
//! f343f64). Both call from their threads, so each call first moves the gate under its lock, which immediately
//! invalidates any previous dispatch, and then passes the rest to the brain. Words are tied to the ticket taken here;
//! if something newer arrived by the time they reach the brain, the brain drops them.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use crate::core::brain::{Inner, Said};
use crate::core::clock::now_ms;
use crate::core::gate::Gate;
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::openai::voice::SpeechTarget;

type OnTalk = Arc<dyn Fn(TalkGesture) + Send + Sync>;

/// Finished words so a phrase can start acting while it is being spoken, as in the GPT-Live lab.
const LIVE_MIN_WORDS: usize = 2;

struct State {
    hearing: bool,
    stop_reason: Rejection,
    on_talk: Option<OnTalk>,
    /// The phrase that is already acting and its words that the brain already has, in comparison form.
    given: Option<(u64, Vec<String>)>,
}

/// The words of a text: as-is and in comparison form (lowercase, no punctuation). Punctuation-only content does not
/// count.
fn words(text: &str) -> Vec<(&str, String)> {
    text.split_whitespace()
        .map(|w| (w, w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>()))
        .filter(|(_, n)| !n.is_empty())
        .collect()
}

/// Finished words of a fragment that is still growing. The last one only counts if followed by a space or
/// punctuation: «calcul» can end up as «calculadora».
fn finished(text: &str) -> Vec<(&str, String)> {
    let mut all = words(text);
    if text.chars().last().is_some_and(char::is_alphanumeric) {
        all.pop();
    }
    all
}

/// How a newer text continues from the words already spoken.
#[derive(Debug, PartialEq)]
enum Next {
    Same,
    More(String),
    Changed,
}

fn next_words(given: &[String], now: &[(&str, String)]) -> Next {
    if now.len() < given.len() || now.iter().zip(given).any(|((_, n), g)| n != g) {
        return Next::Changed;
    }
    let rest: Vec<&str> = now[given.len()..].iter().map(|(w, _)| *w).collect();
    if rest.is_empty() { Next::Same } else { Next::More(rest.join(" ")) }
}

fn forms(words: &[(&str, String)]) -> Vec<String> {
    words.iter().map(|(_, n)| n.clone()).collect()
}

pub struct Bridge {
    pub gate: Arc<Gate>,
    brain: Weak<Inner>,
    state: Mutex<State>,
}

enum Action {
    Ignore,
    Earlier(u64),
    /// The words that were being said under one number act under another.
    Words(u64, u64),
}

impl Bridge {
    pub fn new(gate: Arc<Gate>, brain: Weak<Inner>) -> Bridge {
        Bridge {
            gate,
            brain,
            state: Mutex::new(State { hearing: true, stop_reason: Rejection::Cancelled, on_talk: None, given: None }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn brain(&self, work: impl FnOnce(&Arc<Inner>)) {
        if let Some(brain) = self.brain.upgrade() {
            work(&brain);
        }
    }

    /// Off at session end: nothing heard hands-free can act anymore. The talk key has its own microphone.
    pub fn set_hearing(&self, on: bool) {
        self.lock().hearing = on;
    }

    pub fn last_stop(&self) -> Rejection {
        self.lock().stop_reason
    }

    pub fn note(&self, reason: Rejection) {
        self.lock().stop_reason = reason;
    }

    pub fn set_talk(&self, take: Option<OnTalk>) {
        self.lock().on_talk = take;
    }

    /// The talk key alone never takes over. From the watcher thread: it waits for nothing.
    pub fn talk(&self, gesture: TalkGesture) {
        let take = self.lock().on_talk.clone();
        if let Some(take) = take {
            take(gesture);
        }
    }

    // MARK: Takeover

    /// Speech that was not understood. What was written, «Continuar» or a stop since then has already replaced it,
    /// and a closed microphone has nothing more to say.
    pub fn stop_losing(&self, ticket: Option<u64>, by_key: bool) {
        // With the task done for them, there is nothing to stop: for its check, what nobody understood is a noise.
        if self.brain.upgrade().is_some_and(|b| b.has_told()) {
            return self.heard_nothing(ticket, by_key);
        }
        self.halt(Rejection::SpeechLost, |s, gate| {
            if by_key || s.hearing { ticket.and_then(|t| gate.stop_losing(t)) } else { None }
        });
    }

    /// Sound without words. What was held continues, unless a stop, new words or a closed microphone arrived first.
    pub fn heard_nothing(&self, ticket: Option<u64>, by_key: bool) {
        let released = {
            let s = self.lock();
            if by_key || s.hearing { ticket.and_then(|t| self.gate.release_holding(t)) } else { None }
        };
        if let Some(released) = released {
            self.brain(|b| b.resume_after_noise(released));
        }
    }

    /// The microphone is gone in the middle of a sentence, so nobody will say how it ends. What it held back goes on, and
    /// so does the task that was already acting on its first words.
    pub fn release_speech(&self) {
        let ticket = self.gate.ticket();
        if self.gate.is_live(ticket) {
            self.brain(|b| b.end_live(ticket, None, None));
        } else {
            self.heard_nothing(Some(ticket), true);
        }
    }

    /// The same, and what was said of it does not count. What it held back goes on, but not what was already acting on its first words: half of what
    /// they want can be the opposite.
    pub fn cut_off(&self, ticket: u64) {
        if self.gate.is_live(ticket) {
            self.stop_losing(Some(ticket), true);
        } else {
            self.heard_nothing(Some(ticket), true);
        }
    }

    /// The user takes over, or the watcher is lost. With nothing said or in progress, there is nothing to take.
    pub fn stop(&self, reason: Rejection) {
        self.brain(|b| b.touched(reason));
        self.halt(reason, |_, gate| {
            if reason.is_takeover() {
                gate.take_over(reason == Rejection::TakeoverEscape)
            } else {
                Some(gate.advance(false, true))
            }
        });
    }

    /// The gate decides and moves in its own step. This lock is always taken before the gate's lock.
    fn halt(&self, reason: Rejection, step: impl FnOnce(&State, &Gate) -> Option<u64>) {
        let stopped = {
            let mut s = self.lock();
            let next = step(&s, &self.gate);
            if next.is_some() {
                s.stop_reason = reason;
            }
            next
        };
        if let Some(stopped) = stopped {
            self.brain(|b| b.stop_task(reason, false, Some(stopped)));
        }
    }

    /// True if the input of the user does not take control now: a guide expects it, or may be about to, or they move the mouse
    /// while they talk. `stops` says whether it would.
    pub fn user_input(&self, reason: Rejection, stops: bool) -> bool {
        let is_theirs = self.brain.upgrade().is_some_and(|b| {
            // Two hands on the same pointer are too many also when only Esc stops.
            if reason == Rejection::TakeoverMove {
                b.marks.hand_moved(now_ms());
            }
            b.user_input(reason, stops)
        });
        // With the button held down by the app, their hand takes what it drags somewhere else: talking does not make that theirs.
        let is_dragged = stops && reason == Rejection::TakeoverMove && self.gate.is_speaking() && self.gate.is_holding();
        is_theirs && !is_dragged
    }

    /// Takes the marks off the screen.
    pub fn clear_marks(&self, why: crate::core::marks::Cleared) {
        self.brain(|b| b.clear_marks(why));
    }

    // MARK: Speech

    pub fn speech_ticket(&self) -> u64 {
        self.gate.ticket()
    }

    /// What the user is saying, or has just said, has not become words yet, and nothing has stopped it.
    pub fn is_holding_speech(&self) -> bool {
        self.gate.is_holding_speech()
    }

    pub fn hold_for_speech(&self, by_key: bool) -> Option<u64> {
        self.hold(by_key, |gate| Some(gate.advance(true, false)))
    }

    pub fn hold_again(&self, ticket: Option<u64>, by_key: bool) -> Option<u64> {
        let next = self.hold(by_key, |gate| ticket.and_then(|t| gate.hold_again(t)))?;
        // They are the same words, with what the pointer did meanwhile.
        if let Some(ticket) = ticket {
            self.brain(|b| b.said_as(ticket, next));
        }
        Some(next)
    }

    fn hold(&self, by_key: bool, step: impl FnOnce(&Gate) -> Option<u64>) -> Option<u64> {
        let held = {
            let s = self.lock();
            if by_key || s.hearing { step(&self.gate) } else { None }
        };
        let next = held?;
        self.brain(|b| b.hold_for_speech(next));
        Some(next)
    }

    /// A fragment of the phrase the user is still speaking. With 2 finished words, the phrase starts acting;
    /// subsequent ones add to the same task without interrupting what is running.
    pub fn partial(&self, text: &str, ticket: Option<u64>, by_key: bool) {
        let Some(ticket) = ticket else { return };
        let step = {
            let mut s = self.lock();
            if !(by_key || s.hearing) {
                return;
            }
            let now = finished(text);
            match &s.given {
                Some((t, given)) if *t == ticket => match next_words(given, &now) {
                    Next::More(more) if self.gate.is_live(ticket) => {
                        s.given = Some((ticket, forms(&now)));
                        Some((Said::More, more))
                    }
                    _ => None,
                },
                _ if now.len() >= LIVE_MIN_WORDS && self.gate.go_live(ticket) => {
                    s.given = Some((ticket, forms(&now)));
                    Some((Said::Live, now.iter().map(|(w, _)| *w).collect::<Vec<_>>().join(" ")))
                }
                _ => None,
            }
        };
        match step {
            Some((Said::Live, words)) => self.brain(|b| b.hear_live(&words, ticket)),
            Some((_, more)) => self.brain(|b| b.hear_more(&more, ticket)),
            None => {}
        }
    }

    pub fn submit(&self, text: &str, ticket: Option<u64>, by_key: bool, speech_end: Option<f64>) -> bool {
        // The phrase that already acted: it only counts what the brain does not have yet.
        let given = {
            let mut s = self.lock();
            match (&s.given, ticket) {
                (Some((t, _)), Some(ticket)) if *t == ticket => s.given.take().map(|(_, g)| g),
                _ => None,
            }
        };
        if let (Some(given), Some(ticket)) = (given, ticket) {
            let next = next_words(&given, &words(text));
            if self.gate.is_live(ticket) {
                let rest = match next {
                    Next::Same => None,
                    Next::More(more) => Some((more, Said::More)),
                    Next::Changed => Some((text.trim().to_string(), Said::Retold)),
                };
                self.brain(|b| b.end_live(ticket, rest, speech_end));
                return true;
            }
            // Another phrase started after that: of this one, only what the brain does not have is missing.
            match next {
                Next::Same => return true,
                Next::More(more) => return self.submit_whole(&more, Some(ticket), by_key, speech_end),
                Next::Changed => {}
            }
        }
        self.submit_whole(text, ticket, by_key, speech_end)
    }

    fn submit_whole(&self, text: &str, ticket: Option<u64>, by_key: bool, speech_end: Option<f64>) -> bool {
        let action = {
            let s = self.lock();
            match ticket {
                Some(ticket) if by_key || s.hearing => match self.gate.advance_from(ticket, false, false, true) {
                    Some(next) => Action::Words(ticket, next),
                    // Stopped or replaced since then: the user has already been told. Otherwise, the user is already
                    // saying the next phrase, and both count.
                    None if self.gate.is_discarded(ticket) => Action::Ignore,
                    None => Action::Earlier(ticket),
                },
                _ => Action::Ignore,
            }
        };
        match action {
            Action::Ignore => return false,
            Action::Earlier(ticket) => self.brain(|b| b.hear_earlier(text, ticket, None, speech_end)),
            Action::Words(ticket, next) => self.brain(|b| {
                b.said_as(ticket, next);
                b.hear(text, Some(next), None, speech_end)
            }),
        }
        true
    }
}

/// Hands-free speaks to the brain over the bridge.
impl SpeechTarget for Bridge {
    fn hold_for_speech(&self) -> Option<u64> {
        Bridge::hold_for_speech(self, false)
    }

    fn submit(&self, text: &str, _still_speaking: bool, ticket: Option<u64>, speech_end: Option<f64>) -> bool {
        Bridge::submit(self, text, ticket, false, speech_end)
    }

    fn stop(&self, _reason: &str, ticket: Option<u64>) {
        self.stop_losing(ticket, false);
    }

    fn heard_nothing(&self, ticket: Option<u64>) {
        Bridge::heard_nothing(self, ticket, false)
    }

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        Bridge::hold_again(self, ticket, false)
    }

    fn partial(&self, text: &str, ticket: Option<u64>) {
        Bridge::partial(self, text, ticket, false);
    }
}

/// The path from the talk key to the brain. Closing hands-free only closes the path from its microphone.
pub struct HeldSpeech {
    bridge: Arc<Bridge>,
    log: Log,
    prepared: Mutex<Option<u64>>,
}

impl HeldSpeech {
    pub fn new(bridge: Arc<Bridge>, log: Log) -> HeldSpeech {
        HeldSpeech { bridge, log, prepared: Mutex::new(None) }
    }

    pub fn hold(&self) -> Option<u64> {
        self.bridge.hold_for_speech(true)
    }

    /// The next phrase belongs to the retention that its press already took.
    pub fn prepare(&self, ticket: u64) {
        *self.prepared.lock().unwrap_or_else(|e| e.into_inner()) = Some(ticket);
    }

    pub fn release_prepared(&self) {
        if let Some(ticket) = self.take_prepared() {
            self.bridge.heard_nothing(Some(ticket), true);
        }
    }

    fn take_prepared(&self) -> Option<u64> {
        self.prepared.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn heard_nothing_now(&self, ticket: Option<u64>) {
        self.bridge.heard_nothing(ticket, true);
    }
}

impl SpeechTarget for HeldSpeech {
    fn hold_for_speech(&self) -> Option<u64> {
        self.take_prepared().or_else(|| self.hold())
    }

    fn submit(&self, text: &str, _still_speaking: bool, ticket: Option<u64>, speech_end: Option<f64>) -> bool {
        self.log.write("talk_final", serde_json::json!({}));
        self.bridge.submit(text, ticket, true, speech_end)
    }

    fn stop(&self, _reason: &str, ticket: Option<u64>) {
        self.bridge.stop_losing(ticket, true);
    }

    fn heard_nothing(&self, ticket: Option<u64>) {
        self.bridge.heard_nothing(ticket, true);
    }

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        self.bridge.hold_again(ticket, true)
    }

    fn partial(&self, text: &str, ticket: Option<u64>) {
        // In the phone itself a finger holds a button of the app, and there is nothing else on the screen until it goes up.
        if !crate::phone::is_here() {
            self.bridge.partial(text, ticket, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finished_words_count_while_the_sentence_grows() {
        let given = |t: &str| forms(&finished(t));
        assert_eq!(given(" Abre la calcul"), vec!["abre", "la"]);
        assert_eq!(given(" Abre la calculadora y"), vec!["abre", "la", "calculadora"]);
        assert_eq!(given(" Abre la calculadora y calcula veinticinco por cuatro."), forms(&words("abre la calculadora y calcula veinticinco por cuatro")));
        assert_eq!(given(" Ab"), Vec::<String>::new());
        assert_eq!(given("Hola, "), vec!["hola"]);
    }

    #[test]
    fn later_words_are_what_the_brain_does_not_have() {
        let given = forms(&finished(" Abre la calcul"));
        assert_eq!(next_words(&given, &finished(" Abre la calcul")), Next::Same);
        assert_eq!(next_words(&given, &finished(" Abre la calculadora y")), Next::More("calculadora".into()));
        // The final phrase counts in full, with its signs exactly as they are.
        assert_eq!(next_words(&given, &words("Abre la calculadora, por favor.")), Next::More("calculadora, por favor.".into()));
        assert_eq!(next_words(&given, &words("¡Abre, la!")), Next::Same);
        assert_eq!(next_words(&given, &words("Abre Lola.")), Next::Changed);
        assert_eq!(next_words(&given, &words("Abre")), Next::Changed);
    }
}
