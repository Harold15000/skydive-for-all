//! The phone without the screen or the microphone of this computer, for a server: the tasks come from `ctl`, and what happens is in the
//! log and in `ctl status`.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::link::Address;
use crate::app::Shell;
use crate::config::{Config, data_dir, data_path};
use crate::core::brain::BrainOptions;
use crate::core::desktop::Desktop;
use crate::core::gate::Gate;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::Os;
use crate::core::screen::FrameSource;
use crate::entry::{Entry, Looks};
#[cfg(target_os = "linux")]
use crate::linux::{app::single_instance, key};
use crate::live::parts::{Maker, no_voice};
use crate::live::switch::Switch;
use crate::live::{Live, Setup, System};
#[cfg(target_os = "macos")]
use crate::mac::{app::single_instance, key};
use crate::openai::spend::Spend;
use crate::openai::voice::AudioSource;
use crate::run::{Parts, Run};

/// Nobody speaks to a server.
struct NoMicrophone;

impl AudioSource for NoMicrophone {
    fn start(&self, _sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        Err("there is no microphone here".into())
    }

    fn stop(&self) {}
}

pub fn main(address: Address) -> Result<(), String> {
    let Some(_single) = crate::ctl::only_one(false, single_instance, data_path)? else {
        return Err(concat!(app_name!(), " is already running.").into());
    };
    session(&data_dir()?, address)
}

fn session(data: &Path, address: Address) -> Result<(), String> {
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
    let phone = super::connect(address, &log)?;

    let kept = super::folder(data)?;
    let lessons = Arc::new(Lessons::load(kept.join("lessons.md")));
    let memory = Arc::new(Memory::load(kept.join("recipes.json"), Os::Mac));
    memory.start(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(data) };
    let maker = Maker { data: data.to_path_buf(), spend: spend.clone(), log: log.clone(), microphone: Box::new(|| Arc::new(NoMicrophone)) };
    let switch = Switch::new(maker.model(&config, key.as_ref())?);

    let frames = phone.frames.clone();
    let shell = Shell::new(Box::new(|_| {}), Box::new(move || frames.wake()), no_voice(&config, key.as_ref()), config.talk_key.label());
    shell.set_max_turns(config.max_turns);

    let mut options = BrainOptions::new(Os::Mac);
    super::adapt(&mut options);
    options.model.model = config.model.clone();
    options.model.effort = config.effort.clone();
    options.model.tier = config.tier.clone();
    options.max_turns = config.turn_limit();
    options.only_new_windows = config.new_windows_gate(data);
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
        on_event: Arc::new(move |e| events.event(&super::explained(e, &eyes))),
        voice: None,
    });
    shell.attach(run.clone());
    // As in the usual app: without it there would be no pause, and what was asked could not be forgotten.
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
        system: System {
            model: Box::new(move |config, key| maker.model(config, key)),
            voice: Box::new(|_, _| Ok(None)),
            talk_key: Box::new(|_| {}),
            is_free: Box::new(|_| true),
            languages: Box::new(|_| {}),
        },
    })?;

    let looks = Looks { frames: phone.frames.clone(), windows: windows(phone.desktop.clone()), system: Box::new(|| json!({"driving": "iPhone"})) };
    let mut entry = Entry::open(data, config.port, shell.clone(), lessons, memory, log.clone(), Some(looks))?;
    shell.wait_quit();
    entry.close();
    live.close();
    run.shutdown();
    log.write("app_quit", json!({}));
    Ok(())
}

/// `ctl windows`, with a phone: the app in front.
pub fn windows(desktop: Arc<super::PhoneDesktop>) -> Box<dyn Fn() -> serde_json::Value + Send + Sync> {
    Box::new(move || {
        let (app, at) = (desktop.front_app().and_then(|app| app.name), desktop.display());
        json!([{"title": "", "program": app, "rect": [at.x, at.y, at.w, at.h], "focused": true}])
    })
}
