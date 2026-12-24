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
    /// The words that the last change came from, and how things were drawn before them.
    last: Mutex<Option<(u64, Pen)>>,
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
        if *change == PenChange::Undo {
            let mut before = read(live.data());
            let Some(was) = before.pop() else { return Err("nothing has been changed, there is nothing to go back to".into()) };
            // Only what can be asked for: the file could say anything.
            let known: Vec<&str> = now.settings().iter().map(|(key, _)| *key).collect();
            let settings: Vec<(&str, String)> =
                known.iter().filter_map(|key| was.get(*key)?.as_str().map(|v| (*key, v.to_string()))).filter(|(k, v)| is_right(k, v)).collect();
            live.write_all(&settings)?;
            write(live.data(), &before);
            *last = None;
            return Ok(live.config().pen);
        }
        // What the same words change counts as one: said while they are still talking, «thicker» can come twice.
        let base = last.filter(|(from, _)| *from == order).map_or(now, |(_, pen)| pen);
        let next = match change {
            PenChange::Set(options) => options.iter().fold(now, |pen, option| with_one(pen, base, option)),
            _ => Pen::default(),
        };
        let changed = differences(&now, &next);
        if changed.is_empty() {
            return Ok(now);
        }
        live.write_all(&changed)?;
        let mut before = read(live.data());
        let mut was = if last.is_some_and(|(from, _)| from == order) { before.pop().unwrap_or_default() } else { Map::new() };
        for (key, value) in differences(&next, &base) {
            was.entry(key).or_insert(json!(value));
        }
        // Back to how it was with the same words: there is nothing to undo.
        if !was.is_empty() {
            before.push(was);
        }
        write(live.data(), &before);
        *last = Some((order, base));
        Ok(live.config().pen)
    }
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

fn read(data: &Path) -> Vec<Map<String, Value>> {
    let text = std::fs::read_to_string(data.join(BEFORE)).unwrap_or_default();
    let all: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    all.into_iter().filter_map(|v| if let Value::Object(one) = v { Some(one) } else { None }).collect()
}

/// If the disk does not take it, only the going back is lost.
fn write(data: &Path, before: &[Map<String, Value>]) {
    let from = before.len().saturating_sub(MOST);
    let _ = std::fs::write(data.join(BEFORE), json!(before[from..]).to_string());
}
