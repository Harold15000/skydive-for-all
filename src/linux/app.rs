//! Skydive for All on Linux: it joins the pieces of the system with the session and the capsule, and waits until the user
//! chooses Quit. Everything it keeps goes to `~/.local/share/skydive-for-all/` (or `$XDG_DATA_HOME/skydive-for-all/`).

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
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
use super::watch::{Handlers, UserWatch};
use crate::app::{Choice, Screen, Shell};
use crate::config::{Config, data_dir, data_path};
use crate::core::brain::BrainOptions;
use crate::core::desktop::Desktop;
use crate::core::gate::{Gate, InputSink};
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::{Os, is_phone};
use crate::entry::{Entry, Looks};
use crate::live::parts::{self, Maker};
use crate::live::switch::Switch;
use crate::live::{Live, Setup};
use crate::locale::{system_language, ui};
use crate::openai::spend::Spend;
use crate::panel::window::Window;
use crate::run::hud::Tone;
use crate::run::{Parts, Run};

/// Only one at a time: two watchers and two capsules would get in each other's way. The lock is released when the file is
/// closed. None if the app is already open.
pub fn single_instance() -> Result<Option<OwnedFd>, String> {
    // Without XDG_RUNTIME_DIR there is no Wayland; even so, the folder of the data folders will do.
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(crate::config::data_base)
        .ok_or("HOME is not set")?;
    let path = dir.join(concat!(tech_name!(), ".lock"));
    let fd = rustix::fs::open(
        &path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let free = rustix::fs::flock(&fd, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_ok();
    Ok(free.then_some(fd))
}

/// Where a program of the PATH is.
pub fn find(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(program)).find(|p| p.is_file())
}

fn on_path(program: &str) -> bool {
    find(program).is_some()
}

/// This program. After an update with the app open, the system says that the file it came from is gone; the new one is there.
pub fn program() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = exe.to_str().ok_or("the path of the app has odd letters")?;
    Ok(path.strip_suffix(" (deleted)").unwrap_or(path).to_string())
}

/// Single-quoted for `sh`.
pub fn quoted(text: &str) -> String {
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
    let Ok(exe) = program() else { return };
    let mut inner = format!("{} write", quoted(&exe));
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

/// `show`: with the window of the settings.
pub fn main(show: bool) -> Result<(), String> {
    // The one that is open shows its settings, but it does not change what it drives.
    let Some(_single) = crate::ctl::only_one(show && !is_phone(), single_instance, data_path)? else { return crate::phone::is_late() };
    let data = data_dir()?;
    session(&data, show)
}

fn session(data: &Path, show: bool) -> Result<(), String> {
    let config = Config::load(data)?;
    // From the first moment: a monitor that is left out is not looked at while the app opens.
    crate::config::set_current(Arc::new(config.clone()));
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    // The languages the transcription expects, and the names of the apps.
    let languages = parts::spoken(&config);
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    let compositor = Compositor::detect();
    log.write(
        "session_started",
        json!({"os": "linux", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort, "only_escape": config.only_escape, "compositor": compositor.name()}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    // With a phone, this computer only has the capsule, the voice and the keys.
    let phone = crate::phone::chosen(&log)?;
    let kept = crate::phone::folder(data)?;
    let lessons = Arc::new(Lessons::load(kept.join("lessons.md")));
    let memory = Arc::new(Memory::load(kept.join("recipes.json"), crate::phone::system(Os::Linux)));
    memory.start(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(data) };
    let maker = Arc::new(Maker {
        data: data.to_path_buf(),
        spend: spend.clone(),
        log: log.clone(),
        microphone: Box::new(|| Arc::new(LinMic::default())),
    });
    let switch = Switch::new(maker.model(&config, key.as_ref())?);

    // The capture follows the focus monitor.
    let picker = compositor.clone();
    let frames = LinFrames::start(Box::new(move || picker.focused_output()))?;
    frames.obey(config.read_rules());
    let seen = phone.as_ref().map_or_else(|| frames.clone(), |phone| phone.frames.clone());
    let desktop = Arc::new(LinDesktop::new(frames.clone(), compositor.clone(), config.launch_prefix.clone()));
    apps::warm(apps::Languages { system: system_language(), spoken: languages });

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
        let seen = seen.clone();
        Box::new(move || {
            use crate::core::screen::FrameSource;
            seen.wake();
        })
    };
    let no_voice = parts::no_voice(&config, key.as_ref());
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
        paused: false,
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
    // What is done with this mouse is not done on the phone.
    let on_computer = phone.is_none();
    let watch = UserWatch::start(
        compositor.clone(),
        // Who uses this computer does not get in the way of the phone.
        config.only_escape || phone.is_some(),
        Some((config.talk_key, swallow)),
        Handlers {
            talk: Box::new(move |g| talker.talk(g)),
            stop: Box::new(move |r| stopper.takeover(r)),
            input: Box::new(move |what| {
                if on_computer {
                    helper.user_input(what);
                }
            }),
        },
    )?;
    log.write("watch_started", json!({"source": watch.source().name()}));
    desktop.listen_with(watch.clone());
    log.write(
        "talk_key",
        json!({"key": config.talk_key.label(), "swallowed": swallow, "plan": watch.talk_plan().name()}),
    );
    let sink: Arc<dyn InputSink> = match &phone {
        Some(phone) => phone.sink.clone(),
        None => LinInput::start(frames.clone(), watch.clone(), log.clone())?,
    };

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
    if phone.is_some() {
        crate::phone::adapt(&mut options);
    }

    let voice = maker.voice(&config, key.as_ref(), &shell)?;

    // The marks on the screen: a layer above everything, which steps aside for the captures of the model. A phone has none.
    let marks = crate::core::marks::Board::new();
    match phone.is_none().then(super::overlay::Overlay::start) {
        Some(Ok(overlay)) => marks.set_view(overlay),
        Some(Err(e)) => log.write("marks_failed", json!({"error": e})),
        None => {}
    }
    let driven: Arc<dyn Desktop> = match &phone {
        Some(phone) => phone.desktop.clone(),
        None => desktop.clone(),
    };
    let (events, eyes) = (shell.clone(), seen.clone());
    let run = Run::start(Parts {
        options,
        model: switch.clone(),
        frames: seen.clone(),
        desktop: driven,
        sink,
        gate: Arc::new(Gate::new()),
        lessons: lessons.clone(),
        memory: memory.clone(),
        marks,
        log: log.clone(),
        on_event: Arc::new(move |e| events.event(&crate::phone::explained(e, &eyes))),
        voice,
    });
    shell.attach(run.clone());
    if let Some(e) = seen.last_error() {
        shell.fail(&format!("Screen capture did not start: {e}"));
    }
    // Without a keyboard to watch, there is no talk key or Esc: tasks arrive via the menu or local control.
    let told = shell.clone();
    watch.tell_lacks(Box::new(move |what| told.lacks(what)));

    // From here on the settings can change, and the app go on hold.
    let (hears, asks) = (watch.clone(), watch.clone());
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
        system: maker.system(
            &shell,
            Box::new(move |talk| hears.set_talk_key(talk)),
            Box::new(move |key| asks.is_free(key)),
            Box::new(|spoken| apps::warm(apps::Languages { system: system_language(), spoken })),
        ),
    })?;

    // Local control. Without it, the app continues: it only warns.
    let own = std::process::id();
    let (listing, system_watch, system_compositor) = (compositor.clone(), watch.clone(), compositor.clone());
    let windows: Box<dyn Fn() -> serde_json::Value + Send + Sync> = match phone {
        Some(phone) => crate::phone::windows(phone.desktop),
        None => Box::new(move || {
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
    };
    let looks = Looks {
        frames: seen,
        windows,
        system: Box::new(move || {
            json!({
                "user_idle_ms": system_watch.user_idle_ms().round(),
                "watcher": system_watch.source().name(),
                "compositor": system_compositor.name(),
            })
        }),
    };
    let entry = Entry::open(data, config.port, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks));
    let mut entry = match entry {
        Ok(e) => Some(e),
        Err(e) => {
            log.write("entry_failed", json!({"error": e}));
            shell.notice(&format!("Local control did not start: {e}"));
            None
        }
    };
    // The window of the settings.
    if let Some(e) = &entry {
        let (folder, compositor) = (data.join("window"), compositor.clone());
        let window = Window::new(e.panel(), Box::new(move || super::window::ways(&folder, &compositor)));
        live.set_panel(Box::new(move || window.open()));
    }
    if show {
        live.open_panel();
    }

    shell.wait_quit();
    if let Some(e) = entry.as_mut() {
        e.close();
    }
    live.close();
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
