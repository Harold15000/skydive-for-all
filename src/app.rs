//! The app, without a system: what happens (brain events, the talk key, hands-free) in what the capsule says, and
//! what the user chooses in what the session does. Port of parts of `AppModel` from OVC (MIT, commit f343f64). Each
//! system defines how the capsule is drawn and how the capture is woken up.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use serde_json::{Value, json};

use crate::companion::{Companion, GateState};
use crate::core::clock::now_ms;
use crate::core::event::{Event, EventKind};
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::locale::{Locale, ui};
use crate::openai::voice::{VoiceEvent, VoiceStatus};
use crate::run::Run;
use crate::run::hold::TalkKeyEvent;
use crate::run::hud::{Hud, Phase, Tone};

/// What the capsule displays.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub title: String,
    pub detail: Option<String>,
    pub tone: Tone,
    pub hands_free: bool,
    pub active: bool,
    pub resumable: bool,
    /// The companion's state, and how it is displayed.
    pub gate: GateState,
    pub companion: Companion,
    /// The native cursor: None where it does not exist (Linux), and otherwise, whether it is on.
    pub cursor: Option<bool>,
    /// `max_steps`: requests to the model per task at most; 0 is unlimited.
    pub max_turns: usize,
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
    fn hint(self, lang: Locale) -> &'static str {
        match self {
            NoVoice::Simulated => lang.text(
                "Simulated model, no voice. Click here to type a task.",
                "Modelo simulado, sin voz. Haz clic aquí para escribir la tarea.",
            ),
            NoVoice::NoKey => lang.text(
                "Add your OpenAI API key to start: run the installer again.",
                "Falta tu clave de OpenAI: ejecuta otra vez el instalador para ponerla.",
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
    /// Hands-free on (or turning on).
    hands_free: bool,
    /// Counts hands-free toggles: a stale enable that ends late does not count.
    hands_request: u64,
    /// The last time the talk key was used, no words were heard.
    unheard: bool,
    notice: Option<String>,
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
}

const RESULTS_KEPT: usize = 20;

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
    render: Render,
    wake: Wake,
    /// Why there is no voice; None if there is.
    no_voice: Option<NoVoice>,
    /// The name of the talk key, for notifications.
    talk_key: &'static str,
    run: OnceLock<Arc<Run>>,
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
                unheard: false,
                notice: None,
                quit: false,
                last_run: 0,
                results: VecDeque::new(),
                heard: None,
                companion: Companion::Moving,
                companion_shown_as: Companion::Moving,
                cursor: None,
                max_turns: 0,
            }),
            quit: Condvar::new(),
            ended: Condvar::new(),
            render,
            wake,
            no_voice,
            talk_key,
            run: OnceLock::new(),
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
        self.show(&s);
    }

    /// Turns the own cursor on or off, and saves it for next time.
    fn toggle_cursor(&self) {
        let now = {
            let mut s = self.lock();
            let Some(on) = s.cursor else { return };
            s.cursor = Some(!on);
            self.show(&s);
            !on
        };
        self.keep("cursor", if now { "yes" } else { "no" });
    }

    /// `max_steps` as the configuration says, to display it in the menu.
    pub fn set_max_turns(&self, turns: usize) {
        let mut s = self.lock();
        s.max_turns = turns;
        self.show(&s);
    }

    /// Changes `max_steps` from the next task, and saves it for next time.
    fn choose_max_turns(&self, turns: usize) {
        {
            let mut s = self.lock();
            s.max_turns = turns;
            self.show(&s);
        }
        if let Some(run) = self.run() {
            run.set_max_turns(turns);
        }
        self.keep("max_steps", &turns.to_string());
    }

    /// Saves what is chosen in the menu to the configuration.
    fn keep(&self, key: &str, value: &str) {
        let keep_in = self.keep_in.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(dir) = keep_in
            && let Err(e) = crate::config::Config::remember(&dir, key, value)
        {
            eprintln!("{}: {e}", crate::brand::TECH);
        }
    }

    /// The companion as the configuration says, and where to save what is chosen in the menu.
    pub fn set_companion(&self, companion: Companion, keep_in: Option<std::path::PathBuf>) {
        *self.keep_in.lock().unwrap_or_else(|e| e.into_inner()) = keep_in;
        let mut s = self.lock();
        s.companion = companion;
        if companion.shown() {
            s.companion_shown_as = companion;
        }
        self.show(&s);
    }

    /// Shows or hides the companion, and saves it for next time.
    fn toggle_companion(&self) {
        let now = {
            let mut s = self.lock();
            s.companion = if s.companion.shown() { Companion::Hidden } else { s.companion_shown_as };
            self.show(&s);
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
        self.show(&self.lock());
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
        let hint = if s.unheard {
            Some(lang.text("No words heard. Try again.", "No se oyeron palabras. Prueba otra vez.").to_string())
        } else if let Some(why) = self.no_voice {
            Some(why.hint(lang).to_string())
        } else {
            Some(lang.talk_hint(self.talk_key))
        };
        let detail = match (s.hud.detail(), &s.notice, s.hud.phase()) {
            // While speaking, what has been heard so far; the title says if it is already acting.
            _ if s.heard.is_some() => s.heard.as_deref().map(heard_line),
            (Some(d), _, _) => Some(d.to_string()),
            (None, Some(n), _) => Some(n.clone()),
            (None, None, Phase::Listening) if s.holding => {
                Some(format!("{} {}", lang.text("While you hold", "Mientras mantienes"), lang.talk_key(self.talk_key)))
            }
            (None, None, Phase::Ready) => hint,
            _ => None,
        };
        Screen {
            title: s.hud.title().to_string(),
            detail,
            tone: s.hud.tone(),
            hands_free: s.hands_free,
            active: s.hud.is_active(),
            resumable: s.hud.is_resumable(),
            gate: s.hud.gate(),
            companion: s.companion,
            cursor: s.cursor,
            max_turns: s.max_turns,
        }
    }

    fn show(&self, s: &State) {
        (self.render)(self.screen(s));
    }

    // MARK: What happens

    pub fn event(&self, e: &Event) {
        // The own cursor appears as soon as the command is parsed, before the capsule.
        if e.kind == EventKind::Command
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
            s.hud.apply(e);
            s.last_run = s.last_run.max(e.run);
            if e.kind.is_terminal() || e.kind == EventKind::Instruction {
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
            self.show(&s);
            // Without the watcher, nothing said can act yet.
            e.reason == Some(Rejection::ListeningLost) && s.hands_free
        };
        if close_voice {
            self.set_hands_free(false);
        }
    }

    /// A gesture of the talk key, from the watcher thread: it waits for nothing.
    pub fn talk(&self, gesture: TalkGesture) {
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
        match event {
            TalkKeyEvent::Voice(status) => self.held(status),
            TalkKeyEvent::ToggleHandsFree => {
                let on = !self.lock().hands_free;
                self.set_hands_free(on);
            }
            TalkKeyEvent::NeedsMicrophone => {
                let mut s = self.lock();
                let notice = ui().text(
                    "The microphone is not available. Check the microphone privacy settings of Windows.",
                    "El micrófono no está disponible. Mira la privacidad del micrófono de Windows.",
                );
                s.notice = Some(notice.into());
                self.show(&s);
            }
            TalkKeyEvent::Failed(e) => {
                let mut s = self.lock();
                let lang = ui();
                let why = if e.hint.is_empty() { &e.code } else { &e.hint };
                let why = lang.message(why).trim_end_matches('.');
                s.notice = Some(match lang {
                    Locale::En => format!("The microphone did not start: {why}. You can type the task."),
                    Locale::Es => format!("El micrófono no arrancó: {why}. Puedes escribir la tarea."),
                });
                self.show(&s);
            }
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
            VoiceEvent::Empty | VoiceEvent::Closed | VoiceEvent::Failed(_) => {
                if s.heard.take().is_none() {
                    return;
                }
            }
            _ => return,
        }
        self.show(&s);
    }

    fn held(&self, status: VoiceStatus) {
        let mut s = self.lock();
        if status == VoiceStatus::Unheard {
            s.unheard = true;
            self.show(&s);
            return;
        }
        let was_holding = s.holding;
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
            // Listening lasts while transcribing; what was covered returns when it ends.
            s.hud.voice(false);
        }
        if status == VoiceStatus::Failed {
            let lang = ui();
            let key = lang.talk_key(self.talk_key);
            s.notice = Some(match lang {
                Locale::En => format!("The voice stopped. Hold {key} to try again, or type the task."),
                Locale::Es => format!("La voz se paró. Mantén {key} para probar otra vez, o escribe."),
            });
        }
        let _ = was_holding;
        self.show(&s);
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
                s.hands_free = false;
                s.hud.voice(false);
                let notice = ui().text("Hands-free stopped. You can type the task.", "Manos libres se paró. Puedes escribir la tarea.");
                s.notice = Some(notice.into());
            }
        }
        self.show(&s);
    }

    /// Turns hands-free on or off. Turning on waits for the previous microphone to close: it runs in its own thread.
    pub fn set_hands_free(&self, on: bool) {
        let Some(run) = self.run().cloned() else { return };
        let request = {
            let mut s = self.lock();
            s.hands_request += 1;
            s.hands_free = on;
            if !on {
                s.hud.voice(false);
            }
            self.show(&s);
            s.hands_request
        };
        if !on {
            run.stop_voice();
            return;
        }
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("hands-free".into()).spawn(move || {
            let status_me = me.clone();
            let on_status = Arc::new(move |status: VoiceStatus| {
                if let Some(shell) = status_me.upgrade() {
                    shell.hands_free_status(status, request);
                }
            });
            if let Err(e) = run.start_voice(on_status) {
                if let Some(shell) = me.upgrade() {
                    let mut s = shell.lock();
                    if s.hands_request == request && e.code != "cancelled" {
                        s.hands_free = false;
                        let lang = ui();
                        let why = if e.hint.is_empty() { &e.code } else { &e.hint };
                        let why = lang.message(why).trim_end_matches('.');
                        let failed = lang.text("Hands-free did not start", "Manos libres no arrancó");
                        s.notice = Some(format!("{failed}: {why}."));
                        shell.show(&s);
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
            Choice::HandsFree => {
                let on = !self.lock().hands_free;
                self.set_hands_free(on);
            }
            Choice::Companion | Choice::Cursor | Choice::MaxTurns(_) => {}
            Choice::Continue => run.continue_task(),
            Choice::Stop => {
                run.stop();
                let mut s = self.lock();
                s.hud.stopped_by_user();
                self.show(&s);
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
            "hands_free": screen.hands_free,
            "last_run": s.last_run,
            "last_result": s.results.back().map(|(_, r)| r.clone()),
        })
    }

    pub fn stop(&self) {
        self.choose(Choice::Stop);
    }

    pub fn resume(&self) {
        self.choose(Choice::Continue);
    }

    /// A notice that stops nothing: it shows below the title until the next task.
    pub fn notice(&self, text: &str) {
        let mut s = self.lock();
        s.notice = Some(ui().diagnostic(text));
        self.show(&s);
    }

    pub fn fail(&self, text: &str) {
        let mut s = self.lock();
        s.hud.fail(&ui().diagnostic(text));
        self.show(&s);
    }

    pub fn quit(&self) {
        self.lock().quit = true;
        self.quit.notify_all();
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
        s.show(&s.lock());
        assert_eq!(last(&seen).title, ui().text("Ready", "Listo"));
        assert!(last(&seen).detail.unwrap().contains(ui().text("Hold Right Ctrl", "Mantén Ctrl derecho")));
        assert_eq!(s.status()["phase"], "ready");
        let (s, seen) = shell(false);
        s.show(&s.lock());
        assert!(last(&seen).detail.unwrap().contains(ui().text("OpenAI API key", "clave de OpenAI")));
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
        assert_eq!(crate::config::Config::load(&dir).max_turns, 20);
        s.choose(Choice::MaxTurns(0));
        assert_eq!(crate::config::Config::load(&dir).max_turns, 0);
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
