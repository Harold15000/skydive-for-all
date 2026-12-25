//! What the user changes of how things are drawn by asking for it. It ends in the settings file, like what they change in the
//! panel, and how it was before is kept apart: «as they were» also works another day. Only the settings of drawing can be changed
//! from here: no key, no spending limit, no address.

use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Map, Value, json};

use super::Live;
use crate::config::Config;
use crate::core::pen::{Pen, PenChange, PenKeeper, PenOption};

/// The file with how things were drawn before each of the last changes, in the data folder: the last one, at the end.
const BEFORE: &str = "drawn_before.json";
/// Changes that can be undone, at most.
const MOST: usize = 20;

pub(super) struct Keeper {
    live: Weak<Live>,
    last: Mutex<Option<Last>>,
}

/// The settings that were others before a change, as they were.
type Before = Map<String, Value>;

/// How things are drawn, and what can be undone from there.
type Kept = (Pen, Vec<Before>);

/// What the last words changed. They can come twice, while they are being said and when they end, and the second time has to
/// leave everything as the first one: what they change counts from here.
struct Last {
    order: u64,
    /// How it was before them, or after the last time that they went back.
    from: Kept,
    /// How it was after each time that they went back. What a sentence changed is there as many times as things it was.
    backs: Vec<Kept>,
}

impl Last {
    fn new(order: u64, from: Kept) -> Last {
        Last { order, from, backs: Vec::new() }
    }

    /// Does what these words ask for, and `save`s what it leaves. `now`: how things are drawn, which they can have changed already.
    fn change(&mut self, change: &PenChange, now: Kept, save: impl FnOnce(&Kept) -> Result<(), String>) -> Result<(), String> {
        let (from, before) = &self.from;
        let set = |next: Pen| {
            // What the same words change is undone together, and what ends as it was leaves nothing to undo.
            let was: Before = differences(&next, from).into_iter().map(|(key, value)| (key.into(), json!(value))).collect();
            let before = before.iter().cloned().chain((!was.is_empty()).then_some(was)).collect();
            (next, before)
        };
        let mut goes_back = 0;
        let next = match change {
            PenChange::Set(options) => set(options.iter().fold(now.0, |pen, option| with_one(pen, *from, option))),
            PenChange::Usual => set(Pen::default()),
            PenChange::Undo(times) => match self.backs.get(times - 1) {
                Some(kept) => kept.clone(),
                None => {
                    let (now, mut before) = now;
                    let was = before.pop().ok_or("nothing has been changed, there is nothing to go back to")?;
                    // One is enough for all that a sentence changed, but the model asks for one for each thing that it was.
                    goes_back = was.len().max(1);
                    (as_it_was(now, &was), before)
                }
            },
        };
        save(&next)?;
        if matches!(change, PenChange::Undo(_)) {
            self.backs.extend(vec![next.clone(); goes_back]);
            self.from = next;
        }
        Ok(())
    }
}

impl Keeper {
    pub(super) fn new(live: &Arc<Live>) -> Keeper {
        Keeper { live: Arc::downgrade(live), last: Mutex::new(None) }
    }
}

impl PenKeeper for Keeper {
    fn keep(&self, change: &PenChange, order: u64) -> Result<Pen, String> {
        let live = self.live.upgrade().ok_or("the app is closing")?;
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = (live.config().pen, read(live.data()));
        let known = last.take().filter(|l| l.order == order);
        let last = last.insert(known.unwrap_or_else(|| Last::new(order, now.clone())));
        let pen = now.0;
        last.change(change, now, |(next, before)| {
            live.write_all(&differences(&pen, next))?;
            write(live.data(), before);
            Ok(())
        })?;
        Ok(live.config().pen)
    }
}

/// `pen` as it was before a change. Only what can be asked for: the file could say anything.
fn as_it_was(pen: Pen, was: &Before) -> Pen {
    let settings = pen.settings().into_iter().map(|(key, now)| {
        let value = was.get(key).and_then(Value::as_str).filter(|v| is_right(key, v)).map_or(now, str::to_string);
        format!("{key} = {value}\n")
    });
    Config::parse(&settings.collect::<String>()).pen
}

/// `pen` with an option, where «more» and «less» count from `base`.
fn with_one(mut pen: Pen, base: Pen, option: &PenOption) -> Pen {
    let asked = base.with(std::slice::from_ref(option));
    match option {
        PenOption::Color(_) => pen.color = asked.color,
        PenOption::Width(_) => pen.width = asked.width,
        PenOption::Text(_) => pen.text = asked.text,
        PenOption::Seconds(_) => pen.seconds = asked.seconds,
        PenOption::Follows(_) => pen.follows = asked.follows,
    }
    pen
}

/// The settings of `next` that are not those of `now`.
fn differences(now: &Pen, next: &Pen) -> Vec<(&'static str, String)> {
    let was = now.settings();
    next.settings().into_iter().zip(was).filter(|(new, old)| new.1 != old.1).map(|(new, _)| new).collect()
}

fn is_right(key: &str, value: &str) -> bool {
    Config::parse(&format!("{key} = {value}")).unknown.is_empty()
}

fn read(data: &Path) -> Vec<Before> {
    let text = std::fs::read_to_string(data.join(BEFORE)).unwrap_or_default();
    let all: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    all.into_iter().filter_map(|v| if let Value::Object(one) = v { Some(one) } else { None }).collect()
}

/// If the disk does not take it, only the going back is lost.
fn write(data: &Path, before: &[Before]) {
    let from = before.len().saturating_sub(MOST);
    let _ = std::fs::write(data.join(BEFORE), json!(before[from..]).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::pen::Amount;

    /// What some words leave. They are read twice, while they are being said and when they end.
    fn after(mut kept: Kept, words: &[PenChange]) -> Kept {
        let mut last = Last::new(1, kept.clone());
        let twice = [(); 2].map(|()| {
            for change in words {
                let mut saved = None;
                last.change(change, kept.clone(), |next| {
                    saved = Some(next.clone());
                    Ok(())
                })
                .unwrap();
                kept = saved.unwrap();
            }
            kept.clone()
        });
        assert_eq!(twice[0], twice[1]);
        kept
    }

    /// «Always in green, and leave them for longer», and then «as they were»: the model goes back once for each thing that it changed.
    #[test]
    fn a_sentence_that_changed_two_things_goes_back_as_one_however_many_times_it_is_asked() {
        let (green, longer) = (PenOption::Color([25, 179, 91]), PenOption::Seconds(Amount::More));
        let usual = (Pen::default(), Vec::new());
        let thick = after(usual.clone(), &[PenChange::Set(vec![PenOption::Width(Amount::More)])]);
        for words in [vec![PenChange::Set(vec![green, longer])], vec![PenChange::Set(vec![green]), PenChange::Set(vec![longer])]] {
            let changed = after(thick.clone(), &words);
            assert_eq!((changed.0.color, changed.0.seconds, changed.0.width), ([25, 179, 91], 20.0, 5.5));
            assert_eq!(after(changed.clone(), &[PenChange::Undo(1)]), thick);
            assert_eq!(after(changed.clone(), &[PenChange::Undo(1), PenChange::Undo(2)]), thick);
            // Once more than that is what was said before it.
            assert_eq!(after(changed, &[PenChange::Undo(1), PenChange::Undo(2), PenChange::Undo(3)]), usual);
        }
    }
}
