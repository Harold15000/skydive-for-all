//! The settings while the app runs. Whatever changes them (the panel, the menu of the capsule, the file by hand, the
//! pause) ends here: one thread compares how the parts of the app are with how they have to be, and changes only the
//! ones that differ. With nothing to change it sleeps, and costs nothing.

pub mod parts;
mod pen;
pub mod switch;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, TryLockError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use crate::app::{NoVoice, Shell};
use crate::companion::Companion;
use crate::config::{self, Config};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::model::ModelError;
use crate::core::talk::TalkKey;
#[cfg(target_os = "ios")]
use crate::ios::key as store;
#[cfg(target_os = "linux")]
use crate::linux::key as store;
use crate::locale;
#[cfg(target_os = "macos")]
use crate::mac::key as store;
use crate::openai::key::Key;
use crate::openai::spend::Spend;
use crate::run::{Run, VoiceParts};
#[cfg(windows)]
use crate::win::key as store;
use switch::{Behind, Switch};

/// How long an answer waits for a change to be in place: less than whoever asks waits for the answer. The tests make it wait
/// the whole time.
const SETTLE_MS: f64 = if cfg!(test) { 3000.0 } else { 8000.0 };

/// The file with what the user has asked, in the data folder.
pub const ASKED: &str = "conversation.json";

/// The talk key, if there is one, and whether the focused app does not see it.
pub type Talk = Option<(TalkKey, bool)>;

/// How the parts that a system puts in are made or changed.
pub struct System {
    pub model: Box<dyn Fn(&Config, Option<&Key>) -> Result<Arc<dyn Behind>, String> + Send + Sync>,
    pub voice: Box<dyn Fn(&Config, Option<&Key>) -> Result<Option<VoiceParts>, String> + Send + Sync>,
    pub talk_key: Box<dyn Fn(Talk) + Send + Sync>,
    /// Whether the app would hear that talk key: the desktop may have it for something else.
    pub is_free: Box<dyn Fn(TalkKey) -> bool + Send + Sync>,
    /// The languages the user speaks are others.
    pub languages: Box<dyn Fn(Vec<String>) + Send + Sync>,
}

pub struct Setup {
    pub data: PathBuf,
    /// The settings and the key the app has started with.
    pub config: Config,
    pub key: Option<Key>,
    pub shell: Arc<Shell>,
    pub run: Arc<Run>,
    pub switch: Arc<Switch>,
    pub spend: Arc<Spend>,
    pub memory: Arc<Memory>,
    pub log: Log,
    pub system: System,
}

/// How the parts of the app have to be.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    language: String,
    cap: f64,
    turns: usize,
    companion: Companion,
    cursor: bool,
    memory: bool,
    spoken: Vec<String>,
    no_voice: Option<NoVoice>,
    key_label: &'static str,
    /// How many times the OpenAI key has changed.
    keys: u64,
    /// On hold there is none of the three: nothing listens, nothing is connected, and the talk key is a normal key.
    model: Option<u64>,
    voice: Option<Voice>,
    talk: Talk,
}

/// What a voice is made of. The key is not here, only how many times it has changed.
#[derive(Clone, Debug, PartialEq)]
struct Voice {
    key: u64,
    languages: Vec<String>,
    words: Vec<String>,
    ear: bool,
}

struct State {
    config: Arc<Config>,
    /// The text of the file those settings came from: it can have some that this version does not know.
    text: String,
    key: Option<Key>,
    /// How many times the key has changed.
    keys: u64,
    /// How many times something has been asked for, and up to which one everything is in place.
    asked: u64,
    done: u64,
    closed: bool,
}

pub struct Live {
    settings: PathBuf,
    /// Where what is learned and asked is kept: with a phone, apart from what is of the computer.
    data: PathBuf,
    shell: Arc<Shell>,
    run: Arc<Run>,
    switch: Arc<Switch>,
    spend: Arc<Spend>,
    memory: Arc<Memory>,
    log: Log,
    system: System,
    /// What the model was at the start: the settings of the model need a restart, and a pause is not one.
    first: Config,
    state: Mutex<State>,
    asked: Condvar,
    done: Condvar,
    /// Only one change at a time, from the file to the memory.
    changing: Mutex<()>,
    thread: Mutex<Option<JoinHandle<()>>>,
    panel: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// What was asked leaves the disk, of the computer and of a phone. False if any of it can still be there: if it cannot be deleted, or if there is
/// not even the folder where it has to be.
fn leaves_the_disk(settings: &Path) -> bool {
    let is_there = |file: &PathBuf| std::fs::remove_file(file).is_err_and(|e| e.kind() != ErrorKind::NotFound);
    // Both, whatever happens with the first one.
    let left = crate::phone::asked(settings).iter().filter(|file| is_there(file)).count();
    left == 0 && settings.is_dir()
}

impl Live {
    /// From here on the settings can change. The app has already started with the ones of `setup`.
    pub fn start(setup: Setup) -> Result<Arc<Live>, String> {
        let data = crate::phone::folder(&setup.data)?;
        Live::start_with(setup, data)
    }

    fn start_with(setup: Setup, data: PathBuf) -> Result<Arc<Live>, String> {
        let Setup { data: settings, config, key, shell, run, switch, spend, memory, log, system } = setup;
        let text = config::read_text(&settings).ok().flatten().unwrap_or_default();
        let now = Arc::new(config.clone());
        config::set_current(now.clone());
        if !config.memory {
            // The memory only has what was asked of what is driven now.
            leaves_the_disk(&settings);
        }
        let live = Arc::new(Live {
            settings,
            data,
            shell: shell.clone(),
            run,
            switch,
            spend,
            memory,
            log,
            system,
            first: config,
            state: Mutex::new(State { config: now, text, key, keys: 0, asked: 0, done: 0, closed: false }),
            asked: Condvar::new(),
            done: Condvar::new(),
            changing: Mutex::new(()),
            thread: Mutex::new(None),
            panel: OnceLock::new(),
        });
        let memory = live.memory.clone();
        live.switch.learn_while(Box::new(move || memory.is_enabled()));
        let was = live.wanted(&live.lock(), false);
        let me = live.clone();
        let thread = std::thread::Builder::new()
            .name("settings".into())
            .spawn(move || me.work(was))
            .map_err(|e| format!("settings: {e}"))?;
        *live.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
        live.run.marks.set_keeper(Arc::new(pen::Keeper::new(&live)));
        live.run.marks.set_pen(live.config().pen, now_ms());
        shell.connect(&live);
        if shell.is_paused() {
            // The user did not wait for the app to finish starting.
            live.settle();
        }
        Ok(live)
    }

    /// Nothing more goes out to OpenAI from this moment, or it can again. The rest is for `settle`.
    pub fn hold(&self, on: bool) {
        self.switch.hold(on);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The settings of now.
    pub fn config(&self) -> Arc<Config> {
        self.lock().config.clone()
    }

    /// A value of the file as it is written, also of a setting this version does not know.
    pub fn raw(&self, key: &str) -> Option<String> {
        config::raw(&self.lock().text, key)
    }

    pub fn has_key(&self) -> bool {
        self.lock().key.is_some()
    }

    /// Why there is no voice; None if there is.
    pub fn no_voice(&self) -> Option<NoVoice> {
        let s = self.lock();
        parts::no_voice(&self.with_first_model(&s.config), s.key.as_ref())
    }

    pub fn is_free(&self, key: TalkKey) -> bool {
        (self.system.is_free)(key)
    }

    /// What it has spent on OpenAI, in dollars.
    pub fn spent(&self) -> f64 {
        self.spend.total()
    }

    pub fn may_spend(&self) -> Result<(), ModelError> {
        self.spend.allow()
    }

    /// The folder of what is learned and asked.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// The folder of the settings.
    pub fn settings(&self) -> &Path {
        &self.settings
    }

    /// Where the OpenAI that is in use answers.
    pub fn api(&self) -> &str {
        &self.first.base_url
    }

    /// Something of what decides how the app has to be has changed.
    pub fn settle(&self) {
        self.lock().asked += 1;
        self.asked.notify_all();
    }

    /// Waits until all that has been asked for is in place, before answering whoever asked. False if something still is not.
    pub fn is_in_place(&self) -> bool {
        self.wait(SETTLE_MS)
    }

    /// The same, `ms` at most.
    pub fn wait(&self, ms: f64) -> bool {
        let until = now_ms() + ms;
        let mut s = self.lock();
        let asked = s.asked;
        while s.done < asked && !s.closed {
            let left = until - now_ms();
            if left <= 0.0 {
                return false;
            }
            s = self.done.wait_timeout(s, Duration::from_millis(left.ceil() as u64)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
        s.done >= asked
    }

    /// Changes a setting, in the file and in the app. If it does not understand it, nothing changes.
    pub fn keep(&self, key: &str, value: &str) -> Result<(), String> {
        if !Config::parse(&format!("{key} = {value}")).unknown.is_empty() {
            return Err(format!("{key}: that value is not understood"));
        }
        self.write(key, value)
    }

    /// The same for one that this version may not know: whoever calls has looked at the value.
    pub fn write(&self, key: &str, value: &str) -> Result<(), String> {
        self.write_all(&[(key, value.to_string())])
    }

    /// Several of them, which come in together or not at all.
    fn write_all(&self, settings: &[(&str, String)]) -> Result<(), String> {
        if settings.is_empty() {
            return Ok(());
        }
        let _changing = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        let text = Config::remember_all(&self.settings, settings)?;
        for (key, _) in settings {
            self.log.write("setting_changed", json!({"key": key}));
        }
        self.take(text);
        Ok(())
    }

    /// Takes what somebody has changed in the file by hand. A file that cannot be read changes nothing.
    pub fn reload(&self) {
        let _changing = match self.changing.try_lock() {
            Ok(changing) => changing,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            // Whoever is changing a setting reads the file too, and the disk can keep them for seconds.
            Err(TryLockError::WouldBlock) => return,
        };
        if let Ok(Some(text)) = config::read_text(&self.settings)
            && text != self.lock().text
        {
            self.take(text);
        }
    }

    fn take(&self, text: String) {
        let config = Arc::new(Config::parse(&text));
        if !config.unknown.is_empty() {
            self.log.write("config_unknown", json!({"keys": config.unknown}));
        }
        config::set_current(config.clone());
        self.run.marks.set_pen(config.pen, now_ms());
        {
            let mut s = self.lock();
            (s.config, s.text) = (config, text);
        }
        self.settle();
    }

    /// Another OpenAI key, kept for the next time. It goes in and never comes out.
    pub fn set_key(&self, key: Key) -> Result<(), String> {
        let _changing = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        store::save(&self.settings, &key)?;
        self.log.write("key_changed", json!({}));
        {
            let mut s = self.lock();
            s.key = Some(key);
            s.keys += 1;
        }
        self.settle();
        Ok(())
    }

    /// Forgets what the user has asked, of the computer and of a phone: a task left half way does not go on, and nothing is learned from any.
    /// False if some of it is still on the disk, and then it stays here too: it would be back the next time.
    pub fn forget_asked(&self) -> bool {
        if !leaves_the_disk(&self.settings) {
            return false;
        }
        self.memory.conversation.clear();
        self.shell.forgotten();
        // The tasks that wait go away with it, now or when the one under way ends: counted here, the next ones would be thrown
        // away in their place.
        self.switch.none_waits();
        self.cut_learning();
        leaves_the_disk(&self.settings)
    }

    /// Nothing is learned any more from what was asked until now: what the user makes it forget would come back with it.
    pub fn learn_no_more(&self) {
        self.cut_learning();
        self.switch.forget(self.run.learning().0);
    }

    /// What is being learned right now is not kept.
    fn cut_learning(&self) {
        self.switch.forget(0);
        // An answer that was already here is being kept right now.
        let until = now_ms() + 1000.0;
        while self.run.learning().1 && now_ms() < until {
            sleep_ms(5.0);
        }
    }

    /// What opens the panel, once there is one.
    pub fn set_panel(&self, open: Box<dyn Fn() + Send + Sync>) {
        let _ = self.panel.set(open);
    }

    /// False if there is no panel yet.
    pub fn open_panel(&self) -> bool {
        let open = self.panel.get();
        if let Some(open) = open {
            open();
        }
        open.is_some()
    }

    /// Nothing changes from here on.
    pub fn close(&self) {
        self.lock().closed = true;
        self.asked.notify_all();
        self.done.notify_all();
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }

    fn wanted(&self, s: &State, hold: bool) -> Wanted {
        let config = self.with_first_model(&s.config);
        let no_voice = parts::no_voice(&config, s.key.as_ref());
        let spoken = parts::spoken(&config);
        let voice = Voice { key: s.keys, languages: spoken.clone(), words: config.words.clone(), ear: config.ear };
        Wanted {
            language: config.language.clone(),
            cap: config.cap_usd,
            turns: config.max_turns,
            companion: config.companion,
            cursor: config.cursor,
            memory: config.memory,
            spoken,
            no_voice,
            key_label: config.talk_key.label(),
            keys: s.keys,
            model: (!hold).then_some(s.keys),
            voice: (!hold && no_voice.is_none()).then_some(voice),
            // Without voice the talk key does nothing: let it remain for the apps.
            talk: (!hold).then_some((config.talk_key, config.swallow_talk_key && no_voice.is_none())),
        }
    }

    /// The settings of now, with the model the app started with.
    fn with_first_model(&self, config: &Config) -> Config {
        Config {
            model: self.first.model.clone(),
            base_url: self.first.base_url.clone(),
            script: self.first.script.clone(),
            test_voice: self.first.test_voice.clone(),
            ..config.clone()
        }
    }

    /// Changes what is not as it has to be.
    fn apply(&self, was: &Wanted, now: &Wanted, config: &Config, key: Option<&Key>) {
        if now.language != was.language {
            locale::choose(&now.language);
            self.shell.refresh();
        }
        if now.cap != was.cap {
            self.spend.set_cap(now.cap);
            self.shell.another_limit();
        }
        if now.turns != was.turns {
            self.shell.set_max_turns(now.turns);
        }
        if now.companion != was.companion {
            self.shell.set_companion(now.companion, Some(self.settings.clone()));
        }
        if now.cursor != was.cursor {
            self.shell.show_cursor(now.cursor);
        }
        if now.memory != was.memory {
            // Turned off, what was asked leaves the disk too.
            self.memory.start(now.memory);
            if !now.memory {
                leaves_the_disk(&self.settings);
            }
        }
        if now.spoken != was.spoken {
            (self.system.languages)(now.spoken.clone());
        }
        // To stop, first whoever listens; to start, whoever listens comes last. The key goes back to the other programs before
        // anything else: a microphone that is opening can take seconds to close.
        let stops = now.model.is_none();
        if stops {
            self.put_talk_key(was, now);
            self.put_voice(was, now, config, key);
        }
        if now.model != was.model {
            let model = now.model.and_then(|_| {
                let made = (self.system.model)(config, key);
                made.inspect_err(|e| self.log.write("model_failed", json!({"error": e}))).ok()
            });
            self.switch.set(model);
        }
        if now.keys != was.keys {
            self.shell.another_key();
        }
        self.shell.set_voice(now.no_voice, now.key_label);
        if !stops {
            self.put_voice(was, now, config, key);
            self.put_talk_key(was, now);
        }
    }

    fn put_voice(&self, was: &Wanted, now: &Wanted, config: &Config, key: Option<&Key>) {
        if now.voice == was.voice {
            return;
        }
        let voice = now.voice.as_ref().and_then(|_| {
            let made = (self.system.voice)(config, key);
            made.unwrap_or_else(|e| {
                self.log.write("voice_failed", json!({"error": e}));
                None
            })
        });
        self.shell.voice_leaves();
        self.run.set_voice(voice);
    }

    fn put_talk_key(&self, was: &Wanted, now: &Wanted) {
        if now.talk != was.talk {
            (self.system.talk_key)(now.talk);
            let (key, swallowed) = now.talk.map_or((None, false), |(key, swallow)| (Some(key.label()), swallow));
            self.log.write("talk_key", json!({"key": key, "swallowed": swallowed}));
        }
    }

    /// The thread of the settings, until `close`.
    fn work(&self, mut was: Wanted) {
        let mut held = false;
        loop {
            let (now, config, key, asked, hold) = {
                let mut s = self.lock();
                while s.asked == s.done && !s.closed {
                    s = self.asked.wait(s).unwrap_or_else(|e| e.into_inner());
                }
                if s.closed {
                    return;
                }
                let hold = self.shell.is_paused();
                (self.wanted(&s, hold), self.with_first_model(&s.config), s.key.clone(), s.asked, hold)
            };
            if hold != held {
                self.run.hold_capture(hold);
            }
            self.apply(&was, &now, &config, key.as_ref());
            was = now;
            if hold != held {
                held = hold;
                self.log.write(if hold { "app_paused" } else { "app_resumed" }, json!({}));
            }
            if !hold {
                self.shell.voice_ready();
            }
            self.lock().done = asked;
            self.done.notify_all();
            // Not all of it shows in the capsule, but it does in the panel.
            self.shell.touch();
        }
    }
}


#[cfg(test)]
pub(crate) mod tests;
