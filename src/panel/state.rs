//! What the window of the settings shows. The OpenAI key is not here: only whether there is one.

use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

use super::{Panel, Wrong};
use crate::app::{NoVoice, TURN_CHOICES};
use crate::core::pen;
use crate::core::talk::TalkKey;
use crate::live::{ASKED, Live, parts};
use crate::locale::ui;
use crate::openai::key::Key;

/// The languages that the transcription knows, as ISO 639-1 codes. The page gives them their name.
pub const LANGUAGES: [&str; 57] = [
    "af", "ar", "az", "be", "bg", "bs", "ca", "cs", "cy", "da", "de", "el", "en", "es", "et", "fa", "fi", "fr", "gl", "he", "hi", "hr",
    "hu", "hy", "id", "is", "it", "ja", "kk", "kn", "ko", "lt", "lv", "mi", "mk", "mr", "ms", "ne", "nl", "no", "pl", "pt", "ro", "ru",
    "sk", "sl", "sr", "sv", "sw", "ta", "th", "tl", "tr", "uk", "ur", "vi", "zh",
];

pub(super) const RECIPES: &str = "recipes.json";
/// The files of what is learned and asked. When one changes, the page asks for the list again.
const LEARNED: [&str; 4] = [RECIPES, "catalog.json", "lessons.md", ASKED];

/// What tells one thing it knows of a program from the others: of the same program there can be several, of another system or
/// written by hand.
pub(super) fn fact_id(fact: &Value) -> String {
    json!(["app", "system", "text"].map(|key| fact[key].as_str().unwrap_or(""))).to_string()
}

impl Panel {
    /// The settings while the app runs. There is none only while it opens or closes.
    pub(super) fn live(&self) -> Result<std::sync::Arc<Live>, Wrong> {
        self.shell.live().filter(|_| !self.shell.is_quitting()).ok_or_else(|| (503, "closing").into())
    }

    /// All that the page shows, except the lists. `now` is the number to wait with for what comes next.
    pub(super) fn state(&self, window: u64, now: u64) -> Result<Value, Wrong> {
        let live = self.live()?;
        let (config, lang, app) = (live.config(), ui(), self.shell.summary());
        let key = match live.no_voice() {
            Some(NoVoice::Simulated) => "test",
            Some(NoVoice::NoKey) => "none",
            None if Key::env_wins() => "env",
            None => "kept",
        };
        let offered = TalkKey::choices().into_iter().map(|k| json!([k.word(), lang.talk_key(k.label())]));
        let own = Some(config.max_turns).filter(|t| !TURN_CHOICES.contains(t));
        let steps = TURN_CHOICES.into_iter().chain(own).map(|t| json!([t, lang.turn_option(t)]));
        let mut all = json!({
            "now": now,
            "old": self.door.is_old(window),
            "lang": lang.code(),
            "version": env!("CARGO_PKG_VERSION"),
            "app": {
                "title": app.title,
                "light": app.gate.word(),
                "trouble": app.trouble,
                "busy": app.busy,
                "stops": app.stops,
                "paused": app.paused,
            },
            // Whether all that has been asked for is in place.
            "settled": live.wait(0.0),
            "key": {"is": key, "sealed": cfg!(windows)},
            "voice": {
                "key": config.talk_key.word(),
                "key_name": lang.talk_key(config.talk_key.label()),
                "keys": offered.collect::<Vec<_>>(),
                "hands_free": app.hands_free,
                "auto": config.voice_languages.trim().is_empty() || config.voice_languages.trim() == "auto",
                "languages": parts::spoken(&config),
                "all_languages": LANGUAGES[..],
                "words": config.words,
            },
            "pen": {
                "color": config.pen.color_word(),
                "rgb": pen::hex(config.pen.color),
                "width": config.pen.width,
                "follows": config.pen.follows,
                "colors": pen::COLORS.map(|(name, color)| json!([name, pen::hex(color)])),
            },
            "memory": {"on": self.memory.is_enabled(), "mark": mark(&live)},
            "spending": {"total": live.spent(), "limit": config.cap_usd},
            "general": {
                "autostart": (self.startup.is_on)(),
                "by_hand": (self.startup.by_hand)(),
                "drop": config.companion.word(),
                "cursor": app.cursor,
                "steps": config.max_turns,
                "steps_choices": steps.collect::<Vec<_>>(),
                "language": config.language,
                "language_env": crate::locale::env_wins(),
            },
            "open_on": live.raw("open_on").filter(|v| !v.is_empty()).unwrap_or_else(|| "usual".into()),
        });
        if crate::phone::is_here() {
            all["blocked_apps"] = json!(config.blocked_apps);
        }
        Ok(all)
    }

    /// What it has learned and how much it remembers of what was asked. With names for people, not for the model.
    pub(super) fn learned(&self) -> Value {
        let all = self.memory.export();
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        let list = |key: &str| all[key].as_array().cloned().unwrap_or_default();
        let recipes: Vec<Value> = list("recipes")
            .iter()
            .map(|r| {
                // What the user said, in their language, says it better than the summary for the model.
                let name = [text(&r["said"]), text(&r["when"])].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
                json!({"id": r["id"], "name": name, "app": r["app"], "factory": r["origin"] == "factory"})
            })
            .collect();
        let facts: Vec<Value> = list("app_facts").iter().map(|f| json!({"id": fact_id(f), "app": f["app"], "text": f["text"]})).collect();
        let lessons: Vec<String> = self.lessons.text().lines().map(|l| l.strip_prefix("- ").unwrap_or(l).to_string()).collect();
        json!({
            "recipes": recipes,
            "facts": facts,
            "lessons": lessons,
            "asked": self.memory.conversation.export().as_array().map_or(0, Vec::len),
            // Whether the ones that came with the app are in use. Null in a version without them.
            "catalog": all["catalog"],
        })
    }

    /// The screens of the computer, as local control lists them. Null if it cannot say.
    pub(super) fn screens(&self) -> Value {
        let (port, token) = &self.control;
        let Some(list) = crate::ctl::ask(*port, token, "/screens").ok().and_then(|v| v["screens"].as_array().cloned()) else {
            return Value::Null;
        };
        let lang = ui();
        let shown = list.iter().map(|s| {
            let number = |key: &str| s[key].as_f64().unwrap_or(0.0);
            // Windows places the screens in real pixels; the others, in the ones of the desktop.
            let scale = if cfg!(windows) { 1.0 } else { Some(number("scale")).filter(|v| *v > 0.0).unwrap_or(1.0) };
            let (width, height) = (number("width"), number("height"));
            json!({
                "id": s["id"],
                "name": lang.place(s["place"].as_str().unwrap_or("")).or_else(|| s["name"].as_str().map(str::to_string)),
                "model": s["name"],
                "pixels": [width, height],
                "at": [number("x"), number("y"), width / scale, height / scale],
                "pointer": s["pointer"] == true,
                "seen": s["seen"] != false,
            })
        });
        shown.collect()
    }
}

/// Something that changes when what is learned or asked does: when each file was last written.
fn mark(live: &Live) -> String {
    let written = |name: &str| {
        let at = std::fs::metadata(live.data().join(name)).and_then(|m| m.modified()).ok()?;
        at.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis())
    };
    LEARNED.map(|name| written(name).unwrap_or(0).to_string()).join(".")
}
