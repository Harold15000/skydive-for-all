//! The engine inside an app of the iPhone (`phone/ios/App`): the brain, the voice and the settings run in the phone itself, and act on it through
//! the hand, as they do from a computer. The app is only what the person sees and touches. It comes in through `door`, and what there is to show,
//! to listen with or to keep goes out to its `Host`.

mod agent;
mod door;
pub mod key;
#[cfg(target_os = "ios")]
mod microphone;
pub mod panel;
#[cfg(test)]
pub(crate) mod tests;
mod words;

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::Screen;
use crate::companion::GateState;
use crate::config::Config;
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::entry::{Entry, Looks};
use crate::locale::{self, ui};
use crate::openai::file_audio::FileAudio;
use crate::openai::voice::AudioSource;
use crate::phone::link::{Address, Link};
use crate::phone::session::{Around, Session, begin, windows};
use crate::phone::{self, Leaves};
use crate::run::Run;
use crate::run::hold::TalkKeyEvent;
use crate::run::hud::Tone;
use panel::{Panel, STARTUP, Wrong};

/// While the app is in front, the hand is looked for this often: until it is there, and to know that it still is.
const LOOKS_FOR_IT: Duration = Duration::from_millis(1_000);
const STILL_THERE: Duration = Duration::from_millis(5_000);
/// How long iOS has to tell the app that it is not in front any more, once the phone has taken it away.
const TOLD_BY: Duration = Duration::from_millis(2_000);
/// And when the phone has not, how long until it is asked again.
const AGAIN: Duration = Duration::from_millis(250);
/// The finger that takes the app away can still bring it back this long after it is up. Nobody sees that it has gone and has it open again in less.
const TOO_SOON: Duration = Duration::from_millis(400);

/// What the app does for the engine.
pub trait Host: Send + Sync {
    /// There is something to show. It must not wait for anything, nor ask the engine for something: it can have its locks taken.
    fn told(&self, what: &Value);
    /// From here on the sound of the phone is for the app, or no longer. False if it cannot be.
    fn microphone(&self, on: bool) -> bool;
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
    /// The one of the texts of the app, which is the first of the languages of the person that it has.
    texts: String,
    /// The key of OpenAI, if there is one.
    #[serde(default)]
    key: String,
}

/// How the app and the engine are.
#[derive(Clone, Copy, Default, PartialEq)]
struct Now {
    /// The person has the app in front.
    is_open: bool,
    /// How many times they have opened it.
    times: u64,
    /// They have a finger on the button to talk.
    is_held: bool,
    /// The microphone is open.
    hears: bool,
    /// They have let go of it, and what they said is still to come.
    is_let_go: bool,
    /// They have left the app while they talked, with a button of the phone, and they go on.
    talks_on: bool,
    /// There is something to do, or there is about to be.
    works: bool,
    /// What they said with the button is not a task yet.
    is_said: bool,
    /// Once it is not in front iOS suspends it, since it has refused not to.
    is_suspended: bool,
}

impl Now {
    /// What there is to do is behind the app.
    fn is_in_the_way(&self) -> bool {
        self.is_open && self.works && !self.is_held
    }
}

/// The same, for whoever waits for it to be otherwise.
#[derive(Default)]
struct State {
    now: Mutex<Now>,
    changed: Condvar,
}

impl State {
    fn now(&self) -> Now {
        *lock(&self.now)
    }

    fn change(&self, how: impl FnOnce(&mut Now)) {
        let mut now = lock(&self.now);
        let was = *now;
        how(&mut now);
        if *now != was {
            self.changed.notify_all();
        }
    }

    fn wait_until(&self, is_so: impl Fn(&Now) -> bool) -> Now {
        *self.changed.wait_while(lock(&self.now), |now| !is_so(now)).unwrap_or_else(|e| e.into_inner())
    }

    /// This long at most.
    fn wait_while(&self, most: Duration, is_so: impl Fn(&Now) -> bool) {
        let _ = self.changed.wait_timeout_while(lock(&self.now), most, |now| is_so(now));
    }
}

/// That it is done, until it has been checked. A computer says it as soon as the screen answers, and whoever is there sees whether it goes on after
/// all. Here they look at something else once they have been told, and there is a notice.
#[derive(Default)]
struct Unchecked {
    /// What the engine showed the last time.
    was: Option<Screen>,
    /// When it said that it was done.
    done: Option<Screen>,
}

impl Unchecked {
    /// What there is to show here for this. None if it is nothing: there is something newer, and it comes now.
    fn seen(&mut self, screen: &Screen) -> Option<Screen> {
        let was = self.was.replace(screen.clone());
        let says_it = screen.tone == Tone::Success;
        if screen.told {
            if was.is_none_or(|was| !was.told) {
                self.done = Some(screen.clone());
            }
            // They can be talking meanwhile.
            return Some(if says_it { words::checking(screen, ui()) } else { screen.clone() });
        }
        let done = self.done.take();
        // To stop it, or to ask for something else, ends the check with the same words as if it had seen that it was so. That is what comes now.
        if screen.unseen && says_it {
            return None;
        }
        let has_ended = was.is_some_and(|was| was.told && was.title == screen.title);
        match done.filter(|_| has_ended && !screen.unseen && !says_it) {
            // They pressed the button and said nothing, and it has not been told yet.
            Some(done) => Some(Screen { told: false, hands_free: screen.hands_free, lost: screen.lost.clone(), ..done }),
            None => Some(screen.clone()),
        }
    }
}

/// What the engine says that happens, for the app: only when it is something else than the last time.
struct Shown {
    host: Arc<dyn Host>,
    /// How the key to talk is called on a computer.
    key: &'static str,
    last: Mutex<Value>,
    unchecked: Mutex<Unchecked>,
    state: Arc<State>,
    /// What does the tasks, once there is one.
    run: OnceLock<Arc<Run>>,
}

impl Shown {
    /// The shell has its lock taken.
    fn show(&self, screen: &Screen) {
        // To check it, it only looks at what it has seen: there is nothing to go away for.
        let works = words::is_at_work(screen);
        let seen = lock(&self.unchecked).seen(screen);
        let Some(screen) = &seen else { return };
        let mut now = words::shown(screen, ui(), self.key);
        now["what"] = json!("screen");
        let state = self.state.now();
        let is_covered = !screen.active && !screen.hands_free;
        let is_coming = state.is_let_go && is_covered && self.run.get().is_some_and(|run| run.bridge.is_holding_speech());
        // While somebody talks, and until it is known what they have said, a computer still shows what it had asked, what it had answered or what it
        // is doing. Here the whole screen listens, and whoever has pressed a button in another app has nothing else to know it by.
        if state.is_held && state.hears || screen.said || is_coming {
            (now["title"], now["face"], now["active"]) = (json!(ui().text("Listening", "Escuchando")), json!("listening"), json!(true));
        }
        // Whoever holds the button knows it. What there is to read then is what they say or, until they say something, what they answer to.
        if screen.gate == GateState::Voice && !screen.hands_free && !now["detail"].as_str().is_some_and(|said| said.starts_with(['«', '“'])) {
            now["detail"] = Value::Null;
        }
        // For as long as it is not over there is something to see or to stop from outside of the app. With a finger on the button nobody is there.
        now["open"] = json!(works || screen.told || screen.hands_free || is_coming || screen.active && !state.is_held);
        let mut last = lock(&self.last);
        now["ends"] = json!(last["ends"].as_u64().unwrap_or_default() + u64::from(words::is_an_end(&last, &now)));
        if *last != now {
            self.host.told(&now);
            *last = now;
        }
        // The app knows it first: what it has to begin while it is in front, it has time to.
        self.state.change(|now| (now.works, now.is_said) = (works, screen.said));
    }

    fn last(&self) -> Value {
        lock(&self.last).clone()
    }
}

/// How the hand was, the last time that it was looked for.
#[derive(Default)]
struct Met {
    told: Value,
    is_kept_awake: bool,
}

struct Engine {
    folder: PathBuf,
    session: Session,
    panel: Arc<Panel>,
    shown: Arc<Shown>,
    link: Arc<Link>,
    leaves: Leaves,
    host: Arc<dyn Host>,
    log: Log,
    state: Arc<State>,
    met: Mutex<Met>,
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
    let is_ours = matches!(config.language.trim().to_lowercase().as_str(), "auto" | "");
    locale::choose(if is_ours { &how.texts } else { &config.language });

    let link = Link::new(Address::load(&how.link).unwrap_or_else(|_| Address::awaited(&how.link)));
    let phone = phone::put_to_work(link.clone(), &log);
    let (state, leaves) = (Arc::new(State::default()), phone.leaves());
    let shown = Arc::new(Shown {
        host: host.clone(),
        key: config.talk_key.label(),
        last: Mutex::default(),
        unchecked: Mutex::default(),
        state: state.clone(),
        run: OnceLock::new(),
    });
    let (shows, heard, hears) = (shown.clone(), host.clone(), state.clone());
    let said = config.test_voice.as_ref().map(|said| how.folder.join(said));
    let is_said = said.is_some();
    let around = Around {
        key: key::first(&how.key, &how.folder),
        microphone: Some(Box::new(move || {
            let source = said.clone().map_or_else(|| microphone(&heard), |said| Arc::new(FileAudio::new(said)));
            Arc::new(Watched { source, state: hears.clone() })
        })),
        render: Box::new(move |screen| shows.show(&screen)),
    };
    // The one of the tests goes in as the other.
    let session = Session::start(&how.folder, &Config { test_voice: None, ..config.clone() }, &log, &phone, around)?;
    session.shell.set_test_voice(is_said);
    let _ = shown.run.set(session.run.clone());

    let (shell, lessons, memory) = (session.shell.clone(), session.lessons.clone(), session.memory.clone());
    let entry = if cfg!(any(target_abi = "sim", test)) {
        let looks = Looks { frames: phone.frames.clone(), windows: windows(phone.desktop.clone()), system: Box::new(|| json!({"driving": "iPhone"})) };
        Some(Entry::open(&how.folder, config.port, shell.clone(), lessons.clone(), memory.clone(), log.clone(), Some(looks))?)
    } else {
        None
    };
    let panel = Panel::new((0, String::new()), shell, lessons, memory, log.clone(), STARTUP);
    let (folder, met) = (how.folder.clone(), Mutex::default());
    let engine = Arc::new(Engine { folder, session, panel, shown, link, leaves, host, log, state, met, _entry: Mutex::new(entry) });
    let (looks, goes) = (engine.clone(), engine.clone());
    std::thread::Builder::new().name("hand".into()).spawn(move || looks.look_for_the_hand()).map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("front".into()).spawn(move || goes.leave_the_front()).map_err(|e| e.to_string())?;
    let _ = ENGINE.set(engine);
    Ok(())
}

/// A microphone of which it is known whether it is open.
struct Watched {
    source: Arc<dyn AudioSource>,
    state: Arc<State>,
}

impl AudioSource for Watched {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        self.source.start(sink)?;
        self.state.change(|now| now.hears = true);
        Ok(())
    }

    fn stop(&self) {
        self.source.stop();
        self.state.change(|now| now.hears = false);
    }
}

#[cfg(target_os = "ios")]
fn microphone(host: &Arc<dyn Host>) -> Arc<dyn AudioSource> {
    Arc::new(microphone::Microphone::new(host.clone()))
}

/// The tests run on a computer: there, one that does not open.
#[cfg(not(target_os = "ios"))]
fn microphone(_: &Arc<dyn Host>) -> Arc<dyn AudioSource> {
    Arc::new(FileAudio::new(PathBuf::new()))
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
                self.panel.can_be_told(false)?;
                self.can_go_on()?;
                shell.submit(text);
                done()
            }
            "talk" => {
                let gesture = match is {
                    "pressed" => TalkGesture::Pressed,
                    "released" => TalkGesture::Released,
                    "cancelled" => TalkGesture::Cancelled,
                    _ => return Err(odd()),
                };
                if gesture == TalkGesture::Pressed {
                    self.can_go_on()?;
                    self.can_be_paid()?;
                }
                self.state.change(|now| (now.is_held, now.is_let_go) = (gesture == TalkGesture::Pressed, gesture == TalkGesture::Released));
                shell.talk(gesture);
                if gesture != TalkGesture::Pressed && self.state.now().talks_on {
                    self.state.change(|now| now.talks_on = false);
                    shell.set_at_hand(false);
                }
                done()
            }
            // The settings change it too, but not while it works or just after: on a computer the model sees their window, and here it never does.
            "listen" => {
                let is = asked["is"].as_bool().ok_or_else(odd)?;
                if is {
                    self.panel.can_be_told(true)?;
                }
                shell.set_hands_free(is);
                done()
            }
            // iOS has given the microphone to something else, such as a call. Whoever talks to it from another app has to know.
            "deafened" => {
                self.log.write("phone_deafened", json!({"hands_free": shell.is_hands_free()}));
                shell.lose_hands_free();
                done()
            }
            "stop" => {
                let (seen, checks) = (shell.status(), self.shown.last()["told"] == true);
                shell.stop();
                // Whoever stops it while it does nothing wants it to stop listening: the button of the island is the only one at hand.
                if seen["hands_free"] == true && (seen["active"] == false && !checks || seen["phase"] == "listening") {
                    shell.set_hands_free(false);
                }
                done()
            }
            "continue" => {
                self.panel.can_be_told(false)?;
                self.can_go_on()?;
                shell.resume();
                done()
            }
            // From outside of the app, which iOS may have just started for this. It can take seconds.
            "hand" => Ok(self.meet_the_hand(true)),
            "screen" => Ok(self.shown.last()),
            "settings" => self.panel.all(),
            "learned" => Ok(self.panel.known()),
            "change" => self.panel.put(asked["name"].as_str().unwrap_or_default(), &asked["value"]),
            // The one that the person has of their own, and, with an address, the one that there will be. It can take seconds.
            "agent" => {
                if let Some(address) = asked["address"].as_str() {
                    // As with the settings: the model sees the app like any other, and nothing that it reads gets it to change this.
                    if shell.summary().busy || shell.has_just_acted() {
                        return Err(Wrong { status: 409, code: "busy", message: ui().panel("busy").into() });
                    }
                    agent::connect(&self.folder, address, asked["key"].as_str().unwrap_or_default())?;
                }
                Ok(agent::now(&self.folder))
            }
            _ => Err(odd()),
        }
    }

    /// What it does is behind other apps. If iOS were to suspend it there it would be left half way, with nobody to say so. An app that listens all the
    /// time goes on.
    fn can_go_on(&self) -> Result<(), Wrong> {
        if !self.state.now().is_suspended || self.session.shell.is_hands_free() {
            return Ok(());
        }
        Err(Wrong { status: 409, code: "awake", message: words::suspended(ui()).into() })
    }

    /// What is said is paid for as well. The screen tells it, but it may be telling it since the last time, and whoever asks for it from another app
    /// has to know why nothing listens to them. Hands-free finds it out by itself, and until then it does listen.
    fn can_be_paid(&self) -> Result<(), Wrong> {
        let shell = &self.session.shell;
        let Err(e) = self.session.live.may_spend() else { return Ok(()) };
        if shell.is_hands_free() {
            return Ok(());
        }
        let message = ui().message(&e.hint).into();
        shell.talk_key(TalkKeyEvent::Failed(e));
        Err(Wrong { status: 409, code: "limit", message })
    }

    /// The person has opened the app, or has left it. Whoever opens it takes the phone back, as with a click on a computer: what it was doing can
    /// go on afterwards, and what they had just said is dropped. First that, and then the app is in front: there is nothing to go away for.
    fn front(&self, is: bool) {
        let now = self.state.now();
        if is && !self.link.brings_back(TOO_SOON) {
            self.session.shell.takeover(if now.is_said { Rejection::TakeoverEscape } else { Rejection::TakeoverClick });
        }
        let talks_on = !is && now.is_held;
        self.state.change(|now| (now.is_open, now.times, now.talks_on) = (is, now.times + u64::from(is), talks_on));
        // The voice leaves with them, but not from under what they are saying.
        if !talks_on {
            self.session.shell.set_at_hand(is);
        }
    }

    /// Takes the app away from the front whenever there is something to do. Each new word makes the phone forget what it has not begun yet, and
    /// this can be one of those things: it is asked for until it is done.
    fn leave_the_front(&self) {
        loop {
            self.state.wait_until(Now::is_in_the_way);
            let most = if self.leaves.leave() { TOLD_BY } else { AGAIN };
            self.state.wait_while(most, Now::is_in_the_way);
        }
    }

    /// Says how the hand is, for as long as the person has the app in front: from another one they see it in what the tasks say.
    fn look_for_the_hand(&self) {
        let mut times = 0;
        loop {
            let opened = self.state.wait_until(|now| now.is_open).times;
            let hand = self.meet_the_hand(times != opened);
            if hand["ready"] == true {
                times = opened;
            }
            let most = if hand["ready"] == true && hand["awake"] == true { STILL_THERE } else { LOOKS_FOR_IT };
            self.state.wait_while(most, |now| now.is_open && now.times == opened);
        }
    }

    /// How the hand is now. `anew`: it can be another one, that does not know this app.
    fn meet_the_hand(&self, anew: bool) -> Value {
        let mut met = lock(&self.met);
        let hello = phone::greet(&self.link);
        if let Ok(hello) = &hello {
            let is_new = anew || met.told["ready"] != true;
            if is_new {
                phone::note(hello, &self.log);
            }
            if is_new || !met.is_kept_awake {
                // Without it, iOS would suspend the app as soon as it leaves the front, with the task half way. It can be only now that it is not
                // given.
                let was = std::mem::replace(&mut met.is_kept_awake, self.link.keep_awake(std::process::id()).is_ok());
                if is_new || met.is_kept_awake != was {
                    self.log.write("phone_awake", json!({"is": met.is_kept_awake}));
                }
            }
        }
        let is_suspended = hello.is_ok() && !met.is_kept_awake;
        self.state.change(|now| now.is_suspended = is_suspended);
        let why = match &hello {
            Err(trouble) => Some(words::of_the_hand(trouble, ui())),
            Ok(_) => is_suspended.then(|| words::suspended(ui()).to_string()),
        };
        let now = json!({"what": "hand", "ready": hello.is_ok(), "awake": met.is_kept_awake, "why": why});
        if now != met.told {
            self.host.told(&now);
            met.told = now.clone();
        }
        now
    }
}
