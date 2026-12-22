//! What was requested in a task and what actually happened. Port of `Ledger.swift` and `EarlierScreens.swift` from
//! OVC (MIT, commit f343f64). Survives an interruption, so resuming never starts from scratch.

use std::sync::Arc;

use super::screen::{data_url, Frame, SIGNATURE_CELLS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionState {
    Queued,
    Sent,
    Partial,
    Refused,
    Cancelled,
    Verified,
}

impl ActionState {
    pub fn name(self) -> &'static str {
        match self {
            ActionState::Queued => "queued",
            ActionState::Sent => "sent",
            ActionState::Partial => "partial",
            ActionState::Refused => "refused",
            ActionState::Cancelled => "cancelled",
            ActionState::Verified => "verified",
        }
    }
}

/// A task command and its outcome. Stores only the fixed command name, never its text.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionRecord {
    pub id: usize,
    pub name: String,
    pub state: ActionState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteResult {
    Kept,
    Cut,
    Full,
}

#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub instructions: Vec<String>,
    pub actions: Vec<ActionRecord>,
    /// What the model noted about screens it no longer sees. Task content: memory only, never logged.
    pub notes: Vec<String>,
}

pub const NOTES_LIMIT: usize = 6000;
pub const NOTE_LIMIT: usize = 600;
pub const NOTES_WARNING: usize = 4800;

impl Ledger {
    pub fn notes_length(&self) -> usize {
        self.notes.iter().map(|n| n.chars().count()).sum()
    }

    /// A note over 600 characters is truncated; one that does not fit is rejected, so nothing prior is lost.
    pub fn note(&mut self, text: &str) -> NoteResult {
        let text = text.trim();
        let kept: String = text.chars().take(NOTE_LIMIT).collect();
        let kept_len = kept.chars().count();
        if self.notes_length() + kept_len > NOTES_LIMIT {
            return NoteResult::Full;
        }
        let cut = kept_len < text.chars().count();
        self.notes.push(kept);
        if cut { NoteResult::Cut } else { NoteResult::Kept }
    }

    pub fn rewrite_notes(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.chars().count() > NOTES_LIMIT {
            return false;
        }
        self.notes = if text.is_empty() { vec![] } else { vec![text.to_string()] };
        true
    }

    pub fn notes_block(&self) -> Option<String> {
        if self.notes.is_empty() {
            return None;
        }
        let mut text = String::from("Your notes from earlier screens of this task, oldest first:\n");
        text += &self.notes.iter().enumerate().map(|(i, n)| format!("{}. {}", i + 1, n)).collect::<Vec<_>>().join("\n");
        let length = self.notes_length();
        if length >= NOTES_WARNING {
            text += &format!(
                "\nNotes are nearly full ({length} of {NOTES_LIMIT} characters): rewrite them shorter with notes_rewrite before you add more."
            );
        }
        Some(text)
    }

    pub fn told(&mut self, text: &str) {
        self.instructions.push(text.to_string());
    }

    /// The same phrase, transcribed again: replaces the last instruction.
    pub fn told_again(&mut self, text: &str) {
        self.instructions.pop();
        self.told(text);
    }

    /// More words from the same phrase: follows the last instruction.
    pub fn told_more(&mut self, text: &str) {
        match self.instructions.last_mut() {
            Some(last) => {
                last.push(' ');
                last.push_str(text);
            }
            None => self.told(text),
        }
    }

    pub fn queue(&mut self, name: &str) -> usize {
        let id = self.actions.last().map_or(0, |a| a.id) + 1;
        self.actions.push(ActionRecord { id, name: name.to_string(), state: ActionState::Queued });
        id
    }

    pub fn settle(&mut self, id: usize, state: ActionState) {
        if let Some(a) = self.actions.iter_mut().rev().find(|a| a.id == id) {
            a.state = state;
        }
    }

    pub fn count(&self, states: &[ActionState]) -> usize {
        self.actions.iter().filter(|a| states.contains(&a.state)).count()
    }

    pub fn has_sent(&self) -> bool {
        self.count(&[ActionState::Sent, ActionState::Partial, ActionState::Verified]) > 0
    }

    /// For the model: words so far and the last steps. Deliberately short; the new image says the rest.
    pub fn summary(&self, machine: &str) -> String {
        let list = |states: &[ActionState]| {
            let found: Vec<String> = self
                .actions
                .iter()
                .filter(|a| states.contains(&a.state))
                .collect::<Vec<_>>()
                .iter()
                .rev()
                .take(20)
                .rev()
                .map(|a| format!("#{} {}{}", a.id, a.name, if a.state == ActionState::Partial { " (partly)" } else { "" }))
                .collect();
            if found.is_empty() { "nothing".to_string() } else { found.join(", ") }
        };
        let start = self.instructions.len().saturating_sub(6);
        format!(
            "Instruction: {}\nSent to the {}: {}. Not done: {}.",
            self.instructions[start..].join("\nThen: "),
            machine,
            list(&[ActionState::Sent, ActionState::Partial, ActionState::Verified]),
            list(&[ActionState::Queued, ActionState::Refused, ActionState::Cancelled]),
        )
    }
}

/// A screen the model saw that has since been replaced by a very different one. Stores only the uploaded JPEG and the
/// signature.
#[derive(Clone)]
pub struct EarlierScreen {
    pub id: u64,
    pub jpeg: Arc<Vec<u8>>,
    pub signature: Vec<u8>,
    /// The app that was in front.
    pub app: Option<String>,
}

impl EarlierScreen {
    pub fn new(frame: &Frame, app: Option<String>) -> EarlierScreen {
        EarlierScreen { id: frame.id, jpeg: frame.jpeg(), signature: frame.signature.clone(), app }
    }

    pub fn data_url(&self) -> String {
        data_url(&self.jpeg)
    }
}

/// What the model has seen of the task's other screens, for a request that must restart the context. A chained
/// request does not need this: the server still has those images.
#[derive(Clone, Default)]
pub struct EarlierScreens {
    last: Option<EarlierScreen>,
    left: Vec<EarlierScreen>,
}

pub const EARLIER_LIMIT: usize = 6;
pub const FROM_OTHER_APPS: usize = 2;
pub const FROM_THIS_APP: usize = 1;

fn is_another(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b.iter()).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12).count() >= SIGNATURE_CELLS / 10
}

impl EarlierScreens {
    /// Takes the image from the next request and returns the previous ones worth showing with it, oldest to newest. A
    /// blocked app's screen is never stored.
    pub fn see(&mut self, frame: &Frame, app: Option<String>, blocked: bool) -> Vec<EarlierScreen> {
        if let Some(last) = self.last.take() {
            if last.app != app || is_another(&frame.signature, &last.signature) {
                self.left.retain(|s| !(s.app == last.app && !is_another(&s.signature, &last.signature)));
                self.left.push(last);
                if self.left.len() > EARLIER_LIMIT {
                    let extra = self.left.len() - EARLIER_LIMIT;
                    self.left.drain(..extra);
                }
            }
        }
        self.last = if blocked { None } else { Some(EarlierScreen::new(frame, app.clone())) };
        let others: Vec<usize> = self.left.iter().enumerate().filter(|(_, s)| s.app != app).map(|(i, _)| i).collect();
        let own: Vec<usize> = self
            .left
            .iter()
            .enumerate()
            .filter(|(_, s)| s.app == app && is_another(&frame.signature, &s.signature))
            .map(|(i, _)| i)
            .collect();
        let mut picked: Vec<usize> = others[others.len().saturating_sub(FROM_OTHER_APPS)..]
            .iter()
            .chain(own[own.len().saturating_sub(FROM_THIS_APP)..].iter())
            .copied()
            .collect();
        picked.sort();
        picked.into_iter().map(|i| self.left[i].clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Rect;
    use crate::core::screen::Bgra;

    #[test]
    fn notes_and_summary() {
        let mut l = Ledger::default();
        l.told("open notepad");
        let a = l.queue("open_app");
        l.settle(a, ActionState::Sent);
        let b = l.queue("type");
        l.settle(b, ActionState::Partial);
        let c = l.queue("click");
        l.settle(c, ActionState::Refused);
        assert_eq!(
            l.summary("PC"),
            "Instruction: open notepad\nSent to the PC: #1 open_app, #2 type (partly). Not done: #3 click."
        );
        assert_eq!(l.note(&"x".repeat(700)), NoteResult::Cut);
        assert_eq!(l.notes_length(), 600);
        for _ in 0..9 {
            l.note(&"y".repeat(600));
        }
        assert_eq!(l.note("z"), NoteResult::Full);
        assert!(l.notes_block().unwrap().contains("Notes are nearly full (6000 of 6000 characters)"));
        assert!(l.rewrite_notes("short"));
        assert_eq!(l.notes_block().unwrap(), "Your notes from earlier screens of this task, oldest first:\n1. short");
    }

    #[test]
    fn earlier_screens_keep_other_apps() {
        let display = Rect::new(0.0, 0.0, 320.0, 200.0);
        let white = Frame::from_image(Bgra::filled(320, 200, 255, 255, 255), display, 1.0);
        let black = Frame::from_image(Bgra::filled(320, 200, 0, 0, 0), display, 2.0);
        let mut e = EarlierScreens::default();
        assert!(e.see(&white, Some("a".into()), false).is_empty());
        // Another app: the previous screen is shown.
        let shown = e.see(&black, Some("b".into()), false);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, white.id);
        // A blocked app is not stored.
        let mut e = EarlierScreens::default();
        e.see(&white, Some("vault".into()), true);
        assert!(e.see(&black, Some("b".into()), false).is_empty());
    }
}
