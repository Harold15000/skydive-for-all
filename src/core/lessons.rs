//! Lessons between tasks and between sessions. The model writes them with `learn` and `lessons_rewrite`; they are
//! stored in a text file that can be read and edited by hand, and they go to the end of the instructions for each new
//! task. Changing them mid-task does not change the instructions for that task, so the prompt cache is not broken.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::brain::context::Context;
use super::os::is_phone;

pub const LESSONS_LIMIT: usize = 4000;
pub const LESSON_LIMIT: usize = 300;
pub const LESSONS_WARNING: usize = 3200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Learned {
    Kept,
    Cut,
    Full,
    /// Already done, word for word.
    Known,
}

pub struct Lessons {
    path: Option<PathBuf>,
    state: Mutex<State>,
    /// What the user brings of their own, with its settings.
    pub context: Arc<Context>,
}

struct State {
    items: Vec<String>,
    /// The file modification date from the last time it was read or written: if it changes, someone edited it by
    /// hand.
    seen: Option<SystemTime>,
}

fn clean(line: &str) -> String {
    let line = line.trim();
    let line = line.strip_prefix("- ").unwrap_or(line);
    line.replace('\n', " ").trim().to_string()
}

/// One lesson per line starting with «- ». Everything else (titles, notes) is ignored.
fn parse(text: &str) -> Vec<String> {
    text.lines().filter(|l| l.trim_start().starts_with("- ")).map(clean).filter(|l| !l.is_empty()).collect()
}

fn modified(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Lessons {
    pub fn in_memory() -> Lessons {
        Lessons { path: None, state: Mutex::new(State { items: vec![], seen: None }), context: Context::new(None) }
    }

    /// Reads `lessons.md`.
    pub fn load(path: PathBuf) -> Lessons {
        let seen = modified(&path);
        let items = parse(&std::fs::read_to_string(&path).unwrap_or_default());
        // What is learned with a phone has a folder of its own, inside the one with the settings of the computer. In the phone itself, what the
        // person says of their agent is in that one (`ios::agent`).
        let is_inside = is_phone() && !crate::phone::is_here();
        let settings = path.parent().map(|folder| folder.parent().filter(|_| is_inside).unwrap_or(folder));
        let context = Context::new(settings.map(Path::to_path_buf));
        Lessons { path: Some(path), state: Mutex::new(State { items, seen }), context }
    }

    /// The lessons, re-read if the file changed since the last time: the user (or an assistant) can correct them by
    /// hand with the app open, and what they write applies from the next task and does not overwrite another lesson.
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = &self.path {
            let now = modified(path);
            if now.is_some() && now != s.seen {
                if let Ok(text) = std::fs::read_to_string(path) {
                    s.items = parse(&text);
                    s.seen = now;
                }
            }
        }
        s
    }

    pub fn length(&self) -> usize {
        self.lock().items.iter().map(|l| l.chars().count()).sum()
    }

    /// The block that goes to the end of the instructions.
    pub fn text(&self) -> String {
        self.lock().items.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")
    }

    pub fn learn(&self, text: &str) -> Learned {
        let text = clean(text);
        if text.is_empty() {
            return Learned::Known;
        }
        let kept: String = text.chars().take(LESSON_LIMIT).collect();
        let mut s = self.lock();
        if s.items.iter().any(|l| l.eq_ignore_ascii_case(&kept)) {
            return Learned::Known;
        }
        let length: usize = s.items.iter().map(|l| l.chars().count()).sum();
        if length + kept.chars().count() > LESSONS_LIMIT {
            return Learned::Full;
        }
        let cut = kept.chars().count() < text.chars().count();
        s.items.push(kept);
        self.save(&mut s);
        if cut { Learned::Cut } else { Learned::Kept }
    }

    /// Replaces all. One line per lesson (or «\n» between them).
    pub fn rewrite(&self, text: &str) -> bool {
        let new: Vec<String> = text.split('\n').map(clean).filter(|l| !l.is_empty()).collect();
        if new.iter().map(|l| l.chars().count()).sum::<usize>() > LESSONS_LIMIT {
            return false;
        }
        let mut s = self.lock();
        s.items = new;
        self.save(&mut s);
        true
    }

    /// Takes one out, also when the ones written by hand are over the limit. False if the file still has it.
    pub fn forget(&self, lesson: &str) -> bool {
        let mut s = self.lock();
        s.items.retain(|l| l != lesson);
        let saved = self.save(&mut s);
        if !saved {
            // What the file says is what counts: it is read again.
            s.seen = None;
        }
        saved
    }

    fn save(&self, s: &mut State) -> bool {
        let Some(path) = &self.path else { return true };
        let mut text = String::from(concat!(
            "# Lessons of ",
            app_name!(),
            "\n\nThe model writes them with `learn`, in English. You can edit or delete them: one per line, starting with `- `.\n\n",
        ));
        for l in &s.items {
            text.push_str("- ");
            text.push_str(l);
            text.push('\n');
        }
        let tmp = path.with_extension("md.tmp");
        let saved = std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_ok();
        if saved {
            s.seen = modified(path);
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_reloads_lessons() {
        let dir = std::env::temp_dir().join(format!("skydive-lessons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lessons.md");
        let _ = std::fs::remove_file(&path);
        let lessons = Lessons::load(path.clone());
        assert_eq!(lessons.learn("The calculator opens with open_app Calculator"), Learned::Kept);
        assert_eq!(lessons.learn("the calculator opens with open_app calculator"), Learned::Known);
        assert_eq!(lessons.learn(&"x".repeat(400)), Learned::Cut);
        let again = Lessons::load(path.clone());
        assert_eq!(again.text().lines().count(), 2);
        assert!(again.rewrite("One\nTwo"));
        assert_eq!(Lessons::load(path.clone()).text(), "- One\n- Two");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hand_edits_count_and_are_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("skydive-lessons-by-hand-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lessons.md");
        let _ = std::fs::remove_file(&path);
        let lessons = Lessons::load(path.clone());
        assert_eq!(lessons.learn("First"), Learned::Kept);
        // Somebody edits the file by hand with the app open (the date changes even within the same second).
        std::fs::write(&path, "# Lessons\n\n- First, corrected\n").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert_eq!(lessons.text(), "- First, corrected");
        assert_eq!(lessons.learn("Second"), Learned::Kept);
        assert_eq!(Lessons::load(path.clone()).text(), "- First, corrected\n- Second");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn it_forgets_one_or_says_that_it_could_not() {
        let dir = std::env::temp_dir().join(format!("skydive-lessons-forgotten-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lessons.md");
        // By hand there can be more than the limit.
        let long = "x".repeat(LESSONS_LIMIT);
        std::fs::write(&path, format!("- One\n- Two\n- {long}\n- Three\n")).unwrap();
        let lessons = Lessons::load(path.clone());
        assert!(lessons.forget("Two"));
        assert_eq!(Lessons::load(path.clone()).text(), format!("- One\n- {long}\n- Three"));
        // Something in the way: the file stays as it was, and so do they.
        std::fs::create_dir(dir.join("lessons.md.tmp")).unwrap();
        assert!(!lessons.forget("One"));
        assert_eq!(lessons.text().lines().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
