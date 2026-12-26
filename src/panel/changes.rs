//! What the window of the settings can change: this list and nothing else. Each value is looked at here, whoever sends it.

use std::collections::HashSet;
use std::io::ErrorKind;

use serde_json::{Value, json};

use super::state::{LANGUAGES, RECIPES, fact_id};
use super::{Panel, Wrong};
use crate::app::NoVoice;
use crate::companion::Companion;
use crate::core::clock::sleep_ms;
use crate::core::files::replace;
use crate::core::memory::Change;
use crate::core::pen::Pen;
use crate::core::screens::{Listed, Monitor, Seen};
use crate::core::talk::TalkKey;
use crate::live::parts;
use crate::locale::ui;
use crate::openai::key::Key;
use crate::openai::voice::{connector, takes_the_key};
use crate::openai::ws::WsError;
use crate::phone;

const MOST_WORDS: usize = 100;
const WORD_CHARS: usize = 60;
const MOST_LANGUAGES: usize = 12;
const MOST_USD: f64 = 100_000.0;
const MOST_STEPS: u64 = 1000;
/// The changes that can fix what does not work. After any other one it still does not, and it is still said.
const MENDS: [&str; 5] = ["paused", "key", "limit", "steps", "screen"];

fn not_understood() -> Wrong {
    Wrong::say(400, "value", "not_understood")
}

fn is_on(value: &Value) -> Result<bool, Wrong> {
    value.as_bool().ok_or_else(not_understood)
}

fn text(value: &Value) -> Result<&str, Wrong> {
    value.as_str().map(str::trim).filter(|v| !v.is_empty()).ok_or_else(not_understood)
}

fn yes(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

/// The file could not be written, or the system did not let it.
fn failed(text: &str, why: &str) -> Wrong {
    let mut wrong = Wrong::say(500, "failed", text);
    wrong.message = wrong.message.replace("{why}", &ui().diagnostic(why));
    wrong
}

/// It only says that something is forgotten if it is gone from the disk too: if not, it would be back the next time.
fn forgets(is_gone: bool) -> Result<(), Wrong> {
    if is_gone { Ok(()) } else { Err(Wrong::say(500, "failed", "failed")) }
}

/// An amount as people write it: `7.50`, `7,50` or `7,50 $`. In some places `1.000` is a thousand and in others it is one:
/// with money there is no guessing, so it is not understood. Neither is what would end up as 0, which is no limit at all.
fn dollars(value: &Value) -> Option<f64> {
    let amount = match value.as_str() {
        Some(written) => {
            let written = written.replace([' ', '\u{a0}', '\u{202f}', '$'], "").replace(',', ".");
            written.split_once('.').is_none_or(|(_, cents)| cents.len() <= 2).then(|| written.parse::<f64>().ok())??
        }
        None => value.as_f64()?,
    };
    let kept = (amount * 100.0).round().abs() / 100.0;
    ((0.0..=MOST_USD).contains(&amount) && (kept > 0.0 || amount == 0.0)).then_some(kept)
}

/// A list with one more, or one less, than the one there is. That one can be longer, and have things that are not taken
/// here, if somebody wrote it by hand: it can always get shorter.
fn list(value: &Value, had: usize, most: usize) -> Result<Vec<&str>, Wrong> {
    let list = value.as_array().filter(|l| l.len() <= most.max(had)).ok_or_else(not_understood)?;
    list.iter().map(text).collect()
}

/// The names, each one once, as they go in the file. A comma would be two of them and a `#` a comment; the transcription
/// does not take the others.
fn names(value: &Value, had: &[String]) -> Result<String, Wrong> {
    let mut kept: Vec<&str> = Vec::new();
    for name in list(value, had.len(), MOST_WORDS)? {
        let is_new = !had.iter().any(|h| h == name);
        if is_new && (name.chars().count() > WORD_CHARS || name.contains([',', '#', '<', '>']) || name.chars().any(char::is_control)) {
            return Err(Wrong::say(400, "value", "word_wrong"));
        }
        if !kept.iter().any(|k| k.to_lowercase() == name.to_lowercase()) {
            kept.push(name);
        }
    }
    Ok(kept.join(", "))
}

impl Panel {
    /// Changes one thing and waits until it is in place. It answers with a text to say, if there is something to say.
    ///
    /// While the app is acting, only the pause, to stop it and closing the microphone: the model sees this window like any other, and what
    /// it reads on a page must not get it to raise its own limit or to listen. Neither with its last click, whose effect
    /// arrives when the task is over.
    pub(super) fn change(&self, what: &str, value: &Value) -> Result<Option<&'static str>, Wrong> {
        let quiets = ["paused", "stop"].contains(&what) || (what == "hands_free" && *value == json!(false));
        if !quiets && (self.shell.summary().busy || self.shell.has_just_acted()) {
            return Err(Wrong::say(409, "busy", "busy"));
        }
        let live = self.live()?;
        let keep = |key: &str, value: &str| live.keep(key, value).map_err(|e| failed("not_kept", &e));
        let write = |key: &str, value: &str| live.write(key, value).map_err(|e| failed("not_kept", &e));
        let mut said = None;
        match what {
            "paused" => self.shell.set_paused(is_on(value)?),
            "stop" => self.shell.stop_task(),
            "hands_free" => {
                let on = is_on(value)?;
                match live.no_voice().filter(|_| on) {
                    Some(NoVoice::NoKey) => return Err(Wrong::say(409, "voice", "key_none")),
                    Some(NoVoice::Simulated) => return Err(Wrong::say(409, "voice", "simulated_about")),
                    None => self.shell.set_hands_free(on),
                }
            }
            "talk_key" => {
                let word = text(value)?;
                let key = TalkKey::choices().into_iter().find(|k| k.word() == word).ok_or_else(not_understood)?;
                if key != live.config().talk_key && !live.is_free(key) {
                    return Err(Wrong::say(409, "taken", "talk_key_taken"));
                }
                keep("talk_key", &key.word())?;
            }
            "voice_languages" => {
                let config = live.config();
                let had = parts::spoken(&config);
                let codes = list(value, had.len(), MOST_LANGUAGES)?;
                if codes.iter().any(|c| !LANGUAGES.contains(c) && !had.iter().any(|h| h == c)) {
                    return Err(not_understood());
                }
                keep("voice_languages", &if codes.is_empty() { "auto".to_string() } else { codes.join(", ") })?;
            }
            "words" => keep("words", &names(value, &live.config().words)?)?,
            // On a computer it is for the file: there they are other names.
            "blocked_apps" if phone::is_here() => {
                keep("blocked_apps", &names(value, &live.config().blocked_apps)?)?;
                phone::off_limits_changed();
            }
            "mark_color" => {
                let color = Pen::parse_color(text(value)?).ok_or_else(not_understood)?;
                keep("mark_color", &Pen { color, ..Pen::default() }.color_word())?;
            }
            "mark_width" => {
                let width = value.as_f64().and_then(|w| Pen::parse_width(&w.to_string())).ok_or_else(not_understood)?;
                keep("mark_width", &width.to_string())?;
            }
            "mark_follow" => keep("mark_follow", yes(is_on(value)?))?,
            "memory" => {
                let on = is_on(value)?;
                keep("memory", yes(on))?;
                // Local control can have changed it only until the app is closed. Turned off, what was asked leaves the disk now.
                self.memory.start(on);
            }
            "catalog" => {
                let on = is_on(value)?;
                if !self.memory.export()["catalog"].is_boolean() {
                    return Err(not_understood());
                }
                write("catalog", yes(on))?;
            }
            // What the disk does not let go stays in the list too, and what is being learned now does not bring it back.
            "forget_recipe" => {
                let id = text(value)?;
                self.can_write()?;
                live.learn_no_more();
                self.memory.remove(id);
                self.leave_out("recipes", &|r| r["id"] == id)?;
            }
            "forget_fact" => {
                let id = text(value)?;
                self.can_write()?;
                live.learn_no_more();
                self.forget_the_only_one(id);
                self.leave_out("app_facts", &|f| fact_id(f) == id)?;
            }
            "forget_lesson" => forgets(self.lessons.forget(text(value)?))?,
            "forget_asked" => {
                self.lessons.context.forget();
                forgets(live.forget_asked())?;
            }
            "limit" => {
                let amount = dollars(value).ok_or_else(|| Wrong::say(400, "value", "limit_wrong"))?;
                keep("budget_usd", &amount.to_string())?;
            }
            "key" => said = Some(self.another_key(value.as_str().unwrap_or(""))?),
            "autostart" => (self.startup.set)(is_on(value)?).map_err(|e| failed("autostart_failed", &e))?,
            "drop" => {
                let word = text(value)?;
                let as_it_is = [Companion::Moving, Companion::Still, Companion::Hidden].into_iter().find(|c| c.word() == word);
                keep("companion", as_it_is.ok_or_else(not_understood)?.word())?;
            }
            "cursor" => {
                let on = is_on(value)?;
                self.shell.summary().cursor.ok_or_else(not_understood)?;
                keep("cursor", yes(on))?;
            }
            "steps" => {
                let steps = value.as_u64().filter(|n| *n <= MOST_STEPS).ok_or_else(not_understood)?;
                keep("max_steps", &steps.to_string())?;
            }
            "language" => {
                let word = text(value)?;
                if !["auto", "en", "es"].contains(&word) {
                    return Err(not_understood());
                }
                keep("language", word)?;
            }
            "screen" => {
                let (id, seen) = (text(&value["id"])?, is_on(&value["seen"])?);
                // Somebody can have left another one out in the file since the window was opened.
                live.reload();
                write("screens", &self.screens_with(id, seen, live.raw("screens").as_deref().unwrap_or("all"))?)?;
            }
            "open_on" => {
                let place = text(value)?;
                let is_a_screen = || self.screens().as_array().is_some_and(|l| l.iter().any(|s| s["id"] == place));
                if !["usual", "pointer"].contains(&place) && !is_a_screen() {
                    return Err(not_understood());
                }
                write("open_on", place)?;
            }
            _ => return Err(Wrong::say(400, "what", "not_understood")),
        }
        self.log.write("panel_change", json!({"what": what}));
        if MENDS.contains(&what) {
            self.shell.mend();
        }
        if !live.is_in_place() {
            return Err(Wrong::say(504, "timeout", "not_yet"));
        }
        Ok(said)
    }

    /// Whether the disk takes now a file like the one of what is learned: the memory does not say when it could not write it.
    fn can_write(&self) -> Result<(), Wrong> {
        let path = self.live()?.data().join(RECIPES);
        let mut is_written = false;
        let _ = replace(&path, &std::fs::read(&path).unwrap_or_default(), |_| {
            is_written = true;
            // It was only to see.
            Err(ErrorKind::Interrupted.into())
        });
        forgets(is_written)
    }

    /// The memory forgets by itself all that it knows of a program, with nothing that it learns meanwhile in the way: when it is
    /// only this. If there is more, of another system or written by hand, it is taken out of the file.
    fn forget_the_only_one(&self, id: &str) {
        let known = self.memory.export();
        let name = |fact: &Value| fact["app"].as_str().unwrap_or("").to_lowercase();
        let facts = known["app_facts"].as_array().map(Vec::as_slice).unwrap_or_default();
        if let Some(app) = facts.iter().find(|f| fact_id(f) == id).map(name)
            && facts.iter().filter(|f| name(f) == app).count() == 1
        {
            let _ = self.memory.apply(Change::Fact { app, text: String::new() }, &HashSet::new(), "panel");
        }
    }

    /// Takes something out of the file of what is learned, if it is there. The app reads it again, as when somebody changes it
    /// by hand.
    fn leave_out(&self, list: &str, is_it: &dyn Fn(&Value) -> bool) -> Result<(), Wrong> {
        let path = self.live()?.data().join(RECIPES);
        let is_known = || self.memory.export()[list].as_array().is_some_and(|items| items.iter().any(is_it));
        let leave_out = || -> std::io::Result<()> {
            let there = std::fs::read_to_string(&path)?;
            let mut all: Value = serde_json::from_str(&there)?;
            let Some(items) = all.get_mut(list).and_then(Value::as_array_mut) else { return Ok(()) };
            let had = items.len();
            items.retain(|item| !is_it(item));
            if items.len() == had && !is_known() {
                return Ok(());
            }
            replace(&path, serde_json::to_string_pretty(&all)?.as_bytes(), |file| {
                file.sync_all()?;
                // What the app has learned meanwhile must not be lost.
                if std::fs::read_to_string(&path)? == there { Ok(()) } else { Err(ErrorKind::Interrupted.into()) }
            })
        };
        // What the app learns at this same moment gets in the way, or brings it back.
        for _ in 0..20 {
            match leave_out() {
                Ok(()) if !is_known() => return Ok(()),
                // It knows that the file is another by its date, and two writes in a row can have the same one.
                Ok(()) => sleep_ms(20.0),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        forgets(!path.exists() && !is_known())
    }

    /// The value of `screens` with this one on or off. One that was left out stays out while it is not connected: nobody has
    /// allowed it.
    fn screens_with(&self, id: &str, seen: bool, before: &str) -> Result<String, Wrong> {
        let list = self.screens().as_array().cloned().unwrap_or_default();
        if !list.iter().any(|s| s["id"] == id) || id.contains(',') {
            return Err(not_understood());
        }
        if !list.iter().any(|s| if s["id"] == id { seen } else { s["seen"] == true }) {
            return Err(Wrong::say(409, "last", "screens_last"));
        }
        let word = |v: &Value| v.as_str().unwrap_or("").to_string();
        let one = |s: &Value| Monitor { id: word(&s["id"]), name: word(&s["model"]), ..Monitor::default() };
        let there: Vec<_> = list.iter().map(|s| Listed { monitor: one(s), is_seen: s["seen"] == true, ..Listed::default() }).collect();
        let before = Seen::parse(before);
        let after = if seen { before.allowing(id, &there) } else { Some(before.with(id, false)) };
        Ok(after.ok_or_else(|| Wrong::say(409, "failed", "failed"))?.text())
    }

    /// Keeps another OpenAI key, if OpenAI does not say that it is wrong. Opening the transcription costs nothing.
    fn another_key(&self, text: &str) -> Result<&'static str, Wrong> {
        let written = text.trim();
        let plausible = (8..=400).contains(&written.len()) && written.bytes().all(|b| b.is_ascii_graphic());
        let key = Key::new(written).filter(|_| plausible).ok_or_else(|| Wrong::say(400, "value", "key_wrong"))?;
        let live = self.live()?;
        let connect = connector(key.clone(), live.api()).map_err(|e| failed("not_kept", &e))?;
        let takes = match connect() {
            Ok(openai) => takes_the_key(&openai),
            Err(WsError::Status(401)) => Some(false),
            Err(_) => None,
        };
        let said = match takes {
            Some(true) => "key_kept",
            Some(false) => return Err(Wrong::say(409, "key", "key_refused")),
            None => "key_unchecked",
        };
        live.set_key(key).map_err(|e| failed("not_kept", &e))?;
        Ok(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_understood_as_people_write_them() {
        for (written, amount) in [("10", 10.0), ("7,50", 7.5), ("$7.5", 7.5), (" 0 ", 0.0), ("0,00", 0.0), ("1 000 $", 1000.0), (".25", 0.25)] {
            assert_eq!(dollars(&json!(written)), Some(amount), "{written}");
        }
        assert_eq!((dollars(&json!(3)), dollars(&json!(7.506))), (Some(3.0), Some(7.51)));
        for wrong in ["", "-1", "ten", "1e9", "inf", "NaN", "1.000", "1,000", "1.000,50", "0.004"] {
            assert_eq!(dollars(&json!(wrong)), None, "{wrong}");
        }
        for wrong in [json!(null), json!(true), json!(0.004)] {
            assert_eq!(dollars(&wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_name_cannot_break_the_file_nor_the_transcription() {
        assert_eq!(names(&json!([" Ágora ", "Pixel", "ágora", "Café del Sur"]), &[]).unwrap(), "Ágora, Pixel, Café del Sur");
        assert_eq!(names(&json!([]), &[]).unwrap(), "");
        let long = "x".repeat(WORD_CHARS + 1);
        for wrong in ["a,b", "a#b", "<b>", "a\nb", "", long.as_str()] {
            assert!(names(&json!([wrong]), &[]).is_err(), "{wrong:?}");
        }
        assert!(names(&json!(vec!["x"; MOST_WORDS + 1]), &[]).is_err() && names(&json!("x"), &[]).is_err());
    }

    /// What somebody wrote by hand stays as it is while the rest changes.
    #[test]
    fn a_list_written_by_hand_can_still_change() {
        let had: Vec<String> = std::iter::once("C<T>".to_string()).chain((1..MOST_WORDS + 5).map(|n| format!("name {n}"))).collect();
        assert!(names(&json!(had[..had.len() - 1]), &had).unwrap().starts_with("C<T>, name 1, "));
        let more: Vec<&str> = had.iter().map(String::as_str).chain(["Pixel"]).collect();
        assert!(names(&json!(more), &had).is_err());
        assert!(names(&json!(["C<T>", "D<T>"]), &had).is_err());
    }
}
