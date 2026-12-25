//! The engine with a phone, without the capsule, the keys or the windows of a computer: for a server (`serve.rs`) and for the app that runs
//! in the phone itself (`src/ios`). What shows what happens, and what listens, is of each one.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::Phone;
use crate::app::{Render, Shell};
use crate::config::Config;
use crate::core::brain::BrainOptions;
use crate::core::desktop::Desktop;
use crate::core::event::Event;
use crate::core::gate::Gate;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::Os;
use crate::core::screen::FrameSource;
use crate::live::parts::{Maker, Microphone, no_voice};
use crate::live::switch::Switch;
use crate::live::{Live, Setup, System};
use crate::openai::key::Key;
use crate::openai::spend::Spend;
use crate::run::{Parts, Run};

/// The settings of this folder, which count from here on, and the log of what is about to happen.
pub fn begin(data: &Path) -> Result<(Config, Log), String> {
    let config = Config::load(data)?;
    crate::config::set_current(Arc::new(config.clone()));
    crate::core::safety::block_also(&config.blocked_apps);
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    log.write(
        "session_started",
        json!({"os": "ios", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    Ok((config, log))
}

/// What each one puts in.
pub struct Around {
    /// The key of OpenAI, if there is one.
    pub key: Option<Key>,
    /// None: nobody speaks to it.
    pub microphone: Option<Microphone>,
    pub render: Render,
    /// Sees each event of the brain before the shell does.
    pub on_event: Box<dyn Fn(&Event) + Send + Sync>,
}

pub struct Session {
    pub shell: Arc<Shell>,
    pub run: Arc<Run>,
    pub live: Arc<Live>,
    pub lessons: Arc<Lessons>,
    pub memory: Arc<Memory>,
    log: Log,
}

impl Session {
    pub fn start(data: &Path, config: &Config, log: &Log, phone: &Phone, around: Around) -> Result<Session, String> {
        let Around { key, microphone, render, on_event } = around;
        let kept = super::folder(data)?;
        let lessons = Arc::new(Lessons::load(kept.join("lessons.md")));
        let memory = Arc::new(Memory::load(kept.join("recipes.json"), Os::Mac));
        memory.start(config.memory);
        let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
        let key = key.filter(|_| !config.is_simulated());
        let is_heard = microphone.is_some();
        let maker = Arc::new(Maker {
            data: data.to_path_buf(),
            spend: spend.clone(),
            log: log.clone(),
            microphone: microphone.unwrap_or_else(|| Box::new(|| unreachable!("nobody speaks to it"))),
        });
        let switch = Switch::new(maker.model(config, key.as_ref())?);

        let frames = phone.frames.clone();
        let shell = Shell::new(render, Box::new(move || frames.wake()), no_voice(config, key.as_ref()), config.talk_key.label());
        shell.set_max_turns(config.max_turns);

        let mut options = BrainOptions::new(Os::Mac);
        super::adapt(&mut options);
        options.model.model = config.model.clone();
        options.model.effort = config.effort.clone();
        options.model.tier = config.tier.clone();
        options.max_turns = config.turn_limit();
        options.only_new_windows = config.new_windows_gate(data);
        let voice = if is_heard { maker.voice(config, key.as_ref(), &shell)? } else { None };
        let (events, eyes) = (shell.clone(), phone.frames.clone());
        let run = Run::start(Parts {
            options,
            model: switch.clone(),
            frames: phone.frames.clone(),
            desktop: phone.desktop.clone(),
            sink: phone.sink.clone(),
            gate: Arc::new(Gate::new()),
            lessons: lessons.clone(),
            memory: memory.clone(),
            marks: crate::core::marks::Board::new(),
            log: log.clone(),
            on_event: Arc::new(move |e| {
                on_event(&e);
                events.event(&super::explained(e, &eyes));
            }),
            voice,
        });
        shell.attach(run.clone());
        // As in the usual app: without it there would be no pause, and what was asked could not be forgotten.
        let system = maker.system(&shell, Box::new(|_| {}), Box::new(|_| true), Box::new(|_| {}));
        let live = Live::start(Setup {
            data: data.to_path_buf(),
            config: config.clone(),
            key,
            shell: shell.clone(),
            run: run.clone(),
            switch,
            spend,
            memory: memory.clone(),
            log: log.clone(),
            system: if is_heard { system } else { System { voice: Box::new(|_, _| Ok(None)), ..system } },
        })?;
        Ok(Session { shell, run, live, lessons, memory, log: log.clone() })
    }

    pub fn close(&self) {
        self.live.close();
        self.run.shutdown();
        self.log.write("app_quit", json!({}));
    }
}

/// `ctl windows`, with a phone: the app in front.
pub fn windows(desktop: Arc<super::PhoneDesktop>) -> Box<dyn Fn() -> serde_json::Value + Send + Sync> {
    Box::new(move || {
        let (app, at) = (desktop.front_app().and_then(|app| app.name), desktop.display());
        json!([{"title": "", "program": app, "rect": [at.x, at.y, at.w, at.h], "focused": true}])
    })
}
