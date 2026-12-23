//! What the window of the settings can change: this list and nothing else. Each value is looked at here, whoever sends it.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::state::LANGUAGES;
use super::{Panel, Wrong};
use crate::app::NoVoice;
use crate::companion::Companion;
use crate::core::memory::Change;
use crate::core::pen::Pen;
use crate::core::talk::TalkKey;
use crate::live::parts;
use crate::openai::key::Key;
use crate::openai::voice::connector;
use crate::openai::ws::WsError;

/// How long the answer waits for a change to be in place.
const SETTLE_MS: f64 = 3000.0;
const MOST_WORDS: usize = 100;
const WORD_CHARS: usize = 60;
const MOST_LANGUAGES: usize = 12;
const MOST_USD: f64 = 100_000.0;
const MOST_STEPS: u64 = 1000;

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
    wrong.message = wrong.message.replace("{why}", why);
    wrong
}

/// An amount as people write it: `7.50`, `7,50` or `7,50 $`.
fn dollars(value: &Value) -> Option<f64> {
    let written = value.as_str().map(|t| t.replace([' ', '\u{a0}', '$'], "").replace(',', "."));
    let amount = value.as_f64().or_else(|| written?.parse::<f64>().ok())?;
    (0.0..=MOST_USD).contains(&amount).then(|| (amount * 100.0).round() / 100.0)
}

/// The names, each one once, as they go in the file. A comma would be two of them and a `#` a comment; the transcription
/// does not take the others.
fn names(value: &Value) -> Result<String, Wrong> {
    let list = value.as_array().filter(|l| l.len() <= MOST_WORDS).ok_or_else(not_understood)?;
    let mut kept: Vec<&str> = Vec::new();
    for name in list {
        let name = text(name)?;
        if name.chars().count() > WORD_CHARS || name.contains([',', '#', '<', '>']) || name.chars().any(char::is_control) {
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
    /// While the app is acting, only the pause and closing the microphone: the model sees this window like any other, and what
    /// it reads on a page must not get it to raise its own limit or to listen. Neither with its last click, whose effect
    /// arrives when the task is over.
    pub(super) fn change(&self, what: &str, value: &Value) -> Result<Option<&'static str>, Wrong> {
        let quiets = what == "paused" || (what == "hands_free" && *value == json!(false));
        if !quiets && (self.shell.summary().busy || self.shell.has_just_acted()) {
            return Err(Wrong::say(409, "busy", "busy"));
        }
        let live = self.live()?;
        let keep = |key: &str, value: &str| live.keep(key, value).map_err(|e| failed("not_kept", &e));
        let write = |key: &str, value: &str| live.write(key, value).map_err(|e| failed("not_kept", &e));
        let mut said = None;
        match what {
            "paused" => self.shell.set_paused(is_on(value)?),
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
                let list = value.as_array().filter(|l| l.len() <= MOST_LANGUAGES).ok_or_else(not_understood)?;
                let codes: Vec<&str> = list.iter().map(text).collect::<Result<_, _>>()?;
                if codes.iter().any(|c| !LANGUAGES.contains(c) && !had.iter().any(|h| h == c)) {
                    return Err(not_understood());
                }
                keep("voice_languages", &if codes.is_empty() { "auto".to_string() } else { codes.join(", ") })?;
            }
            "words" => keep("words", &names(value)?)?,
            "mark_color" => {
                let color = Pen::parse_color(text(value)?).ok_or_else(not_understood)?;
                keep("mark_color", &Pen { color, ..Pen::default() }.color_word())?;
            }
            "mark_width" => {
                let width = value.as_f64().and_then(|w| Pen::parse_width(&w.to_string())).ok_or_else(not_understood)?;
                keep("mark_width", &width.to_string())?;
            }
            "memory" => {
                let on = is_on(value)?;
                keep("memory", yes(on))?;
                // Local control can have changed it only until the app is closed.
                self.memory.set_enabled(on);
            }
            "catalog" => {
                let on = is_on(value)?;
                if !self.memory.export()["catalog"].is_boolean() {
                    return Err(not_understood());
                }
                write("catalog", yes(on))?;
            }
            "forget_recipe" => {
                self.memory.remove(text(value)?);
            }
            "forget_fact" => {
                let change = Change::Fact { app: text(value)?.to_string(), text: String::new() };
                self.memory.apply(change, &HashSet::new(), "panel").map_err(|_| not_understood())?;
            }
            "forget_lesson" => {
                let lesson = text(value)?;
                let all = self.lessons.text();
                let left: Vec<&str> = all.lines().filter(|l| l.trim_start_matches("- ") != lesson).collect();
                self.lessons.rewrite(&left.join("\n"));
            }
            "forget_asked" => self.memory.conversation.clear(),
            "limit" => {
                let amount = dollars(value).ok_or_else(|| Wrong::say(400, "value", "limit_wrong"))?;
                keep("budget_usd", &amount.to_string())?;
            }
            "key" => said = Some(self.another_key(value.as_str().unwrap_or(""))?),
            "autostart" => (self.startup.set)(is_on(value)?).map_err(|e| failed("autostart_failed", &e))?,
            "pilot" => {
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
        self.shell.mend();
        live.wait(SETTLE_MS);
        Ok(said)
    }

    /// The value of `screens` with this one on or off. With all of them on it is `all`, also for the ones that are plugged in
    /// later; if not, the ones that are allowed and not connected now stay allowed.
    fn screens_with(&self, id: &str, seen: bool, before: &str) -> Result<String, Wrong> {
        let list = self.screens().as_array().cloned().unwrap_or_default();
        let ids: Vec<&str> = list.iter().filter_map(|s| s["id"].as_str()).collect();
        if !ids.contains(&id) || id.contains(',') {
            return Err(not_understood());
        }
        let on = |s: &&Value| if s["id"] == id { seen } else { s["seen"] == true };
        let mut allowed: Vec<&str> = list.iter().filter(on).filter_map(|s| s["id"].as_str()).collect();
        if allowed.is_empty() {
            return Err(Wrong::say(409, "last", "screens_last"));
        }
        if allowed.len() == ids.len() {
            return Ok("all".into());
        }
        let gone = |i: &&str| !i.is_empty() && !i.eq_ignore_ascii_case("all") && !ids.iter().any(|here| here.eq_ignore_ascii_case(i));
        allowed.extend(before.split(',').map(str::trim).filter(gone));
        Ok(allowed.join(", "))
    }

    /// Keeps another OpenAI key, if OpenAI does not say that it is wrong. Opening the transcription costs nothing.
    fn another_key(&self, text: &str) -> Result<&'static str, Wrong> {
        let written = text.trim();
        let plausible = (8..=400).contains(&written.len()) && written.bytes().all(|b| b.is_ascii_graphic());
        let key = Key::new(written).filter(|_| plausible).ok_or_else(|| Wrong::say(400, "value", "key_wrong"))?;
        let live = self.live()?;
        let connect = connector(key.clone(), live.api()).map_err(|e| failed("not_kept", &e))?;
        let said = match connect() {
            Ok(_) => "key_kept",
            Err(WsError::Status(401)) => return Err(Wrong::say(409, "key", "key_refused")),
            Err(_) => "key_unchecked",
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
        for (written, amount) in [(json!("10"), 10.0), (json!("7,50"), 7.5), (json!("$7.506"), 7.51), (json!(" 0 "), 0.0), (json!(3), 3.0)] {
            assert_eq!(dollars(&written), Some(amount), "{written}");
        }
        for wrong in [json!(""), json!("-1"), json!("ten"), json!("1e9"), json!("inf"), json!("NaN"), json!(null), json!(true), json!("1.000,50")] {
            assert_eq!(dollars(&wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_name_cannot_break_the_file_nor_the_transcription() {
        assert_eq!(names(&json!([" Ágora ", "Pixel", "ágora", "Café del Sur"])).unwrap(), "Ágora, Pixel, Café del Sur");
        assert_eq!(names(&json!([])).unwrap(), "");
        let long = "x".repeat(WORD_CHARS + 1);
        for wrong in ["a,b", "a#b", "<b>", "a\nb", "", long.as_str()] {
            assert!(names(&json!([wrong])).is_err(), "{wrong:?}");
        }
        assert!(names(&json!(vec!["x"; MOST_WORDS + 1])).is_err() && names(&json!("x")).is_err());
    }
}
