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

/// A task command and its outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionRecord {
    pub id: usize,
    /// The command as the model wrote it, in short; of what is done with the pointer, only its name, because the place says
    /// nothing later. Task content: it goes to the model, never to the log.
    pub what: String,
    pub state: ActionState,
}

/// In one line. The items of a list stay apart: «Ana / Luis / Marta».
pub fn one_line(text: &str) -> String {
    let lines = text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
    lines.filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" / ")
}

/// One line of at most `limit` characters; «…» says that there was more.
pub fn cut(text: &str, limit: usize) -> String {
    let one = one_line(text);
    if one.chars().count() <= limit { one } else { format!("{}…", one.chars().take(limit.saturating_sub(1)).collect::<String>()) }
}

/// The newest of the pieces that fit in `limit`, whole and in their order; «…» says that there were more. If the last one
/// alone does not fit, how it starts and how it ends.
pub fn newest(pieces: &[String], between: &str, limit: usize) -> String {
    let mut kept: Vec<String> = vec![];
    let mut left = limit;
    for piece in pieces.iter().rev() {
        let length = piece.chars().count() + between.chars().count();
        if length > left && !kept.is_empty() {
            kept.push("…".into());
            break;
        }
        left = left.saturating_sub(length);
        kept.push(ends(piece, limit));
    }
    kept.reverse();
    kept.join(between)
}

fn ends(text: &str, limit: usize) -> String {
    let all: Vec<char> = text.chars().collect();
    if all.len() <= limit {
        return text.to_string();
    }
    let half = limit / 2;
    all[..half].iter().chain(['…'].iter()).chain(&all[all.len() - half..]).collect()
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
    /// What time it was with each of them, for «tomorrow» or «in ten minutes».
    times: Vec<Option<String>>,
    pub actions: Vec<ActionRecord>,
    /// What the model noted about screens it no longer sees. Task content: memory only, never logged.
    pub notes: Vec<String>,
}

pub const NOTES_LIMIT: usize = 6000;
pub const NOTE_LIMIT: usize = 600;
pub const NOTES_WARNING: usize = 4800;
/// What is kept of the text of a command, and of the words that followed the first ones when they are summed up.
const ACTION_LIMIT: usize = 60;
const INSTRUCTIONS_LIMIT: usize = 3_000;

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

    pub fn told(&mut self, text: &str, time: Option<String>) {
        self.instructions.push(text.to_string());
        self.times.push(time);
    }

    /// The same phrase, transcribed again: replaces the last instruction.
    pub fn told_again(&mut self, text: &str) {
        self.instructions.pop();
        let time = self.times.pop().flatten();
        self.told(text, time);
    }

    /// More words from the same phrase: follows the last instruction.
    pub fn told_more(&mut self, text: &str) {
        match self.instructions.last_mut() {
            Some(last) => {
                last.push(' ');
                last.push_str(text);
            }
            None => self.told(text, None),
        }
    }

    pub fn queue(&mut self, what: &str) -> usize {
        let id = self.actions.last().map_or(0, |a| a.id) + 1;
        self.actions.push(ActionRecord { id, what: cut(what, ACTION_LIMIT), state: ActionState::Queued });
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

    /// What was sent, for the tasks that come later: the last ones, and how many times each if they repeat.
    pub fn sent(&self) -> String {
        let mut runs: Vec<(&str, usize)> = vec![];
        for a in self.actions.iter().filter(|a| matches!(a.state, ActionState::Sent | ActionState::Partial | ActionState::Verified)) {
            match runs.last_mut() {
                Some((what, times)) if *what == a.what => *times += 1,
                _ => runs.push((&a.what, 1)),
            }
        }
        let start = runs.len().saturating_sub(12);
        let list: Vec<String> =
            runs[start..].iter().map(|(what, times)| if *times > 1 { format!("{what} x{times}") } else { (*what).to_string() }).collect();
        list.join(", ")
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
                .map(|a| format!("#{} {}{}", a.id, a.what, if a.state == ActionState::Partial { " (partly)" } else { "" }))
                .collect();
            if found.is_empty() { "nothing".to_string() } else { found.join(", ") }
        };
        // The first words say what it is about: they always go whole, as they came. Of the ones that followed, the newest.
        let with_time = |(words, time): (&String, &Option<String>)| time.as_ref().map_or(words.clone(), |t| format!("({t}) {words}"));
        let instructions: Vec<String> = self.instructions.iter().zip(&self.times).map(with_time).collect();
        let words = match instructions.split_first() {
            Some((first, rest)) if !rest.is_empty() => format!("{first}\nThen: {}", newest(rest, "\nThen: ", INSTRUCTIONS_LIMIT)),
            first => first.map(|(first, _)| first.clone()).unwrap_or_default(),
        };
        format!(
            "Instruction: {words}\nSent to the {}: {}. Not done: {}.",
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
    /// With several monitors, the number of the one it was on.
    pub monitor: Option<usize>,
}

impl EarlierScreen {
    pub fn new(frame: &Frame, app: Option<String>, monitor: Option<usize>) -> EarlierScreen {
        EarlierScreen { id: frame.id, jpeg: frame.jpeg(), signature: frame.signature.clone(), app, monitor }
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
    /// With the last one that there was then.
    kept: Option<(EarlierScreen, u64)>,
}

pub const EARLIER_LIMIT: usize = 6;
pub const FROM_OTHER_APPS: usize = 2;
pub const FROM_THIS_APP: usize = 1;

fn is_another(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b.iter()).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12).count() >= SIGNATURE_CELLS / 10
}

impl EarlierScreens {
    /// This image will be needed, or none will, however little has changed since: it is the one of the last request or, with
    /// several monitors, that of another one that the model had seen, with its number. With a blocked app in front, it is not
    /// kept.
    pub fn keep(&mut self, needed: Option<(&Frame, Option<usize>)>) {
        self.kept = self.last.as_ref().zip(needed).map(|(last, (frame, monitor))| {
            let kept = if frame.id == last.id { last.clone() } else { EarlierScreen::new(frame, None, monitor) };
            (kept, last.id)
        });
    }

    /// The one that was kept goes last, without those that came after it. Whether there is one.
    pub fn add_kept(&self, shown: &mut Vec<EarlierScreen>) -> bool {
        let Some((kept, last)) = &self.kept else { return false };
        shown.retain(|s| s.id <= *last && s.id != kept.id);
        shown.push(kept.clone());
        true
    }

    /// Takes the image from the next request and returns the previous ones worth showing with it, oldest to newest. A
    /// blocked app's screen is never stored.
    pub fn see(&mut self, frame: &Frame, app: Option<String>, monitor: Option<usize>, blocked: bool) -> Vec<EarlierScreen> {
        let is_here = |s: &EarlierScreen| s.app == app && s.monitor == monitor;
        if let Some(last) = self.last.take() {
            if !is_here(&last) || is_another(&frame.signature, &last.signature) {
                let is_same = |s: &EarlierScreen| s.app == last.app && s.monitor == last.monitor;
                self.left.retain(|s| !(is_same(s) && !is_another(&s.signature, &last.signature)));
                self.left.push(last);
                if self.left.len() > EARLIER_LIMIT {
                    let extra = self.left.len() - EARLIER_LIMIT;
                    self.left.drain(..extra);
                }
            }
        }
        self.last = if blocked { None } else { Some(EarlierScreen::new(frame, app.clone(), monitor)) };
        let others: Vec<usize> = self.left.iter().enumerate().filter(|(_, s)| !is_here(s)).map(|(i, _)| i).collect();
        let own: Vec<usize> = self
            .left
            .iter()
            .enumerate()
            .filter(|(_, s)| is_here(s) && is_another(&frame.signature, &s.signature))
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
        l.told("open notepad", None);
        let a = l.queue("open_app notepad");
        l.settle(a, ActionState::Sent);
        let b = l.queue("type Ana");
        l.settle(b, ActionState::Partial);
        let c = l.queue("click");
        l.settle(c, ActionState::Refused);
        assert_eq!(
            l.summary("PC"),
            "Instruction: open notepad\nSent to the PC: #1 open_app notepad, #2 type Ana (partly). Not done: #3 click."
        );
        for _ in 0..3 {
            let d = l.queue("click");
            l.settle(d, ActionState::Verified);
        }
        assert_eq!(l.sent(), "open_app notepad, type Ana, click x3");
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
    fn what_a_task_is_about_is_not_lost_among_the_words_that_follow() {
        let mut l = Ledger::default();
        let list = format!("write these guests:\n{}", "Ana Ruiz\n".repeat(900));
        l.told(&list, None);
        for i in 0..300 {
            l.told(&format!("next, number {i}"), None);
        }
        let text = l.summary("PC");
        assert!(text.starts_with(&format!("Instruction: {list}\nThen: …\nThen: next, number ")), "{text}");
        assert!(text.contains("Then: next, number 299\nSent"), "{text}");
        assert!(text.chars().count() < list.chars().count() + INSTRUCTIONS_LIMIT + 100);
        let pieces = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        assert_eq!(newest(&pieces(&["one", "two", "three"]), " / ", 100), "one / two / three");
        assert_eq!(newest(&pieces(&["one", "two", "three"]), " / ", 16), "… / two / three");
        assert_eq!(newest(&pieces(&["one", "0123456789"]), " / ", 6), "… / 012…789");
        assert_eq!(newest(&[], " / ", 6), "");
        assert_eq!(one_line("one\n\n  two   three\n"), "one / two three");
        assert_eq!(cut("one\n two  three", 9), "one / tw…");
    }

    /// «In ten minutes» counts from when it was said.
    #[test]
    fn each_instruction_keeps_its_time() {
        let mut l = Ledger::default();
        l.told("remind me in", Some("Thursday, 10:00".into()));
        l.told_again("remind me in ten minutes");
        l.told("and call Ana", Some("Thursday, 10:05".into()));
        l.told_more("in one hour");
        let text = l.summary("PC");
        let said = "Instruction: (Thursday, 10:00) remind me in ten minutes\nThen: (Thursday, 10:05) and call Ana in one hour\n";
        assert!(text.starts_with(said), "{text}");
    }

    #[test]
    fn earlier_screens_keep_other_apps() {
        let display = Rect::new(0.0, 0.0, 320.0, 200.0);
        let white = Frame::from_image(Bgra::filled(320, 200, 255, 255, 255), display, 1.0);
        let black = Frame::from_image(Bgra::filled(320, 200, 0, 0, 0), display, 2.0);
        let mut e = EarlierScreens::default();
        assert!(e.see(&white, Some("a".into()), None, false).is_empty());
        // Another app: the previous screen is shown.
        let shown = e.see(&black, Some("b".into()), None, false);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, white.id);
        // A blocked app is not stored.
        let mut e = EarlierScreens::default();
        e.see(&white, Some("vault".into()), None, true);
        assert!(e.see(&black, Some("b".into()), None, false).is_empty());
    }

    #[test]
    fn the_same_app_on_two_monitors_is_two_earlier_screens() {
        let display = Rect::new(0.0, 0.0, 320.0, 200.0);
        let white = || Frame::from_image(Bgra::filled(320, 200, 255, 255, 255), display, 1.0);
        let mut e = EarlierScreens::default();
        assert!(e.see(&white(), Some("a".into()), Some(1), false).is_empty());
        // They look alike, but it is another monitor.
        let shown = e.see(&white(), Some("a".into()), Some(2), false);
        assert_eq!(shown.iter().map(|s| s.monitor).collect::<Vec<_>>(), [Some(1)]);
        // Still on it, the other one is still worth showing.
        assert_eq!(e.see(&white(), Some("a".into()), Some(2), false).len(), 1);
    }

    /// Little changes when a button is pressed, and how it was before is what tells that it was.
    #[test]
    fn the_image_from_before_a_click_can_be_kept() {
        let display = Rect::new(0.0, 0.0, 320.0, 200.0);
        let image = |shade| Frame::from_image(Bgra::filled(320, 200, shade, shade, shade), display, 1.0);
        let ids = |shown: &[EarlierScreen]| shown.iter().map(|s| s.id).collect::<Vec<_>>();
        let (mail, before, after, later) = (image(90), image(200), image(201), image(20));
        let mut e = EarlierScreens::default();
        let see = |e: &mut EarlierScreens, frame: &Frame, app: &str| {
            let mut shown = e.see(frame, Some(app.into()), None, app == "vault");
            (e.add_kept(&mut shown), ids(&shown))
        };
        see(&mut e, &mail, "mail");
        see(&mut e, &before, "web");
        e.keep(Some((&before, None)));
        // It goes last, and once.
        assert_eq!(see(&mut e, &after, "web"), (true, vec![mail.id, before.id]));
        // What came after it is not from before.
        assert_eq!(see(&mut e, &later, "web"), (true, vec![mail.id, before.id]));
        e.keep(None);
        assert!(!see(&mut e, &later, "web").0);
        // Nor does it go twice if the click brought another page, and it goes for that already.
        let mut e = EarlierScreens::default();
        see(&mut e, &mail, "mail");
        see(&mut e, &before, "web");
        e.keep(Some((&before, None)));
        assert_eq!(see(&mut e, &later, "web"), (true, vec![mail.id, before.id]));
        // One of a blocked app is not kept.
        see(&mut e, &before, "vault");
        e.keep(Some((&before, None)));
        assert!(!see(&mut e, &after, "web").0);
        // The one of another monitor can be older than the last one.
        let mut e = EarlierScreens::default();
        see(&mut e, &before, "web");
        e.keep(Some((&mail, Some(1))));
        let mut shown = e.see(&later, Some("web".into()), None, false);
        assert!(e.add_kept(&mut shown));
        assert_eq!(shown.iter().map(|s| (s.id, s.monitor, s.app.is_some())).collect::<Vec<_>>(), [
            (before.id, None, true),
            (mail.id, Some(1), false)
        ]);
    }
}
