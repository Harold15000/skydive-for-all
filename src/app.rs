//! The app, without a system: what happens (brain events, the talk key, hands-free) in what the capsule says, and
//! what the user chooses in what the session does. Port of parts of `AppModel` from OVC (MIT, commit f343f64). Each
//! system defines how the capsule is drawn and how the capture is woken up.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use serde_json::{Value, json};

use crate::companion::{Companion, GateState};
use crate::core::clock::now_ms;
use crate::core::event::{Event, EventKind};
use crate::core::model::ModelError;
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::live::Live;
use crate::locale::{Locale, ui};
use crate::openai::reply::error;
use crate::openai::voice::{VoiceEvent, VoiceStatus};
use crate::run::Run;
use crate::run::hold::TalkKeyEvent;
use crate::run::hud::{DONE_MS, Hud, Phase, Tone, half_done};

/// What the capsule displays.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub title: String,
    pub detail: Option<String>,
    /// There is nothing to say: the capsule can close, and with the pointer on it, it says `hint`.
    pub rests: bool,
    pub hint: String,
    pub tone: Tone,
    pub hands_free: bool,
    pub active: bool,
    pub resumable: bool,
    /// What the light of the drop says, and how it is displayed.
    pub gate: GateState,
    pub companion: Companion,
    /// The native cursor: None where it does not exist (Linux), and otherwise, whether it is on.
    pub cursor: Option<bool>,
    /// `max_steps`: requests to the model per task at most; 0 is unlimited.
    pub max_turns: usize,
    /// The whole app is on hold: the menu offers to go on, and nothing that needs it.
    pub paused: bool,
    /// The talk key is up, and some of the words that were said with it are known: they are about to be a task.
    pub said: bool,
    /// The user knows that it is done, and it is still being checked.
    pub told: bool,
    /// That check has just been left, for something else that came, and nobody has seen whether it was so.
    pub unseen: bool,
    /// That nobody listens any more, once there is nothing under way: the sentence of the app that says it, alone. In a phone that is locked,
    /// what goes with it cannot be read.
    pub lost: Option<String>,
}

/// How the app is, for the panel. Never what the user says.
pub struct Summary {
    /// What it is doing, in the words of the capsule. Not how the last task ended, unless it failed.
    pub title: String,
    /// What the light of the drop says of that.
    pub gate: GateState,
    /// Why it does not work, if it does not.
    pub trouble: Option<String>,
    /// The model is using the computer.
    pub busy: bool,
    /// There is a task to stop: one that goes on, that waits for the user, or that they have just taken over with the mouse, maybe on
    /// their way to the button that stops it.
    pub stops: bool,
    pub paused: bool,
    /// On hold, whether it comes back with the app.
    pub hands_free: bool,
    pub cursor: Option<bool>,
}

/// What the menu offers for `max_steps`, unlimited first.
pub const TURN_CHOICES: [usize; 4] = [0, 20, 40, 80];

/// Why there is no voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoVoice {
    /// `model = simulated`: typed tasks follow the script.
    Simulated,
    /// There is no OpenAI key, so tasks do not work either.
    NoKey,
}

impl NoVoice {
    pub fn hint(self, lang: Locale) -> &'static str {
        match self {
            NoVoice::Simulated => lang.text(
                "Simulated model, no voice. Click here to type a task.",
                "Modelo simulado, sin voz. Haz clic aquí para escribir la tarea.",
            ),
            NoVoice::NoKey => lang.text(
                "Add your OpenAI API key to start: click here and choose Settings.",
                "Falta tu clave de OpenAI: haz clic aquí y ponla en Ajustes.",
            ),
        }
    }
}

/// What comes next in the menu that cycles through options when pressed.
pub fn next_turns(turns: usize) -> usize {
    TURN_CHOICES.iter().copied().find(|t| *t > turns).unwrap_or(0)
}

/// What the user chooses in the capsule.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    /// Opened the input box: what runs waits.
    Typing,
    Task(String),
    HandsFree,
    /// Show or hide the companion.
    Companion,
    /// Turn the native cursor on or off.
    Cursor,
    /// `max_steps` from the next task; 0 is unlimited.
    MaxTurns(usize),
    Continue,
    Stop,
    /// Put the whole app on hold, or take it back to work.
    Pause(bool),
    /// Open the window of the settings.
    Panel,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Idle,
    Speaking,
    Transcribing,
}

struct State {
    hud: Hud,
    /// The talk key has the microphone open.
    holding: bool,
    held: Heard,
    /// The user wants hands-free. On hold it stays as it was, and it comes back with the app.
    hands_free: bool,
    /// Counts the microphones of hands-free: what an older one says late does not count.
    hands_request: u64,
    /// The voice is being put in place: hands-free waits for it.
    voice_coming: bool,
    /// The last time the talk key was used, no words were heard.
    unheard: bool,
    notice: Option<String>,
    /// What the system does not let the app do now.
    lacking: Option<&'static str>,
    quit: bool,
    /// The newest task seen.
    last_run: u64,
    /// How the latest tasks ended, for local control.
    results: VecDeque<(u64, Value)>,
    /// What is heard of the phrase still being spoken: the provisional transcription. It shows in the capsule until
    /// the final one arrives.
    heard: Option<String>,
    /// The companion, and how it returns if hidden and shown again (with or without movement).
    companion: Companion,
    companion_shown_as: Companion,
    /// The custom cursor: None if the system does not have one.
    cursor: Option<bool>,
    max_turns: usize,
    /// Why there is no voice; None if there is.
    no_voice: Option<NoVoice>,
    /// The name of the talk key, for notifications.
    talk_key: &'static str,
    /// When the app last clicked or typed.
    acted_at: f64,
    /// When it last said that a task was done.
    done_at: f64,
    /// Counts what has been shown, so that the panel knows when to look again.
    shown: u64,
}

const RESULTS_KEPT: usize = 20;
/// What the app clicked can take this long to have an effect, also after its task has ended.
const EFFECT_MS: f64 = 1000.0;

/// What moves the custom cursor: where (screen pixels) and whether it clicks there. It must not wait for anything.
pub type Pointer = Arc<dyn Fn(crate::core::geometry::Point, bool) + Send + Sync>;
/// The most that is shown of what is heard: the end, which is the new part. It fits in two lines of the capsule.
const HEARD_CHARS: usize = 90;

/// What was heard, in quotes, with its end in view: “…and then look up the weather in Madrid”.
fn heard_line(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= HEARD_CHARS {
        return ui().quote(text);
    }
    let tail: String = chars[chars.len() - HEARD_CHARS..].iter().collect();
    // From a whole word.
    let tail = match tail.split_once(' ') {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => tail.as_str(),
    };
    ui().quote(&format!("…{tail}"))
}

/// That nobody listens any more. Below it goes how the task that was under way ended.
pub(crate) fn voice_lost() -> &'static str {
    ui().text("Hands-free stopped. You can type the task.", "Manos libres se paró. Puedes escribir la tarea.")
}

/// What can be spent is over, for the voice and for the tasks.
const OF_THE_LIMIT: [&str; 2] = ["budget_spent", "spend_unreadable"];

fn is_of_the_limit(e: &ModelError) -> bool {
    OF_THE_LIMIT.contains(&e.code.as_str())
}

/// That nobody listens any more, for whatever it is: it is still news when the task that was under way ends.
fn is_of_the_voice(notice: &str) -> bool {
    notice == voice_lost() || OF_THE_LIMIT.iter().any(|code| ui().message(&error(code).hint) == notice)
}

/// Nothing is heard any more. It is told as it is of a task, and not that this one can be typed. The one that is under way tells it by
/// itself, when it asks for more. What has just been answered is paid for as well, and can be what reaches the limit: nobody has read it
/// yet when hands-free finds out. Whoever presses the key wants something else.
fn tell_the_limit(s: &mut State, e: &ModelError) {
    let why = ui().message(&e.hint);
    let was_hands_free = std::mem::take(&mut s.hands_free);
    s.heard = None;
    s.hud.voice(false);
    let is_to_be_read = was_hands_free && s.hud.has_ended();
    if s.hud.is_active() || is_to_be_read { s.notice = Some(why.into()) } else { s.hud.fail(why) }
}

/// How a task ended, for whoever sent it from outside.
fn result_of(e: &Event) -> Value {
    let end = match e.kind {
        EventKind::Finished => "finished",
        EventKind::FinishedWithoutAction => "finished_without_action",
        EventKind::FinishedUnverified => "finished_unverified",
        EventKind::Asked => "asked",
        EventKind::Answered => "answered",
        EventKind::Waiting => "waiting",
        EventKind::Stopped => "stopped",
        _ => "failed",
    };
    json!({
        "run": e.run,
        "end": end,
        "note": e.note,
        "reason": e.reason.map(|r| r.code()),
        "reason_text": e.reason.map(|r| r.user_text(Locale::En)),
        "posted": e.posted,
    })
}

pub type Render = Box<dyn Fn(Screen) + Send + Sync>;
pub type Wake = Box<dyn Fn() + Send + Sync>;

/// What the voice tells the capsule, in both ways of speaking. With a weak reference: the voice session lives inside
/// the app itself.
pub fn voice_callbacks(shell: &Arc<Shell>) -> crate::openai::voice::Callbacks {
    let me = Arc::downgrade(shell);
    crate::openai::voice::Callbacks {
        on_status: Arc::new(|_| {}),
        on_event: Arc::new(move |e| {
            if let Some(shell) = me.upgrade() {
                shell.voice_event(&e);
            }
        }),
        // The companion's waves follow the real microphone level. No locks: it arrives with each chunk of sound.
        on_level: Arc::new(crate::companion::set_level),
    }
}

pub struct Shell {
    me: Weak<Shell>,
    state: Mutex<State>,
    quit: Condvar,
    /// A task finished.
    ended: Condvar,
    /// Something new is shown.
    changed: Condvar,
    render: Render,
    wake: Wake,
    /// The whole app is on hold. Outside the state, because the watcher of the keys asks and waits for nothing.
    paused: AtomicBool,
    /// Only one pause or resume at a time: what a pause cuts must not be what the resume after it has started.
    pausing: Mutex<()>,
    run: OnceLock<Arc<Run>>,
    /// The settings and the parts they change. Without it (tests), what is chosen only counts here.
    live: OnceLock<Weak<Live>>,
    /// The microphone is a WAV (`test_voice`): local control can press the talk key.
    test_voice: std::sync::atomic::AtomicBool,
    /// The configuration folder, to save what is chosen in the capsule. Without it (tests), nothing is saved.
    keep_in: Mutex<Option<std::path::PathBuf>>,
    pointer: Mutex<Option<Pointer>>,
}

impl Shell {
    pub fn new(render: Render, wake: Wake, no_voice: Option<NoVoice>, talk_key: &'static str) -> Arc<Shell> {
        Arc::new_cyclic(|me| Shell {
            me: me.clone(),
            state: Mutex::new(State {
                hud: Hud::default(),
                holding: false,
                held: Heard::Idle,
                hands_free: false,
                hands_request: 0,
                voice_coming: false,
                unheard: false,
                notice: None,
                lacking: None,
                quit: false,
                last_run: 0,
                results: VecDeque::new(),
                heard: None,
                companion: Companion::Moving,
                companion_shown_as: Companion::Moving,
                cursor: None,
                max_turns: 0,
                no_voice,
                talk_key,
                acted_at: f64::NEG_INFINITY,
                done_at: f64::NEG_INFINITY,
                shown: 0,
            }),
            quit: Condvar::new(),
            ended: Condvar::new(),
            changed: Condvar::new(),
            render,
            wake,
            paused: AtomicBool::new(false),
            pausing: Mutex::new(()),
            run: OnceLock::new(),
            live: OnceLock::new(),
            test_voice: std::sync::atomic::AtomicBool::new(false),
            keep_in: Mutex::new(None),
            pointer: Mutex::new(None),
        })
    }

    /// The system's own cursor, on or off as the configuration says.
    pub fn set_cursor(&self, on: bool, pointer: Pointer) {
        *self.pointer.lock().unwrap_or_else(|e| e.into_inner()) = Some(pointer);
        let mut s = self.lock();
        s.cursor = Some(on);
        self.show(&mut s);
    }

    /// Turns the own cursor on or off, where there is one.
    pub fn show_cursor(&self, on: bool) {
        let mut s = self.lock();
        s.cursor = s.cursor.map(|_| on);
        self.show(&mut s);
    }

    /// Turns the own cursor on or off, and saves it for next time.
    fn toggle_cursor(&self) {
        let now = {
            let mut s = self.lock();
            let Some(on) = s.cursor else { return };
            s.cursor = Some(!on);
            self.show(&mut s);
            !on
        };
        self.keep("cursor", if now { "yes" } else { "no" });
    }

    /// `max_steps`, from the next task.
    pub fn set_max_turns(&self, turns: usize) {
        {
            let mut s = self.lock();
            s.max_turns = turns;
            self.show(&mut s);
        }
        if let Some(run) = self.run() {
            run.set_max_turns(turns);
        }
    }

    /// Changes `max_steps` from the next task, and saves it for next time.
    fn choose_max_turns(&self, turns: usize) {
        self.set_max_turns(turns);
        self.keep("max_steps", &turns.to_string());
    }

    /// Saves what is chosen in the menu to the configuration. What cannot be saved is not left half way: it says so, and
    /// everything is again as the configuration says.
    fn keep(&self, key: &str, value: &str) {
        let live = self.live();
        let kept = match &live {
            Some(live) => live.keep(key, value),
            None => match self.keep_in.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
                Some(dir) => crate::config::Config::remember(dir, key, value).map(|_| ()),
                None => Ok(()),
            },
        };
        let Err(e) = kept else { return };
        if let Some(live) = live {
            let config = live.config();
            self.set_companion(config.companion, Some(live.settings().to_path_buf()));
            self.show_cursor(config.cursor);
            self.set_max_turns(config.max_turns);
        }
        self.notice(&ui().panel("not_kept").replace("{why}", &ui().diagnostic(&e)));
    }

    /// The settings and the parts they change, once they are ready.
    pub fn connect(&self, live: &Arc<Live>) {
        // In order with a pause: either the pause sees them, or they see the pause.
        let _pausing = self.pausing.lock().unwrap_or_else(|e| e.into_inner());
        {
            let _order = self.lock();
            let _ = self.live.set(Arc::downgrade(live));
        }
        live.hold(self.is_paused());
    }

    pub fn live(&self) -> Option<Arc<Live>> {
        self.live.get().and_then(Weak::upgrade)
    }

    /// Whether there is a voice and with which key, when that changes.
    pub fn set_voice(&self, no_voice: Option<NoVoice>, talk_key: &'static str) {
        let mut s = self.lock();
        if (s.no_voice, s.talk_key) == (no_voice, talk_key) {
            return;
        }
        (s.no_voice, s.talk_key) = (no_voice, talk_key);
        self.show(&mut s);
    }

    /// The OpenAI key is another one: what failed with the one before does not count any more, and its task can go on.
    pub fn another_key(&self) {
        let mut s = self.lock();
        s.hud.forget_failure();
        s.notice = None;
        self.show(&mut s);
    }

    /// The spending limit is another one: that the voice stopped at the one before is not news any more.
    pub fn another_limit(&self) {
        for code in OF_THE_LIMIT {
            self.take_back(ui().message(&error(code).hint));
        }
    }

    /// What the user asked is forgotten: the capsule does not offer to go on with a task that cannot.
    pub fn forgotten(&self) {
        // Outside the lock: the brain tells what it does from inside its own.
        let can_continue = self.run().is_some_and(|run| run.can_continue());
        let mut s = self.lock();
        if !can_continue {
            s.hud.forget_task();
        }
        if s.hands_free && !s.voice_coming && !self.is_paused() {
            s.hud.voice_waiting();
        }
        self.show(&mut s);
    }

    /// Says it all again: in another language, for instance.
    pub fn refresh(&self) {
        self.show(&mut self.lock());
    }

    /// The companion as the configuration says, and where to save what is chosen in the menu.
    pub fn set_companion(&self, companion: Companion, keep_in: Option<std::path::PathBuf>) {
        *self.keep_in.lock().unwrap_or_else(|e| e.into_inner()) = keep_in;
        let mut s = self.lock();
        s.companion = companion;
        if companion.shown() {
            s.companion_shown_as = companion;
        }
        self.show(&mut s);
    }

    /// Shows or hides the companion, and saves it for next time.
    fn toggle_companion(&self) {
        let now = {
            let mut s = self.lock();
            s.companion = if s.companion.shown() { Companion::Hidden } else { s.companion_shown_as };
            self.show(&mut s);
            s.companion
        };
        self.keep("companion", now.word());
    }

    pub fn set_test_voice(&self, on: bool) {
        self.test_voice.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Tests: the talk key pressed for `ms` milliseconds, from local control. Only with `test_voice`: with a real
    /// microphone it would record what is said in the room. False if not allowed.
    pub fn talk_for(&self, ms: f64) -> bool {
        if !self.test_voice.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("ctl-talk".into()).spawn(move || {
            if let Some(shell) = me.upgrade() {
                shell.talk(TalkGesture::Pressed);
            }
            crate::core::clock::sleep_ms(ms);
            if let Some(shell) = me.upgrade() {
                shell.talk(TalkGesture::Released);
            }
        });
        true
    }

    /// Tests: hands-free on or off from local control, to measure it with the WAV phrase (which plays when the
    /// microphone opens). Only with `test_voice`, like `talk_for`. False if not allowed.
    pub fn hands_free_for_test(&self, on: bool) -> bool {
        if !self.test_voice.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        self.set_hands_free(on);
        true
    }

    pub fn attach(&self, run: Arc<Run>) {
        let _ = self.run.set(run);
        self.refresh();
    }

    // MARK: On hold

    /// The whole app on hold: it does not listen, look or spend, and the talk key is a normal key. What was running can
    /// go on afterwards. The parts themselves are stopped and started by `Live`, in its thread.
    pub fn set_paused(&self, on: bool) {
        let _pausing = self.pausing.lock().unwrap_or_else(|e| e.into_inner());
        let live = {
            let mut s = self.lock();
            if self.paused.swap(on, Ordering::SeqCst) == on {
                return;
            }
            let live = self.live();
            s.notice = None;
            if on {
                // An enable on its way ends in nothing.
                s.hands_request += 1;
                (s.holding, s.held, s.heard, s.unheard) = (false, Heard::Idle, None, false);
                s.hud.holding = false;
                s.hud.voice(false);
            } else if live.is_some() {
                s.voice_coming = true;
            } else if s.hands_free {
                self.listen(&mut s);
            }
            self.show(&mut s);
            live
        };
        if let Some(live) = &live {
            live.hold(on);
        }
        if on && let Some(run) = self.run() {
            run.bridge.clear_marks(crate::core::marks::Cleared::Escape);
            run.interrupt(Rejection::AppPaused);
        }
        if let Some(live) = live {
            live.settle();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn is_hands_free(&self) -> bool {
        self.lock().hands_free && !self.is_paused()
    }

    /// The voice is about to be another one. Its microphone closes, and that is not the user turning hands-free off.
    pub fn voice_leaves(&self) {
        let mut s = self.lock();
        s.hands_request += 1;
        s.voice_coming = true;
        if s.hands_free {
            s.hud.voice(false);
            self.show(&mut s);
        }
    }

    /// The voice is in place: hands-free goes on with it if the user still wants it.
    pub fn voice_ready(&self) {
        let mut s = self.lock();
        if !self.is_paused() && std::mem::take(&mut s.voice_coming) && s.hands_free {
            self.listen(&mut s);
        }
    }

    /// Opens the window of the settings, or brings it to the front. False if there is none yet, or not any more.
    pub fn open_panel(&self) -> bool {
        self.live().is_some_and(|live| !self.is_quitting() && live.open_panel())
    }

    /// How many times something has been shown. With `after`, it waits until there is something newer, at most `ms`.
    pub fn shown(&self, after: Option<u64>, ms: f64) -> u64 {
        let deadline = now_ms() + ms;
        let mut s = self.lock();
        while after == Some(s.shown) && !s.quit {
            let left = deadline - now_ms();
            if left <= 0.0 {
                break;
            }
            s = self.changed.wait_timeout(s, Duration::from_millis(left.ceil() as u64)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
        s.shown
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self) -> Option<&Arc<Run>> {
        self.run.get()
    }

    /// What the capsule says now. It is drawn with the lock held, so two threads do not race.
    fn screen(&self, s: &State) -> Screen {
        let lang = ui();
        if self.is_paused() {
            return Screen {
                title: lang.text("Paused", "En pausa").into(),
                detail: Some(s.notice.as_ref().map_or(lang.on_hold().into(), |n| lang.diagnostic(n))),
                rests: s.notice.is_none(),
                hint: lang.on_hold().into(),
                tone: Tone::Neutral,
                hands_free: false,
                active: false,
                resumable: false,
                gate: GateState::Resting,
                companion: s.companion,
                cursor: s.cursor,
                max_turns: s.max_turns,
                paused: true,
                said: false,
                told: false,
                unseen: false,
                lost: None,
            };
        }
        let hint = if s.unheard {
            Some(lang.text("No words heard. Try again.", "No se oyeron palabras. Prueba otra vez.").to_string())
        } else if let Some(why) = s.no_voice {
            Some(why.hint(lang).to_string())
        } else {
            Some(lang.talk_hint(s.talk_key))
        };
        let detail = match (s.hud.detail(), &s.notice, s.hud.phase()) {
            // While speaking, what has been heard so far; the title says if it is already acting.
            _ if s.heard.is_some() => s.heard.as_deref().map(heard_line),
            // Whoever reads how it ended may go on talking. It goes first: where there is little room, what is long is cut at its end.
            (Some(d), Some(n), _) if n != d && is_of_the_voice(n) && !s.hud.is_active() => Some(format!("{n}\n{d}")),
            (Some(d), _, _) => Some(d.to_string()),
            (None, Some(n), _) => Some(lang.diagnostic(n)),
            (None, None, Phase::Listening) if s.holding => {
                Some(format!("{} {}", lang.text("While you hold", "Mientras mantienes"), lang.talk_key(s.talk_key)))
            }
            (None, None, Phase::Ready) if s.hud.is_after_done() && !s.unheard && s.no_voice.is_none() => None,
            (None, None, Phase::Ready) => hint,
            _ => None,
        };
        let lost = s.notice.as_deref().into_iter().chain(s.hud.own_failure()).find(|said| is_of_the_voice(said) && !s.hud.is_active());
        // Why there is no voice is always said: nobody finds out by talking.
        let has_news = s.heard.is_some() || s.hud.detail().is_some() || s.notice.is_some() || s.no_voice.is_some();
        Screen {
            title: s.hud.title().to_string(),
            detail,
            rests: s.hud.phase() == Phase::Ready && !has_news,
            hint: lang.more_hint(s.talk_key),
            tone: s.hud.tone(),
            hands_free: s.hands_free,
            active: s.hud.is_active(),
            resumable: s.hud.is_resumable(),
            // In a phone, iOS says whether something listens.
            gate: if crate::phone::is_here() { s.hud.gate() } else { s.hud.light() },
            companion: s.companion,
            cursor: s.cursor,
            max_turns: s.max_turns,
            paused: false,
            // After a stop they are still on their way, and mean nothing.
            said: s.held == Heard::Transcribing && s.heard.is_some() && self.run().is_some_and(|run| run.bridge.is_holding_speech()),
            told: s.hud.is_told(),
            unseen: s.hud.is_unseen(),
            lost: lost.map(str::to_string),
        }
    }

    fn show(&self, s: &mut State) {
        // The capsule of a computer has taken it away by itself, and what comes now is about something else. In a phone it stays.
        if now_ms() - s.done_at >= DONE_MS && !crate::phone::is_here() {
            s.hud.put_done_away();
        }
        s.shown += 1;
        self.changed.notify_all();
        (self.render)(self.screen(s));
    }

    /// Something that can fix it was changed in the panel: what failed before is no longer news there.
    pub fn mend(&self) {
        self.lock().hud.mend();
        self.touch();
    }

    /// Something that the capsule does not say is different: the panel looks again.
    pub fn touch(&self) {
        self.lock().shown += 1;
        self.changed.notify_all();
    }

    /// How the app is, for the panel.
    pub fn summary(&self) -> Summary {
        let s = self.lock();
        let paused = self.is_paused();
        // How the last task ended is for the capsule, unless something does not work: that may be fixed in the panel.
        let failed = s.hud.has_failed();
        let halfway = !paused && s.hud.phase() == Phase::Paused;
        let busy = !paused && matches!(s.hud.phase(), Phase::Planning | Phase::Checking | Phase::Blocked);
        let shown = (paused || failed || halfway || s.hud.is_active()).then(|| self.screen(&s));
        let (calm, light) = if s.hud.hears() { (ui().text("Listening", "Escuchando"), GateState::Voice) } else { (ui().ready(), GateState::Idle) };
        Summary {
            gate: shown.as_ref().map_or(light, |s| s.gate),
            title: match shown {
                _ if halfway => half_done().into(),
                Some(shown) => shown.title,
                None => calm.into(),
            },
            trouble: match failed {
                _ if paused => None,
                true => s.hud.detail().map(str::to_string),
                false => s.notice.as_deref().or(s.lacking).map(|n| ui().diagnostic(n)),
            },
            busy,
            stops: busy || halfway || (!paused && s.hud.phase() == Phase::Waiting),
            paused,
            hands_free: s.hands_free,
            cursor: s.cursor,
        }
    }

    /// The app clicked or typed so little ago that it may still have an effect.
    pub fn has_just_acted(&self) -> bool {
        now_ms() - self.lock().acted_at < EFFECT_MS
    }

    // MARK: What happens

    pub fn event(&self, e: &Event) {
        // The own cursor appears as soon as the command is parsed, before the capsule.
        if matches!(e.kind, EventKind::Command | EventKind::Posted)
            && let Some(point) = e.point
            && self.lock().cursor == Some(true)
        {
            let pointer = self.pointer.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(pointer) = pointer {
                pointer(point, e.verb.as_deref().is_some_and(crate::cursor::presses));
            }
        }
        let close_voice = {
            let mut s = self.lock();
            // The end of its check says nothing new.
            let was_told = s.hud.is_told();
            s.hud.apply(e);
            if s.hud.phase() == Phase::Done && !was_told {
                s.done_at = now_ms();
            }
            s.last_run = s.last_run.max(e.run);
            if e.kind == EventKind::Posted {
                s.acted_at = now_ms();
            }
            // That nobody listens any more is still news when the task that was under way ends.
            let ends = e.kind.is_terminal() || e.kind == EventKind::Told;
            if e.kind == EventKind::Instruction || ends && !s.notice.as_deref().is_some_and(is_of_the_voice) {
                s.notice = None;
            }
            // A handoff for a new task is not its end: the end is that of the new one.
            if e.kind.is_terminal() && e.reason != Some(Rejection::Superseded) {
                s.results.push_back((e.run, result_of(e)));
                while s.results.len() > RESULTS_KEPT {
                    s.results.pop_front();
                }
                self.ended.notify_all();
            }
            self.show(&mut s);
            // Without the watcher, nothing said can act yet.
            e.reason == Some(Rejection::ListeningLost) && s.hands_free
        };
        if close_voice {
            self.set_hands_free(false);
        }
    }

    /// A gesture of the talk key, from the watcher thread: it waits for nothing.
    pub fn talk(&self, gesture: TalkGesture) {
        if self.is_paused() {
            return;
        }
        if gesture == TalkGesture::Pressed {
            (self.wake)();
            if let Some(run) = self.run() {
                run.open_connection();
            }
        }
        if let Some(run) = self.run() {
            run.bridge.talk(gesture);
        }
    }

    /// The user took control, or the watcher was lost. Esc also takes the marks away, with a task or without it.
    pub fn takeover(&self, reason: Rejection) {
        if let Some(run) = self.run() {
            if reason == Rejection::TakeoverEscape {
                run.bridge.clear_marks(crate::core::marks::Cleared::Escape);
            } else if reason.is_takeover() && run.bridge.user_input(reason, true) {
                // A guide was waiting for the user: their click and their mouse are part of it.
                return;
            }
            run.bridge.stop(reason);
        }
    }

    /// The user did something and that stops nothing (`only_esc_stops`): it may be the step a guide waits for.
    pub fn user_input(&self, what: Rejection) {
        if let Some(run) = self.run() {
            run.bridge.user_input(what, false);
        }
    }

    pub fn talk_key(&self, event: TalkKeyEvent) {
        let lang = ui();
        let notice = match event {
            TalkKeyEvent::Voice(status) => return self.held(status),
            TalkKeyEvent::ToggleHandsFree => {
                // Two taps just before the pause can be told after it.
                if !self.is_paused() {
                    self.set_hands_free(!self.is_hands_free());
                }
                return;
            }
            TalkKeyEvent::NeedsMicrophone => lang
                .text(
                    "The microphone is not available. Check the microphone privacy settings of Windows.",
                    "El micrófono no está disponible. Mira la privacidad del micrófono de Windows.",
                )
                .to_string(),
            TalkKeyEvent::Failed(e) if is_of_the_limit(&e) => {
                let mut s = self.lock();
                if !self.is_paused() {
                    tell_the_limit(&mut s, &e);
                    self.show(&mut s);
                }
                return;
            }
            TalkKeyEvent::Failed(e) => {
                let why = if e.hint.is_empty() { &e.code } else { &e.hint };
                let why = lang.message(why).trim_end_matches('.');
                match lang {
                    Locale::En => format!("The microphone did not start: {why}. You can type the task."),
                    Locale::Es => format!("El micrófono no arrancó: {why}. Puedes escribir la tarea."),
                }
            }
        };
        let mut s = self.lock();
        if !self.is_paused() {
            s.notice = Some(notice);
            self.show(&mut s);
        }
    }

    /// What counts for the voice of the current phrase, from the key or hands-free: what has been transcribed so far
    /// is seen in the capsule while speaking, and goes away when the full phrase arrives.
    pub fn voice_event(&self, e: &VoiceEvent) {
        let mut s = self.lock();
        match e {
            VoiceEvent::SpeechStarted => s.heard = None,
            VoiceEvent::Partial(text, _) => {
                let text = text.trim();
                if text.is_empty() || s.heard.as_deref() == Some(text) {
                    return;
                }
                s.heard = Some(text.to_string());
            }
            VoiceEvent::Final(text, accepted) => {
                s.heard = None;
                // If it was already acting with the first words, the capsule now says the full phrase.
                if *accepted {
                    s.hud.whole_words(text);
                }
            }
            VoiceEvent::Failed(e) if is_of_the_limit(e) => tell_the_limit(&mut s, e),
            VoiceEvent::Empty | VoiceEvent::Closed | VoiceEvent::Failed(_) => {
                if s.heard.take().is_none() {
                    return;
                }
            }
            _ => return,
        }
        self.show(&mut s);
    }

    fn held(&self, status: VoiceStatus) {
        let mut s = self.lock();
        if self.is_paused() {
            // The end of what was open when the app was put on hold: it has already been told.
            return;
        }
        if status == VoiceStatus::Unheard {
            s.unheard = true;
            self.show(&mut s);
            return;
        }
        let was_heard = s.held != Heard::Idle;
        s.holding = status == VoiceStatus::Speaking;
        s.held = match status {
            VoiceStatus::Speaking => Heard::Speaking,
            VoiceStatus::Transcribing => Heard::Transcribing,
            _ => Heard::Idle,
        };
        s.hud.holding = s.holding;
        if s.holding {
            s.unheard = false;
            s.notice = None;
            s.hud.voice(true);
        } else if was_heard && s.held == Heard::Idle {
            // Listening lasts while transcribing; what was covered returns when it ends. Hands-free can have been turned on meanwhile.
            if s.hands_free && !s.voice_coming { s.hud.voice_waiting() } else { s.hud.voice(false) }
        }
        if status == VoiceStatus::Failed {
            let lang = ui();
            let key = lang.talk_key(s.talk_key);
            s.notice = Some(match lang {
                Locale::En => format!("The voice stopped. Hold {key} to try again, or type the task."),
                Locale::Es => format!("La voz se paró. Mantén {key} para probar otra vez, o escribe."),
            });
        }
        self.show(&mut s);
    }

    fn hands_free_status(&self, status: VoiceStatus, request: u64) {
        let mut s = self.lock();
        if request != s.hands_request {
            return;
        }
        match status {
            VoiceStatus::Listening => s.hud.voice_waiting(),
            VoiceStatus::Speaking => {
                (self.wake)();
                s.hud.voice(true);
            }
            VoiceStatus::Transcribing | VoiceStatus::Unheard => {}
            VoiceStatus::Off => {
                s.hands_free = false;
                s.hud.voice(false);
            }
            VoiceStatus::Failed => {
                // Whoever has said why has turned it off too.
                if std::mem::take(&mut s.hands_free) {
                    s.notice = Some(voice_lost().into());
                }
                s.hud.voice(false);
            }
        }
        self.show(&mut s);
    }

    /// Whether the user has where to press the talk key now.
    pub fn set_at_hand(&self, is: bool) {
        if let Some(run) = self.run() {
            run.set_at_hand(is);
        }
    }

    /// The system has given the microphone of hands-free to something else. It is told as when the voice is lost: it is not the
    /// user who turns it off, and what they were saying has no end.
    pub fn lose_hands_free(&self) {
        let Some(run) = self.run() else { return };
        let request = {
            let s = self.lock();
            if !s.hands_free {
                return;
            }
            s.hands_request
        };
        self.hands_free_status(VoiceStatus::Failed, request);
        run.lose_voice();
    }

    /// Turns hands-free on or off. With the app on hold, or before its voice is back, it listens to nothing: it is for when
    /// there is a voice.
    pub fn set_hands_free(&self, on: bool) {
        let Some(run) = self.run() else { return };
        {
            let mut s = self.lock();
            s.hands_free = on;
            if on && !self.is_paused() && !s.voice_coming {
                return self.listen(&mut s);
            }
            if !on {
                s.hands_request += 1;
                s.hud.voice(false);
            }
            self.show(&mut s);
        }
        if !on {
            run.stop_voice();
        }
    }

    /// Opens the microphone of hands-free. It waits for the previous one to close: it runs in its own thread. Its turn is
    /// taken here, so if it is turned off before that thread starts, it opens nothing.
    fn listen(&self, s: &mut State) {
        let Some(run) = self.run().cloned() else { return };
        s.hands_request += 1;
        let request = s.hands_request;
        if s.notice.as_deref().is_some_and(is_of_the_voice) {
            s.notice = None;
        }
        self.show(s);
        let turn = run.stop_voice();
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("hands-free".into()).spawn(move || {
            let status_me = me.clone();
            let on_status = Arc::new(move |status: VoiceStatus| {
                if let Some(shell) = status_me.upgrade() {
                    shell.hands_free_status(status, request);
                }
            });
            if let Err(e) = run.start_voice(turn, on_status) {
                if let Some(shell) = me.upgrade() {
                    let mut s = shell.lock();
                    if s.hands_request == request && e.code != "cancelled" {
                        s.hands_free = false;
                        s.hud.voice(false);
                        if is_of_the_limit(&e) {
                            tell_the_limit(&mut s, &e);
                            return shell.show(&mut s);
                        }
                        let lang = ui();
                        let why = if e.hint.is_empty() { &e.code } else { &e.hint };
                        let why = lang.message(why).trim_end_matches('.');
                        let failed = lang.text("Hands-free did not start", "Manos libres no arrancó");
                        s.notice = Some(format!("{failed}: {why}."));
                        shell.show(&mut s);
                    }
                }
            }
        });
    }

    // MARK: What the user chooses

    pub fn choose(&self, choice: Choice) {
        if choice == Choice::Companion {
            self.toggle_companion();
            return;
        }
        if choice == Choice::Cursor {
            self.toggle_cursor();
            return;
        }
        if let Choice::MaxTurns(turns) = choice {
            self.choose_max_turns(turns);
            return;
        }
        if let Choice::Pause(on) = choice {
            self.set_paused(on);
            return;
        }
        if choice == Choice::Panel {
            if !self.open_panel() {
                self.notice(crate::panel::window::NOT_OPENED);
            }
            return;
        }
        // On hold nothing starts: neither a task nor the capture for it.
        if self.is_paused() && matches!(choice, Choice::Typing | Choice::Task(_) | Choice::Continue) {
            return;
        }
        let Some(run) = self.run().cloned() else {
            if choice == Choice::Quit {
                self.quit();
            }
            return;
        };
        match choice {
            Choice::Typing => {
                (self.wake)();
                run.pause_for_typing();
            }
            Choice::Task(text) => {
                (self.wake)();
                run.submit(&text);
            }
            // The other way round from what the menu shows.
            Choice::HandsFree => self.set_hands_free(!self.is_hands_free()),
            Choice::Companion | Choice::Cursor | Choice::MaxTurns(_) | Choice::Pause(_) | Choice::Panel => {}
            Choice::Continue => run.continue_task(),
            Choice::Stop => {
                run.stop();
                let mut s = self.lock();
                s.hud.stopped_by_user();
                self.show(&mut s);
            }
            Choice::Quit => self.quit(),
        }
    }

    /// A task that comes from outside (local control), as if it had been typed.
    pub fn submit(&self, text: &str) {
        self.choose(Choice::Task(text.to_string()));
    }

    /// The newest task seen: whatever finishes after sending something is newer than it.
    pub fn last_run(&self) -> u64 {
        self.lock().last_run
    }

    /// The end of the newest first task that `after`, waiting at most `timeout_ms`.
    pub fn wait_result(&self, after: u64, timeout_ms: f64) -> Option<Value> {
        let deadline = now_ms() + timeout_ms;
        let mut s = self.lock();
        loop {
            if let Some((_, r)) = s.results.iter().find(|(run, _)| *run > after) {
                return Some(r.clone());
            }
            let left = deadline - now_ms();
            if left <= 0.0 || s.quit {
                return None;
            }
            s = self.ended.wait_timeout(s, Duration::from_millis(left.min(1000.0) as u64)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// What is currently visible, for local control.
    pub fn status(&self) -> Value {
        let s = self.lock();
        let screen = self.screen(&s);
        json!({
            "phase": s.hud.phase_name(),
            "title": screen.title,
            "detail": screen.detail,
            "active": screen.active,
            "resumable": screen.resumable,
            "paused": screen.paused,
            "hands_free": screen.hands_free,
            "last_run": s.last_run,
            "last_result": s.results.back().map(|(_, r)| r.clone()),
        })
    }

    pub fn stop(&self) {
        self.choose(Choice::Stop);
    }

    /// The same, for a button that can still be there when the task has just ended: how it ended is not covered.
    pub fn stop_task(&self) {
        if self.summary().stops {
            self.stop();
        } else if let Some(run) = self.run() {
            // The user knows that it is done, but it can still be being checked.
            run.stop();
        }
    }

    /// Takes the app off its hold or, if it is not on hold, goes on with the task that was interrupted.
    pub fn resume(&self) {
        if self.is_paused() {
            self.set_paused(false);
        } else {
            self.choose(Choice::Continue);
        }
    }

    /// A notice that stops nothing: it shows below the title until the next task.
    pub fn notice(&self, text: &str) {
        let mut s = self.lock();
        // As it comes: the language can change while it is there.
        s.notice = Some(text.into());
        self.show(&mut s);
    }

    /// What a notice said is no longer so.
    pub fn take_back(&self, text: &str) {
        let mut s = self.lock();
        if s.notice.as_deref() == Some(text) {
            s.notice = None;
            self.show(&mut s);
        }
    }

    /// What the system does not let the app do now, if there is something. The capsule says it once, as a notice; the panel,
    /// for as long as it lasts.
    pub fn lacks(&self, what: Option<&'static str>) {
        let mut s = self.lock();
        if s.lacking == what {
            return;
        }
        if what.is_some() || s.notice.as_deref() == s.lacking {
            s.notice = what.map(str::to_string);
        }
        s.lacking = what;
        self.show(&mut s);
    }

    pub fn fail(&self, text: &str) {
        let mut s = self.lock();
        s.hud.fail(&ui().diagnostic(text));
        self.show(&mut s);
    }

    pub fn quit(&self) {
        self.lock().quit = true;
        self.quit.notify_all();
        self.changed.notify_all();
    }

    pub fn is_quitting(&self) -> bool {
        self.lock().quit
    }

    /// Waits for the user to choose Exit.
    pub fn wait_quit(&self) {
        let mut s = self.lock();
        while !s.quit {
            s = self.quit.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::EventKind;

    fn shell(voice: bool) -> (Arc<Shell>, Arc<Mutex<Vec<Screen>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let no_voice = (!voice).then_some(NoVoice::NoKey);
        let s = Shell::new(Box::new(move |screen| sink.lock().unwrap().push(screen)), Box::new(|| {}), no_voice, "Right Ctrl");
        (s, seen)
    }

    fn last(seen: &Arc<Mutex<Vec<Screen>>>) -> Screen {
        seen.lock().unwrap().last().cloned().unwrap()
    }

    #[test]
    fn ready_says_how_to_talk_or_type() {
        let (s, seen) = shell(true);
        s.refresh();
        assert_eq!(last(&seen).title, ui().text("Ready", "Listo"));
        assert!(last(&seen).detail.unwrap().contains(ui().text("Hold Right Ctrl", "Mantén Ctrl derecho")));
        assert_eq!(s.status()["phase"], "ready");
        let (s, seen) = shell(false);
        s.refresh();
        assert!(last(&seen).detail.unwrap().contains(ui().text("OpenAI API key", "clave de OpenAI")));
        // The key arrives, and the talk key is another: it says so at once, without starting again.
        s.set_voice(None, "F13");
        assert!(last(&seen).detail.unwrap().contains("F13"));
    }

    #[test]
    fn on_hold_it_says_so_and_nothing_starts() {
        let (s, seen) = shell(true);
        s.set_companion(Companion::Moving, None);
        s.held(VoiceStatus::Speaking);
        s.voice_event(&VoiceEvent::Partial("open the".into(), Some(1)));
        s.choose(Choice::Pause(true));
        let shown = last(&seen);
        assert!(shown.paused && !shown.active && !shown.resumable && !shown.hands_free);
        assert_eq!(shown.title, ui().text("Paused", "En pausa"));
        assert_eq!(shown.detail.as_deref(), Some(ui().on_hold()));
        assert_eq!((shown.gate, shown.companion), (GateState::Resting, Companion::Moving));
        assert_eq!(s.status()["paused"], true);
        // What was open ends, and what arrives late does not wake it up.
        let before = seen.lock().unwrap().len();
        s.held(VoiceStatus::Listening);
        s.choose(Choice::Typing);
        s.submit("open the calculator");
        assert_eq!(seen.lock().unwrap().len(), before);
        s.event(&Event::new(EventKind::Stopped, 1).reason(Rejection::AppPaused));
        assert!(last(&seen).paused);
        // Afterwards, the task that was half way is offered again. It does not go on alone.
        s.resume();
        let shown = last(&seen);
        assert!(!shown.paused && shown.resumable);
        assert_eq!(shown.detail.as_deref(), Some(Rejection::AppPaused.user_text(ui())));
        assert_eq!(s.status()["paused"], false);
        assert_eq!((s.summary().title.as_str(), s.summary().trouble), (ui().text("Half done", "A medias"), None));
    }

    /// Regression test: the hand that goes to the button of the panel to stop a task pauses it on its way, and there it found another
    /// button, the one that puts the whole app on hold.
    #[test]
    fn what_a_hand_pauses_on_its_way_to_stop_it_can_still_be_stopped() {
        let (s, _) = shell(true);
        let how = || {
            let now = s.summary();
            (now.title, now.busy, now.stops)
        };
        assert_eq!(how(), (ui().ready().to_string(), false, false));
        s.event(&Event::new(EventKind::Instruction, 1));
        assert_eq!(how(), (ui().text("Thinking", "Pensando").to_string(), true, true));
        s.event(&Event::new(EventKind::Stopped, 1).reason(Rejection::TakeoverMove));
        // Not «Paused»: there, that is the whole app.
        assert_eq!(how(), (ui().text("Half done", "A medias").to_string(), false, true));
        assert_eq!(s.summary().gate, GateState::Resting);
        s.event(&Event::new(EventKind::Instruction, 2));
        s.event(&Event::new(EventKind::Waiting, 2));
        assert_eq!(how(), (ui().text("Your turn", "Tu turno").to_string(), false, true));
        s.choose(Choice::Pause(true));
        assert_eq!(how(), (ui().text("Paused", "En pausa").to_string(), false, false));
    }

    #[test]
    fn the_panel_says_what_does_not_work_until_something_is_changed() {
        let (s, seen) = shell(true);
        s.event(&Event::new(EventKind::Finished, 1).note("Calculator open"));
        assert_eq!((s.summary().title.as_str(), s.summary().trouble), (ui().ready(), None), "how a task ended is for the capsule");
        s.event(&Event::new(EventKind::Failed, 2).reason(Rejection::BudgetSpent));
        let why = Rejection::BudgetSpent.user_text(ui());
        assert_eq!((s.summary().title.as_str(), s.summary().trouble.as_deref()), (ui().text("Failed", "Falló"), Some(why)));
        s.mend();
        assert_eq!((s.summary().title.as_str(), s.summary().trouble), (ui().ready(), None));
        // It can still be continued, now with a higher limit.
        s.refresh();
        assert!(last(&seen).resumable && last(&seen).detail.as_deref() == Some(why));
        // With another key the capsule does not say it either.
        s.event(&Event::new(EventKind::Failed, 3).reason(Rejection::ModelFailed));
        s.notice("the voice stopped");
        s.another_key();
        assert_eq!((last(&seen).title.as_str(), last(&seen).detail.clone()), (ui().text("Half done", "A medias"), None));
        assert!(last(&seen).resumable);
        assert_eq!((s.summary().title.as_str(), s.summary().trouble), (ui().text("Half done", "A medias"), None));
    }

    #[test]
    fn a_microphone_that_fails_late_says_nothing_on_hold() {
        let (s, seen) = shell(true);
        s.choose(Choice::Pause(true));
        s.talk_key(TalkKeyEvent::Failed(crate::core::model::ModelError::new("microphone", "The microphone did not open.")));
        s.talk_key(TalkKeyEvent::NeedsMicrophone);
        assert_eq!(last(&seen).detail.as_deref(), Some(ui().on_hold()));
        // What goes wrong with something chosen on hold does say so.
        s.choose(Choice::Panel);
        assert_eq!(last(&seen).detail, Some(ui().diagnostic(crate::panel::window::NOT_OPENED)));
        s.choose(Choice::Pause(false));
        assert!(last(&seen).detail.unwrap().contains(ui().talk_key("Right Ctrl")));
        s.talk_key(TalkKeyEvent::NeedsMicrophone);
        assert!(last(&seen).detail.unwrap().contains("Windows"));
    }

    #[test]
    fn the_panel_keeps_saying_what_the_system_does_not_let_it_do() {
        let (s, seen) = shell(true);
        s.lacks(Some("no keyboard"));
        assert_eq!((last(&seen).detail.as_deref(), s.summary().trouble.as_deref()), (Some("no keyboard"), Some("no keyboard")));
        s.event(&Event::new(EventKind::Instruction, 1));
        s.event(&Event::new(EventKind::Finished, 1).note("Calculator open"));
        s.mend();
        // The capsule says it once.
        s.lacks(Some("no keyboard"));
        assert_eq!((last(&seen).detail.as_deref(), s.summary().trouble.as_deref()), (Some("Calculator open"), Some("no keyboard")));
        s.notice("something else");
        assert_eq!(s.summary().trouble.as_deref(), Some("something else"));
        s.lacks(None);
        assert_eq!(s.summary().trouble.as_deref(), Some("something else"), "it is about another thing");
        s.lacks(Some("the key is taken"));
        s.lacks(None);
        assert_eq!(s.summary().trouble, None, "it was no longer so");
        s.lacks(Some("no keyboard"));
        s.choose(Choice::Pause(true));
        assert_eq!(s.summary().trouble, None, "on hold nothing is missing");
    }

    /// Regression test: with something to say of the task that was under way, nobody said that the voice had stopped meanwhile.
    #[test]
    fn a_voice_that_is_lost_while_it_works_is_said_with_how_it_ended() {
        let (s, seen) = shell(true);
        let voice = listening(&s);
        s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
        voice(VoiceStatus::Failed);
        let shown = last(&seen);
        assert!(!shown.detail.unwrap().contains(voice_lost()) && shown.lost.is_none(), "what it does is what there is to see");
        for kind in [EventKind::Told, EventKind::Finished] {
            s.event(&Event::new(kind, 1).note("Calculator open"));
            let shown = last(&seen);
            assert_eq!(shown.detail.unwrap(), format!("{}\nCalculator open", voice_lost()));
            assert_eq!(shown.lost.as_deref(), Some(voice_lost()));
        }
        // It is of that time only.
        s.event(&Event::new(EventKind::Instruction, 2).note("close it"));
        s.event(&Event::new(EventKind::Finished, 2).note("Calculator closed"));
        let shown = last(&seen);
        assert_eq!((shown.detail.as_deref(), shown.lost), (Some("Calculator closed"), None));
    }

    #[test]
    fn whoever_waits_for_something_new_is_woken_up() {
        let (s, _) = shell(true);
        let seen = s.shown(None, 0.0);
        assert_eq!(s.shown(Some(seen), 20.0), seen, "nothing new");
        let waiting = s.clone();
        let t = std::thread::spawn(move || waiting.shown(Some(seen), 5000.0));
        s.notice("something");
        assert_eq!(t.join().unwrap(), seen + 1);
        let waiting = s.clone();
        let t = std::thread::spawn(move || waiting.shown(Some(seen + 1), 60_000.0));
        s.quit();
        assert_eq!(t.join().unwrap(), seen + 1);
    }

    #[test]
    fn the_companion_follows_the_task_and_hides_from_the_menu() {
        let (s, seen) = shell(true);
        s.set_companion(Companion::Still, None);
        assert_eq!((last(&seen).gate, last(&seen).companion), (GateState::Idle, Companion::Still));
        s.held(VoiceStatus::Speaking);
        assert_eq!(last(&seen).gate, GateState::Voice);
        s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
        s.held(VoiceStatus::Listening);
        assert_eq!(last(&seen).gate, GateState::Thinking);
        // With no task running, the menu also hides it; and it returns to how it was (quiet).
        s.choose(Choice::Companion);
        assert_eq!(last(&seen).companion, Companion::Hidden);
        s.choose(Choice::Companion);
        assert_eq!(last(&seen).companion, Companion::Still);
    }

    /// `max_steps` has no limit by default, and it can also be changed from the menu.
    #[test]
    fn steps_per_task_are_chosen_in_the_menu_and_kept() {
        assert_eq!([0, 20, 40, 80, 30, 100].map(next_turns), [20, 40, 80, 0, 40, 0]);
        let dir = std::env::temp_dir().join(format!("steps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (s, seen) = shell(true);
        s.set_companion(Companion::Moving, Some(dir.clone()));
        s.set_max_turns(0);
        assert_eq!(last(&seen).max_turns, 0);
        s.choose(Choice::MaxTurns(next_turns(0)));
        assert_eq!(last(&seen).max_turns, 20);
        assert_eq!(crate::config::Config::load(&dir).unwrap().max_turns, 20);
        s.choose(Choice::MaxTurns(0));
        assert_eq!(crate::config::Config::load(&dir).unwrap().max_turns, 0);
        std::fs::remove_file(dir.join(crate::config::FILE)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn the_cursor_goes_where_the_order_points_only_when_it_is_on() {
        use crate::core::geometry::Point;
        let (s, seen) = shell(true);
        s.set_companion(Companion::Moving, None);
        // Without a system cursor (Linux), the menu does not have it and choosing it does nothing.
        assert_eq!(last(&seen).cursor, None);
        s.choose(Choice::Cursor);
        assert_eq!(last(&seen).cursor, None);
        let flights: Arc<Mutex<Vec<(Point, bool)>>> = Arc::default();
        let log = flights.clone();
        s.set_cursor(false, Arc::new(move |p, press| log.lock().unwrap().push((p, press))));
        assert_eq!(last(&seen).cursor, Some(false));
        let mut click = Event::new(EventKind::Command, 1);
        click.verb = Some("double_click".into());
        click.point = Some(Point::new(300.0, 200.0));
        s.event(&click);
        assert!(flights.lock().unwrap().is_empty());
        s.choose(Choice::Cursor);
        assert_eq!(last(&seen).cursor, Some(true));
        s.event(&click);
        let mut scroll = Event::new(EventKind::Command, 1);
        scroll.verb = Some("scroll".into());
        scroll.point = Some(Point::new(10.0, 20.0));
        s.event(&scroll);
        // A command without a place (a key) does not move it.
        let mut key = Event::new(EventKind::Command, 1);
        key.verb = Some("key".into());
        s.event(&key);
        assert_eq!(*flights.lock().unwrap(), vec![(Point::new(300.0, 200.0), true), (Point::new(10.0, 20.0), false)]);
        // The place of a `click_when` is only known once it has clicked.
        let mut found = Event::new(EventKind::Posted, 1);
        (found.verb, found.point) = (Some("click".into()), Some(Point::new(50.0, 60.0)));
        s.event(&found);
        assert_eq!(flights.lock().unwrap().last(), Some(&(Point::new(50.0, 60.0), true)));
    }

    #[test]
    fn holding_the_key_listens_and_the_words_plan() {
        let (s, seen) = shell(true);
        s.held(VoiceStatus::Speaking);
        let shown = last(&seen);
        assert_eq!((shown.title.as_str(), shown.tone), (ui().text("Listening", "Escuchando"), Tone::Warning));
        assert_eq!(shown.detail.as_deref(), Some(ui().text("While you hold Right Ctrl", "Mientras mantienes Ctrl derecho")));
        s.held(VoiceStatus::Transcribing);
        assert_eq!(last(&seen).title, ui().text("Listening", "Escuchando"));
        s.event(&Event::new(EventKind::Instruction, 1).note("open the notepad"));
        s.held(VoiceStatus::Listening);
        assert_eq!(last(&seen).title, ui().text("Thinking", "Pensando"));
        s.event(&Event::new(EventKind::Finished, 1));
        assert_eq!((last(&seen).title.as_str(), last(&seen).tone), (ui().text("Done", "Hecho"), Tone::Success));
    }

    /// Hands-free on, and its microphone open.
    fn listening(seen_by: &Arc<Shell>) -> impl Fn(VoiceStatus) {
        let request = {
            let mut s = seen_by.lock();
            s.hands_free = true;
            s.hands_request
        };
        seen_by.hands_free_status(VoiceStatus::Listening, request);
        let shell = seen_by.clone();
        move |status| shell.hands_free_status(status, request)
    }

    /// Whoever looks only at the drop knows by its light whether what they say is heard. What there is to read stays.
    #[test]
    fn with_the_microphone_of_hands_free_open_the_light_always_says_so() {
        let calm = [
            Event::new(EventKind::Finished, 1).note("Calculator open"),
            Event::new(EventKind::Stopped, 1).reason(Rejection::TakeoverEscape),
            Event::new(EventKind::Stopped, 1).reason(Rejection::Stuck),
            Event::new(EventKind::Failed, 1).reason(Rejection::Stuck),
            Event::new(EventKind::Asked, 1).note("To which of the two?"),
            Event::new(EventKind::Answered, 1).note("It is ten"),
            Event::new(EventKind::FinishedWithoutAction, 1),
            Event::new(EventKind::FinishedUnverified, 1).note("The list is empty"),
            Event::new(EventKind::Waiting, 1),
        ];
        for end in calm {
            let (s, seen) = shell(true);
            // How it would be with nobody listening.
            s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
            s.event(&end);
            let deaf = last(&seen);
            let (s, seen) = shell(true);
            let voice = listening(&s);
            voice(VoiceStatus::Speaking);
            s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
            voice(VoiceStatus::Listening);
            s.event(&end);
            let shown = last(&seen);
            assert!(deaf.gate != GateState::Voice && shown.gate == GateState::Voice, "{:?}: {:?}", end.kind, shown.gate);
            assert_eq!((&shown.title, &shown.detail, shown.tone), (&deaf.title, &deaf.detail, deaf.tone), "{:?}", end.kind);
            assert_eq!(s.summary().gate, GateState::Voice, "{:?}, in the settings", end.kind);
            // And it stops saying so when it closes.
            voice(VoiceStatus::Off);
            assert_eq!(last(&seen).gate, deaf.gate, "{:?}", end.kind);
        }
        // On hold it does not listen, and does not look as if it did.
        let (s, seen) = shell(true);
        let _voice = listening(&s);
        s.set_paused(true);
        assert_eq!(last(&seen).gate, GateState::Resting);
    }

    /// Hands-free is still on when a task ends. Five seconds later the capsule closed by itself and said «Ready».
    #[test]
    fn after_done_the_capsule_says_that_it_goes_on_listening() {
        use crate::capsule::{Said, View};
        use crate::core::geometry::Rect;
        let (s, seen) = shell(true);
        let voice = listening(&s);
        let five_seconds_later = |screen: Screen| {
            let mut said = Said::new(View::of(screen, Rect::new(0.0, 0.0, 1920.0, 1080.0)), 0.0);
            said.say(View::back_to_ready, DONE_MS);
            // Nobody has the pointer on it.
            (said.view.title.clone(), said.view.tone, said.view.active, said.view.gate, said.is_open(60_000.0))
        };
        let before = five_seconds_later(last(&seen));
        assert_eq!(before, (ui().text("Listening", "Escuchando").to_string(), Tone::Accent, true, GateState::Voice, true));
        voice(VoiceStatus::Speaking);
        s.event(&Event::new(EventKind::Instruction, 1).note("open the notepad"));
        voice(VoiceStatus::Listening);
        s.event(&Event::new(EventKind::Finished, 1).note("Notepad open"));
        assert_eq!(last(&seen).detail.as_deref(), Some("Notepad open"), "first there is something to read");
        assert_eq!(five_seconds_later(last(&seen)), before);
    }

    /// The capsule has taken it away by itself after a while. A setting says nothing of the last task, and still less «Forget it all».
    #[test]
    fn what_was_said_of_a_task_does_not_come_back_with_a_setting() {
        use crate::capsule::{Said, View};
        use crate::core::geometry::Rect;
        let display = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let settings: [(&str, fn(&Shell)); 3] =
            [("the steps of a task", |s| s.set_max_turns(20)), ("forget it all", |s| s.forgotten()), ("the drop", |s| s.set_companion(Companion::Still, None))];
        for (name, set) in settings {
            for hands_free in [false, true] {
                let (s, seen) = shell(true);
                let _voice = hands_free.then(|| listening(&s));
                s.event(&Event::new(EventKind::Instruction, 1).note("how much is there in the account"));
                s.event(&Event::new(EventKind::Finished, 1).note("There are 1,234 euros"));
                // Before that it is still being read.
                s.refresh();
                assert_eq!(last(&seen).detail.as_deref(), Some("There are 1,234 euros"), "{name}");
                let mut said = Said::new(View::of(last(&seen), display), 0.0);
                said.say(View::back_to_ready, DONE_MS);
                s.lock().done_at -= DONE_MS;
                set(&s);
                said.say(|view| *view = View::of(last(&seen), display), 60_000.0);
                let title = if hands_free { ui().text("Listening", "Escuchando") } else { ui().ready() };
                let is_open = said.is_open(60_000.0);
                assert_eq!((said.view.title.as_str(), said.view.detail, is_open), (title, None, hands_free), "{name}, hands-free: {hands_free}");
            }
        }
    }

    /// Neither typing nor talking again gets round it.
    #[test]
    fn when_the_limit_stops_the_voice_it_says_why() {
        let why = Rejection::BudgetSpent.user_text(ui());
        let spent = || error("budget_spent");
        // Turned off by it, with what it had begun to hear.
        let (s, seen) = shell(true);
        let voice = listening(&s);
        voice(VoiceStatus::Speaking);
        s.voice_event(&VoiceEvent::Partial("open the".into(), Some(1)));
        s.voice_event(&VoiceEvent::Failed(spent()));
        voice(VoiceStatus::Failed);
        let shown = last(&seen);
        assert_eq!((shown.title.as_str(), shown.detail.as_deref()), (ui().text("Failed", "Falló"), Some(why)));
        assert!(!shown.hands_free && shown.gate == GateState::Worried);
        assert_eq!(shown.lost.as_deref(), Some(why));
        // With the key, before it opens, also over an answer.
        for answered in [false, true] {
            let (s, seen) = shell(true);
            if answered {
                s.event(&Event::new(EventKind::Answered, 1).note("It is ten"));
            }
            s.talk_key(TalkKeyEvent::Failed(spent()));
            assert_eq!(last(&seen).detail.as_deref(), Some(why), "answered: {answered}");
        }
        // A task that goes on can still be stopped, and says it by itself if it asks for more. If not, it is said with how it ends.
        for (end, detail) in [
            (Event::new(EventKind::Finished, 1).note("Calculator open"), format!("{why}\nCalculator open")),
            (Event::new(EventKind::Failed, 1).reason(Rejection::BudgetSpent), why.to_string()),
        ] {
            let (s, seen) = shell(true);
            let voice = listening(&s);
            s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
            s.voice_event(&VoiceEvent::Failed(spent()));
            voice(VoiceStatus::Failed);
            assert!(last(&seen).active && last(&seen).lost.is_none());
            s.event(&end);
            assert_eq!((last(&seen).detail, last(&seen).lost.as_deref()), (Some(detail), Some(why)));
        }
        // What has just ended has not been read yet, and it is paid for as well.
        for end in [
            Event::new(EventKind::Answered, 1).note("It is ten"),
            Event::new(EventKind::Asked, 1).note("Which one?"),
            Event::new(EventKind::Told, 1).note("Calculator open"),
            Event::new(EventKind::Finished, 1).note("Calculator open"),
            Event::new(EventKind::FinishedUnverified, 1).note("Nothing changed"),
            Event::new(EventKind::Failed, 1).reason(Rejection::StaleTarget),
            Event::new(EventKind::Stopped, 1).reason(Rejection::TakeoverMove),
        ] {
            let (s, seen) = shell(true);
            let voice = listening(&s);
            s.event(&Event::new(EventKind::Instruction, 1).note("what time is it"));
            s.event(&end);
            let before = last(&seen);
            s.voice_event(&VoiceEvent::Failed(spent()));
            voice(VoiceStatus::Failed);
            let shown = last(&seen);
            assert_eq!((&shown.title, shown.resumable, shown.hands_free), (&before.title, before.resumable, false), "{end:?}");
            assert_eq!(shown.detail, before.detail.map(|read| format!("{why}\n{read}")).or(Some(why.into())), "{end:?}");
            assert_eq!(shown.lost.as_deref(), Some(why), "{end:?}");
        }
        // With nobody who listened, it is only of the task.
        let (s, seen) = shell(true);
        s.event(&Event::new(EventKind::Instruction, 1).note("open the calculator"));
        s.event(&Event::new(EventKind::Failed, 1).reason(Rejection::BudgetSpent));
        assert_eq!((last(&seen).detail.as_deref(), last(&seen).lost), (Some(why), None));
    }

    #[test]
    fn the_words_show_while_speaking_and_the_title_says_when_it_acts() {
        let (s, seen) = shell(true);
        let shown = |seen: &Arc<Mutex<Vec<Screen>>>| (last(seen).title, last(seen).detail.unwrap_or_default());
        s.held(VoiceStatus::Speaking);
        s.voice_event(&VoiceEvent::SpeechStarted);
        s.voice_event(&VoiceEvent::Partial("open the".into(), Some(1)));
        assert_eq!(shown(&seen), (ui().text("Listening", "Escuchando").into(), ui().quote("open the")));
        // With two words it already acts; the ones that follow keep showing, with the title of what it does.
        s.event(&Event::new(EventKind::Instruction, 1).note("open the"));
        s.voice_event(&VoiceEvent::Partial("open the calculator and".into(), Some(1)));
        assert_eq!(shown(&seen), (ui().text("Thinking", "Pensando").into(), ui().quote("open the calculator and")));
        let whole = "open the calculator and multiply 12 by 34";
        s.voice_event(&VoiceEvent::Final(whole.into(), true));
        assert_eq!(shown(&seen).1, ui().quote(whole));
        // A new sentence starts without the words of the previous one.
        s.voice_event(&VoiceEvent::SpeechStarted);
        s.voice_event(&VoiceEvent::Empty);
        assert_eq!(shown(&seen).1, ui().quote(whole));
    }

    #[test]
    fn a_long_sentence_shows_its_end() {
        assert_eq!(heard_line("hello"), ui().quote("hello"));
        let long = format!("{} and at the end look up the weather in Madrid", "word ".repeat(30));
        let line = heard_line(&long);
        assert!(line.contains("…word") && line.contains("the weather in Madrid"), "{line}");
        assert!(line.chars().count() <= HEARD_CHARS + 3);
    }

    #[test]
    fn nothing_heard_is_said() {
        let (s, seen) = shell(true);
        s.held(VoiceStatus::Speaking);
        s.held(VoiceStatus::Unheard);
        s.held(VoiceStatus::Listening);
        assert_eq!(last(&seen).title, ui().text("Ready", "Listo"));
        assert_eq!(last(&seen).detail.as_deref(), Some(ui().text("No words heard. Try again.", "No se oyeron palabras. Prueba otra vez.")));
    }

    #[test]
    fn quit_wakes_the_waiter() {
        let (s, _) = shell(false);
        let waiter = s.clone();
        let t = std::thread::spawn(move || waiter.wait_quit());
        s.choose(Choice::Quit);
        t.join().unwrap();
    }
}
