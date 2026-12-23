//! Skydive for All on Linux: it joins the pieces of the system with the session and the capsule, and waits until the user
//! chooses Quit. Everything it keeps goes to `~/.local/share/skydive-for-all/` (or `$XDG_DATA_HOME/skydive-for-all/`).

use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use serde_json::json;

use super::apps;
use super::audio::LinMic;
use super::capsule::{LinCapsule, View};
use super::capture::LinFrames;
use super::compositor::Compositor;
use super::desktop::LinDesktop;
use super::input::LinInput;
use super::key;
use super::watch::{Handlers, Source, UserWatch};
use crate::app::{Choice, NoVoice, Screen, Shell};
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

/// Only one at a time: two watchers and two capsules would get in each other's way. The lock is released when the file is
/// closed.
fn single_instance() -> Result<OwnedFd, String> {
    // Without XDG_RUNTIME_DIR there is no Wayland; even so, the folder of the data folders will do.
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .or_else(crate::config::data_base)
        .ok_or("HOME is not set")?;
    let path = dir.join(concat!(tech_name!(), ".lock"));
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

/// A program is in the PATH.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Single-quoted for `sh`.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command that opens a terminal with `command` inside: the XDG default terminal, `$TERMINAL`, or the first known
/// one.
fn terminal_with(command: &str) -> Option<String> {
    if on_path("xdg-terminal-exec") {
        return Some(format!("xdg-terminal-exec {command}"));
    }
    if let Ok(t) = std::env::var("TERMINAL") {
        if !t.trim().is_empty() {
            return Some(format!("{t} -e {command}"));
        }
    }
    let known = [
        ("foot", ""),
        ("alacritty", "-e"),
        ("kitty", ""),
        ("ghostty", "-e"),
        ("wezterm", "start --"),
        ("konsole", "-e"),
        ("gnome-terminal", "--"),
        ("xterm", "-e"),
    ];
    known.iter().find(|(t, _)| on_path(t)).map(|(t, flag)| if flag.is_empty() { format!("{t} {command}") } else { format!("{t} {flag} {command}") })
}

/// The logical size of the terminal of «Type a task…».
const PROMPT_SIZE: (u32, u32) = (760, 180);

/// «Type a task…»: a small terminal with `skydive-for-all write`, which sends the line to this session through local
/// control. The terminal takes care of the keyboard layout and the dead keys.
fn open_prompt(compositor: &Compositor, log: &Log) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut inner = format!("{} write", quoted(&exe.to_string_lossy()));
    // The compositor launches the terminal with its environment: use the same data folder as this session.
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        inner = format!("env XDG_DATA_HOME={} {inner}", quoted(&dir.to_string_lossy()));
    }
    let Some(terminal) = terminal_with(&inner) else {
        log.write("prompt_failed", json!({"error": "no terminal"}));
        return;
    };
    // Floating, small, and centered (in Hyprland; the rules apply only to this window).
    if let Err(e) = compositor.exec_floating(&terminal, PROMPT_SIZE) {
        log.write("prompt_failed", json!({"error": e}));
    }
}

pub fn main() -> Result<(), String> {
    let _single = single_instance()?;
    let data = data_dir()?;
    session(&data)
}

fn session(data: &Path) -> Result<(), String> {
    let config = Config::load(data);
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    // The languages the transcription expects, and the names of the apps.
    let languages = voice_languages(&config.voice_languages, system_language().as_deref());
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    let compositor = Compositor::detect();
    log.write(
        "session_started",
        json!({"os": "linux", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort, "only_escape": config.only_escape, "compositor": compositor.name()}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    let lessons = Arc::new(Lessons::load(data.join("lessons.md")));
    let memory = Arc::new(Memory::load(data.join("recipes.json"), Os::Linux));
    memory.start(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(data) };
    let model: Arc<dyn Model> = match &key {
        Some(k) => OpenAi::new(k.clone(), &config.base_url, &config.model, spend.clone(), log.clone())?,
        None if !config.is_simulated() => Arc::new(NoKey),
        None => scripted_model(data, &config),
    };

    // The capture follows the focus monitor.
    let picker = compositor.clone();
    let frames = LinFrames::start(Box::new(move || picker.focused_output()))?;
    frames.obey(config.read_rules());
    let desktop = Arc::new(LinDesktop::new(frames.clone(), compositor.clone(), config.launch_prefix.clone()));
    apps::warm(apps::Languages { system: system_language(), spoken: languages.clone() });

    let capsule_slot: Arc<OnceLock<Arc<LinCapsule>>> = Arc::new(OnceLock::new());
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
    // The focused app does not see the talk key, voice only: without it there is nothing to say.
    let swallow = config.swallow_talk_key && no_voice.is_none();
    let shell = Shell::new(render, wake, no_voice, config.talk_key.label());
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
        max_turns: config.max_turns,
        display: frames.display(),
    };
    let (chooser, prompt_compositor, prompt_log) = (shell.clone(), compositor.clone(), log.clone());
    let on_choice = Box::new(move |choice: Choice| {
        if choice == Choice::Typing {
            open_prompt(&prompt_compositor, &prompt_log);
        }
        chooser.choose(choice);
    });
    let capsule = LinCapsule::start(first, on_choice, compositor.focused_output())?;
    let _ = capsule_slot.set(capsule.clone());
    desktop.set_capsule(capsule.clone());

    let (talker, stopper, helper) = (shell.clone(), shell.clone(), shell.clone());
    let watch = UserWatch::start(
        compositor.clone(),
        config.only_escape,
        config.talk_key,
        swallow,
        Handlers {
            talk: Box::new(move |g| talker.talk(g)),
            stop: Box::new(move |r| stopper.takeover(r)),
            input: Box::new(move |what| helper.user_input(what)),
        },
    )?;
    log.write("watch_started", json!({"source": watch.source().name()}));
    desktop.listen_with(watch.clone());
    log.write(
        "talk_key",
        json!({"key": config.talk_key.label(), "swallowed": swallow, "plan": watch.talk_plan().name()}),
    );
    let sink = LinInput::start(frames.clone(), watch.clone(), log.clone())?;

    let mut options = BrainOptions::new(Os::Linux);
    options.model.model = config.model.clone();
    options.model.effort = config.effort.clone();
    options.model.tier = config.tier.clone();
    options.max_turns = config.turn_limit();
    options.rules = config.read_rules();
    // The allowlist, with the compositor windows and layers (`linux::allow`).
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
                None => Arc::new(LinMic::default()),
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

    // The marks on the screen: a layer above everything, which steps aside for the captures of the model.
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
    } else if watch.source() == Source::Nothing {
        // Without a keyboard to watch, there is no talk key or Esc: tasks arrive via the menu or local control.
        shell.notice("No keyboard access: the talk key and Esc will not work. See the README.");
    }

    // Local control. Without it, the app continues: it only warns.
    let own = std::process::id();
    let (listing, system_watch, system_compositor) = (compositor.clone(), watch.clone(), compositor.clone());
    let looks = Looks {
        frames: frames.clone(),
        windows: Box::new(move || {
            let list: Vec<_> = listing
                .windows()
                .into_iter()
                .filter(|w| w.layer == 0 && w.pid != own)
                .map(|w| {
                    json!({
                        "title": w.title,
                        "program": w.class,
                        "rect": [w.rect.x, w.rect.y, w.rect.w, w.rect.h],
                        "focused": w.focused,
                    })
                })
                .collect();
            json!(list)
        }),
        system: Box::new(move || {
            json!({
                "user_idle_ms": system_watch.user_idle_ms().round(),
                "watcher": system_watch.source().name(),
                "compositor": system_compositor.name(),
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
    // The other copies of the watcher (mouse and virtual keyboard) live longer: the shortcuts are removed now.
    watch.close();
    log.write("app_quit", json!({}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_quoted_for_the_shell() {
        assert_eq!(quoted("/srv/a b/app"), "'/srv/a b/app'");
        assert_eq!(quoted("it's"), r"'it'\''s'");
    }
}
