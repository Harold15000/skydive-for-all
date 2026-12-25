//! Skydive for All on macOS: assembles the system pieces with the session and the capsule, like on Windows and Linux.
//! AppKit requires the main thread: The app loop runs there, and the session runs on another thread. On choosing
//! Quit, the session closes its resources, then the app. Saved data goes to `~/.local/share/skydive-for-all/`, like
//! on Linux.
//!
//! No Dock icon or own menus, like OVC: the capsule is the app. The window of the settings has them, in its own process.

use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate};
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{NSObject, NSString};
use serde_json::json;

use super::audio::MacMic;
use super::capsule::{Capsule, View};
use super::capture::MacFrames;
use super::desktop::{MacDesktop, window_infos};
use super::hooks::{Handlers, Hooks};
use super::input::MacInput;
use super::key;
use super::window::Helper;
use crate::app::{Choice, Screen, Shell};
use crate::config::{Config, data_base, data_dir, data_path};
use crate::core::brain::BrainOptions;
use crate::core::desktop::Desktop;
use crate::core::gate::{Gate, InputSink};
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::{Os, is_phone};
use crate::core::screen::FrameSource;
use crate::entry::{Entry, Looks};
use crate::live::parts::{self, Maker};
use crate::live::switch::Switch;
use crate::live::{Live, Setup};
use crate::locale::ui;
use crate::openai::spend::Spend;
use crate::panel::window::Window;
use crate::run::hud::Tone;
use crate::run::{Parts, Run};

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

/// Only one at a time: two watchers and two capsules would conflict. The lock is released when the file is closed. None if
/// there is already another.
pub fn single_instance() -> Result<Option<OwnedFd>, String> {
    let dir = data_base().ok_or("HOME is not set")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{}.lock", crate::brand::TECH));
    let fd = rustix::fs::open(
        &path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let free = rustix::fs::flock(&fd, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_ok();
    Ok(free.then_some(fd))
}

/// Who opens the settings, once there are any.
static SETTINGS: OnceLock<Arc<Shell>> = OnceLock::new();
/// Somebody has opened the app again, and it was still starting.
static ASKED: AtomicBool = AtomicBool::new(false);

define_class!(
    // SAFETY: NSObject requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// Opening in the Finder the app that is already open: macOS does not start another one, it tells this one.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _visible: bool) -> bool {
            ASKED.store(true, Ordering::SeqCst);
            if let Some(shell) = SETTINGS.get()
                && ASKED.swap(false, Ordering::SeqCst)
            {
                shell.choose(Choice::Panel);
            }
            false
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject init, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// How long the Mac has been without mouse or keyboard input, from any source (including injected input), in ms.
fn idle_ms() -> f64 {
    // `kCGAnyInputEventType`: all bits.
    let any = CGEventType(!0);
    (CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::CombinedSessionState, any) * 1000.0).round()
}

/// `show`: with the window of the settings.
pub fn main(show: bool) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the app has to start on the main thread")?;
    // The one that is open shows its settings, but it does not change what it drives.
    let Some(_single) = crate::ctl::only_one(show && !is_phone(), single_instance, data_path)? else { return crate::phone::is_late() };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    super::desktop::stay_awake();
    // The app does not keep it: it lives until the end of this function.
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let data = data_dir()?;
    std::thread::Builder::new()
        .name("session".into())
        .spawn(move || {
            super::permissions::wait();
            let result = session(&data, show);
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

fn session(data: &Path, show: bool) -> Result<(), String> {
    let config = Config::load(data)?;
    // From the first moment: a monitor that is left out is not looked at while the app opens.
    crate::config::set_current(Arc::new(config.clone()));
    crate::core::safety::block_also(&config.blocked_apps);
    // The ones that are not understood already go in config_unknown.
    let _ = crate::core::safety::block_keys_also(&config.blocked_keys);
    let log = Log::open(&data.join("logs")).unwrap_or_else(|_| Log::none());
    log.write(
        "session_started",
        json!({"os": "macos", "version": env!("CARGO_PKG_VERSION"), "model": config.model, "effort": config.effort, "only_escape": config.only_escape}),
    );
    if !config.unknown.is_empty() {
        log.write("config_unknown", json!({"keys": config.unknown}));
    }
    // With a phone, this Mac only has the capsule, the voice and the keys.
    let phone = crate::phone::chosen(&log)?;
    let kept = crate::phone::folder(data)?;
    let lessons = Arc::new(Lessons::load(kept.join("lessons.md")));
    let memory = Arc::new(Memory::load(kept.join("recipes.json"), Os::Mac));
    memory.start(config.memory);
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    let key = if config.is_simulated() { None } else { key::load(data) };
    let maker = Arc::new(Maker {
        data: data.to_path_buf(),
        spend: spend.clone(),
        log: log.clone(),
        microphone: Box::new(|| Arc::new(MacMic::default())),
    });
    let switch = Switch::new(maker.model(&config, key.as_ref())?);

    let frames = MacFrames::start()?;
    frames.obey(config.read_rules());
    let seen = phone.as_ref().map_or_else(|| frames.clone(), |phone| phone.frames.clone());
    // macOS asks whether the app may look at the screen when it first does, and again every month. Better now than over
    // the first task.
    seen.wake();
    let desktop = Arc::new(MacDesktop::new(frames.clone()));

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
        let seen = seen.clone();
        Box::new(move || seen.wake())
    };
    let no_voice = parts::no_voice(&config, key.as_ref());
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
        // No own cursor on macOS yet: the menu does not show it.
        cursor: None,
        max_turns: config.max_turns,
        paused: false,
        display: frames.display(),
    };
    let chooser = shell.clone();
    let capsule = Capsule::start(first, Box::new(move |choice| chooser.choose(choice)))?;
    let _ = capsule_slot.set(capsule.clone());
    *desktop.capsule.lock().unwrap_or_else(|e| e.into_inner()) = capsule.window();

    let (talker, stopper, helper) = (shell.clone(), shell.clone(), shell.clone());
    // What is done with this mouse is not done on the phone.
    let on_computer = phone.is_none();
    super::hooks::set_talk_key(Some(config.talk_key));
    let hooks = Hooks::start(
        // Who uses this Mac does not get in the way of the phone.
        config.only_escape || phone.is_some(),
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
    let sink: Arc<dyn InputSink> = match &phone {
        Some(phone) => phone.sink.clone(),
        None => Arc::new(MacInput::new(hooks.clone(), log.clone())),
    };

    let mut options = BrainOptions::new(Os::Mac);
    options.model.model = config.model.clone();
    options.model.effort = config.effort.clone();
    options.model.tier = config.tier.clone();
    options.max_turns = config.turn_limit();
    options.rules = config.read_rules();
    // The allow list: on macOS it is not yet known how to inspect it, so no screen is sent with it.
    options.only_new_windows = config.new_windows_gate(data);
    if let Some(gate) = &options.only_new_windows {
        log.write("only_new_windows", json!({"folder": gate.folder.is_some()}));
    }
    if phone.is_some() {
        crate::phone::adapt(&mut options);
    }

    let voice = maker.voice(&config, key.as_ref(), &shell)?;

    // Without its layer there are no marks, and the app goes on. On a phone there are none.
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

    // From here on the settings can change, and the app go on hold.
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
            Box::new(|talk| super::hooks::set_talk_key(talk.map(|(key, _)| key))),
            // Any talk key is free: the app sees it whatever the rest of the programs do with it.
            Box::new(|_| true),
            Box::new(|_| {}),
        ),
    })?;

    // Local control. Without it, the app continues: it only warns.
    let own = std::process::id();
    let windows: Box<dyn Fn() -> serde_json::Value + Send + Sync> = match phone {
        Some(phone) => crate::phone::windows(phone.desktop),
        None => Box::new(move || {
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
    };
    let looks = Looks {
        frames: seen,
        windows,
        system: Box::new(|| {
            json!({
                "idle_ms": idle_ms(),
                "user_idle_ms": super::hooks::user_idle_ms().round(),
                "last_physical_input_ms": super::hooks::physical_wall_ms().round(),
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
        let helper = Arc::new(Helper::default());
        let window = Window::new(e.panel(), Box::new(move || super::window::ways(&helper)));
        live.set_panel(Box::new(move || window.open()));
    }
    let _ = SETTINGS.set(shell.clone());
    if ASKED.swap(false, Ordering::SeqCst) || show {
        live.open_panel();
    }

    shell.wait_quit();
    if let Some(e) = entry.as_mut() {
        e.close();
    }
    live.close();
    run.shutdown();
    capsule.close();
    drop(hooks);
    log.write("app_quit", json!({}));
    Ok(())
}
