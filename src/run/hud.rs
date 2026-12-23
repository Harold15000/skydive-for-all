//! What the capsule says. Port of `HUDState` from OVC (MIT, commit f343f64): a pure value, to test each change
//! without a window. Each system's capsule only draws it.

use crate::core::event::{Event, EventKind};
use crate::core::rejection::Rejection;
use crate::locale::ui;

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
}

impl Default for Hud {
    fn default() -> Hud {
        Hud { phase: Phase::Ready, detail: None, run: 0, covered: None, holding: false }
    }
}

const KEPT: [Phase; 2] = [Phase::Failed, Phase::Stopped];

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

    /// The companion's face: listening, thinking, or acting; when done, happy or worried; when paused, half asleep.
    pub fn gate(&self) -> crate::companion::GateState {
        use crate::companion::GateState;
        match self.phase {
            Phase::Listening => GateState::Voice,
            Phase::Planning | Phase::Blocked => GateState::Thinking,
            Phase::Checking => GateState::Working,
            Phase::Done | Phase::Answered => GateState::Happy,
            Phase::Failed => GateState::Worried,
            Phase::Paused | Phase::Stopped => GateState::Resting,
            // Eyes open, on the user: it is their turn.
            Phase::Ready | Phase::Asking | Phase::Waiting | Phase::NoAction | Phase::Unverified => GateState::Idle,
        }
    }

    /// A task is in progress: Stop has something to stop.
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Listening | Phase::Planning | Phase::Checking | Phase::Blocked | Phase::Waiting)
    }

    /// Continue is only requested by the user, and only when the agent released. A stopped task is finished.
    pub fn is_resumable(&self) -> bool {
        let is_under_answer = self.phase == Phase::Answered && self.covered.is_some();
        is_under_answer || matches!(self.phase, Phase::Paused | Phase::Failed | Phase::Unverified)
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
        match event.kind {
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
                Some(r) if r.is_pause() => self.set(Phase::Paused, Some(reason_text(r).to_string())),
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
                Some(r) if r.is_pause() => self.set(Phase::Paused, Some(reason_text(r).into())),
                Some(r) => self.set(Phase::Stopped, Some(reason_text(r).into())),
                None => self.set(Phase::Stopped, event.note.clone()),
            },
            // The title already says it: the detail is only for what adds something.
            EventKind::Finished => self.set(Phase::Done, event.note.clone().filter(|n| n != "Done")),
            EventKind::FinishedWithoutAction => {
                self.set(Phase::NoAction, event.note.as_deref().filter(|n| *n != "No action was taken.").map(|n| ui().note(n)))
            }
            EventKind::FinishedUnverified => self.set(Phase::Unverified, event.note.as_deref().map(|n| ui().note(n))),
            EventKind::Asked => self.set(Phase::Asking, event.note.clone()),
            EventKind::Answered => {
                let card = self.is_resumable().then(|| Card { phase: self.phase, detail: self.detail.clone() });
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
            let card = KEPT.contains(&self.phase).then(|| Card { phase: self.phase, detail: self.detail.clone() });
            self.set(Phase::Listening, None);
            self.covered = card;
        } else if self.phase == Phase::Listening {
            let card = self.covered.take();
            match card {
                Some(c) => self.set(c.phase, c.detail),
                None => self.set(Phase::Ready, None),
            }
        }
    }

    /// Hands-free is on and nothing is heard: a Failed or Stopped state persists or returns; otherwise, it shows
    /// Listening.
    pub fn voice_waiting(&mut self) {
        let listening = self.covered.is_none() && !KEPT.contains(&self.phase);
        self.voice(listening);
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
    }

    /// A notice specific to the app, without changing phase (for example, the key pressed).
    pub fn notice(&mut self, phase: Phase, text: Option<String>) {
        self.set(phase, text);
    }

    fn set(&mut self, phase: Phase, detail: Option<String>) {
        self.phase = phase;
        self.detail = detail;
        self.covered = None;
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
