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
    /// How it was after each time that they went back.
    backs: Vec<Kept>,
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
        let now = live.config().pen;
        let known = last.take().filter(|l| l.order == order);
        let last = last.insert(known.unwrap_or_else(|| Last { order, from: (now, read(live.data())), backs: Vec::new() }));
        let (from, before) = &last.from;
        let set = |next: Pen| {
            // What the same words change is undone together, and what ends as it was leaves nothing to undo.
            let was: Before = differences(&next, from).into_iter().map(|(key, value)| (key.into(), json!(value))).collect();
            let before = before.iter().cloned().chain((!was.is_empty()).then_some(was)).collect();
            (next, before)
        };
        let next = match change {
            PenChange::Set(options) => set(options.iter().fold(now, |pen, option| with_one(pen, *from, option))),
            PenChange::Usual => set(Pen::default()),
            PenChange::Undo(times) => match last.backs.get(times - 1) {
                Some(kept) => kept.clone(),
                None => {
                    let mut before = read(live.data());
                    let was = before.pop().ok_or("nothing has been changed, there is nothing to go back to")?;
                    (as_it_was(now, &was), before)
                }
            },
        };
        live.write_all(&differences(&now, &next.0))?;
        write(live.data(), &next.1);
        if let PenChange::Undo(times) = change {
            if last.backs.len() < *times {
                last.backs.push(next.clone());
            }
            last.from = next;
        }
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
