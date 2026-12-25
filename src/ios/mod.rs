//! The engine inside an app of the iPhone (`phone/ios/App`): the brain, the voice and the settings run in the phone itself, and act on it through
//! the hand, as they do from a computer. The app is only what the person sees and touches. It comes in through `door`, and what there is to show,
//! to listen with or to keep goes out to its `Host`.

mod door;
pub mod key;
#[cfg(target_os = "ios")]
mod microphone;
pub mod panel;
#[cfg(test)]
mod tests;
mod words;

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::Screen;
use crate::core::event::EventKind;
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::entry::{Entry, Looks};
use crate::locale::{self, ui};
use crate::openai::voice::AudioSource;
use crate::phone::link::{Address, Link};
use crate::phone::session::{Around, Session, begin, windows};
use crate::phone::{self, Leaves};
use panel::{Panel, STARTUP, Wrong};

/// While the app is in front, the hand is looked for this often: until it is there, and to know that it still is.
const LOOKS_FOR_IT: Duration = Duration::from_millis(1_000);
const STILL_THERE: Duration = Duration::from_millis(5_000);

/// What the app does for the engine.
pub trait Host: Send + Sync {
    /// There is something to show. It must not wait for anything, nor ask the engine for something: it can have its locks taken.
    fn told(&self, what: &Value);
    /// From here on the sound of the phone is for the app, or no longer. If it cannot be, why not, for the person.
    fn microphone(&self, on: bool) -> Result<(), String>;
    /// Keeps the key of OpenAI for the next time. False if it could not.
    fn keep_key(&self, key: &str) -> bool;
}

static HOST: OnceLock<Arc<dyn Host>> = OnceLock::new();
/// The one of the phone, as `es-ES`.
static LANGUAGE: OnceLock<String> = OnceLock::new();
/// The only one there is.
static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();

fn host() -> Option<&'static Arc<dyn Host>> {
    HOST.get()
}

pub fn language() -> Option<String> {
    LANGUAGE.get().cloned()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the app says of itself when it starts.
#[derive(Deserialize)]
pub struct Start {
    /// Its identifier and its name. It is the only app of the phone that the model neither sees nor opens.
    app: String,
    name: String,
    /// Where it keeps what is its own.
    folder: PathBuf,
    /// Where it is written where the hand is, once the Mac has left it there.
    link: PathBuf,
    language: String,
    /// The key of OpenAI, if there is one.
    #[serde(default)]
    key: String,
}

/// What the engine says that happens, for the app: only when it is something else than the last time.
struct Shown {
    host: Arc<dyn Host>,
    /// How the key to talk is called on a computer.
    key: &'static str,
    state: Mutex<(Value, bool)>,
}

impl Shown {
    fn new(host: Arc<dyn Host>, key: &'static str) -> Shown {
        Shown { host, key, state: Mutex::new((Value::Null, false)) }
    }

    /// The shell has its lock taken.
    fn show(&self, screen: &Screen) {
        let mut state = lock(&self.state);
        state.1 |= words::is_hearing(screen);
        let mut now = words::shown(screen, ui(), self.key);
        now["what"] = json!("screen");
        if state.0 != now {
            self.host.told(&now);
            state.0 = now;
        }
    }

    fn last(&self) -> Value {
        lock(&self.state).0.clone()
    }

    /// Whether any word has been understood since the last time that this was asked.
    fn has_heard(&self) -> bool {
        std::mem::take(&mut lock(&self.state).1)
    }
}

/// Whether the person has the app in front.
#[derive(Default)]
struct Front {
    is: bool,
    /// How many times they have opened it.
    times: u64,
}

struct Engine {
    session: Session,
    panel: Arc<Panel>,
    shown: Arc<Shown>,
    link: Arc<Link>,
    leaves: Leaves,
    host: Arc<dyn Host>,
    log: Log,
    front: Arc<Mutex<Front>>,
    came: Condvar,
    /// Local control, for the tests in a simulator: on a phone nobody else comes in.
    _entry: Mutex<Option<Entry>>,
}

/// Puts the engine to work, once. The hand can come later, and the key too.
pub fn start(how: &Start, host: Arc<dyn Host>) -> Result<(), String> {
    let _ = LANGUAGE.set(how.language.clone());
    phone::runs_in(&how.app, &how.name);
    if HOST.set(host.clone()).is_err() {
        return Err("it has started already".into());
    }
    std::fs::create_dir_all(&how.folder).map_err(|e| format!("{}: {e}", how.folder.display()))?;
    let (config, log) = begin(&how.folder)?;
    locale::choose(&config.language);

    let link = Link::new(Address::load(&how.link).unwrap_or_else(|_| Address::awaited(&how.link)));
    let phone = phone::put_to_work(link.clone(), &log);
    let (front, leaves) = (Arc::new(Mutex::new(Front::default())), phone.leaves());
    let shown = Arc::new(Shown::new(host.clone(), config.talk_key.label()));
    let (shows, heard) = (shown.clone(), host.clone());
    let (its_front, its_leaves) = (front.clone(), leaves.clone());
    let around = Around {
        key: key::first(&how.key, &how.folder),
        microphone: Some(Box::new(move || microphone(&heard))),
        render: Box::new(move |screen| shows.show(&screen)),
        // There is a task, and what it is about is behind the app.
        on_event: Box::new(move |event| {
            if event.kind == EventKind::Instruction && lock(&its_front).is {
                its_leaves.leave();
            }
        }),
    };
    let session = Session::start(&how.folder, &config, &log, &phone, around)?;

    let (shell, lessons, memory) = (session.shell.clone(), session.lessons.clone(), session.memory.clone());
    let entry = if cfg!(any(target_abi = "sim", test)) {
        let looks = Looks { frames: phone.frames.clone(), windows: windows(phone.desktop.clone()), system: Box::new(|| json!({"driving": "iPhone"})) };
        Some(Entry::open(&how.folder, config.port, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks))?)
    } else {
        None
    };
    let panel = Panel::new((0, String::new()), shell, lessons, memory, log.clone(), STARTUP);
    let engine = Arc::new(Engine { session, panel, shown, link, leaves, host, log, front, came: Condvar::new(), _entry: Mutex::new(entry) });
    let looks = engine.clone();
    std::thread::Builder::new().name("hand".into()).spawn(move || looks.look_for_the_hand()).map_err(|e| e.to_string())?;
    let _ = ENGINE.set(engine);
    Ok(())
}

#[cfg(target_os = "ios")]
fn microphone(host: &Arc<dyn Host>) -> Arc<dyn AudioSource> {
    Arc::new(microphone::Microphone::new(host.clone()))
}

/// The tests run on a computer: there, one that does not open.
#[cfg(not(target_os = "ios"))]
fn microphone(_: &Arc<dyn Host>) -> Arc<dyn AudioSource> {
    Arc::new(crate::openai::file_audio::FileAudio::new(PathBuf::new()))
}

/// What the app asks for: `{"what": …}`, with what goes with it. To change a setting can take seconds, and the rest waits for nothing.
pub fn ask(asked: &Value) -> Value {
    let told = ENGINE.get().ok_or_else(|| Wrong { status: 503, code: "closed", message: String::new() }).and_then(|engine| engine.ask(asked));
    told.unwrap_or_else(|wrong| {
        let message = words::of_the_phone(&wrong.message, ui(), "");
        json!({"wrong": wrong.code, "message": message})
    })
}

impl Engine {
    fn ask(&self, asked: &Value) -> Result<Value, Wrong> {
        let shell = &self.session.shell;
        let done = || Ok(json!({}));
        let is = asked["is"].as_str().unwrap_or_default();
        let odd = || Wrong { status: 400, code: "value", message: String::new() };
        match asked["what"].as_str().unwrap_or_default() {
            "front" => {
                self.front(asked["is"] == true);
                done()
            }
            "task" => {
                let text = asked["text"].as_str().map(str::trim).filter(|text| !text.is_empty()).ok_or_else(odd)?;
                shell.submit(text);
                self.leave();
                done()
            }
            "talk" => {
                self.talk(match is {
                    "pressed" => TalkGesture::Pressed,
                    "released" => TalkGesture::Released,
                    "cancelled" => TalkGesture::Cancelled,
                    _ => return Err(odd()),
                });
                done()
            }
            "stop" => {
                let seen = shell.status();
                shell.stop();
                // Whoever stops it while it does nothing wants it to stop listening: the button of the island is the only one at hand.
                if seen["hands_free"] == true && (seen["active"] == false || seen["phase"] == "listening") {
                    shell.set_hands_free(false);
                }
                done()
            }
            "continue" => {
                shell.resume();
                if self.session.run.is_task_open() {
                    self.leave();
                }
                done()
            }
            "screen" => Ok(self.shown.last()),
            "settings" => self.panel.all(),
            "learned" => Ok(self.panel.known()),
            "change" => self.panel.put(asked["name"].as_str().unwrap_or_default(), &asked["value"]),
            _ => Err(odd()),
        }
    }

    /// The person has opened the app, or has left it. Whoever opens it while it works takes the phone back, as with a click on a computer: what
    /// it was doing can go on afterwards.
    fn front(&self, is: bool) {
        {
            let mut front = lock(&self.front);
            (front.is, front.times) = (is, front.times + u64::from(is));
        }
        self.came.notify_all();
        if is && self.session.shell.summary().busy {
            self.session.shell.takeover(Rejection::TakeoverClick);
        }
    }

    fn talk(&self, gesture: TalkGesture) {
        if gesture == TalkGesture::Pressed {
            self.shown.has_heard();
        }
        self.session.shell.talk(gesture);
        if gesture == TalkGesture::Released && self.shown.has_heard() {
            // The last words are not here yet, but there will be a task.
            self.leave();
        }
    }

    /// Goes away from the front, if the app is there. What there is to do can be forgotten meanwhile, and then it is asked for again with the
    /// first instruction.
    fn leave(&self) {
        if lock(&self.front).is {
            self.leaves.leave();
        }
    }

    /// Says how the hand is, for as long as the person has the app in front: from another one they see it in what the tasks say.
    fn look_for_the_hand(&self) {
        let mut told = Value::Null;
        let (mut times, mut is_kept_awake) = (0, false);
        loop {
            let opened = self.wait_until_in_front();
            let hello = phone::greet(&self.link);
            if let Ok(hello) = &hello {
                if times != opened || told["ready"] != true {
                    phone::note(hello, &self.log);
                    // Without it, iOS would suspend the app as soon as it leaves the front, with the task half way.
                    is_kept_awake = self.link.keep_awake(std::process::id()).is_ok();
                    self.log.write("phone_awake", json!({"is": is_kept_awake}));
                }
                times = opened;
            }
            let why = hello.as_ref().err().map(|trouble| words::of_the_hand(trouble, ui()));
            let now = json!({"what": "hand", "ready": hello.is_ok(), "awake": is_kept_awake, "why": why});
            if now != told {
                self.host.told(&now);
                told = now;
            }
            let front = lock(&self.front);
            let most = if hello.is_ok() { STILL_THERE } else { LOOKS_FOR_IT };
            let _ = self.came.wait_timeout_while(front, most, |front| front.is && front.times == opened);
        }
    }

    /// How many times the app has been opened.
    fn wait_until_in_front(&self) -> u64 {
        let front = lock(&self.front);
        self.came.wait_while(front, |front| !front.is).unwrap_or_else(|e| e.into_inner()).times
    }
}
