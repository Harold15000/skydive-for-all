//! Windows operator: assembles the system pieces with the session and the capsule, and waits for the user to choose
//! Exit. Everything it saves goes in `data\` next to the executable (in the installation,
//! `%LOCALAPPDATA%\Programs\Skydive for All\`).

use std::sync::{Arc, OnceLock};

use serde_json::json;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::PCWSTR;

use super::audio::WinMic;
use super::capsule::{Capsule, View};
use super::capture::WinFrames;
use super::desktop::WinDesktop;
use super::hooks::{Handlers, Hooks};
use super::input::WinInput;
use super::{idle_ms, init, key, session_id, wide, winlist};
use crate::app::{NoVoice, Screen, Shell};
use crate::config::{Config, data_dir, scripted_model};
use crate::core::brain::BrainOptions;
use crate::core::gate::Gate;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::model::Model;
use crate::core::os::Os;
use crate::entry::{Entry, Looks, token};
use crate::locale::{system_language, ui, voice_languages};
use crate::openai::client::{NoKey, OpenAi};
use crate::openai::file_audio::FileAudio;
use crate::openai::spend::Spend;
use crate::openai::voice::{AudioSource, VoiceOptions, connector};
use crate::run::hud::Tone;
use crate::run::{Parts, Run, VoiceParts};

/// A visible and blocking notice, only for what prevents startup.
pub fn alert(text: &str) {
    let text = wide(text);
    let title = wide(crate::brand::NAME);
    // SAFETY: null-terminated strings that live for the duration of the call.
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

pub fn main() -> Result<(), String> {
    init();
    // One at a time: two watchers and two capsules would collide. SAFETY: a named mutex that closes on exit.
    let name = wide(&format!("Local\\{}", crate::brand::TECH));
    let single = unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) }.map_err(|e| e.to_string())?;
    // SAFETY: reading the last error of this thread.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(concat!(app_name!(), " is already running.").into());
    }
    let result = session();
    // SAFETY: the mutex handle, once.
    unsafe {
        let _ = CloseHandle(single);
    }
    result
}

fn session() -> Result<(), String> {
    let data = data_dir()?;
    let config = Config::load(&data);
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    // The languages the transcription expects.
    let languages = voice_languages(&config.voice_languages, system_language().as_deref());
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    log.write(
        "session_started",
        json!({"os": "windows", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort, "only_escape": config.only_escape}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    let lessons = Arc::new(Lessons::load(data.join("lessons.md")));
    let memory = Arc::new(Memory::load(data.join("recipes.json"), Os::Windows));
    memory.start(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(&data) };
    let model: Arc<dyn Model> = match &key {
        Some(k) => OpenAi::new(k.clone(), &config.base_url, &config.model, spend.clone(), log.clone())?,
        None if !config.is_simulated() => Arc::new(NoKey),
        None => scripted_model(&data, &config),
    };

    let frames = WinFrames::start()?;
    frames.obey(config.read_rules());
    let desktop = Arc::new(WinDesktop::new(frames.clone()));
    super::apps::warm();

    let capsule_slot: Arc<OnceLock<Arc<Capsule>>> = Arc::new(OnceLock::new());
    let render = {
        let (slot, frames) = (capsule_slot.clone(), frames.clone());
        Box::new(move |screen: Screen| {
            if let Some(c) = slot.get() {
                c.show(View::of(screen, frames.display()));
            }
        })
    };
    let wake = {
        let frames = frames.clone();
        Box::new(move || {
            use crate::core::screen::FrameSource;
            frames.wake();
        })
    };
    let no_voice = match &key {
        Some(_) => None,
        None if config.is_simulated() => Some(NoVoice::Simulated),
        None => Some(NoVoice::NoKey),
    };
    // Without voice, the talk key does nothing: let it remain for the apps.
    let swallow = config.swallow_talk_key && no_voice.is_none();
    let shell = Shell::new(render, wake, no_voice, config.talk_key.label());
    shell.set_companion(config.companion, Some(data.clone()));
    shell.set_max_turns(config.max_turns);

    let first = View {
        title: ui().text("Starting", "Arrancando").into(),
        detail: None,
        tone: Tone::Neutral,
        hands_free: false,
        active: false,
        resumable: false,
        gate: crate::companion::GateState::Idle,
        companion: config.companion,
        cursor: Some(config.cursor),
        max_turns: config.max_turns,
        display: frames.display(),
    };
    let chooser = shell.clone();
    let capsule = Capsule::start(first, Box::new(move |choice| chooser.choose(choice)), config.capsule_in_captures)?;
    let _ = capsule_slot.set(capsule.clone());
    desktop.set_capsule(capsule.clone());
    // The own cursor: its window is always present, hidden and using nothing; it only moves if it is on.
    match super::cursor::Cursor::start() {
        Ok(cursor) => shell.set_cursor(config.cursor, Arc::new(move |p, press| cursor.fly(p, press))),
        Err(e) => log.write("cursor_failed", json!({"error": e})),
    }

    let (talker, stopper, helper, away_log) = (shell.clone(), shell.clone(), shell.clone(), log.clone());
    let hooks = Hooks::start(
        config.only_escape,
        config.talk_key,
        swallow,
        Handlers {
            talk: Box::new(move |g| talker.talk(g)),
            stop: Box::new(move |r| stopper.takeover(r)),
            input: Box::new(move |what| helper.user_input(what)),
            // Only listens to the machine that has the pointer: the press was from LAN Mouse, for the other machine.
            elsewhere: Box::new(move || away_log.write("talk_key_elsewhere", json!({}))),
        },
    )?;
    log.write("talk_key", json!({"key": config.talk_key.label(), "swallowed": swallow}));
    // What the previous instance saw about when the user last touched the PC, if nobody has touched anything since
    // then.
    let idle_file = data.join("idle.json");
    super::hooks::recall(&idle_file);
    let sink = Arc::new(WinInput::new(hooks.clone(), log.clone()));

    let mut options = BrainOptions::new(Os::Windows);
    options.model.model = config.model.clone();
    options.model.effort = config.effort.clone();
    options.model.tier = config.tier.clone();
    options.max_turns = config.turn_limit();
    options.rules = config.read_rules();
    options.only_new_windows = config.new_windows_gate(&data);
    if let Some(gate) = &options.only_new_windows {
        log.write("only_new_windows", json!({"folder": gate.folder.is_some()}));
    }

    let voice = match &key {
        Some(k) => {
            let notify_shell = shell.clone();
            // With `test_voice`, a WAV plays the part of the microphone.
            let audio: Arc<dyn AudioSource> = match &config.test_voice {
                Some(path) => {
                    let path = data.join(path);
                    log.write("test_voice", json!({"file": path.file_name().map(|n| n.to_string_lossy().into_owned())}));
                    shell.set_test_voice(true);
                    Arc::new(FileAudio::new(path))
                }
                None => Arc::new(WinMic::default()),
            };
            // The names of `words` help the transcription; they never go to the log.
            let words = config.words.clone();
            Some(VoiceParts {
                options: VoiceOptions {
                    languages: languages.clone(),
                    keywords: Arc::new(move || words.clone()),
                    ear: config.ear,
                    ..VoiceOptions::default()
                },
                audio,
                connect: connector(k.clone(), &config.base_url)?,
                callbacks: crate::app::voice_callbacks(&shell),
                spend: Some(spend.clone()),
                may_listen: Arc::new(|| true),
                notify: Arc::new(move |e| notify_shell.talk_key(e)),
            })
        }
        None => None,
    };

    // The marks on the screen, in their layered window, which stays out of captures.
    let marks = crate::core::marks::Board::new();
    match super::overlay::Overlay::start(true) {
        Ok(overlay) => marks.set_view(overlay),
        Err(e) => log.write("marks_failed", json!({"error": e})),
    }
    let events = shell.clone();
    let run = Run::start(Parts {
        options,
        model,
        frames: frames.clone(),
        desktop: desktop.clone(),
        sink,
        gate: Arc::new(Gate::new()),
        lessons: lessons.clone(),
        memory: memory.clone(),
        marks,
        log: log.clone(),
        on_event: Arc::new(move |e| events.event(&e)),
        voice,
    });
    shell.attach(run.clone());
    if let Some(e) = frames.last_error() {
        shell.fail(&format!("Screen capture did not start: {e}"));
    }
    // Local control. Without it, the app continues: it only warns.
    let own = std::process::id();
    let looks = Looks {
        frames: frames.clone(),
        windows: Box::new(move || {
            let front = winlist::foreground().map(|(_, h)| winlist::raw(h));
            let list: Vec<_> = winlist::app_windows(own)
                .into_iter()
                .map(|(h, pid, title)| {
                    let r = winlist::bounds(h);
                    json!({
                        "title": title,
                        "program": winlist::process_name(pid),
                        "rect": [r.left, r.top, r.right - r.left, r.bottom - r.top],
                        "focused": Some(winlist::raw(h)) == front,
                    })
                })
                .collect();
            json!(list)
        }),
        system: Box::new(|| {
            json!({
                "idle_ms": idle_ms(),
                "user_idle_ms": super::hooks::user_idle_ms().round(),
                "last_physical_input_ms": super::hooks::physical_wall_ms().round(),
                "session": session_id(),
            })
        }),
    };
    let entry = token(&data).and_then(|t| Entry::start(config.port, t, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks)));
    let mut entry = match entry {
        Ok(e) => Some(e),
        Err(e) => {
            log.write("entry_failed", json!({"error": e}));
            shell.notice(&format!("Local control did not start: {e}"));
            None
        }
    };

    shell.wait_quit();
    if let Some(e) = entry.as_mut() {
        e.close();
    }
    run.shutdown();
    capsule.close();
    super::hooks::remember(&idle_file);
    drop(hooks);
    log.write("app_quit", json!({}));
    Ok(())
}
