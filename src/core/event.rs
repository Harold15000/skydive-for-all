//! What the brain tells the capsule and the local control. In-memory only: a note may carry the user's words or a
//! response. Never to the log.

use super::geometry::Point;
use super::rejection::Rejection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Instruction,
    Preparing,
    Request,
    FirstDelta,
    Command,
    Rejected,
    Posted,
    Stopped,
    /// The model says that it is done and the screen answered: the user is told, and the check goes on behind them. The end of
    /// the task comes after it.
    Told,
    Finished,
    Failed,
    /// The model said it was done, but nothing was done for it.
    FinishedWithoutAction,
    /// The input was sent, but nothing shows if it worked.
    FinishedUnverified,
    /// The model needs a response: the task waits for the next words.
    Asked,
    /// The model finished with a response for the user.
    Answered,
    /// A guide waits for the user to take the step.
    Waiting,
}

impl EventKind {
    /// Closes a task.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            EventKind::Stopped
                | EventKind::Finished
                | EventKind::Failed
                | EventKind::FinishedWithoutAction
                | EventKind::FinishedUnverified
                | EventKind::Asked
                | EventKind::Answered
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: EventKind,
    pub run: u64,
    pub turn: Option<usize>,
    pub reason: Option<Rejection>,
    pub note: Option<String>,
    pub point: Option<Point>,
    pub verb: Option<String>,
    pub ms: Option<f64>,
    pub changed: Option<f64>,
    /// For the endings: the task reached sending real input.
    pub posted: bool,
    /// For the end of what the user had been told: something else came before the check could see whether it was so.
    pub unseen: bool,
}

impl Event {
    pub fn new(kind: EventKind, run: u64) -> Event {
        Event { kind, run, turn: None, reason: None, note: None, point: None, verb: None, ms: None, changed: None, posted: false, unseen: false }
    }

    pub fn note(mut self, note: impl Into<String>) -> Event {
        self.note = Some(note.into());
        self
    }

    pub fn reason(mut self, reason: Rejection) -> Event {
        self.reason = Some(reason);
        self
    }

    pub fn turn(mut self, turn: usize) -> Event {
        self.turn = Some(turn);
        self
    }
}
