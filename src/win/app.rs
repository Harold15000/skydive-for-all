//! Windows operator: assembles the system pieces with the session and the capsule, and waits for the user to choose
//! Exit. Everything it saves goes in `data\` next to the executable (in the installation,
//! `%LOCALAPPDATA%\Programs\Skydive for All\`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::PCWSTR;

use super::audio::WinMic;
use super::capsule::{Capsule, View};
use super::capture::WinFrames;
use super::desktop::WinDesktop;
use super::hooks::{Handlers, Hooks};
use super::input::WinInput;
use super::{idle_ms, init, key, session_id, wide, winlist};
use crate::app::{Screen, Shell};
use crate::config::{Config, data_dir, data_next_to, data_path};
use crate::core::brain::BrainOptions;
use crate::core::gate::Gate;
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::Os;
use crate::entry::{Entry, Looks, TOKEN_FILE};
use crate::live::parts::{self, Maker};
use crate::live::switch::Switch;
use crate::live::{Live, Setup};
use crate::locale::ui;
use crate::openai::spend::Spend;
use crate::panel::window::Window;
use crate::run::hud::Tone;
use crate::run::{Parts, Run};

/// A visible and blocking notice, only for what prevents startup.
pub fn alert(text: &str) {
    let text = wide(text);
    let title = wide(crate::brand::NAME);
    // SAFETY: null-terminated strings that live for the duration of the call.
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

/// The place of the only app that is open. Letting go of it leaves the place.
struct Single(HANDLE);

impl Drop for Single {
    fn drop(&mut self) {
        // SAFETY: the mutex handle, once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// One at a time: two watchers and two capsules would collide. None if the app is already open.
fn single_instance() -> Result<Option<Single>, String> {
    let name = wide(&format!("Local\\{}", crate::brand::TECH));
    // SAFETY: a named mutex, and the last error of this thread right after.
    let (made, last) = unsafe { (CreateMutexW(None, true, PCWSTR(name.as_ptr())), GetLastError()) };
    match made.map(Single) {
        Ok(single) if last != ERROR_ALREADY_EXISTS => return Ok(Some(single)),
        // This handle does not stay: the mutex would still be there after the one that is open closes.
        Ok(_) => {}
        // It belongs to one opened as administrator.
        Err(_) if last == ERROR_ACCESS_DENIED => {}
        Err(e) => return Err(e.to_string()),
    }
    // The one that is open may bring its window to the front, now that the user has opened this one.
    super::window::allow_front();
    Ok(None)
}

/// The data folder of the app that is open: each copy has its own. The one of this copy if that one has no window yet.
fn data_of_open() -> Result<PathBuf, String> {
    let class = wide(super::capsule::CLASS);
    // SAFETY: a null-terminated string that lives for the duration of the call.
    let capsule = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) };
    let exe = capsule.ok().and_then(|window| winlist::image_path(winlist::pid_of(window)));
    let its = exe.and_then(|exe| data_next_to(Path::new(&exe)).ok()).filter(|data| data.join(TOKEN_FILE).is_file());
    its.map_or_else(data_path, Ok)
}

/// `show`: with the window of the settings.
pub fn main(show: bool) -> Result<(), String> {
    init();
    let Some(_single) = crate::ctl::only_one(show, single_instance, data_of_open)? else { return Ok(()) };
    session(show)
}

fn session(show: bool) -> Result<(), String> {
    let data = data_dir()?;
    let config = Config::load(&data)?;
    // From the first moment: a monitor that is left out is not looked at while the app opens.
    crate::config::set_current(Arc::new(config.clone()));
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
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
    let maker = Arc::new(Maker {
        data: data.clone(),
        spend: spend.clone(),
        log: log.clone(),
        microphone: Box::new(|| Arc::new(WinMic::default())),
    });
    let switch = Switch::new(maker.model(&config, key.as_ref())?);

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
    let no_voice = parts::no_voice(&config, key.as_ref());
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
        paused: false,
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
        Some((config.talk_key, swallow)),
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

    let voice = maker.voice(&config, key.as_ref(), &shell)?;

    // The marks on the screen, in their layered window, which stays out of captures.
    let marks = crate::core::marks::Board::new();
    match super::overlay::Overlay::start(true) {
        Ok(overlay) => marks.set_view(overlay),
        Err(e) => log.write("marks_failed", json!({"error": e})),
    }
    let events = shell.clone();
    let run = Run::start(Parts {
        options,
        model: switch.clone(),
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

    // From here on the settings can change, and the app go on hold.
    let live = Live::start(Setup {
        data: data.clone(),
        config: config.clone(),
        key,
        shell: shell.clone(),
        run: run.clone(),
        switch,
        spend,
        memory: memory.clone(),
        log: log.clone(),
        // Any talk key is free: the hook sees it before the rest of the programs.
        system: maker.system(&shell, Box::new(super::hooks::set_talk_key), Box::new(|_| true), Box::new(|_| {})),
    })?;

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
                "hears_user": super::hooks::hears_user(),
                "last_physical_input_ms": super::hooks::physical_wall_ms().round(),
                "session": session_id(),
            })
        }),
    };
    let entry = Entry::open(&data, config.port, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks));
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
        let folder = data.join("window");
        let window = Window::new(e.panel(), Box::new(move || super::window::ways(&folder)));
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
    super::hooks::remember(&idle_file);
    drop(hooks);
    log.write("app_quit", json!({}));
    Ok(())
}
