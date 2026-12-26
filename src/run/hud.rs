//! What the capsule says. Port of `HUDState` from OVC (MIT, commit f343f64): a pure value, to test each change
//! without a window. Each system's capsule only draws it.

use crate::core::event::{Event, EventKind};
use crate::core::rejection::Rejection;
use crate::locale::ui;

/// «Done» stays for a while in the capsule of a computer, then goes back to «Ready».
pub const DONE_MS: f64 = 5_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Ready,
    Listening,
    Planning,
    Checking,
    /// The user took control with the mouse, keyboard, or Esc. It stays that way until they continue or give another
    /// task.
    Paused,
    Blocked,
    Stopped,
    Failed,
    Done,
    /// The model marked the task as done without doing anything.
    NoAction,
    /// The input was sent, but nothing shows if it worked.
    Unverified,
    /// The model needs a response to continue.
    Asking,
    /// The model finished with a response (`detail`).
    Answered,
    /// A guide waits for the user to take the step.
    Waiting,
}

/// The capsule color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Warning,
    Success,
    Danger,
}

#[derive(Clone, Debug, PartialEq)]
struct Card {
    phase: Phase,
    detail: Option<String>,
    left_half_way: bool,
    mended: bool,
    of_the_app: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hud {
    phase: Phase,
    detail: Option<String>,
    /// The newest task seen. Events from an older one arrive late and do not count.
    run: u64,
    /// A Failed or Stopped state that covers Listening while the microphone hears something. Or the task that was left
    /// half way when the answer of an older job came over it.
    covered: Option<Card>,
    /// The talk key is pressed.
    pub holding: bool,
    /// The microphone is open, the one of the key or the one of hands-free.
    hears: bool,
    /// The task was left half way, and not by the user taking control: by the pause of the whole app, which is over by the time
    /// this shows, or by a key that is no longer the one in use.
    left_half_way: bool,
    /// What failed has been seen to since, for example with a higher limit. It can still be continued.
    mended: bool,
    /// What failed is not a task, but a piece of the app.
    of_the_app: bool,
    /// The task that the user knows is done, while it is checked. If the check finds nothing, its end changes nothing: they can
    /// be talking already.
    told: Option<u64>,
    /// That check has just ended without having seen whether it was so.
    is_unseen: bool,
    /// There is nothing to say since the last task: nor how to begin.
    after_done: bool,
}

impl Default for Hud {
    fn default() -> Hud {
        Hud {
            phase: Phase::Ready,
            detail: None,
            run: 0,
            covered: None,
            holding: false,
            hears: false,
            left_half_way: false,
            mended: false,
            of_the_app: false,
            told: None,
            is_unseen: false,
            after_done: false,
        }
    }
}

const KEPT: [Phase; 2] = [Phase::Failed, Phase::Stopped];
/// From these, the user can make the task go on.
const CONTINUED: [Phase; 3] = [Phase::Paused, Phase::Failed, Phase::Unverified];

/// What a task that was left half way is called where «Paused» would be the whole app.
pub fn half_done() -> &'static str {
    ui().text("Half done", "A medias")
}

/// Why something was not done, for the user.
fn reason_text(reason: Rejection) -> &'static str {
    reason.user_text(ui())
}

impl Hud {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The phase, as local control names it. It does not change with the language.
    pub fn phase_name(&self) -> &'static str {
        match self.phase {
            Phase::Ready => "ready",
            Phase::Listening => "listening",
            Phase::Planning => "thinking",
            Phase::Checking => "checking",
            Phase::Paused => "paused",
            Phase::Blocked => "blocked",
            Phase::Stopped => "stopped",
            Phase::Failed => "failed",
            Phase::Done => "done",
            Phase::NoAction => "no_action",
            Phase::Unverified => "unverified",
            Phase::Asking => "asking",
            Phase::Answered => "answered",
            Phase::Waiting => "waiting",
        }
    }

    pub fn title(&self) -> &'static str {
        let lang = ui();
        match self.phase {
            Phase::Ready => lang.ready(),
            Phase::Listening => lang.text("Listening", "Escuchando"),
            Phase::Planning => lang.text("Thinking", "Pensando"),
            Phase::Checking => lang.text("Checking", "Comprobando"),
            // Not «Paused»: whoever has just resumed the app would think that it did not work.
            Phase::Paused if self.left_half_way => half_done(),
            Phase::Paused => lang.text("Paused", "En pausa"),
            Phase::Blocked => lang.text("Blocked · checking again", "Bloqueado · mirando otra vez"),
            Phase::Stopped => lang.text("Stopped", "Parado"),
            Phase::Failed => lang.text("Failed", "Falló"),
            Phase::Done => lang.text("Done", "Hecho"),
            Phase::NoAction => lang.text("No action taken", "No se hizo nada"),
            Phase::Unverified => lang.text("Sent · unverified", "Enviado · sin comprobar"),
            Phase::Asking => lang.text("Question", "Pregunta"),
            Phase::Answered => lang.text("Answer", "Respuesta"),
            Phase::Waiting => lang.text("Your turn", "Tu turno"),
        }
    }

    pub fn tone(&self) -> Tone {
        match self.phase {
            Phase::Listening if self.holding => Tone::Warning,
            Phase::Listening | Phase::Planning | Phase::Checking | Phase::Asking | Phase::Answered | Phase::Waiting => {
                Tone::Accent
            }
            Phase::Blocked | Phase::Unverified | Phase::NoAction => Tone::Warning,
            Phase::Done => Tone::Success,
            Phase::Failed => Tone::Danger,
            Phase::Ready | Phase::Paused | Phase::Stopped => Tone::Neutral,
        }
    }

    /// The light of the drop: listening, thinking or acting; when done, full or nearly out; when paused, grey.
    pub fn gate(&self) -> crate::companion::GateState {
        use crate::companion::GateState;
        match self.phase {
            Phase::Listening => GateState::Voice,
            Phase::Planning | Phase::Blocked => GateState::Thinking,
            Phase::Checking => GateState::Working,
            Phase::Done | Phase::Answered => GateState::Happy,
            Phase::Failed => GateState::Worried,
            Phase::Paused | Phase::Stopped => GateState::Resting,
            // Calm: it is the turn of the user.
            Phase::Ready | Phase::Asking | Phase::Waiting | Phase::NoAction | Phase::Unverified => GateState::Idle,
        }
    }

    /// The microphone is open.
    pub fn hears(&self) -> bool {
        self.hears
    }

    /// The light of the drop where nothing else says whether it listens: with the microphone open it says so over all that has ended and all
    /// that waits. What there is to read stays.
    pub fn light(&self) -> crate::companion::GateState {
        use crate::companion::GateState;
        let gate = self.gate();
        if self.hears && !matches!(gate, GateState::Thinking | GateState::Working) { GateState::Voice } else { gate }
    }

    /// A task is in progress: Stop has something to stop.
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Listening | Phase::Planning | Phase::Checking | Phase::Blocked | Phase::Waiting)
    }

    /// Continue is only requested by the user, and only when the agent released. A stopped task is finished.
    pub fn is_resumable(&self) -> bool {
        let is_under_answer = self.phase == Phase::Answered && self.covered.is_some();
        is_under_answer || CONTINUED.contains(&self.phase)
    }

    /// The user knows that it is done, and it is still being checked: there can be more to do, or to say.
    pub fn is_told(&self) -> bool {
        self.told.is_some()
    }

    /// It is not being checked any more, and nobody has seen whether it was so.
    pub fn is_unseen(&self) -> bool {
        self.is_unseen
    }

    /// Something does not work, and nobody has done anything about it yet.
    pub fn has_failed(&self) -> bool {
        self.phase == Phase::Failed && !self.mended
    }

    /// A setting has changed: what failed before may not fail any more.
    pub fn mend(&mut self) {
        self.mended = true;
    }

    pub fn apply(&mut self, event: &Event) {
        if event.run < self.run {
            return;
        }
        if event.run > self.run {
            self.run = event.run;
        } else if self.phase == Phase::Paused {
            // Late arrivals from the task the user took do not wake it.
            return;
        }
        let was_told = self.told.take() == Some(event.run);
        self.is_unseen = was_told && event.unseen;
        match event.kind {
            EventKind::Finished if was_told => {}
            EventKind::Instruction => self.set(Phase::Planning, event.note.as_ref().map(|n| ui().quote(n))),
            EventKind::Preparing | EventKind::Request | EventKind::FirstDelta => {
                let keep = if self.phase == Phase::Planning { self.detail.clone() } else { None };
                self.set(Phase::Planning, keep);
            }
            EventKind::Command => {
                self.set(Phase::Checking, event.verb.as_deref().map(|v| ui().checking(v)))
            }
            EventKind::Rejected => match event.reason {
                None => self.set(Phase::Planning, None),
                Some(r) if r.is_pause() => self.pause(r),
                Some(r) => {
                    let phase = if r.is_stale() { Phase::Blocked } else { Phase::Planning };
                    self.set(phase, Some(reason_text(r).to_string()));
                }
            },
            EventKind::Posted => {
                self.set(Phase::Planning, event.verb.as_deref().map(|v| ui().posted(v)))
            }
            EventKind::Stopped => match event.reason {
                Some(Rejection::Superseded) => {}
                Some(Rejection::ListeningLost) => self.set(Phase::Failed, Some(reason_text(Rejection::ListeningLost).into())),
                Some(r) if r.is_pause() => self.pause(r),
                Some(r) => self.set(Phase::Stopped, Some(reason_text(r).into())),
                None => self.set(Phase::Stopped, event.note.clone()),
            },
            // The title already says it: the detail is only for what adds something.
            EventKind::Told | EventKind::Finished => {
                self.told = (event.kind == EventKind::Told).then_some(event.run);
                self.set(Phase::Done, event.note.clone().filter(|n| n != "Done"));
            }
            EventKind::FinishedWithoutAction => {
                self.set(Phase::NoAction, event.note.as_deref().filter(|n| *n != "No action was taken.").map(|n| ui().note(n)))
            }
            EventKind::FinishedUnverified => self.set(Phase::Unverified, event.note.as_deref().map(|n| ui().note(n))),
            EventKind::Asked => self.set(Phase::Asking, event.note.clone()),
            EventKind::Answered => {
                let card = self.is_resumable().then(|| self.card());
                self.set(Phase::Answered, event.note.clone());
                self.covered = card;
            }
            EventKind::Waiting => self.set(Phase::Waiting, Some(ui().text("Do what is marked and I will go on", "Haz lo marcado y sigo").into())),
            EventKind::Failed => {
                // The note on a failed request says what type it was; it is fixed text, never from the server.
                let kind = match event.reason {
                    Some(Rejection::ModelFailed) => event.note.as_deref().map(|n| ui().message(n).to_owned()),
                    Some(Rejection::Stuck) => event.note.as_deref().map(|n| ui().note(n)),
                    _ => None,
                };
                let text = kind.or_else(|| event.reason.map(|r| reason_text(r).to_string())).or_else(|| event.note.clone());
                self.set(Phase::Failed, text);
            }
        }
    }

    /// Voice runs separately from tasks. Listening covers a Failed or Stopped state while the microphone hears
    /// something, and the notice returns when it stops hearing without anything else happening.
    pub fn voice(&mut self, listening: bool) {
        self.hears = listening;
        if self.is_active() && self.phase != Phase::Listening {
            return;
        }
        if matches!(self.phase, Phase::Paused | Phase::Asking | Phase::Unverified | Phase::NoAction | Phase::Answered) {
            return;
        }
        if listening {
            if self.phase == Phase::Listening {
                return;
            }
            let card = KEPT.contains(&self.phase).then(|| self.card());
            self.set(Phase::Listening, None);
            self.covered = card;
        } else if self.phase == Phase::Listening {
            match self.covered.take() {
                Some(card) => self.put(card),
                None => self.set(Phase::Ready, None),
            }
        }
    }

    /// Hands-free is on and nothing is heard: a Failed or Stopped state persists or returns; otherwise, it shows
    /// Listening.
    pub fn voice_waiting(&mut self) {
        let listening = self.covered.is_none() && !KEPT.contains(&self.phase);
        self.voice(listening);
        // What failed was not a task but the app, and the user has seen to it: it hears again.
        if self.phase == Phase::Failed && self.of_the_app && self.mended {
            self.set(Phase::Listening, None);
        }
        self.hears = true;
    }

    /// That a task is done was for a moment, and it is over.
    pub fn put_done_away(&mut self) {
        if self.phase == Phase::Done {
            self.set(if self.hears { Phase::Listening } else { Phase::Ready }, None);
            self.after_done = true;
        }
    }

    pub fn is_after_done(&self) -> bool {
        self.after_done
    }

    /// The full phrase of what started acting with its first words: if the capsule still shows the command, show the
    /// full phrase.
    pub fn whole_words(&mut self, text: &str) {
        let text = text.trim();
        if self.phase == Phase::Planning && self.detail.as_deref().is_some_and(|d| d.starts_with(['«', '“'])) && !text.is_empty() {
            self.detail = Some(ui().quote(text));
        }
    }

    pub fn stopped_by_user(&mut self) {
        self.set(Phase::Stopped, None);
    }

    pub fn fail(&mut self, text: &str) {
        self.set(Phase::Failed, Some(text.to_string()));
        self.of_the_app = true;
    }

    /// It says how a task ended, or where it was left: there is something to read there.
    pub fn has_ended(&self) -> bool {
        !self.is_active() && self.phase != Phase::Ready && !(self.phase == Phase::Failed && self.of_the_app)
    }

    /// Why it failed, if it was not a task but the app.
    pub fn own_failure(&self) -> Option<&str> {
        self.detail().filter(|_| self.phase == Phase::Failed && self.of_the_app)
    }

    /// The key is another one: why a task failed is no longer true, and it was left half way.
    pub fn forget_failure(&mut self) {
        let half_way = Card { phase: Phase::Paused, detail: None, left_half_way: true, mended: false, of_the_app: false };
        if self.phase == Phase::Failed && !self.of_the_app {
            self.put(half_way);
        } else if let Some(c) = self.covered.as_mut().filter(|c| c.phase == Phase::Failed && !c.of_the_app) {
            *c = half_way;
        }
    }

    /// The task that could be continued cannot any more: there is nothing to say of it.
    pub fn forget_task(&mut self) {
        let is_a_task = |phase: Phase, of_the_app: bool| CONTINUED.contains(&phase) && !of_the_app;
        if is_a_task(self.phase, self.of_the_app) {
            self.set(Phase::Ready, None);
        } else if self.covered.as_ref().is_some_and(|c| is_a_task(c.phase, c.of_the_app)) {
            self.covered = None;
        }
    }

    /// A notice specific to the app, without changing phase (for example, the key pressed).
    pub fn notice(&mut self, phase: Phase, text: Option<String>) {
        self.set(phase, text);
    }

    fn pause(&mut self, reason: Rejection) {
        self.set(Phase::Paused, Some(reason_text(reason).into()));
        self.left_half_way = reason == Rejection::AppPaused;
    }

    fn set(&mut self, phase: Phase, detail: Option<String>) {
        self.put(Card { phase, detail, left_half_way: false, mended: false, of_the_app: false });
    }

    /// What it shows now, to put it back later.
    fn card(&self) -> Card {
        Card {
            phase: self.phase,
            detail: self.detail.clone(),
            left_half_way: self.left_half_way,
            mended: self.mended,
            of_the_app: self.of_the_app,
        }
    }

    fn put(&mut self, card: Card) {
        (self.covered, self.after_done) = (None, false);
        (self.phase, self.detail) = (card.phase, card.detail);
        (self.left_half_way, self.mended, self.of_the_app) = (card.left_half_way, card.mended, card.of_the_app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: EventKind, run: u64) -> Event {
        Event::new(kind, run)
    }

    #[test]
    fn status_titles_follow_the_ui_language() {
        let mut h = Hud::default();
        for (phase, en, es) in [
            (Phase::Ready, "Ready", "Listo"),
            (Phase::Listening, "Listening", "Escuchando"),
            (Phase::Planning, "Thinking", "Pensando"),
            (Phase::Checking, "Checking", "Comprobando"),
            (Phase::Paused, "Paused", "En pausa"),
            (Phase::Blocked, "Blocked · checking again", "Bloqueado · mirando otra vez"),
            (Phase::Stopped, "Stopped", "Parado"),
            (Phase::Failed, "Failed", "Falló"),
            (Phase::Done, "Done", "Hecho"),
            (Phase::NoAction, "No action taken", "No se hizo nada"),
            (Phase::Unverified, "Sent · unverified", "Enviado · sin comprobar"),
            (Phase::Asking, "Question", "Pregunta"),
            (Phase::Answered, "Answer", "Respuesta"),
        ] {
            h.phase = phase;
            assert_eq!(h.title(), ui().text(en, es));
        }
    }

    #[test]
    fn a_task_goes_from_words_to_done() {
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Instruction, 1).note("open the calculator"));
        assert_eq!((h.title(), h.detail()), (ui().text("Thinking", "Pensando"), Some(ui().quote("open the calculator").as_str())));
        h.apply(&ev(EventKind::Request, 1));
        assert_eq!(h.detail(), Some(ui().quote("open the calculator").as_str()));
        let mut c = ev(EventKind::Command, 1);
        c.verb = Some("open_app".into());
        h.apply(&c);
        assert_eq!(h.title(), ui().text("Checking", "Comprobando"));
        assert_eq!(h.detail(), Some(ui().text("Checking the screen before opening the app", "Mirando la pantalla antes de abrir la app")));
        assert!(h.is_active());
        assert_eq!(h.gate(), crate::companion::GateState::Working);
        h.apply(&ev(EventKind::Finished, 1).note("Calculator open"));
        assert_eq!((h.title(), h.tone()), (ui().text("Done", "Hecho"), Tone::Success));
        assert_eq!(h.detail(), Some("Calculator open"));
        assert_eq!(h.gate(), crate::companion::GateState::Happy);
        h.apply(&ev(EventKind::Finished, 1).note("Done"));
        assert_eq!(h.detail(), None, "the title already says it");
        h.apply(&ev(EventKind::FinishedWithoutAction, 1).note("No action was taken."));
        assert_eq!((h.title(), h.detail()), (ui().text("No action taken", "No se hizo nada"), None));
        h.apply(&ev(EventKind::FinishedWithoutAction, 1).note("No action was taken. The model replied: “Hi”"));
        assert!(h.detail().unwrap().ends_with("“Hi”"));
        h.apply(&ev(EventKind::Failed, 2).reason(Rejection::Stuck));
        assert_eq!(h.gate(), crate::companion::GateState::Worried);
        h.apply(&ev(EventKind::Stopped, 3).reason(Rejection::TakeoverMove));
        assert_eq!(h.gate(), crate::companion::GateState::Resting);
    }

    /// Told that it is done, the user goes on with something else while it is checked.
    #[test]
    fn a_check_that_finds_nothing_changes_nothing() {
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Told, 1).note("Sent"));
        assert_eq!((h.phase(), h.detail(), h.is_active()), (Phase::Done, Some("Sent"), false));
        h.voice(true);
        h.apply(&ev(EventKind::Finished, 1).note("Sent"));
        assert_eq!(h.phase(), Phase::Listening);
        // If it finds something, it says so, and if it goes on with it, the end is another one.
        h.apply(&ev(EventKind::Told, 2));
        h.apply(&ev(EventKind::FinishedUnverified, 2).note("The list is empty"));
        assert_eq!(h.phase(), Phase::Unverified);
        h.apply(&ev(EventKind::Told, 3));
        h.apply(&ev(EventKind::Command, 3));
        assert_eq!(h.phase(), Phase::Checking);
        h.apply(&ev(EventKind::Finished, 3).note("Sent"));
        assert_eq!((h.phase(), h.detail()), (Phase::Done, Some("Sent")));
    }

    #[test]
    fn a_takeover_pauses_and_late_events_do_not_wake_it() {
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Instruction, 2).note("x"));
        h.apply(&ev(EventKind::Stopped, 2).reason(Rejection::TakeoverClick));
        assert_eq!(h.title(), ui().text("Paused", "En pausa"));
        assert_eq!(h.detail(), Some(Rejection::TakeoverClick.user_text(ui())));
        assert!(h.is_resumable());
        h.apply(&ev(EventKind::Posted, 2));
        assert_eq!(h.phase(), Phase::Paused);
        h.apply(&ev(EventKind::Instruction, 1));
        assert_eq!(h.phase(), Phase::Paused, "an old task does not count");
        h.apply(&ev(EventKind::Instruction, 3).note("y"));
        assert_eq!(h.phase(), Phase::Planning);
        // The pause of the whole app is over when this shows: it does not say the same word.
        h.apply(&ev(EventKind::Stopped, 3).reason(Rejection::AppPaused));
        assert_eq!((h.phase(), h.title()), (Phase::Paused, ui().text("Half done", "A medias")));
        assert!(h.is_resumable());
        h.apply(&ev(EventKind::Stopped, 4).reason(Rejection::TakeoverMove));
        assert_eq!(h.title(), ui().text("Paused", "En pausa"));
    }

    #[test]
    fn what_failed_counts_until_something_is_done_about_it() {
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Failed, 1).reason(Rejection::BudgetSpent));
        assert!(h.has_failed());
        h.mend();
        assert!(!h.has_failed() && h.is_resumable(), "the capsule still offers to go on with it");
        // A touch of the talk key without saying anything leaves it as it was.
        h.voice(true);
        assert!(h.phase() == Phase::Listening && !h.is_resumable());
        h.voice(false);
        assert!(!h.has_failed() && h.is_resumable());
        assert_eq!(h.detail(), Some(Rejection::BudgetSpent.user_text(ui())));
        h.apply(&ev(EventKind::Failed, 2).reason(Rejection::BudgetSpent));
        assert!(h.has_failed());
        h.voice(true);
        h.voice(false);
        assert!(h.has_failed());
    }

    #[test]
    fn a_task_that_is_forgotten_leaves_nothing_to_go_on_with() {
        let mut h = Hud::default();
        for reason in [Rejection::AppPaused, Rejection::TakeoverClick] {
            h.apply(&ev(EventKind::Stopped, 1).reason(reason));
            h.forget_task();
            assert_eq!((h.phase(), h.detail(), h.is_resumable()), (Phase::Ready, None, false));
        }
        h.apply(&ev(EventKind::Failed, 2).reason(Rejection::BudgetSpent));
        h.voice(true);
        h.forget_task();
        assert_eq!(h.phase(), Phase::Listening);
        h.voice(false);
        assert_eq!(h.phase(), Phase::Ready);
        // How one ended that could not go on anyway stays, and so does what does not work in the app.
        h.apply(&ev(EventKind::Finished, 3).note("Calculator open"));
        h.forget_task();
        assert_eq!(h.detail(), Some("Calculator open"));
        h.fail("The capture has stopped.");
        h.forget_task();
        assert_eq!(h.phase(), Phase::Failed);
    }

    #[test]
    fn with_another_key_a_failed_task_is_only_half_done() {
        let mut h = Hud::default();
        h.forget_failure();
        assert_eq!(h.phase(), Phase::Ready);
        h.apply(&ev(EventKind::Failed, 1).reason(Rejection::ModelFailed).note("OpenAI rejected the API key. Check it."));
        h.forget_failure();
        assert_eq!((h.title(), h.detail()), (ui().text("Half done", "A medias"), None));
        assert!(h.is_resumable() && !h.has_failed());
        h.apply(&ev(EventKind::Failed, 2).reason(Rejection::ModelFailed));
        h.voice(true);
        h.forget_failure();
        h.voice(false);
        assert_eq!((h.title(), h.is_resumable()), (ui().text("Half done", "A medias"), true));
        // A piece of the app that does not work has nothing to do with the key.
        h.fail("The screen capture did not start.");
        h.voice(true);
        h.voice(false);
        h.forget_failure();
        assert_eq!((h.phase(), h.detail()), (Phase::Failed, Some("The screen capture did not start.")));
    }

    #[test]
    fn listening_covers_a_failure_and_gives_it_back() {
        let mut h = Hud::default();
        let error = "OpenAI rejected the API key. Check it.";
        let expected = (ui().text("Failed", "Falló"), Some(ui().message(error)));
        h.apply(&ev(EventKind::Failed, 1).reason(Rejection::ModelFailed).note(error));
        assert_eq!((h.title(), h.detail()), expected);
        h.voice(true);
        assert_eq!(h.title(), ui().text("Listening", "Escuchando"));
        h.voice(false);
        assert_eq!((h.title(), h.detail()), expected);
        // What needs to be read is not covered.
        h.apply(&ev(EventKind::Answered, 2).note(error));
        h.voice(true);
        assert_eq!(h.title(), ui().text("Answer", "Respuesta"));
        assert_eq!(h.detail(), Some(error), "answers of the model are shown as they are");
    }

    /// What the app has asked or answered stays to be read, and its light fills with the voice all the same.
    #[test]
    fn the_light_listens_over_what_there_is_to_read_while_the_key_is_held() {
        use crate::companion::GateState;
        for kind in [EventKind::Asked, EventKind::Answered, EventKind::FinishedUnverified, EventKind::FinishedWithoutAction] {
            let mut h = Hud::default();
            h.apply(&ev(EventKind::Instruction, 1).note("send the mail"));
            h.apply(&ev(kind, 1).note("To which of the two?"));
            let (calm, title, text) = (h.light(), h.title(), h.detail().map(str::to_string));
            assert_ne!(calm, GateState::Voice);
            h.holding = true;
            h.voice(true);
            assert_eq!((h.light(), h.title(), h.detail()), (GateState::Voice, title, text.as_deref()), "{kind:?}");
            // In the phone, a question is told from an answer by this one.
            assert_eq!(h.gate(), calm, "{kind:?}");
            h.holding = false;
            h.voice(false);
            assert_eq!((h.light(), h.title()), (calm, title), "{kind:?}");
        }
        // While it works, the light says what it does.
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Instruction, 1).note("send the mail"));
        h.voice(true);
        assert_eq!(h.light(), GateState::Thinking);
    }

    #[test]
    fn superseded_stops_say_nothing_and_lost_listening_fails() {
        let mut h = Hud::default();
        h.apply(&ev(EventKind::Instruction, 1).note("a"));
        h.apply(&ev(EventKind::Stopped, 1).reason(Rejection::Superseded));
        assert_eq!(h.phase(), Phase::Planning);
        h.apply(&ev(EventKind::Stopped, 1).reason(Rejection::ListeningLost));
        assert_eq!((h.phase(), h.tone()), (Phase::Failed, Tone::Danger));
    }
}
