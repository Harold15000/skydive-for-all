//! Skydive for All on macOS: assembles the system pieces with the session and the capsule, like on Windows and Linux.
//! AppKit requires the main thread: The app loop runs there, and the session runs on another thread. On choosing
//! Quit, the session closes its resources, then the app. Saved data goes to `~/.local/share/skydive-for-all/`, like
//! on Linux.
//!
//! No Dock icon or own menus, like OVC: the capsule is the app.

use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_core_graphics::{
    CGEventSource, CGEventSourceStateID, CGEventType, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_foundation::NSString;
use serde_json::json;

use super::audio::MacMic;
use super::capsule::{Capsule, View};
use super::capture::MacFrames;
use super::desktop::{MacDesktop, window_infos};
use super::hooks::{Handlers, Hooks};
use super::input::MacInput;
use super::key;
use crate::app::{NoVoice, Screen, Shell};
use crate::config::{Config, data_base, data_dir, scripted_model};
use crate::core::brain::BrainOptions;
use crate::core::gate::Gate;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::model::Model;
use crate::core::os::Os;
use crate::entry::{Entry, Looks, token};
use crate::locale::{Locale, system_language, ui, voice_languages};
use crate::openai::client::{NoKey, OpenAi};
use crate::openai::file_audio::FileAudio;
use crate::openai::spend::Spend;
use crate::openai::voice::{AudioSource, VoiceOptions, connector};
use crate::run::hud::Tone;
use crate::run::{Parts, Run, VoiceParts};

/// The one from OVC: the right Cmd.
pub const TALK_KEY: &str = "Right Cmd";

/// A visible and blocking warning, only for what prevents startup. Outside the main thread, to the error output.
pub fn alert(text: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("{}: {text}", crate::brand::TECH);
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(crate::brand::NAME));
    alert.setInformativeText(&NSString::from_str(text));
    NSApplication::sharedApplication(mtm).activate();
    alert.runModal();
}

/// Only one at a time: two watchers and two capsules would conflict. The lock is released when the file is closed.
fn single_instance() -> Result<OwnedFd, String> {
    let dir = data_base().ok_or("HOME is not set")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{}.lock", crate::brand::TECH));
    let fd = rustix::fs::open(
        &path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    rustix::fs::flock(&fd, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| concat!(app_name!(), " is already running.").to_string())?;
    Ok(fd)
}

/// The permissions the app needs but does not have yet. Requesting them triggers the system prompt the first time;
/// macOS requests the Microphone permission itself, the first time it listens.
fn missing_permissions() -> Vec<&'static str> {
    let mut missing = Vec::new();
    // SAFETY: a system key, which does not change.
    let prompt: &CFString = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[prompt], &[CFBoolean::new(true)]);
    // SAFETY: a dictionary with the key and the value the function requires.
    if !unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) } {
        missing.push(ui().text("Accessibility", "Accesibilidad"));
    }
    if !CGPreflightScreenCaptureAccess() {
        CGRequestScreenCaptureAccess();
        missing.push(ui().text("Screen Recording", "Grabación de pantalla"));
    }
    missing
}

/// How long the Mac has been without mouse or keyboard input, from any source (including injected input), in ms.
fn idle_ms() -> f64 {
    // `kCGAnyInputEventType`: all bits.
    let any = CGEventType(!0);
    (CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::CombinedSessionState, any) * 1000.0).round()
}

pub fn main() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the app has to start on the main thread")?;
    let _single = single_instance()?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let missing = missing_permissions();
    if !missing.is_empty() {
        let (app, lang) = (app_name!(), ui());
        let missing = missing.join(lang.text(" and ", " y de "));
        return Err(match lang {
            Locale::En => format!(
                "Missing permission: {missing}. Open System Settings → Privacy & Security, turn on {app} in each list and \
                 open the app again."
            ),
            Locale::Es => format!(
                "Falta permiso de {missing}. Ábrelo en Ajustes del Sistema → Privacidad y seguridad, activa {app} en cada \
                 lista y vuelve a abrir la app."
            ),
        });
    }
    let data = data_dir()?;
    std::thread::Builder::new()
        .name("session".into())
        .spawn(move || {
            let result = session(&data);
            DispatchQueue::main().exec_async(move || {
                let Some(mtm) = MainThreadMarker::new() else { return };
                if let Err(e) = &result {
                    alert(e);
                    std::process::exit(1);
                }
                NSApplication::sharedApplication(mtm).terminate(None);
            });
        })
        .map_err(|e| format!("session: {e}"))?;
    app.run();
    Ok(())
}

fn session(data: &Path) -> Result<(), String> {
    let config = Config::load(data);
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    // The languages the transcription expects.
    let languages = voice_languages(&config.voice_languages, system_language().as_deref());
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    log.write(
        "session_started",
        json!({"os": "macos", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort, "only_escape": config.only_escape}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    let lessons = Arc::new(Lessons::load(data.join("lessons.md")));
    let memory = Arc::new(Memory::load(data.join("recipes.json"), Os::Mac));
    memory.set_enabled(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(data) };
    let model: Arc<dyn Model> = match &key {
        Some(k) => OpenAi::new(k.clone(), &config.base_url, &config.model, spend.clone(), log.clone())?,
        None if !config.is_simulated() => Arc::new(NoKey),
        None => scripted_model(data, &config),
    };

    let frames = MacFrames::start()?;
    let desktop = Arc::new(MacDesktop::new());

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
    let shell = Shell::new(render, wake, no_voice, TALK_KEY);
    shell.set_companion(config.companion, Some(data.to_path_buf()));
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
        // No own cursor on macOS yet: the menu does not show it.
        cursor: None,
        max_turns: config.max_turns,
        display: frames.display(),
    };
    let chooser = shell.clone();
    let capsule = Capsule::start(first, Box::new(move |choice| chooser.choose(choice)))?;
    let _ = capsule_slot.set(capsule.clone());
    *desktop.capsule.lock().unwrap_or_else(|e| e.into_inner()) = capsule.window();

    let (talker, stopper, clicked) = (shell.clone(), shell.clone(), shell.clone());
    let hooks = Hooks::start(
        config.only_escape,
        Handlers {
            talk: Box::new(move |g| talker.talk(g)),
            stop: Box::new(move |r| stopper.takeover(r)),
            click: Box::new(move || clicked.clicked()),
        },
    )?;
    let sink = Arc::new(MacInput::new(hooks.clone(), log.clone()));

    let mut options = BrainOptions::new(Os::Mac);
    options.model.model = config.model.clone();
    options.model.effort = config.effort.clone();
    options.model.tier = config.tier.clone();
    options.max_turns = config.turn_limit();
    // The allow list: on macOS it is not yet known how to inspect it, so no screen is sent with it.
    options.only_new_windows = config.new_windows_gate(data);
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
                None => Arc::new(MacMic::default()),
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

    // Without its layer there are no marks, and the app goes on.
    let marks = crate::core::marks::Board::new();
    match super::overlay::Overlay::start() {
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
            let infos: Vec<_> = window_infos().into_iter().filter(|w| w.layer == 0 && w.alpha > 0.0).collect();
            // The front one is the first of the app that is in front.
            let front = objc2_app_kit::NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .map(|a| a.processIdentifier() as crate::core::safety::Pid);
            let front_id = infos.iter().find(|w| Some(w.pid) == front).map(|w| w.id);
            let list: Vec<_> = infos
                .iter()
                .filter(|w| w.pid != own)
                .map(|w| {
                    json!({
                        "title": w.title,
                        "program": w.owner,
                        "rect": [w.bounds.x, w.bounds.y, w.bounds.w, w.bounds.h],
                        "focused": Some(w.id) == front_id,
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
            })
        }),
    };
    let entry = token(data).and_then(|t| Entry::start(config.port, t, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks)));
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
    drop(hooks);
    log.write("app_quit", json!({}));
    Ok(())
}
