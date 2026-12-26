//! The only place where the app's input exits. Port of `LiveGate` from OVC (MIT, commit f343f64): turn checks and
//! dispatch share a lock with cancellation, so stopping, taking over, or issuing a new command cancels any prior
//! dispatch. Nothing slow runs inside the lock.

use std::sync::{Arc, Mutex};

use super::commands::KeyChord;
use super::geometry::Point;
use super::rejection::Rejection;

/// A real input. Points are in virtual desktop pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum InputAction {
    Click(Point, u32),
    RightClick(Point),
    Move(Point),
    DragDown(Point),
    DragMove(Point),
    DragUp(Point),
    Scroll(Point, i32),
    Key(KeyChord),
    Text(String),
}

/// Sends input to the system. Each event carries the mark of the app so the takeover watcher does not confuse it with
/// the user.
pub trait InputSink: Send + Sync {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection>;
    /// Fails if the user watcher is not listening: without it, no one could stop the app.
    fn check_listening(&self) -> Result<(), Rejection> {
        Ok(())
    }
    /// The user is holding a key that would modify the input: the talk key is right Ctrl, and with it a click becomes
    /// a Ctrl+click. The input sender waits for the user to release it.
    fn keys_held(&self) -> bool {
        false
    }
    /// How many of the last characters that it has taken are not written, once something has not gone well. None: nobody knows. For what takes
    /// its time to write them, such as a phone: a computer has already done it.
    fn unwritten(&self) -> Option<usize> {
        Some(0)
    }
    /// What was sent and has not happened yet must not happen any more. For what takes its time to do each thing, such as a phone:
    /// a computer has already done it. The gate is closed meanwhile, so it cannot wait for anything.
    fn forget(&self) {}
}

struct State {
    epoch: u64,
    last_stop: u64,
    last_discard: u64,
    speaking: bool,
    /// The phrase being spoken already acts on its first words: its turn can send input even if the user keeps
    /// talking.
    live: Option<u64>,
    closed: bool,
    /// The newest words taken to act, until their task ends. None if there is nothing a takeover can interrupt.
    accepted: Option<u64>,
    /// The mouse button that the app holds: which one and where to release it.
    release_drag: Option<(Arc<dyn InputSink>, Point)>,
    /// Who is told that what was sent is not wanted any more.
    sink: Option<Arc<dyn InputSink>>,
}

impl State {
    fn forget(&self) {
        if let Some(sink) = &self.sink {
            sink.forget();
        }
    }

    fn end_drag(&mut self) {
        if let Some((sink, at)) = self.release_drag.take() {
            self.forget();
            let _ = sink.perform(&InputAction::DragUp(at));
        }
    }

    fn step(&mut self, held: bool, stop: bool) -> u64 {
        self.forget();
        self.end_drag();
        self.epoch += 1;
        if stop {
            self.last_stop = self.epoch;
            self.accepted = None;
        }
        self.speaking = held;
        self.live = None;
        self.epoch
    }

    /// Nothing exits: the user is talking and what they say has not acted yet.
    fn holds_speech(&self) -> bool {
        self.speaking && self.live != Some(self.epoch)
    }
}

pub struct Gate {
    state: Mutex<State>,
}

impl Default for Gate {
    fn default() -> Self {
        Gate::new()
    }
}

impl Gate {
    pub fn new() -> Gate {
        Gate {
            state: Mutex::new(State {
                epoch: 0,
                last_stop: 0,
                last_discard: 0,
                speaking: false,
                live: None,
                closed: false,
                accepted: None,
                release_drag: None,
                sink: None,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Who does what is sent through here. It has to know when that is not wanted any more, whatever there is between the two.
    pub fn tell(&self, sink: Arc<dyn InputSink>) {
        self.lock().sink = Some(sink);
    }

    pub fn ticket(&self) -> u64 {
        self.lock().epoch
    }

    pub fn is_current(&self, ticket: u64) -> bool {
        self.lock().epoch == ticket
    }

    /// The user is speaking a phrase: its end has not arrived yet.
    pub fn is_speaking(&self) -> bool {
        self.lock().speaking
    }

    /// The user is talking and nothing exits until their words arrive or the task stops.
    pub fn is_holding_speech(&self) -> bool {
        self.lock().holds_speech()
    }

    /// The first words of the phrase `ticket`, which is still being spoken, start to act. False if something newer
    /// happened, if no one is talking, or if the session ended.
    pub fn go_live(&self, ticket: u64) -> bool {
        let mut s = self.lock();
        if s.closed || s.epoch != ticket || !s.speaking {
            return false;
        }
        s.live = Some(ticket);
        s.accepted = Some(ticket);
        true
    }

    /// The `run` phrase is still being spoken and its words already act.
    pub fn is_live(&self, run: u64) -> bool {
        let s = self.lock();
        !s.closed && s.epoch == run && s.speaking && s.live == Some(run)
    }

    /// The `ticket` phrase ends, which was already acting. With `supersede` it brought words the model has not seen:
    /// everything running is cancelled and their turn is returned. None if something newer happened.
    pub fn end_live(&self, ticket: u64, supersede: bool) -> Option<u64> {
        let mut s = self.lock();
        if s.closed || s.epoch != ticket || s.live != Some(ticket) {
            return None;
        }
        if supersede {
            let next = s.step(false, false);
            s.accepted = Some(next);
            return Some(next);
        }
        s.speaking = false;
        s.live = None;
        Some(ticket)
    }

    /// A task is open or about to open. Without it, user clicks do not interrupt anything.
    pub fn is_working(&self) -> bool {
        self.lock().accepted.is_some()
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Takes the words from `ticket`. False if something newer happened or the session ended.
    pub fn accept(&self, ticket: u64) -> bool {
        let mut s = self.lock();
        if s.epoch != ticket || s.closed {
            return false;
        }
        s.accepted = Some(ticket);
        true
    }

    /// Lets an open task continue with `ticket`, which brought no words. `words` are the newest ones it took.
    pub fn go_on(&self, ticket: u64, words: u64) -> bool {
        let mut s = self.lock();
        if s.epoch != ticket || s.closed {
            return false;
        }
        s.accepted = Some(s.accepted.unwrap_or(words).max(words));
        true
    }

    /// A turn for words from before a sound that ended with none. None while the user is speaking.
    pub fn ticket_for_earlier_words(&self) -> Option<u64> {
        let mut s = self.lock();
        if s.closed || s.speaking || s.accepted == Some(s.epoch) {
            return None;
        }
        Some(s.step(false, false))
    }

    /// The `run` task ended. Words taken since then are still in flight and still interruptible.
    pub fn finish(&self, run: u64) {
        let mut s = self.lock();
        if s.accepted.is_some_and(|a| a <= run) {
            s.accepted = None;
        }
    }

    /// The user takes control. Esc also drops what is still being said; any other input only counts against the work,
    /// because the user can click while dictating. None if nothing is interrupted.
    pub fn take_over(&self, escape: bool) -> Option<u64> {
        let mut s = self.lock();
        if s.accepted.is_some() || (escape && s.speaking) { Some(s.step(false, true)) } else { None }
    }

    /// Stops because the words from `ticket` were lost, unless a stop or something newer already replaced them.
    pub fn stop_losing(&self, ticket: u64) -> Option<u64> {
        let mut s = self.lock();
        if ticket < s.last_stop.max(s.last_discard) { None } else { Some(s.step(false, true)) }
    }

    /// The sound that held `ticket` had no words. Releases the hold unless something newer happened. Not a stop.
    pub fn release_holding(&self, ticket: u64) -> Option<u64> {
        let mut s = self.lock();
        if s.epoch == ticket && s.speaking && !s.closed { Some(s.step(false, false)) } else { None }
    }

    /// The sound from `ticket` was released and did have words in the end. Overrides the previous state and holds as
    /// new speech.
    pub fn hold_again(&self, ticket: u64) -> Option<u64> {
        let mut s = self.lock();
        if s.closed || ticket < s.last_stop.max(s.last_discard) { None } else { Some(s.step(true, false)) }
    }

    /// Nothing exits through this gate again. The session lost the screen or ended.
    pub fn close(&self) {
        let mut s = self.lock();
        s.step(false, true);
        s.closed = true;
    }

    /// The mouse button is held down by the app.
    pub fn is_holding(&self) -> bool {
        self.lock().release_drag.is_some()
    }

    /// Overrides all previous sends. Safe from any thread, including the watcher's.
    pub fn advance(&self, held: bool, stop: bool) -> u64 {
        self.lock().step(held, stop)
    }

    /// Advances only if nothing happened since `ticket`. `accept` takes the words from the new turn.
    pub fn advance_from(&self, ticket: u64, held: bool, stop: bool, accept: bool) -> Option<u64> {
        let mut s = self.lock();
        if s.epoch != ticket || (accept && s.closed) {
            return None;
        }
        let next = s.step(held, stop);
        if accept {
            s.accepted = Some(next);
        }
        Some(next)
    }

    pub fn was_stopped_since(&self, ticket: u64) -> bool {
        let s = self.lock();
        s.closed || ticket < s.last_stop
    }

    /// Typed words or «sigue» replace speech: everything said before is void, not counted as a stop.
    pub fn replace_speech(&self, held: bool) -> Option<u64> {
        let mut s = self.lock();
        if s.closed {
            return None;
        }
        let next = s.step(held, false);
        s.last_discard = next;
        s.accepted = Some(next);
        Some(next)
    }

    /// The `ticket` words stopped or were replaced: their late transcription means nothing.
    pub fn is_discarded(&self, ticket: u64) -> bool {
        let s = self.lock();
        s.closed || ticket < s.last_stop.max(s.last_discard)
    }

    pub fn release_run(&self, run: u64) {
        let mut s = self.lock();
        if run == s.epoch {
            s.end_drag();
        }
    }

    /// Starts something that is not an input event (opening an app) with the same checks as a send.
    pub fn start<E: From<Rejection>>(
        &self,
        run: u64,
        sink: &dyn InputSink,
        body: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let s = self.lock();
        if s.closed || s.epoch != run || s.holds_speech() {
            return Err(Rejection::Superseded.into());
        }
        sink.check_listening()?;
        let result = body();
        drop(s);
        result
    }

    pub fn post(&self, action: &InputAction, run: u64, sink: &Arc<dyn InputSink>) -> Result<(), Rejection> {
        let release = match action {
            InputAction::DragDown(p) | InputAction::DragMove(p) => Some((sink.clone(), *p)),
            _ => None,
        };
        let mut s = self.lock();
        if s.closed || s.epoch != run || s.holds_speech() {
            return Err(Rejection::Superseded);
        }
        match action {
            InputAction::DragMove(_) | InputAction::DragUp(_) => {
                if s.release_drag.is_none() {
                    return Err(Rejection::Superseded);
                }
            }
            _ => {
                if s.release_drag.is_some() {
                    return Err(Rejection::InputFailed);
                }
            }
        }
        // If it fails, the button is still as it was, and somebody has to let go of it.
        sink.check_listening()?;
        sink.perform(action)?;
        s.release_drag = release;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<InputAction>>);

    impl InputSink for Recorder {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            self.0.lock().unwrap().push(action.clone());
            Ok(())
        }
    }

    #[test]
    fn stale_tickets_are_refused() {
        let gate = Gate::new();
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn InputSink> = rec.clone();
        let run = gate.advance(false, false);
        assert!(gate.post(&InputAction::Click(Point::new(1.0, 1.0), 1), run, &sink).is_ok());
        gate.advance(true, false);
        assert_eq!(gate.post(&InputAction::Click(Point::new(1.0, 1.0), 1), run, &sink), Err(Rejection::Superseded));
        assert_eq!(rec.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_stop_releases_the_mouse_button() {
        let gate = Gate::new();
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn InputSink> = rec.clone();
        let run = gate.advance(false, false);
        assert!(gate.accept(run));
        gate.post(&InputAction::DragDown(Point::new(5.0, 5.0)), run, &sink).unwrap();
        gate.post(&InputAction::DragMove(Point::new(9.0, 9.0)), run, &sink).unwrap();
        assert!(gate.is_holding());
        assert!(gate.take_over(false).is_some());
        assert!(!gate.is_holding());
        assert_eq!(rec.0.lock().unwrap().last(), Some(&InputAction::DragUp(Point::new(9.0, 9.0))));
        // With no work, a touch interrupts nothing.
        assert!(gate.take_over(false).is_none());
    }

    /// While it `fails`, nothing can be sent. Without ears, because nobody listens to the user.
    #[derive(Default)]
    struct Failing {
        has_ears: bool,
        fails: AtomicBool,
        sent: Recorder,
    }

    impl InputSink for Failing {
        fn check_listening(&self) -> Result<(), Rejection> {
            if !self.has_ears && self.fails.load(Ordering::SeqCst) { Err(Rejection::ListeningLost) } else { Ok(()) }
        }

        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            if self.fails.load(Ordering::SeqCst) { Err(Rejection::InputFailed) } else { self.sent.perform(action) }
        }
    }

    #[test]
    fn a_button_that_could_not_come_up_is_still_to_be_let_go() {
        let at = Point::new(5.0, 5.0);
        for has_ears in [false, true] {
            for is_stopped in [false, true] {
                let gate = Gate::new();
                let failing = Arc::new(Failing { has_ears, ..Failing::default() });
                let sink: Arc<dyn InputSink> = failing.clone();
                let run = gate.advance(false, false);
                assert!(gate.accept(run));
                gate.post(&InputAction::DragDown(at), run, &sink).unwrap();
                failing.fails.store(true, Ordering::SeqCst);
                assert!(gate.post(&InputAction::DragUp(at), run, &sink).is_err());
                failing.fails.store(false, Ordering::SeqCst);
                if is_stopped {
                    assert!(gate.take_over(false).is_some());
                } else {
                    gate.release_run(run);
                }
                assert_eq!(failing.sent.0.lock().unwrap().last(), Some(&InputAction::DragUp(at)), "{has_ears}, {is_stopped}");
                assert!(!gate.is_holding());
            }
        }
    }

    /// It does nothing until somebody asks, and it can still forget it until then.
    #[derive(Default)]
    struct Slow(Mutex<Vec<InputAction>>);

    impl InputSink for Slow {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            let mut waiting = self.0.lock().unwrap();
            // It only knows how to make a drag whole.
            if !matches!(action, InputAction::DragUp(_)) || waiting.iter().any(|a| matches!(a, InputAction::DragDown(_))) {
                waiting.push(action.clone());
            }
            Ok(())
        }

        fn forget(&self) {
            self.0.lock().unwrap().clear();
        }
    }

    /// It only knows how to pass on what is sent.
    struct Through(Arc<Slow>);

    impl InputSink for Through {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            self.0.perform(action)
        }
    }

    #[test]
    fn what_has_not_happened_yet_does_not_happen_after_a_stop() {
        let gate = Gate::new();
        let slow = Arc::new(Slow::default());
        gate.tell(slow.clone());
        let sink: Arc<dyn InputSink> = Arc::new(Through(slow.clone()));
        let waiting = || slow.0.lock().unwrap().len();
        let click = InputAction::Click(Point::new(1.0, 1.0), 1);
        let (from, to) = (InputAction::DragDown(Point::new(5.0, 5.0)), InputAction::DragMove(Point::new(9.0, 9.0)));

        let run = gate.advance(false, false);
        gate.accept(run);
        gate.post(&click, run, &sink).unwrap();
        // The end of a task is not a stop: the last thing it asked for goes on.
        gate.finish(run);
        assert_eq!(waiting(), 1);
        gate.accept(run);
        assert!(gate.take_over(true).is_some());
        assert_eq!(waiting(), 0);

        // The user starts to talk halfway through a drag, and a drag that could not go on is let go.
        for talks in [true, false] {
            let run = gate.advance(false, false);
            gate.post(&from, run, &sink).unwrap();
            gate.post(&to, run, &sink).unwrap();
            if talks {
                gate.advance(true, false);
            } else {
                gate.release_run(run);
            }
            assert_eq!(waiting(), 0, "half a drag is not a drag");
        }
    }

    #[test]
    fn speech_holds_everything() {
        let gate = Gate::new();
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn InputSink> = rec.clone();
        let held = gate.advance(true, false);
        assert!(gate.is_speaking());
        assert_eq!(gate.post(&InputAction::Key(KeyChord::parse("a").unwrap()), held, &sink), Err(Rejection::Superseded));
        let words = gate.release_holding(held).unwrap();
        assert!(!gate.is_speaking());
        assert!(gate.accept(words));
    }

    #[test]
    fn the_words_of_a_sentence_act_while_it_is_still_said() {
        let gate = Gate::new();
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn InputSink> = rec.clone();
        let key = InputAction::Key(KeyChord::parse("a").unwrap());
        let held = gate.advance(true, false);
        assert!(gate.is_holding_speech());
        assert!(!gate.is_live(held));
        assert!(gate.go_live(held));
        assert!(gate.is_live(held) && gate.is_speaking() && !gate.is_holding_speech() && gate.is_working());
        assert!(gate.post(&key, held, &sink).is_ok());
        // The phrase ends with what was already given: what is running keeps the same turn.
        assert_eq!(gate.end_live(held, false), Some(held));
        assert!(!gate.is_live(held) && !gate.is_speaking());
        assert!(gate.post(&key, held, &sink).is_ok());
        assert_eq!(rec.0.lock().unwrap().len(), 2);
    }

    #[test]
    fn new_words_at_the_end_of_a_sentence_cancel_what_runs() {
        let gate = Gate::new();
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn InputSink> = rec.clone();
        let held = gate.advance(true, false);
        assert!(gate.go_live(held));
        let next = gate.end_live(held, true).unwrap();
        assert!(next > held && !gate.is_speaking() && gate.is_working());
        assert_eq!(gate.post(&InputAction::Key(KeyChord::parse("a").unwrap()), held, &sink), Err(Rejection::Superseded));
        assert!(rec.0.lock().unwrap().is_empty());
    }

    #[test]
    fn only_the_sentence_being_said_can_act() {
        let gate = Gate::new();
        let held = gate.advance(true, false);
        assert!(gate.go_live(held));
        // Another phrase starts: the previous one is retained as always.
        let again = gate.advance(true, false);
        assert!(!gate.is_live(held) && !gate.is_live(again) && gate.is_holding_speech());
        assert_eq!(gate.end_live(held, false), None);
        // Without speech, or with an old turn, there is nothing to start.
        let quiet = Gate::new();
        let run = quiet.advance(false, false);
        assert!(!quiet.go_live(run));
        assert!(!gate.go_live(held));
        // A stop ends everything.
        assert!(gate.go_live(again));
        assert!(gate.take_over(true).is_some());
        assert!(!gate.is_live(again) && !gate.is_speaking());
    }
}
