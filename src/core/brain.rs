//! The task loop. Port of `LiveBrain` from OVC (MIT, commit f343f64), using threads instead of `async`: inputs
//! (voice, text, stop, takeover) arrive from other threads and mutate state under a lock; the loop runs on its own
//! thread and releases the lock while waiting for a frame, reading the model, or executing a command.
//!
//! Each model response is read on another thread, and each line executes as soon as it arrives, without waiting for a
//! new frame. New words or the user starting to speak cancel the response and start a new one with the latest frame.
//! A changing screen does not cancel it: each command is checked right before sending, and one that no longer fits
//! drops the rest of the response. All input passes through the gate; stop, takeover, speaking, and new words advance
//! it, which invalidates previous sends.
//!
//! To act while the user speaks, words arrive as `Words` with their ticket. A provisional version enters through the
//! same `hear` with a mark, and the executor (`check_user`) decides which commands can go out meanwhile.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use super::clock::{now_ms, sleep_ms, wall_ms};
pub use super::allow::NewWindows;
use super::commands::{
    app_and_link, capped_scroll, chosen_screen, known_name, reads_as_text, ClickKind, Command, FinishKind, Step, NOT_A_COMMAND,
};
use super::desktop::{Desktop, Outcome, Refusal};
use super::event::{Event, EventKind};
use super::executor::{Around, Evidence, Executor, StepContext};
use super::gate::{Gate, InputSink};
use super::geometry::{Point, Rect};
use super::conversation;
use super::ledger::{ActionState, EarlierScreens, Ledger, NoteResult, NOTES_LIMIT, NOTES_WARNING, NOTE_LIMIT};
use super::lessons::{Learned, Lessons, LESSONS_LIMIT, LESSONS_WARNING, LESSON_LIMIT};
use super::log::Log;
use super::guide;
use super::ink::Ink;
use super::marks::{Board, Cleared, Progress, Shape, Trail, UserStep, area_to_desktop};
use super::memory::{self, Memory, RECIPES_LEAD};
use super::model::{efforts, Chain, Message, Model, ModelError, ModelOptions, ReplyBox, ReplySink, Request, Scene};
use super::os::Os;
use super::pen::PenChange;
use super::prompt;
use super::reflect::{self, Reflector, TaskRecord};
use super::rejection::Rejection;
use super::safety::{WindowStamp, is_blocked_app};
use super::screen::{capture_of, settled, still, Bgra, ClickResult, Frame, FrameSource, Pacing, VIEW_QUALITY};
use super::screens::{Monitor, OpenOn, ReadRules, Rules, Seen};
use super::stage::{Acted, Choice, Stage};
use behind::{Gone, Hands, Told};

mod behind;

/// Consecutive responses with no command before the task stops as unusable.
pub const MAX_EMPTY_REPLIES: usize = 3;
/// Consecutive changes to another app, with nothing done in between, before telling the model.
pub const MAX_IDLE_SWITCHES: usize = 4;
/// How long the end of a response whose rest was discarded can still take, in ms. WebSocket only.
pub const REPLY_TAIL: f64 = 150.0;
/// How often somebody looks at the screen while the model thinks. Its capture closes if nobody does for a while, and then what the
/// model answers has to wait for it to open again.
const LOOK_EVERY_MS: f64 = 1_000.0;
/// A wait of a few milliseconds that takes this long is no wait: the system had put the app to sleep.
const ASLEEP_MS: f64 = 500.0;
pub const MAX_PUSHBACKS: usize = 2;
/// How many noises in the room can cut a check off, and have it asked for again.
const MAX_CUT_LOOKS: usize = 5;
/// A similar task that starts before this after the previous one ends repeats it: the previous one did not finish.
pub const REPEAT_WITHIN: f64 = 60_000.0;
/// The final check waits at least this long after the last input, then this calm (at most the cap).
pub const CHECK_DELAY: f64 = 700.0;
pub const CHECK_QUIET: f64 = 250.0;
pub const CHECK_TIMEOUT: f64 = 1500.0;
/// With `only_new_windows`, what is invalid is rechecked during this before cutting the task (an app starting up).
pub const WITHHELD_GRACE_MS: f64 = 5_000.0;
const WITHHELD_RETRY_MS: f64 = 250.0;
/// Rejections that mean the user spoke, stopped, or took control, not that the plan failed.
const INTERRUPTIONS: [&str; 4] = ["superseded", "speaking", "stopped", "cancelled"];

/// Draw commands per response, at most.
const MAX_DRAWN_PER_TURN: usize = 60;
/// The most a task waits for the first image of the screen.
const FIRST_IMAGE_MS: f64 = 3_000.0;
/// With several monitors, the image of one is from now if its capture looked this recently: they are not all watched all the time.
const RECENT_MS: f64 = 250.0;
/// The most a request waits for the captures that were stopped.
const LOOK_AROUND_MS: f64 = 500.0;
/// How many times the window in front can go to another monitor while its image is being taken.
const MAX_MOVES: usize = 3;
/// What the model is told when the rest of the monitors are gone in the middle of a task.
const ONE_SCREEN_LEFT: &str = "Only one screen is left, the one in the new image. Coordinates are pixels of that image, and there \
are no other screens to act on.";
/// What `wait_user` waits for from the user.
const USER_WAIT_MS: f64 = 300_000.0;
/// With several monitors, how often a step looks whether its own is still plugged in.
const STILL_THERE_MS: f64 = 500.0;

#[derive(Clone)]
pub struct BrainOptions {
    pub os: Os,
    pub model: ModelOptions,
    /// Wait after the last input before taking the next frame.
    pub settle: f64,
    /// How many requests a task can make. None (like OpenAI) is unlimited.
    pub max_turns: Option<usize>,
    pub max_turns_with_notes: usize,
    pub fps: f64,
    pub max_commands_per_turn: usize,
    pub max_images: usize,
    pub pushes_back_on_stuck: bool,
    /// The calm the reflection waits for, in ms.
    pub reflect_quiet_ms: f64,
    /// `only_new_windows`: the screen is only sent if everything visible is from the tests.
    pub only_new_windows: Option<NewWindows>,
    /// With several monitors: which ones it may see, and where apps open.
    pub rules: ReadRules,
    /// The date and the time where the user is, in words.
    pub local_time: fn() -> Option<String>,
    /// The captures have the windows of the app, also where they do not have its marks (`capsule_in_captures`).
    pub app_in_captures: bool,
}

impl BrainOptions {
    pub fn new(os: Os) -> BrainOptions {
        BrainOptions {
            os,
            model: ModelOptions::default(),
            settle: 120.0,
            max_turns: None,
            max_turns_with_notes: 80,
            fps: 10.0,
            max_commands_per_turn: prompt::MOST_COMMANDS,
            max_images: 6,
            pushes_back_on_stuck: true,
            reflect_quiet_ms: reflect::QUIET_MS,
            only_new_windows: None,
            rules: Arc::new(Rules::default),
            local_time: super::clock::local_time,
            app_in_captures: false,
        }
    }
}

/// A Send from the text box: when it happened, and how long focus and the first frame after it took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sent {
    pub at: f64,
    pub wait_ms: f64,
    pub focus_ready: bool,
}

/// How spoken or typed words arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    /// A complete sentence: typed, or the final transcription.
    Whole,
    /// The first words of a sentence the user is still speaking.
    Live,
    /// More words of that same sentence.
    More,
    /// The final transcription changed words already spoken: the sentence arrives in full.
    Retold,
}

#[derive(Clone, Debug)]
struct Words {
    utterance: u64,
    text: String,
    said: Said,
    at: f64,
    sent: Option<Sent>,
    /// When the user stopped speaking (key release or end of voice), to measure the transcription.
    speech_end: Option<f64>,
}

impl Words {
    /// The user's «sigue», which carries no words.
    fn is_continue(&self) -> bool {
        self.text.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Ending {
    Done(Option<String>),
    Unverified(String),
    /// The check saw that something was missing, and it was not its turn to do it.
    Missing,
    Stuck(String),
    Asked(String),
    Answered(String, Option<Point>),
}

struct TurnResult {
    ending: Option<Ending>,
    cancelled: bool,
    /// Something else came in the middle, if only a noise: it did not get to its end.
    is_void: bool,
    pacing: Pacing,
    /// It only drew, with no step for the user, and they took control meanwhile: it counts if the task goes on.
    held: Option<Rejection>,
    /// The image that its last commands were for, and what they did.
    frame: Arc<Frame>,
    acted: Acted,
}

/// What is noted from the current task to learn from it.
#[derive(Default)]
struct Draft {
    /// Where their messages start in the history.
    from: usize,
    started: f64,
    said: Vec<String>,
    /// Where the last sentence begins in `said`: the rest are more words of it.
    sentence: usize,
    /// The recipes for all of `said` have been looked for.
    is_searched: bool,
    given: Vec<String>,
    /// The model has been told that what is to be sent may not be for now.
    is_held: bool,
    /// All the apps that were in front, and the one that is now.
    apps: Vec<String>,
    front: String,
    /// It began with the memory off, or goes on from a task that ended like that: its words do not go to the disk.
    unsaved: bool,
    steps: u32,
    corrected: bool,
    /// What was under each click, uncompressed: it compresses only if the task goes to reflection. From a long task,
    /// the first and last clicks remain. With several monitors, each one with the monitor it is from.
    views: Vec<(String, Option<Monitor>, Bgra)>,
    /// How many clicks the task saw, even if not all remain in `views`.
    clicks: usize,
}

/// The previous task, to see if the next one repeats it.
struct LastTask {
    task: usize,
    terms: Vec<String>,
    ended: f64,
    given: Vec<String>,
    counted_win: bool,
}

enum TaskError {
    Cancelled,
    Rejection(Rejection),
    Model(ModelError),
    /// `only_new_windows`: the screen was not sent for this reason (program and class, no titles).
    Withheld(String),
}

enum Piece {
    First(f64),
    Line(String, f64),
    End(Result<(), ModelError>),
}

struct State {
    history: Vec<Message>,
    pending: Vec<Words>,
    task_open: bool,
    /// Ticket for the newest words. A stop before it is for something older.
    heard_at: u64,
    streaming: bool,
    turn_count: usize,
    empty_replies: usize,
    utterance: u64,
    ended: HashSet<u64>,
    acted: bool,
    refusal: Option<Rejection>,
    posted: bool,
    ledger: Ledger,
    unseen: Vec<Unseen>,
    verifying: bool,
    /// The user knows that it is done, and what is left is the check.
    told: Option<Told>,
    /// What has been sent for these words since the model last said that it was done.
    went: Vec<Gone>,
    /// And what had been sent by then, each time that it said so.
    gone: Vec<Gone>,
    /// How many times the check found something missing, and the task went on.
    mended: usize,
    looks: usize,
    /// How many times a noise cut the check off.
    cut_looks: usize,
    pushbacks: usize,
    effort: String,
    last_input_at: Option<f64>,
    interrupted: Option<(Ledger, String)>,
    /// The part that `inspect` asked for, and the monitor it is of.
    close_up: Option<(Option<Rect>, Rect)>,
    /// The image that a scroll was done on, and the windows there were.
    scrolled_from: Option<(Arc<Frame>, Arc<Vec<WindowStamp>>)>,
    wrote_note: bool,
    earlier_screens: EarlierScreens,
    idle_switches: usize,
    /// `open_on`, for this task.
    open_on: OpenOn,
    run: u64,
    chain: Option<Chain>,
    socket_failed: bool,
    task_count: usize,
    task_ended: bool,
    task_start_utterance: Option<u64>,
    asked_question: Option<String>,
    task_log: Log,
    request_log: Log,
    reader_cancel: Option<Arc<AtomicBool>>,
    instructions: Arc<String>,
    /// Pending signals for the loop thread: one per open task.
    wakes: usize,
    draft: Draft,
    /// What was asked and done before this task, as the model got it: a long task keeps it when it is summed up.
    before: Option<Message>,
    /// Where the messages of the task before this one start in the history.
    last_from: usize,
    /// The user made it forget while a task was open.
    forgotten: bool,
    /// Apps whose data the model already saw in the current chain: without a chain, they are given again.
    facts_seen: HashSet<String>,
    last_task: Option<LastTask>,
}

pub struct Inner {
    pub gate: Arc<Gate>,
    pub options: BrainOptions,
    model: Arc<dyn Model>,
    frames: Arc<dyn FrameSource>,
    desktop: Arc<dyn Desktop>,
    sink: Arc<dyn InputSink>,
    lessons: Arc<Lessons>,
    pub memory: Arc<Memory>,
    reflector: Arc<Reflector>,
    log: Log,
    on_event: Box<dyn Fn(Event) + Send + Sync>,
    state: Mutex<State>,
    wake: Condvar,
    stop_requested: AtomicBool,
    speaking: AtomicBool,
    /// The running command must be cancelled (`running?.cancel()` from OVC).
    command_cancel: AtomicBool,
    /// What the user has done with the mouse and the keyboard since they were told that a task is done.
    hands: Hands,
    shut: AtomicBool,
    /// Model requests per task at most, 0 for unlimited: starts as the options say and changes from the capsule menu;
    /// counts from the next task.
    max_turns: AtomicUsize,
    /// The marks on the screen.
    pub marks: Arc<Board>,
    /// Where the user's pointer was while they spoke, and the phrase currently looking at it (None: no one is
    /// looking).
    trail: Trail,
    sampling: Mutex<Option<u64>>,
    /// What they went round with it.
    ink: Mutex<Ink>,
}

/// How often to check the pointer position while the user speaks: going round something can take half a second.
const POINTER_EVERY_MS: f64 = 25.0;
/// The maximum number of checks per phrase.
const POINTER_MOST_MS: f64 = 60_000.0;

pub struct Brain {
    pub inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
    reflection: Mutex<Option<JoinHandle<()>>>,
}

struct ChannelSink(mpsc::Sender<Piece>);

impl ReplySink for ChannelSink {
    fn first(&mut self, at: f64) {
        let _ = self.0.send(Piece::First(at));
    }

    fn line(&mut self, text: String, at: f64) {
        let _ = self.0.send(Piece::Line(text, at));
    }
}

fn quoted(text: Option<&str>) -> String {
    match text {
        Some(t) if !t.is_empty() => format!(" The model replied: “{t}”"),
        _ => String::new(),
    }
}

/// Some words change the plan and cut the running response: all except those that follow the phrase already acting
/// (`More`), which wait for the next turn. They arrive every few hundred milliseconds and Terra takes longer for its
/// first line: if they cut, nothing happens until the phrase ends.
fn has_new_words(pending: &[Words]) -> bool {
    pending.iter().any(|w| w.said != Said::More)
}

/// Pieces of the same phrase waiting for a turn go together: the model sees one instruction, not several.
fn merge_more(pending: Vec<Words>) -> Vec<Words> {
    let mut out: Vec<Words> = Vec::with_capacity(pending.len());
    for words in pending {
        match out.last_mut() {
            Some(last)
                if words.said == Said::More
                    && matches!(last.said, Said::Live | Said::More)
                    && last.utterance == words.utterance =>
            {
                last.text.push(' ');
                last.text.push_str(&words.text);
            }
            _ => out.push(words),
        }
    }
    out
}

/// Something it sent whose result nobody has looked at yet.
#[derive(Clone)]
struct Unseen {
    /// Its number in the ledger.
    action: usize,
    evidence: Evidence,
    /// The monitor where it landed, if it is known.
    on: Option<Rect>,
    /// What the check is told of it. Nothing, if it is from before this task went on.
    what: String,
    /// It did something with the pointer, and nobody knows the name of what it was on.
    is_nameless: bool,
}

/// With several monitors, an image of the one at `here` would not show everything it did. The last thing that a reply did shows
/// where the work went after it, unless it chose a screen then, or its keys were held back.
fn acted_elsewhere(unseen: &[Unseen], here: Rect, acted: Option<Acted>) -> bool {
    let followed = unseen.last().filter(|_| !matches!(acted, Some(Acted::Chose | Acted::HeldBack))).and_then(|u| u.on);
    let is_elsewhere = |on: Rect| on != here && Some(on) != followed;
    unseen.iter().any(|u| u.evidence != Evidence::Confirmed && u.on.is_some_and(is_elsewhere))
}

/// What the model reads before anything else. Without what it was taught if the user has turned learning off.
fn fixed_text(os: Os, lessons: &Lessons, memory: &Memory) -> Arc<String> {
    let taught = if memory.is_enabled() { lessons.text() } else { String::new() };
    Arc::new(prompt::with_lessons(os, &taught))
}

/// Of a task that is over, or that is summed up, the last messages go as they were.
const LAST_MESSAGES: usize = 12;

/// The task ends there, whatever came of it.
fn says_done(line: &str) -> bool {
    Step::parse(line).is_ok_and(|s| s.command == Command::Done)
}

fn short(text: &str, length: usize) -> String {
    text.trim().chars().take(length).collect()
}

fn number(value: f64) -> String {
    if value == value.round() && value.abs() < 1e15 { format!("{}", value as i64) } else { format!("{value}") }
}

impl Brain {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        options: BrainOptions,
        model: Arc<dyn Model>,
        frames: Arc<dyn FrameSource>,
        desktop: Arc<dyn Desktop>,
        sink: Arc<dyn InputSink>,
        gate: Arc<Gate>,
        lessons: Arc<Lessons>,
        memory: Arc<Memory>,
        marks: Arc<Board>,
        log: Log,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Brain {
        let effort = options.model.effort.clone();
        let instructions = fixed_text(options.os, &lessons, &memory);
        let quiet = options.reflect_quiet_ms;
        let max_turns = AtomicUsize::new(options.max_turns.unwrap_or(0));
        let inner = Arc::new(Inner {
            gate,
            options,
            model,
            frames,
            desktop,
            sink,
            lessons,
            memory,
            reflector: Reflector::new(quiet),
            log: log.clone(),
            on_event: Box::new(on_event),
            state: Mutex::new(State {
                history: vec![],
                pending: vec![],
                task_open: false,
                heard_at: 0,
                streaming: false,
                turn_count: 0,
                empty_replies: 0,
                utterance: 0,
                ended: HashSet::new(),
                acted: false,
                refusal: None,
                posted: false,
                ledger: Ledger::default(),
                unseen: vec![],
                verifying: false,
                told: None,
                went: vec![],
                gone: vec![],
                mended: 0,
                looks: 0,
                cut_looks: 0,
                pushbacks: 0,
                effort,
                last_input_at: None,
                interrupted: None,
                close_up: None,
                scrolled_from: None,
                wrote_note: false,
                earlier_screens: EarlierScreens::default(),
                idle_switches: 0,
                open_on: OpenOn::Usual,
                run: 0,
                chain: None,
                socket_failed: false,
                task_count: 0,
                task_ended: true,
                task_start_utterance: None,
                asked_question: None,
                task_log: log.clone(),
                request_log: log,
                reader_cancel: None,
                instructions,
                wakes: 0,
                draft: Draft::default(),
                before: None,
                last_from: 0,
                forgotten: false,
                facts_seen: HashSet::new(),
                last_task: None,
            }),
            wake: Condvar::new(),
            stop_requested: AtomicBool::new(false),
            speaking: AtomicBool::new(false),
            command_cancel: AtomicBool::new(false),
            hands: Hands::default(),
            shut: AtomicBool::new(false),
            max_turns,
            marks,
            trail: Trail::default(),
            sampling: Mutex::new(None),
            ink: Mutex::default(),
        });
        Brain { inner, thread: Mutex::new(None), reflection: Mutex::new(None) }
    }

    /// Model requests per task at most from the next task; 0 is unlimited.
    pub fn set_max_turns(&self, turns: usize) {
        self.inner.max_turns.store(turns, Ordering::SeqCst);
    }

    pub fn max_turns(&self) -> usize {
        self.inner.max_turns.load(Ordering::SeqCst)
    }

    pub fn start(&self) {
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if thread.is_some() {
            return;
        }
        let inner = self.inner.clone();
        inner.log.write("session_started", json!({"build": env!("CARGO_PKG_VERSION"), "os": inner.options.os.system()}));
        inner.model.open();
        inner.lessons.context.attach(&inner.marks, &inner.log, &inner.memory);
        inner.prime();
        let mut executor =
            Executor::new(inner.sink.clone(), inner.gate.clone(), inner.desktop.clone(), inner.frames.clone(), inner.options.os);
        let check = inner.clone();
        executor.check_user = Box::new(move || {
            if check.command_cancel.load(Ordering::SeqCst) || check.shut.load(Ordering::SeqCst) {
                return Err(Refusal::new("cancelled", "cancelled", Rejection::Cancelled));
            }
            if check.stop_requested.load(Ordering::SeqCst) {
                return Err(Refusal::new("stopped", "the user stopped", Rejection::Cancelled));
            }
            if check.speaking.load(Ordering::SeqCst) {
                return Err(Refusal::new("speaking", "the user started speaking", Rejection::Superseded));
            }
            check.keep_listening();
            if check.has_come_back() {
                return Err(Refusal::new("cancelled", "the user has gone on with something else", Rejection::Cancelled));
            }
            Ok(())
        });
        let marks = inner.marks.clone();
        executor.drawn = Box::new(move |display| marks.in_captures().then(|| marks.occupied(now_ms(), display)));
        executor.app_in_captures = inner.options.app_in_captures;
        let user = inner.clone();
        executor.is_handed_over = Box::new(move || user.is_handed_over());
        // Reflection asks if something is running without taking its own lock; to cut it immediately, the brain warns
        // it when opening a task or when the user starts speaking.
        let weak = Arc::downgrade(&inner);
        let is_busy = Box::new(move || weak.upgrade().is_none_or(|i| i.is_busy()));
        *self.reflection.lock().unwrap_or_else(|e| e.into_inner()) = Some(reflect::start(
            inner.reflector.clone(),
            inner.model.clone(),
            inner.memory.clone(),
            inner.options.model.clone(),
            inner.options.os,
            inner.log.clone(),
            inner.options.rules.clone(),
            is_busy,
        ));
        *thread = Some(
            std::thread::Builder::new()
                .name("brain".into())
                .spawn(move || inner.run_loop(executor))
                .expect("brain thread"),
        );
    }

    pub fn shutdown(&self) {
        self.inner.shutdown();
        self.inner.reflector.shut();
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
        if let Some(t) = self.reflection.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

impl std::ops::Deref for Brain {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.inner
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopping(&self) -> bool {
        self.stop_requested.load(Ordering::SeqCst)
    }

    fn is_speaking_now(&self) -> bool {
        self.speaking.load(Ordering::SeqCst)
    }

    pub fn is_task_open(&self) -> bool {
        self.lock().task_open
    }

    /// There is unfinished work to continue with.
    pub fn can_continue(&self) -> bool {
        let mut s = self.lock();
        if !s.task_open {
            self.forget_if_asked(&mut s);
        }
        !s.task_open && s.interrupted.is_some()
    }

    /// The user made it forget what they had asked: neither the last messages nor unfinished work are left.
    fn forget_if_asked(&self, s: &mut State) -> bool {
        let is_new = self.memory.conversation.take_wiped(|| self.lessons.context.forget());
        let wiped = is_new || s.forgotten;
        if wiped {
            if !is_new {
                self.lessons.context.forget();
            }
            self.reflector.forget();
            // While a task ends, its last reply can still come: it goes when the next one opens.
            s.forgotten = s.task_open;
            s.history.clear();
            s.last_from = 0;
            s.before = None;
            s.interrupted = None;
            s.chain = None;
        }
        wiped
    }

    /// While a spoken phrase has started and its end has not arrived.
    pub fn is_awaiting_speech(&self) -> bool {
        self.is_speaking_now() || self.gate.is_speaking()
    }

    /// Something is running: a task, words to take, or the user speaking. Reflection waits until there is none.
    fn is_busy(&self) -> bool {
        if self.is_awaiting_speech() {
            return true;
        }
        let s = self.lock();
        s.task_open || !s.pending.is_empty()
    }

    /// Tasks waiting for reflection, and if one is running now.
    pub fn reflection_state(&self) -> (usize, bool) {
        (self.reflector.waiting(), self.reflector.is_running())
    }

    /// The user is about to give a task: make sure the connection, model, and capture are ready. It does not send
    /// anything of its own.
    pub fn open_connection(&self) {
        self.model.open();
        self.prime();
        self.frames.wake();
    }

    /// Warms up the model with the same instructions the next task will use. The model decides if it is needed: it
    /// does not repeat if it did so recently.
    fn prime(&self) {
        let instructions = fixed_text(self.options.os, &self.lessons, &self.memory);
        let (model, options, log) = (self.model.clone(), self.options.model.clone(), self.log.clone());
        self.lessons.context.refresh(move |context| model.prime(&ModelOptions { context, ..options }, instructions, &log));
    }

    // MARK: Input

    /// Written text, or a finalized voice transcription.
    pub fn submit(&self, text: &str) {
        self.hear(text, None, None, None);
    }

    /// Words that start a task or correct the open one. `ticket` is one the caller already took from the gate; if the
    /// gate has already passed it, something newer happened: a stop drops the words, and another phrase counts with them.
    pub fn hear(&self, raw: &str, ticket: Option<u64>, sent: Option<Sent>, speech_end: Option<f64>) {
        let text = raw.trim();
        if text.is_empty() {
            return;
        }
        let ticket = ticket.unwrap_or_else(|| self.gate.advance(false, false));
        // The gate is asked with the brain in hand, here and in the ones below. A stop that came between the two would find
        // nothing to stop, and the task of these words would stay open behind it, waiting for it.
        let mut s = self.lock();
        if !self.gate.accept(ticket) {
            drop(s);
            return self.hear_earlier(text, ticket, sent, speech_end);
        }
        self.take_in(&mut s, Words { utterance: ticket, text: text.to_string(), said: Said::Whole, at: now_ms(), sent, speech_end });
    }

    /// The first words of a phrase the user is still saying. `ticket` is the one for the phrase, which the gate has
    /// already let act. They start a task or correct the open one, like any new words.
    pub fn hear_live(&self, raw: &str, ticket: u64) {
        let text = raw.trim();
        let mut s = self.lock();
        if text.is_empty() || !self.gate.is_live(ticket) {
            return;
        }
        let words = Words { utterance: ticket, text: text.to_string(), said: Said::Live, at: now_ms(), sent: None, speech_end: None };
        self.take_in(&mut s, words);
    }

    /// More words from the phrase that is already acting. They enter the next turn: what is running is not cut off.
    pub fn hear_more(&self, raw: &str, ticket: u64) {
        let text = raw.trim();
        let mut s = self.lock();
        if text.is_empty() || !self.gate.is_live(ticket) {
            return;
        }
        let words = Words { utterance: ticket, text: text.to_string(), said: Said::More, at: now_ms(), sent: None, speech_end: None };
        if !s.task_open || self.stopping() {
            // The task ended for another reason: what follows starts a new one.
            return self.take_in(&mut s, Words { said: Said::Live, ..words });
        }
        s.task_log.write_at("words_more", words.at, json!({"utterance": ticket}));
        s.pending.push(words);
        self.search_own(&s);
    }

    /// The phrase that was already acting ended, with its final transcription. With nothing new, what is running
    /// continues and the task can close. With words the model has not seen, including pieces still waiting for their
    /// turn, what is running is canceled and re-planned with them: nothing that commits goes out without the model
    /// seeing them.
    pub fn end_live(&self, ticket: u64, words: Option<(String, Said)>, speech_end: Option<f64>) {
        let mut s = self.lock();
        if !self.gate.is_live(ticket) {
            return;
        }
        if let Some((text, said)) = words.filter(|(t, _)| !t.trim().is_empty()) {
            s.pending.push(Words { utterance: ticket, text: text.trim().to_string(), said, at: now_ms(), sent: None, speech_end });
        }
        let unseen = !s.pending.is_empty();
        let unseen = self.add_late_ink(&mut s, ticket, speech_end) || unseen;
        // If the gate has already passed to something else, a stop or a new phrase decides.
        let Some(next) = self.gate.end_live(ticket, unseen) else { return };
        s.task_log.write("speech_ended", json!({"utterance": ticket, "new_words": unseen, "speech_end_ms": speech_end}));
        if !unseen {
            return;
        }
        if s.task_open && !self.stopping() {
            self.replan(&mut s, "words");
            self.command_cancel.store(true, Ordering::SeqCst);
        }
        s.run = next;
        s.heard_at = next;
        s.empty_replies = 0;
        if !s.task_open {
            self.open_task(&mut s);
            self.signal(&mut s);
        }
        self.search_own(&s);
    }

    fn take_in(&self, s: &mut State, words: Words) {
        let ticket = words.utterance;
        let text = words.text.clone();
        self.log.write_at("text_submitted", words.at, json!({"utterance": ticket, "live": words.said == Said::Live}));
        // For the user that one is over: these are for something else.
        self.end_told(s);
        self.speaking.store(false, Ordering::SeqCst);
        s.pending.push(words);
        if s.task_open && !self.stopping() {
            self.replan(s, "words");
            self.command_cancel.store(true, Ordering::SeqCst);
        }
        s.run = ticket;
        s.heard_at = ticket;
        s.empty_replies = 0;
        let run = s.run;
        self.emit(s, Event::new(EventKind::Instruction, run).note(text));
        if !s.task_open {
            self.open_task(s);
            self.signal(s);
        }
        self.search_own(s);
    }

    /// The end of a phrase that a newer one has already interrupted. It is part of the request, but nothing runs
    /// until the new words arrive.
    pub fn hear_earlier(&self, raw: &str, ticket: u64, sent: Option<Sent>, speech_end: Option<f64>) {
        let text = raw.trim();
        if text.is_empty() {
            return;
        }
        let mut s = self.lock();
        if self.gate.is_discarded(ticket) {
            return self.log_dropped(sent, Rejection::Superseded);
        }
        // What interrupted it had no words and has already ended, so there will be no others to start it.
        if let Some(next) = self.gate.ticket_for_earlier_words() {
            drop(s);
            self.said_as(ticket, next);
            return self.hear(text, Some(next), sent, speech_end);
        }
        self.log.write("text_submitted", json!({"utterance": ticket}));
        self.end_told(&mut s);
        s.heard_at = s.heard_at.max(ticket);
        s.pending.push(Words { utterance: ticket, text: text.to_string(), said: Said::Whole, at: now_ms(), sent, speech_end });
        if !s.task_open {
            self.open_task(&mut s);
            self.signal(&mut s);
        }
    }

    /// The user returns control. The task continues from a new image and what it actually did; nothing in the queue
    /// is sent, and the instruction is not given again as if it were new.
    pub fn continue_task(&self) {
        let mut s = self.lock();
        if !s.task_open || s.task_ended {
            self.forget_if_asked(&mut s);
        }
        if s.interrupted.is_none() && !s.task_open && !self.gate.is_working() {
            let reason = Rejection::NoInstruction;
            (self.on_event)(Event::new(EventKind::Stopped, self.gate.ticket()).reason(reason).note(reason.text()));
            return;
        }
        if s.interrupted.is_none() || s.pending.iter().any(|w| w.sent.is_some() || w.is_continue()) {
            return;
        }
        let Some(ticket) = self.gate.replace_speech(false) else { return };
        self.log.write("task_continued", json!({}));
        s.run = ticket;
        s.heard_at = ticket;
        self.speaking.store(false, Ordering::SeqCst);
        s.empty_replies = 0;
        s.pending =
            vec![Words { utterance: ticket, text: String::new(), said: Said::Whole, at: now_ms(), sent: None, speech_end: None }];
        let run = s.run;
        self.emit(&s, Event::new(EventKind::Preparing, run));
        if !s.task_open {
            self.open_task(&mut s);
            self.signal(&mut s);
        }
    }

    /// The user started typing over what was said or what was running. Returns the ticket for the written words.
    pub fn hold_for_typing(&self) -> u64 {
        let Some(ticket) = self.gate.replace_speech(true) else { return self.gate.ticket() };
        self.open_connection();
        self.lock().pending.clear();
        // While typing, the pointer is in the capsule: it does not say «here».
        self.hold(ticket);
        ticket
    }

    /// Waits for the keyboard to return to the user's app and the newest image to show it, up to 200 ms.
    pub fn wait_for_focus(&self, sent_at: f64, ticket: u64) -> bool {
        let mut focus = super::screen::FocusReturn::new(sent_at);
        let own = self.desktop.own_pid();
        while self.gate.is_current(ticket) {
            let held = self.desktop.owns_keyboard() || self.desktop.front_app().is_none_or(|a| a.pid == own);
            match focus.check(now_ms(), held, self.frames.checked_at()) {
                super::screen::FocusVerdict::Confirmed => return true,
                super::screen::FocusVerdict::TimedOut => return false,
                super::screen::FocusVerdict::Wait => sleep_ms(5.0),
            }
        }
        false
    }

    /// Words rejected because the user stopped or took control before. It says so instead of staying silent.
    pub fn report_dropped(&self, reason: Rejection, sent: Option<Sent>) {
        let s = self.lock();
        self.report_dropped_locked(&s, reason, sent);
    }

    fn report_dropped_locked(&self, s: &State, reason: Rejection, sent: Option<Sent>) {
        self.log_dropped(sent, reason);
        if s.task_open {
            return;
        }
        let reason = if reason.is_pause() && s.interrupted.is_none() { Rejection::Cancelled } else { reason };
        (self.on_event)(Event::new(EventKind::Stopped, self.gate.ticket()).reason(reason).note(reason.text()));
    }

    pub fn log_dropped(&self, sent: Option<Sent>, reason: Rejection) {
        let Some(sent) = sent else { return };
        self.log.write(
            "send_dropped",
            json!({"sent_ms": sent.at, "wall_ms": wall_ms(sent.at), "dry_run": false, "reason": reason.code()}),
        );
    }

    /// The user started speaking, or resumed after a short pause. The command and the in-progress response are left
    /// to the moment; the task waits for the words, which correct it, or a stop. The caller has already advanced the
    /// gate and passes that ticket. While speaking, marks do not fade and the pointer position is checked.
    pub fn hold_for_speech(self: &Arc<Self>, ticket: u64) {
        if !self.gate.is_current(ticket) {
            return;
        }
        self.marks.speaking(true, now_ms());
        self.follow_pointer(ticket);
        self.hold(ticket);
    }

    /// Check the pointer position every `POINTER_EVERY_MS` while the user speaks, for the phrase `ticket`. When
    /// speaking ends, marks resume counting their seconds.
    fn follow_pointer(self: &Arc<Self>, ticket: u64) {
        // The first one, immediately: the first request may leave before the thread checks.
        if let Some(p) = self.desktop.pointer() {
            self.trail.push(ticket, now_ms(), p);
        }
        {
            let mut sampling = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
            let running = sampling.is_some();
            *sampling = Some(ticket);
            if running {
                return;
            }
        }
        let me = Arc::downgrade(self);
        let start = now_ms();
        let spawned = std::thread::Builder::new().name("puntero".into()).spawn(move || {
            let points = me.upgrade().map_or_else(Vec::new, |b| b.points());
            loop {
                let Some(b) = me.upgrade() else { return };
                {
                    let mut sampling = b.sampling.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(ticket) = *sampling else { return };
                    if let Some(p) = b.desktop.pointer() {
                        b.trail.push(ticket, now_ms(), p);
                        b.follow_ink(ticket, p, &points);
                    }
                    let talking = b.gate.is_speaking() || b.speaking.load(Ordering::SeqCst);
                    if !talking || b.shut.load(Ordering::SeqCst) || now_ms() - start > POINTER_MOST_MS {
                        *sampling = None;
                        drop(sampling);
                        b.end_ink(ticket);
                        b.marks.speaking(false, now_ms());
                        return;
                    }
                }
                drop(b);
                sleep_ms(POINTER_EVERY_MS);
            }
        });
        if spawned.is_err() {
            *self.sampling.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.marks.speaking(false, now_ms());
        }
    }

    /// The user touched the mouse or the keyboard (not Esc), and `stops` says whether that takes control. True if it does
    /// not now: a guide expected it, or a reply is still drawing what may be a step for them (see `Board::drawing`).
    pub fn user_input(&self, reason: Rejection, stops: bool) -> bool {
        self.hands.note(reason);
        // Asked before it counts: this click can be the last one that the guide was waiting for.
        let expected = self.marks.expects_user();
        if !expected && !self.marks.is_drawing() {
            return false;
        }
        match reason {
            Rejection::TakeoverClick => {
                let at = self.desktop.clicked_at();
                self.marks.user_clicked(at, now_ms());
                self.log.write("guide_click", json!({"x": at.map(|p| p.x.round()), "y": at.map(|p| p.y.round())}));
            }
            Rejection::TakeoverKey => self.marks.user_worked(true, now_ms()),
            Rejection::TakeoverScroll => self.marks.user_worked(false, now_ms()),
            _ => {}
        }
        expected || !stops || self.marks.hold_takeover(reason)
    }

    /// The user took control while a reply only drew, and it showed no step for them: it counts now.
    fn take_over(&self, reason: Rejection) {
        if let Some(stopped) = self.gate.take_over(false) {
            if self.marks.clear_loose(now_ms()) {
                self.log.write("marks_cleared", json!({"why": Cleared::Ended.code()}));
            }
            self.stop_task(reason, false, Some(stopped));
        }
    }

    /// The guide watcher (the line to follow, signals, and clicks), if needed.
    fn start_guide(&self) {
        let desktop = self.desktop.clone();
        let probe = desktop.pointer().is_none();
        // When each thing turned on (its x and wall-clock time), to know later if it was in time.
        let log = self.log.clone();
        let reached = move |xs: &[f64]| {
            let xs: Vec<f64> = xs.iter().map(|x| x.round()).collect();
            log.write("line_reached", json!({"x": xs, "wall_ms": wall_ms(now_ms()).round()}));
        };
        let keep = move || desktop.expect_user();
        guide::watch(self.marks.clone(), self.frames.clone(), probe, Box::new(keep), Box::new(reached));
    }

    /// This reply drew something, which may be a step for the user: what they do from now on may be the step.
    fn drawing(&self) {
        self.marks.drawing(now_ms());
        self.desktop.expect_user();
    }

    /// The capsule is over what the user has to click, and a click there would open its menu: it goes to the other end of the screen. Not
    /// with the pointer on it, that may be about to press it, nor if it would be over that there too. Returns whether it goes.
    fn capsule_gives_way(&self, area: Rect, screen: Rect, pointer: Option<Point>) -> bool {
        let is_over = |w: &WindowStamp| w.is_own && w.bounds.intersection(&area).is_some();
        let over: Vec<WindowStamp> = self.desktop.windows().into_iter().filter(is_over).collect();
        let Some(at) = over.iter().find(|w| self.desktop.capsule_window() == Some(w.id)).map(|w| w.bounds) else { return false };
        let there = Rect { y: screen.y + screen.max_y() - at.max_y(), ..at };
        if there.intersection(&area).is_some() || pointer.is_some_and(|pointer| at.contains(pointer)) {
            return false;
        }
        self.desktop.move_capsule_aside();
        true
    }

    /// `wait_user` and `wait_keys`: until the user takes a step, speaks, or stops, or `USER_WAIT_MS` elapses. `seen`: the
    /// image that the model asked for it from, and until when that one shows what the user did. `is_one_of_several`: when it
    /// asked, there were more screens. Returns since when the screen shows what came of the step, to look at it from that point.
    fn await_user(
        &self,
        step: UserStep,
        seen: (&Arc<Frame>, f64),
        is_one_of_several: bool,
        run: u64,
        turn: usize,
        log: &Log,
    ) -> Option<f64> {
        // Where the system does not say where a click was, the change it made has already told it was a step.
        let mut pointer = self.desktop.pointer();
        let located = pointer.is_some();
        let mut before = guide::BeforeClick::default();
        let target = match step {
            UserStep::Click(area) => area,
            UserStep::Keys => None,
        };
        let frames = self.capture_of(seen.0);
        let look = || {
            // Asked before taking the image, which is at least as new. On a still screen, no newer one comes.
            let current = frames.checked_at();
            // Without the marks, for the time that a capture takes, nothing is as it was.
            frames.latest().filter(|frame| !self.marks.were_aside(current.max(frame.captured_at)))
        };
        let interrupted = || {
            let s = self.lock();
            s.run != run
                || self.stopping()
                || self.shut.load(Ordering::SeqCst)
                || has_new_words(&s.pending)
                || self.is_speaking_now()
                || !self.gate.is_current(run)
        };
        self.marks.ask_from(seen.0);
        self.marks.await_user(step, seen.1, now_ms());
        self.start_guide();
        {
            let s = self.lock();
            self.hands.are_awaited();
            self.emit(&s, Event::new(EventKind::Waiting, run).turn(turn));
        }
        let mut wait = target.map_or_else(|| json!({}), |a| Shape::Box(a).numbers());
        wait["keys"] = json!(step == UserStep::Keys);
        log.write("user_wait", wait);
        let started = now_ms();
        let display = seen.0.geometry.display;
        let mut found = started;
        // When it was last looked at whether the capsule is over it, and whether it has got out of the way. Once is enough: it takes more or
        // less room with what it says, and it would come and go.
        let (mut uncovered, mut has_given_way) = (f64::NEG_INFINITY, false);
        // From when on the screen is looked at again, the last image that was, and when the pointer moved for the last time.
        let (mut look_at, mut compared, mut moved_at) = (started, 0, started);
        let mut now = started;
        let outcome = loop {
            sleep_ms(15.0);
            let last = std::mem::replace(&mut now, now_ms());
            if is_one_of_several && now - found >= STILL_THERE_MS {
                if !self.frames.listed().iter().any(|l| l.monitor.rect == display) {
                    break "unplugged";
                }
                found = now;
            }
            if !has_given_way && now - uncovered >= STILL_THERE_MS {
                uncovered = now;
                has_given_way = self.marks.awaited_area().is_some_and(|area| self.capsule_gives_way(area, display, pointer));
            }
            // With Ctrl or Shift down, there is more to come.
            if self.marks.is_typing() && self.sink.keys_held() {
                self.marks.user_worked(true, now);
            }
            match self.marks.user_done(now) {
                Some(Progress::Clicked) => {
                    // Nobody may have looked at the last image without the click: the page can have changed a moment before it.
                    if let Some(frame) = look().filter(|f| !before.is_empty() && f.captured_at < last) {
                        before.keep(frame);
                    }
                    break "done";
                }
                Some(Progress::Typed) => break "typed",
                None => break "removed",
                Some(Progress::Pending) => {
                    let is_at = self.desktop.pointer();
                    if is_at != pointer {
                        (pointer, moved_at) = (is_at, now);
                    }
                    // What a page does because the pointer comes to the button, little by little, is not what the click does.
                    let is_coming = now - moved_at < guide::COMES_MS && pointer.is_some_and(|at| self.marks.awaits_click(at));
                    // Whoever looks makes the capture read all of the screen, also for each step of a mark that moves.
                    if let Some(frame) = (is_coming || now >= look_at).then(look).flatten() {
                        look_at = now + guide::SELDOM_MS;
                        // Return instead of the button, or the wheel: what was marked is no longer there. A page can take its
                        // time, so it is looked at for as long as it takes. The page can take it somewhere else, with its mark.
                        if self.marks.worked_instead(now)
                            && frame.id != compared
                            && let Some((was, area)) = target.zip(self.marks.awaited_area())
                        {
                            compared = frame.id;
                            if guide::replaced((seen.0, was), (&frame, area)) {
                                break "typed";
                            }
                        }
                        before.keep(frame);
                    }
                }
            }
            if now_ms() - started > USER_WAIT_MS {
                break "timeout";
            }
            if interrupted() {
                break "interrupted";
            }
        };
        let at = now_ms();
        // If the user spoke, the zone remains armed: the walk continues in the next response.
        log.write("user_waited", json!({"outcome": outcome, "ms": (at - started).round()}));
        // Otherwise the marks of the step no longer apply.
        let over = |why: Cleared| {
            if self.marks.clear_loose(at) {
                log.write("marks_cleared", json!({"why": why.code()}));
            }
        };
        let done = matches!(outcome, "done" | "typed");
        let said = match outcome {
            "done" | "typed" => {
                // Where the marks are in the captures, that they go away is not what the click did.
                let own = frames.latest().map_or_else(Vec::new, |f| self.marks.occupied(at, f.geometry.display));
                over(Cleared::Step);
                // What they typed already shows, and so does what a click from before the wait did.
                let shows = outcome == "typed" || !located || before.is_empty();
                let changed = shows || before.wait_change(&*frames, at, &own, &interrupted);
                if changed {
                    guide::calm(&*frames, &interrupted);
                }
                log.write("step_shown", json!({"changed": changed, "ms": (now_ms() - at).round()}));
                if outcome == "typed" {
                    "the user did something and paused, and your marks were removed. Look at the new image: show the next step, \
the same one again if it is not finished, or end the task."
                } else {
                    "the user did it, and your marks were removed. Look at the new image and show the next step, or end the task."
                }
            }
            "timeout" => {
                over(Cleared::Ended);
                "the user did not do it in five minutes, and your marks were removed. End the task with answer or done."
            }
            "unplugged" => {
                over(Cleared::Ended);
                "the screen of this step was unplugged, and your marks were removed. Look at the new image: show the step again \
if it is still to be done, or end the task."
            }
            "removed" => "the user removed the marks.",
            _ => "the user spoke or stopped before doing it.",
        };
        let mut s = self.lock();
        let name = if step == UserStep::Keys { "wait_keys" } else { "wait_user" };
        s.history.push(Message::user(format!("Results:\n{name}: {said}")));
        done.then(now_ms)
    }

    /// Removes the marks from the screen, via Esc or from outside.
    pub fn clear_marks(&self, why: Cleared) {
        if self.marks.clear(now_ms()) {
            self.log.write("marks_cleared", json!({"why": why.code()}));
        }
    }

    fn hold(&self, ticket: u64) {
        if !self.gate.is_current(ticket) {
            return;
        }
        self.speaking.store(true, Ordering::SeqCst);
        self.reflector.busy();
        self.frames.wake();
        let mut s = self.lock();
        if !s.task_open || self.stopping() {
            drop(s);
            self.model.open();
            self.prime();
            return;
        }
        s.task_log.write("speech_hold", json!({}));
        self.replan(&mut s, "speech");
        self.command_cancel.store(true, Ordering::SeqCst);
    }

    /// A wordless sound held the task, and the gate released it with `ticket`. The task resumes from a new frame.
    pub fn resume_after_noise(&self, ticket: u64) {
        if !self.gate.is_current(ticket) {
            return;
        }
        self.speaking.store(false, Ordering::SeqCst);
        let mut s = self.lock();
        if !s.task_open || self.stopping() || !self.gate.go_on(ticket, s.heard_at) {
            return;
        }
        s.task_log.write("speech_released", json!({}));
        self.replan(&mut s, "speech");
        self.command_cancel.store(true, Ordering::SeqCst);
        if s.told.is_some() {
            // The check goes on, and what the user does still interrupts nothing.
            self.gate.finish(ticket);
        }
        s.run = ticket;
        self.emit(&s, Event::new(EventKind::Preparing, ticket));
    }

    /// Ends the open task without asking the model. Takeover, losing the live ear, and stop arrive here. `advance` is
    /// false if the caller already moved the gate. `ticket` is from its stop: from another thread it may arrive after
    /// newer words, which it must leave alone.
    pub fn stop_task(&self, reason: Rejection, advance: bool, ticket: Option<u64>) {
        let mut s = self.lock();
        self.stop_task_locked(&mut s, reason, advance, ticket);
    }

    fn stop_task_locked(&self, s: &mut State, reason: Rejection, advance: bool, ticket: Option<u64>) {
        if let Some(ticket) = ticket {
            if s.heard_at > ticket && reason != Rejection::ListeningLost {
                return;
            }
        }
        if s.told.is_some() && reason == Rejection::Typing {
            // They have not said what comes next. The check goes on, and keeps out of their way.
            self.touched(reason);
            return;
        }
        if advance {
            self.gate.advance(false, true);
        }
        if s.told.is_some() {
            // There is nothing left to stop. If it is the model that leaves the check, or the app is put on hold, nobody else is going to say
            // how that ended.
            if matches!(reason, Rejection::CancelledByUser | Rejection::AppPaused) {
                self.replan(s, "told");
                self.command_cancel.store(true, Ordering::SeqCst);
                self.conclude_unchecked(s);
            } else {
                self.end_told(s);
            }
            self.speaking.store(self.gate.is_speaking(), Ordering::SeqCst);
            // By then their hands stop nothing, but for words that were on their way here.
            if reason == Rejection::ListeningLost || reason.is_takeover() {
                (self.on_event)(Event::new(EventKind::Stopped, self.gate.ticket()).reason(reason).note(reason.text()));
            }
            return;
        }
        // Words that arrived after a previous stop and still have no task.
        if self.stopping() {
            for w in &s.pending {
                self.log_dropped(w.sent, reason);
            }
        }
        let waiting: Vec<Words> = s.pending.iter().filter(|w| !w.is_continue()).cloned().collect();
        s.pending.clear();
        self.speaking.store(self.gate.is_speaking(), Ordering::SeqCst);
        if !s.task_open || self.stopping() {
            if reason == Rejection::ListeningLost || (reason.is_takeover() && !s.task_open) {
                self.report_dropped_locked(s, reason, None);
            }
            // Stop is final, even for work that was only interrupted.
            if !reason.is_pause() && reason != Rejection::ListeningLost {
                s.interrupted = None;
            }
            return;
        }
        s.task_log.write("task_stopped", json!({"reason": reason.code()}));
        if s.task_ended {
            // They were told that it was done, and these words were for the next one.
            (s.ledger, s.posted, s.interrupted) = (Ledger::default(), false, None);
        }
        // Words that no request has used yet still belong to the task. They have just been said.
        let time = if waiting.is_empty() { None } else { (self.options.local_time)() };
        for w in waiting {
            if s.interrupted.is_none() || w.sent.is_some() {
                match w.said {
                    // It is kept already, or its first words are: what was new can be only what they went round while they said it.
                    _ if w.text == drawing::NO_WORDS => {}
                    Said::Retold => s.ledger.told_again(&w.text),
                    Said::More => s.ledger.told_more(&w.text),
                    _ => s.ledger.told(&w.text, time.clone()),
                }
            }
        }
        let keep = (reason.is_pause() || reason == Rejection::ListeningLost).then(|| reason.text().to_string());
        Self::keep(s, keep);
        self.stop_requested.store(true, Ordering::SeqCst);
        self.replan(s, "stop");
        self.command_cancel.store(true, Ordering::SeqCst);
        let run = s.run;
        self.end(s, run, Event::new(EventKind::Stopped, run).reason(reason).note(reason.text()), None);
    }

    pub fn shutdown(&self) {
        self.gate.close();
        self.stop_task(Rejection::Cancelled, true, None);
        self.shut.store(true, Ordering::SeqCst);
        self.lessons.context.close();
        let mut s = self.lock();
        if let Some(c) = &s.reader_cancel {
            c.store(true, Ordering::SeqCst);
        }
        s.wakes += 1;
        self.wake.notify_all();
    }

    // MARK: Tasks

    fn signal(&self, s: &mut State) {
        s.wakes += 1;
        self.wake.notify_all();
    }

    /// Saves the open task for later, or forgets it if there is no reason to continue.
    fn keep(s: &mut State, reason: Option<String>) {
        s.interrupted = reason.and_then(|r| (!s.ledger.instructions.is_empty()).then(|| (s.ledger.clone(), r)));
    }

    fn open_task(&self, s: &mut State) {
        // First: let the in-progress reflection release the net.
        self.reflector.busy();
        // What is drawn is no longer from the previous guide, and its pending steps no longer apply.
        self.marks.new_task(now_ms());
        self.lessons.context.open();
        s.task_open = false;
        self.forget_if_asked(s);
        s.task_open = true;
        s.ledger = s.interrupted.as_ref().map(|i| i.0.clone()).unwrap_or_default();
        // It goes on: its end will tell both.
        let last = s.interrupted.as_ref().and_then(|_| self.memory.conversation.take_last());
        s.task_count += 1;
        s.task_ended = false;
        let unsaved = !self.memory.is_enabled() || last.is_some_and(|e| e.unsaved);
        s.draft = Draft { started: now_ms(), unsaved, ..Draft::default() };
        s.task_log = self.log.scoped(json!({"task": s.task_count}));
        let start = s.pending.first().map_or(now_ms(), |w| w.sent.map_or(w.at, |x| x.at));
        s.task_log.write("task_started", json!({"sent_ms": start, "wall_ms": wall_ms(start), "dry_run": false}));
        s.asked_question = None;
        s.task_start_utterance = s.pending.first().map(|w| w.utterance);
        self.frames.wake();
        self.search_own(s);
    }

    /// `end`: how it ended, for the model, in the tasks that come later.
    fn close_task(&self, s: &mut State, outcome: &str, reason: Option<Rejection>, failure: Option<&str>, end: &str) {
        if s.task_ended {
            return;
        }
        s.task_ended = true;
        if self.forget_if_asked(s) {
            // It includes this task: nothing is learned from it either.
            s.draft = Draft::default();
        } else if !s.ledger.instructions.is_empty() {
            let entry = conversation::Entry {
                at: wall_ms(now_ms()),
                asked: s.ledger.instructions.clone(),
                app: s.draft.front.clone(),
                sent: s.ledger.sent(),
                end: end.to_string(),
                notes: s.ledger.notes.clone(),
                ..Default::default()
            };
            self.tell_own(s, &entry, outcome);
            self.memory.conversation.add(entry, self.memory.is_enabled() && !s.draft.unsaved);
        }
        s.task_log.write(
            "task_ended",
            json!({
                "outcome": outcome,
                "reason": reason.map(|r| r.code()),
                "failure": failure,
                "sent": s.ledger.count(&[ActionState::Sent, ActionState::Partial]),
                "verified": s.ledger.count(&[ActionState::Verified]),
                "not_done": s.ledger.count(&[ActionState::Queued, ActionState::Refused, ActionState::Cancelled]),
            }),
        );
        self.learn_from(s, outcome, reason);
    }

    /// What remains of a task, without a model: the figures of the recipes it was given, whether the previous one
    /// repeated, and the log for reflection, which will arrive when there is calm.
    fn learn_from(&self, s: &mut State, outcome: &str, reason: Option<Rejection>) {
        let draft = std::mem::take(&mut s.draft);
        if !self.memory.is_enabled() || draft.unsaved || draft.said.is_empty() {
            return;
        }
        let now = now_ms();
        let said = draft.said.join(" ");
        let terms = memory::terms(&said);
        // Requesting the same thing right after says the previous one did not succeed, even if it seemed done.
        let mut retry = false;
        if let Some(last) = s.last_task.take() {
            if draft.started - last.ended < REPEAT_WITHIN && memory::similar(&last.terms, &terms) >= 0.6 {
                retry = true;
                if last.counted_win {
                    self.memory.record_repeat(&last.given);
                }
                self.reflector.mark_repeated(last.task);
                s.task_log.write("task_repeated", json!({"previous": last.task}));
            }
        }
        let won = outcome == "finished" && !draft.corrected;
        let lost = draft.corrected || matches!(outcome, "stopped" | "failed" | "replaced");
        // If the model did not answer (network, cost cap), the recipes were never tested. Nor to the end if the user put the app
        // on hold, which says nothing of them.
        let untried = matches!(reason, Some(Rejection::ModelFailed | Rejection::AppPaused));
        if !draft.given.is_empty() && (won || lost) && !untried {
            self.memory.record_use(&draft.given, won, draft.steps);
        }
        s.last_task = Some(LastTask {
            task: s.task_count,
            terms,
            ended: now,
            given: draft.given.clone(),
            counted_win: won && !draft.given.is_empty(),
        });
        let from = draft.from.min(s.history.len());
        let mut lines = vec![];
        // Also what was typed before the history was summed up, because the summary has it.
        // What goes in a link is of the user too: a message, or who it is for.
        let written = |line: &str| match Step::parse(line).map(|step| step.command) {
            Ok(Command::OpenApp(asked)) => app_and_link(&asked).1.map(str::to_string),
            _ => line.strip_prefix("type ").or_else(|| context::written(line)).map(str::to_string),
        };
        let mut typed: Vec<String> =
            s.ledger.actions.iter().filter_map(|a| written(&a.what)).map(|t| t.trim_end_matches('…').to_string()).collect();
        for m in &s.history[from..] {
            if m.role == "assistant" {
                typed.extend(m.content.lines().filter_map(written));
                lines.push(format!("Assistant:\n{}", m.content));
            } else if !m.content.starts_with(RECIPES_LEAD) && !m.content.starts_with(context::FOUND_LEAD) {
                lines.push(m.content.clone());
            }
        }
        let record = TaskRecord {
            task: s.task_count,
            said,
            transcript: lines.join("\n"),
            typed,
            outcome: outcome.to_string(),
            reason: reason.map(|r| r.code().to_string()),
            steps: draft.steps,
            seconds: ((now - draft.started) / 100.0).round() / 10.0,
            apps: draft.apps,
            corrected: draft.corrected,
            repeated: false,
            retry,
            given: draft.given,
            views: vec![],
            clicks: draft.clicks,
        };
        if record.worth_it() {
            let views: Vec<reflect::View> =
                draft.views.into_iter().map(|(line, screen, image)| reflect::View { line, jpeg: image.jpeg(VIEW_QUALITY), screen }).collect();
            let bytes: usize = views.iter().map(|v| v.jpeg.len()).sum();
            s.task_log.write("task_kept_for_reflection", json!({"steps": record.steps, "views": views.len(), "view_bytes": bytes}));
            self.reflector.push(TaskRecord { views, ..record });
        }
    }

    fn run_loop(self: Arc<Self>, mut executor: Executor) {
        loop {
            {
                let mut s = self.lock();
                while s.wakes == 0 {
                    s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                }
                s.wakes -= 1;
            }
            if self.shut.load(Ordering::SeqCst) {
                return;
            }
            let result = self.task(&mut executor);
            self.lock().earlier_screens = EarlierScreens::default();
            if let Err(error) = result {
                self.fail(error);
            }
            let mut s = self.lock();
            self.close_task(&mut s, "replaced", None, None, "cut off by the words that came next");
            self.stop_requested.store(false, Ordering::SeqCst);
            // Words that arrived while the last task was ending start the next one.
            if s.pending.is_empty() {
                s.task_open = false;
                self.gate.finish(s.run);
            } else {
                self.open_task(&mut s);
                self.signal(&mut s);
            }
            if self.shut.load(Ordering::SeqCst) {
                return;
            }
        }
    }

    /// A failure of the old plan must not end the task that new words just started.
    fn fail(&self, error: TaskError) {
        let mut s = self.lock();
        if !s.pending.is_empty() || self.stopping() {
            return;
        }
        if !matches!(error, TaskError::Cancelled) && self.conclude_unchecked(&mut s) {
            return;
        }
        let run = s.run;
        match error {
            TaskError::Cancelled => {}
            TaskError::Rejection(r) => {
                Self::keep(&mut s, Some(r.text().to_string()));
                self.end(&mut s, run, Event::new(EventKind::Failed, run).reason(r).note(r.text()), None);
            }
            TaskError::Model(e) => {
                Self::keep(&mut s, Some("The connection to the model failed.".into()));
                let event = Event::new(EventKind::Failed, run).reason(Rejection::ModelFailed).note(e.hint.clone());
                self.end(&mut s, run, event, Some(&e.code));
            }
            // Without reflection: from a screen that was not seen, there is nothing to learn. The note says what was
            // there, for the tests.
            TaskError::Withheld(why) => {
                let event = Event::new(EventKind::Failed, run).reason(Rejection::ForeignScreen).note(why);
                self.end(&mut s, run, event, None);
            }
        }
    }

    fn replan(&self, s: &mut State, reason: &str) {
        // The last response may already be complete while the next screen settles.
        s.chain = None;
        if !s.streaming {
            return;
        }
        s.streaming = false;
        s.request_log.write("stream_cancelled", json!({"reason": reason}));
        if let Some(c) = &s.reader_cancel {
            c.store(true, Ordering::SeqCst);
        }
    }

    /// Where the capture starts when somebody needs it (macOS), the first image takes a moment.
    fn first_frame(&self, frames: &dyn FrameSource, stop: &dyn Fn() -> bool) -> Option<Arc<Frame>> {
        let until = now_ms() + FIRST_IMAGE_MS;
        frames.wake();
        while now_ms() < until && !stop() && !self.stopping() {
            if let Some(frame) = frames.latest() {
                return Some(frame);
            }
            sleep_ms(10.0);
        }
        frames.latest()
    }

    /// The user is speaking and their words have not acted yet, or they stopped from another thread and the stop is
    /// still on its way.
    fn must_hold(&self) -> bool {
        let (heard_at, has_ended) = {
            let s = self.lock();
            (s.heard_at, s.task_ended)
        };
        !self.stopping()
            && !has_ended
            && (self.is_speaking_now() || self.gate.is_holding_speech() || self.gate.was_stopped_since(heard_at))
    }

    /// Before closing: wait for the phrase still being spoken to finish, or for new words or a stop.
    fn wait_while_live(&self) {
        loop {
            {
                let s = self.lock();
                if !s.pending.is_empty() || !self.gate.is_live(s.run) {
                    return;
                }
            }
            if self.stopping() || self.shut.load(Ordering::SeqCst) {
                return;
            }
            sleep_ms(10.0);
        }
    }

    /// The capture of the screen that the commands act on. With one monitor, the only one there is.
    fn working_on(&self, stage: Option<&Stage>) -> Arc<dyn FrameSource> {
        stage.map_or_else(|| self.frames.clone(), |s| s.current().frames.clone())
    }

    /// The capture that `frame` is from. If its monitor is gone, or there is only one, the usual one.
    fn capture_of(&self, frame: &Frame) -> Arc<dyn FrameSource> {
        capture_of(&self.frames, frame.geometry.display).unwrap_or_else(|| self.frames.clone())
    }

    /// A name that no monitor has can be of one that is not plugged in, or a mistake: then the app sees the one that they meant.
    fn note_unknown_screens(&self) {
        let seen = (self.options.rules)().seen;
        if seen == Seen::All {
            return;
        }
        let monitors: Vec<Monitor> = self.frames.listed().into_iter().map(|l| l.monitor).collect();
        let names = seen.unknown(&monitors);
        if !names.is_empty() {
            self.lock().task_log.write("screens_unknown", json!({"names": names}));
        }
    }

    /// The monitors for the next request, as they are now. None if there is only one: then nothing here changes.
    fn set_stage(&self, stage: Option<Stage>, is_first: bool) -> Result<Option<Stage>, TaskError> {
        let screens = self.frames.screens();
        if screens.is_empty() {
            if stage.is_some() {
                let mut s = self.lock();
                s.history.push(Message::user(ONE_SCREEN_LEFT));
                s.earlier_screens = EarlierScreens::default();
            }
            return Ok(None);
        }
        if stage.as_ref().is_some_and(|s| s.is_still(&screens)) {
            return Ok(stage);
        }
        // The images from before have the numbers that the monitors had then.
        self.lock().earlier_screens = EarlierScreens::default();
        let user_on = self.frames.user_on();
        let next = match stage {
            Some(stage) => stage.moved_to(screens, user_on.as_deref()),
            None => Stage::new(screens, user_on.as_deref()).map(|mut stage| {
                stage.note_front(self.desktop.front_window().as_ref());
                if !is_first {
                    stage.changed();
                }
                stage
            }),
        };
        if next.is_none() {
            // Left there, these words would start the same task again at once, and again, for ever.
            self.lock().pending.clear();
            return Err(TaskError::Rejection(Rejection::NoScreen));
        }
        Ok(next)
    }

    /// With several monitors, the work goes where the window in front went. True if that is another screen.
    fn follow_front(&self, stage: &mut Stage, acted: Acted) -> bool {
        let (app, window) = self.in_front();
        stage.follow(window.as_ref(), app.and_then(|a| a.name).as_deref(), acted)
    }

    /// With several monitors, the image to work on, as `take` takes it (told whether the work has just moved to that one). If the
    /// window in front goes to another one, also while it is being taken, it is of that one.
    fn frame_in_front(
        &self,
        stage: &mut Stage,
        acted: Option<Acted>,
        take: &dyn Fn(&dyn FrameSource, bool) -> Option<Arc<Frame>>,
        stop: &dyn Fn() -> bool,
    ) -> Option<Arc<Frame>> {
        let has_moved = acted.is_some_and(|a| self.follow_front(stage, a));
        let watched = |stage: &Stage| {
            let frames = stage.current().frames.clone();
            frames.wake();
            settled(&*frames, now_ms() - RECENT_MS, None, RECENT_MS + LOOK_AROUND_MS, stop);
            frames
        };
        let mut frame = take(&*watched(stage), has_moved);
        // What it did is already counted. If it asked for a screen, it stays there.
        let then = if acted == Some(Acted::Chose) { Acted::Chose } else { Acted::No };
        for _ in 0..MAX_MOVES {
            if acted.is_none() || stop() || !self.follow_front(stage, then) {
                break;
            }
            frame = take(&*watched(stage), true);
        }
        frame
    }

    fn task(self: &Arc<Self>, exec: &mut Executor) -> Result<(), TaskError> {
        let options = &self.options;
        self.lessons.context.begin();
        let mut look_at = {
            let mut s = self.lock();
            s.empty_replies = 0;
            s.acted = false;
            s.refusal = None;
            s.unseen.clear();
            s.close_up = None;
            s.verifying = false;
            s.told = None;
            self.hands.are_awaited();
            s.mended = 0;
            s.scrolled_from = None;
            s.earlier_screens = EarlierScreens::default();
            s.open_on = (options.rules)().open_on;
            s.idle_switches = 0;
            s.posted = s.ledger.has_sent();
            s.pushbacks = 0;
            s.effort = options.model.effort.clone();
            // Continue: what was sent earlier still needs to be seen.
            if s.posted {
                s.unseen = vec![Unseen { action: 0, evidence: Evidence::None, on: None, what: String::new(), is_nameless: false }];
            }
            (s.went, s.gone) = (vec![], vec![]);
            // A task starts from the text of previous ones, never from their images.
            s.chain = None;
            s.socket_failed = false;
            // All of them go in short, and of the last one also its last messages.
            let from = s.last_from.max(s.history.len().saturating_sub(LAST_MESSAGES)).min(s.history.len());
            s.history.drain(..from);
            // The recipes were for the previous task; the ones for this one are searched with its words.
            s.history.retain(|m| !(m.role == "user" && (m.content.starts_with(RECIPES_LEAD) || m.content.starts_with(conversation::LEAD))));
            s.history.retain(|m| !m.content.starts_with(context::FOUND_LEAD));
            s.before = self.memory.conversation.text(wall_ms(now_ms()), self.memory.is_enabled()).map(Message::told);
            if let Some(told) = s.before.clone() {
                let tasks = told.content.matches("\n- ").count();
                s.task_log.write("conversation_given", json!({"length": told.content.chars().count(), "tasks": tasks}));
                s.history.insert(0, told);
            }
            s.draft.from = s.history.len();
            s.last_from = s.draft.from;
            // Lessons are read at the start of each task: this way a whole task uses the same instructions.
            s.instructions = fixed_text(options.os, &self.lessons, &self.memory);
            if s.posted { s.last_input_at.map(|t| t + options.settle) } else { None }
        };
        exec.forget_click();
        self.note_unknown_screens();
        let mut click: Option<ClickResult> = None;
        let mut first = true;
        let mut outdated = 0;
        // Once, a check said that what had been done could not be done; and once, that it did not see whether it worked.
        let (mut was_stuck, mut was_unsure) = (false, false);
        let mut turns = 0;
        let most = Some(self.max_turns.load(Ordering::SeqCst)).filter(|t| *t > 0);
        let mut limit = most;
        let mut check_calm = false;
        // What the user is told if the screen answers before the check.
        let remark: RefCell<Option<String>> = RefCell::new(None);
        // With several monitors: what the model knows of them, and what its last reply did.
        let mut stage: Option<Stage> = None;
        let mut acted: Option<Acted> = None;
        // The user took control while the last reply drew.
        let mut held: Option<Rejection> = None;
        let stop_waiting = || self.shut.load(Ordering::SeqCst);
        while limit.is_none_or(|l| turns < l) {
            turns += 1;
            if self.shut.load(Ordering::SeqCst) {
                return Err(TaskError::Cancelled);
            }
            let mut frame;
            // While the user speaks, nothing runs; the following words decide.
            loop {
                while self.must_hold() {
                    sleep_ms(10.0);
                    self.keep_listening();
                    if self.shut.load(Ordering::SeqCst) {
                        return Err(TaskError::Cancelled);
                    }
                }
                // The task goes on after that reply, so it counts now. Not if they have said something since: that is what they want.
                if let Some(reason) = held.take() {
                    let has_words = !self.lock().pending.is_empty();
                    if !has_words {
                        self.take_over(reason);
                    }
                }
                frame = None;
                if self.stopping() || self.is_over() {
                    break;
                }
                stage = self.set_stage(stage.take(), first)?;
                // The window of an app that had to open on a given screen can come up at any moment.
                if !self.is_handed_over()
                    && let Some(placed) = exec.place_opened()
                {
                    self.lock().task_log.write("window_placed", json!({"how": placed.code()}));
                }
                let (since, turn_count) = {
                    let s = self.lock();
                    (s.last_input_at, s.turn_count)
                };
                // After switching to another app, or to another monitor, the image counts when its window stops moving.
                let take = |frames: &dyn FrameSource, has_moved: bool| {
                    if check_calm && since.is_some() {
                        self.calm_frame(frames, since.unwrap_or_default(), exec, &remark)
                    } else if has_moved || (!first && exec.has_switched_app(turn_count)) {
                        still(frames, 120.0, 800.0, &stop_waiting)
                    } else if let Some(at) = look_at {
                        settled(frames, at, click.as_ref(), 600.0, &stop_waiting)
                    } else {
                        frames.latest()
                    }
                };
                frame = match &mut stage {
                    Some(stage) => self.frame_in_front(stage, acted, &take, &stop_waiting),
                    None => take(&*self.frames, false),
                };
                if !self.must_hold() {
                    break;
                }
            }
            let is_calm = std::mem::take(&mut check_calm);
            remark.take();
            if self.stopping() {
                break;
            }
            if self.is_over() {
                return Ok(());
            }
            {
                let mut s = self.lock();
                if s.verifying && s.pending.is_empty() && s.cut_looks > MAX_CUT_LOOKS {
                    self.conclude(&mut s, Ending::Unverified(String::new()));
                    return Ok(());
                }
            }
            let frames = self.working_on(stage.as_ref());
            let frame = frame.or_else(|| self.first_frame(&*frames, &stop_waiting));
            if !is_calm && frame.as_ref().is_some_and(|frame| self.is_out_of_sight(&frame.geometry.display)) {
                self.conclude_unchecked(&mut self.lock());
                return Ok(());
            }
            if self.has_come_back() {
                let mut s = self.lock();
                if s.pending.is_empty() && !self.stopping() {
                    let ending = if s.verifying { Ending::Unverified(String::new()) } else { Ending::Missing };
                    self.conclude(&mut s, ending);
                    return Ok(());
                }
            }
            if self.stopping() {
                break;
            }
            let Some(frame) = frame else {
                // Left there, these words would start the same task again at once, and again, for ever.
                self.lock().pending.clear();
                return Err(TaskError::Rejection(Rejection::StreamStalled));
            };
            // Input that cannot be sent does not deserve a request or a capture.
            if self.sink.check_listening().is_err() {
                self.stop_task(Rejection::ListeningLost, true, None);
                break;
            }
            let mut recent = now_ms() - RECENT_MS;
            if let Some(stage) = &mut stage
                && !first
            {
                let s = self.lock();
                recent = s.last_input_at.map_or(recent, |at| recent.max(at));
                // What the user asks for can be on any screen, also halfway through.
                if has_new_words(&s.pending) {
                    drop(s);
                    stage.introduce(self.frames.user_on().as_deref());
                } else if acted_elsewhere(&s.unseen, frame.geometry.display, acted) {
                    stage.show_all();
                }
            }
            // Once the user is at something of theirs, the check only gets the image that it already had.
            let is_theirs = || self.is_theirs();
            let stop_looking = || stop_waiting() || is_theirs();
            let mut shows_all = stage.as_mut().filter(|s| s.shows_all() && !is_theirs());
            // Where the marks appear in captures (Linux), the model receives one without them.
            let asked = now_ms();
            let hidden = if is_theirs() {
                None
            } else {
                self.marks.without_marks(asked, |since| {
                    let clean = settled(&*frames, since, None, 400.0, &stop_looking);
                    if let Some(stage) = &mut shows_all {
                        stage.look_around(since, 400.0, &stop_looking);
                    }
                    clean
                })
            };
            if let Some(stage) = shows_all.filter(|_| hidden.is_none()) {
                stage.look_around(recent, LOOK_AROUND_MS, &stop_looking);
            }
            let frame = match hidden {
                Some(Some(clean)) if !is_theirs() => {
                    let s = self.lock();
                    s.task_log.write(
                        "marks_hidden",
                        json!({"ms": (now_ms() - asked).round(), "frame_after_ms": (clean.captured_at - asked).round()}),
                    );
                    clean
                }
                _ => frame,
            };
            let is_new = {
                let mut s = self.lock();
                if s.task_ended && !self.stopping() {
                    // The words that ended it are for the next one, which has to find them.
                    return Ok(());
                }
                // A stopped capture returns the old image again: that one shows nothing of what was sent.
                let is_new = s
                    .last_input_at
                    .is_none_or(|t| frame.captured_at > t || frames.checked_at() >= t + options.settle);
                if is_new {
                    s.unseen.clear();
                }
                self.take_words(&mut s, first, &frame, stage.as_ref());
                self.compact(&mut s);
                is_new
            };
            first = false;
            let result = self.turn(exec, frame, stage.as_mut())?;
            acted = Some(result.acted);
            held = result.held;
            {
                let s = self.lock();
                // Reading something long takes one turn per screen.
                if s.wrote_note {
                    if let (Some(most), Some(now)) = (most, limit) {
                        limit = Some(most.max(options.max_turns_with_notes).min(now + 1));
                    }
                }
            }
            click = result.pacing.click.clone();
            look_at = result.pacing.look_at(options.settle, 1000.0 / options.fps.max(1.0));
            if self.stopping() {
                break;
            }
            if self.is_over() {
                return Ok(());
            }
            if result.cancelled {
                // Only if these are still the newest words.
                let (pending_empty, run) = {
                    let s = self.lock();
                    (s.pending.is_empty(), s.run)
                };
                if pending_empty && self.gate.advance_from(run, false, true, false).is_some() {
                    self.stop_task(Rejection::CancelledByUser, false, None);
                }
                if self.stopping() {
                    break;
                }
                continue;
            }
            let mut s = self.lock();
            if let Some(ending) = result.ending.clone() {
                // The user is still saying the phrase: what is missing can change everything.
                if s.pending.is_empty() && !self.stopping() && self.gate.is_live(s.run) {
                    s.task_log.write("ending_waits_for_speech", json!({}));
                    drop(s);
                    self.wait_while_live();
                    s = self.lock();
                }
                // The screen changed while the model assumed the old one was done. Once the user has been told and has their hands on
                // the computer, or can have them, it is what they do that changes it.
                let mut is_another = false;
                if matches!(ending, Ending::Done(_)) && s.pending.is_empty() && !self.stopping() && self.is_of_the_task(&s) {
                    drop(s);
                    is_another = exec.is_another_screen(&result.frame);
                    s = self.lock();
                    if s.task_ended && !self.stopping() {
                        return Ok(());
                    }
                }
                if s.pending.is_empty() && !self.stopping() {
                    // It was sent and the screen answered, whichever command that was of, and maybe the user knows that it is done. It
                    // looks once more, and if it says the same, nobody knows.
                    if let Ending::Stuck(why) = &ending
                        && s.verifying
                        && (s.told.is_some() || exec.has_reacted())
                    {
                        if was_stuck {
                            self.conclude(&mut s, Ending::Unverified(why.clone()));
                            return Ok(());
                        }
                        was_stuck = true;
                        s.looks += 1;
                        s.task_log.write("done_and_stuck", json!({}));
                        s.history.push(Message::user(behind::NOT_STUCK));
                        continue;
                    }
                    if matches!(ending, Ending::Unverified(_)) && s.verifying && !was_unsure {
                        was_unsure = true;
                        drop(s);
                        let is_late = self.comes_up_late(&result.frame, exec);
                        s = self.lock();
                        if s.task_ended && !self.stopping() {
                            return Ok(());
                        }
                        if is_late && s.pending.is_empty() && !self.stopping() {
                            s.looks += 1;
                            let after = s.last_input_at.map(|at| (now_ms() - at).round());
                            s.task_log.write("came_up_late", json!({"after_ms": after}));
                            s.history.push(Message::user(behind::CAME_UP));
                            check_calm = true;
                            click = None;
                            continue;
                        }
                    }
                    // Whoever asks for a hard task wants it tried another way before giving up.
                    if matches!(ending, Ending::Stuck(_))
                        && options.pushes_back_on_stuck
                        && !s.verifying
                        && s.pushbacks < MAX_PUSHBACKS
                    {
                        drop(s);
                        if !self.must_hold() {
                            // With the user in control, there is no other way to try.
                            if held.is_none() {
                                self.push_back();
                                // The other way may be on another monitor.
                                if let Some(stage) = &mut stage {
                                    stage.show_all();
                                }
                            }
                            continue;
                        }
                        s = self.lock();
                    }
                    let is_outdated = is_another && self.is_of_the_task(&s) && !self.is_only_marks(&result.frame);
                    if matches!(ending, Ending::Done(_)) && is_outdated && (s.verifying || !s.acted) {
                        let count = if s.verifying {
                            s.looks += 1;
                            s.looks
                        } else {
                            outdated += 1;
                            outdated
                        };
                        if count > 2 {
                            self.conclude(&mut s, Ending::Unverified(String::new()));
                            return Ok(());
                        }
                        s.history.push(Message::user("Much of the screen changed while you replied. Look at the new image: is it done?"));
                        continue;
                    }
                    let mut lost = None;
                    if matches!(ending, Ending::Done(_)) && exec.is_led() {
                        drop(s);
                        lost = exec.lost_link();
                        s = self.lock();
                    }
                    if matches!(ending, Ending::Done(_)) && (!s.unseen.is_empty() || is_outdated || lost.is_some()) {
                        drop(s);
                        let confirmed = !is_outdated && lost.is_none() && self.is_confirmed(exec);
                        s = self.lock();
                        if !confirmed {
                            if !is_new {
                                // The capture is stopped: there is nothing to check against.
                                self.conclude(&mut s, Ending::Unverified(String::new()));
                                return Ok(());
                            }
                            s.verifying = true;
                            (s.looks, s.cut_looks) = (0, 0);
                            // Check after the screen has already reacted and settled (final check with calm).
                            check_calm = true;
                            click = None;
                            // What it had to mend is seen to be done before it is told.
                            if let Ending::Done(said) = &ending
                                && s.acted
                                && s.mended == 0
                                && lost.is_none()
                            {
                                *remark.borrow_mut() = Some(said.clone().unwrap_or_else(|| "Done".into()));
                            }
                            s.task_log.write("checking_result", json!({}));
                            // The image that it clicked on. After that one, it can have looked at another monitor.
                            let clicked = s.unseen.last().filter(|u| u.is_nameless).and_then(|u| u.on);
                            let as_it_was = Some(&*result.frame).filter(|f| clicked == Some(f.geometry.display));
                            s.earlier_screens.keep(as_it_was.map(|f| (f, stage.as_ref().map(Stage::number))));
                            let went = std::mem::take(&mut s.went);
                            s.gone.extend(went);
                            let sent: Vec<String> = s.unseen.iter().map(|u| u.what.clone()).filter(|w| !w.is_empty()).collect();
                            s.history.push(Message::user(lost.map_or_else(|| behind::check(&sent), |refusal| refusal.message)));
                            continue;
                        }
                    }
                    if !s.pending.is_empty() || self.stopping() {
                        continue;
                    }
                    self.conclude(&mut s, ending);
                    return Ok(());
                }
            }
            if self.stopping() {
                break;
            }
            if exec.held_back >= 3 && s.pending.is_empty() {
                self.conclude(&mut s, Ending::Stuck("The screen kept changing, so no key was pressed.".into()));
                return Ok(());
            }
            if s.verifying && s.pending.is_empty() {
                let count = if result.is_void { &mut s.cut_looks } else { &mut s.looks };
                *count += 1;
                if s.looks > 2 {
                    self.conclude(&mut s, Ending::Unverified(String::new()));
                    return Ok(());
                }
            }
            if s.empty_replies >= MAX_EMPTY_REPLIES {
                Self::keep(&mut s, Some("The model gave no command that could run.".into()));
                let run = s.run;
                let event = Event::new(EventKind::Failed, run)
                    .reason(Rejection::Invalid)
                    .note("The model gave no command it could run.");
                self.end(&mut s, run, event, None);
                return Ok(());
            }
        }
        let mut s = self.lock();
        if self.stopping() {
            if s.interrupted.is_none() {
                s.history.push(Message::user("The user stopped this task. Do not continue it."));
            }
        } else if s.pending.is_empty() && !s.task_ended && !self.conclude_unchecked(&mut s) {
            Self::keep(&mut s, Some(Rejection::MaxTurns.text().into()));
            let run = s.run;
            let event = Event::new(EventKind::Failed, run).reason(Rejection::MaxTurns).note(Rejection::MaxTurns.text());
            self.end(&mut s, run, event, None);
        }
        Ok(())
    }

    fn push_back(&self) {
        let mut s = self.lock();
        s.pushbacks += 1;
        let offered = efforts(&self.options.model.model);
        if let Some(i) = offered.iter().position(|e| *e == s.effort) {
            if i + 1 < offered.len() {
                s.effort = offered[i + 1].to_string();
            }
        }
        let (pushbacks, effort) = (s.pushbacks, s.effort.clone());
        s.task_log.write("stuck_pushed_back", json!({"pushbacks": pushbacks, "effort": effort}));
        let last = if pushbacks == MAX_PUSHBACKS { "This is the last chance. " } else { "" };
        s.history.push(Message::user(format!(
            "{last}You wrote finish stuck, but the task is not finished and the user still wants it done. Try a clearly \
different way than before: for example the app's menus or its search, a keyboard shortcut, a right-click, another app that \
can do the job, or opening the file another way. The new image shows the screen now. Write finish stuck only when no \
different way is left."
        )));
    }

    fn conclude(&self, s: &mut State, ending: Ending) {
        let run = s.run;
        match ending {
            Ending::Answered(text, point) => {
                s.interrupted = None;
                s.task_log.write(
                    "answer_given",
                    json!({"text_length": text.chars().count(), "notes_length": s.ledger.notes_length(), "confirmed": point.is_some()}),
                );
                let mut event = Event::new(EventKind::Answered, run).note(text);
                event.point = point;
                self.end(s, run, event, None);
            }
            Ending::Asked(question) => {
                s.asked_question = Some(question.clone());
                Self::keep(s, Some(format!("You asked the user: {question}")));
                self.end(s, run, Event::new(EventKind::Asked, run).note(question), None);
            }
            Ending::Stuck(why) => {
                Self::keep(s, Some("You could not go on.".into()));
                let mut event = Event::new(EventKind::Failed, run).reason(Rejection::Stuck);
                if !why.is_empty() {
                    event.note = Some(why);
                }
                self.end(s, run, event, None);
            }
            Ending::Unverified(why) if s.posted => {
                Self::keep(s, Some("The screen did not show whether it worked.".into()));
                let note = format!("Everything was sent, but the screen does not show whether it worked.{}", quoted(Some(&why)));
                self.end(s, run, Event::new(EventKind::FinishedUnverified, run).note(note), None);
            }
            Ending::Missing => {
                Self::keep(s, Some("When you looked at the result, you saw that something was missing.".into()));
                let note = "It may not be finished: something still looked missing.";
                self.end(s, run, Event::new(EventKind::FinishedUnverified, run).note(note), None);
            }
            Ending::Done(_) if !s.acted && s.refusal.is_some() => {
                let refusal = s.refusal.unwrap_or(Rejection::Invalid);
                s.task_log.write("done_without_action", json!({"reason": refusal.code()}));
                Self::keep(s, Some(refusal.text().into()));
                self.end(s, run, Event::new(EventKind::Failed, run).reason(refusal).note(refusal.text()), None);
            }
            Ending::Done(remark) if s.acted => {
                s.interrupted = None;
                self.end(s, run, Event::new(EventKind::Finished, run).note(remark.unwrap_or_else(|| "Done".into())), None);
            }
            Ending::Done(remark) => {
                // Saying «done» is just the model's word. Nothing ran for these words, and it is not a failure.
                s.interrupted = None;
                let lead = if s.posted { "No further action was taken." } else { "No action was taken." };
                let note = format!("{lead}{}", quoted(remark.as_deref()));
                self.end(s, run, Event::new(EventKind::FinishedWithoutAction, run).note(note), None);
            }
            Ending::Unverified(why) => {
                s.interrupted = None;
                let note = format!("No action was taken.{}", quoted(Some(&why)));
                self.end(s, run, Event::new(EventKind::FinishedWithoutAction, run).note(note), None);
            }
        }
    }

    /// If the system itself shows that everything sent from the newest image worked.
    fn is_confirmed(&self, exec: &Executor) -> bool {
        let (unseen, turn) = {
            let s = self.lock();
            (s.unseen.clone(), s.turn_count)
        };
        let Some(last) = unseen.last() else { return false };
        if last.evidence == Evidence::Focusing {
            return false;
        }
        for one in unseen.iter().filter(|u| u.evidence != Evidence::Focusing) {
            let is_shown = matches!(one.evidence, Evidence::Shown(sent) if sent < turn);
            if !is_shown && !exec.confirm(&one.evidence) {
                return false;
            }
            self.lock().ledger.settle(one.action, ActionState::Verified);
        }
        true
    }

    /// A long task keeps what came before it, its words, what was done, and the last steps; the images were never here.
    fn compact(&self, s: &mut State) {
        if s.history.len() <= 40 {
            return;
        }
        let tail: Vec<Message> = s.history[s.history.len() - LAST_MESSAGES..].to_vec();
        let found = context::found_in(&s.history[..s.history.len() - LAST_MESSAGES]);
        let mut history: Vec<Message> = s.before.iter().cloned().collect();
        s.draft.from = history.len();
        s.last_from = s.draft.from;
        history.push(Message::user(format!("The task so far.\n{}", s.ledger.summary(self.options.os.owner_machine()))));
        history.extend(found);
        history.extend(tail);
        s.history = history;
        s.chain = None;
    }

    /// `here`: the image that goes with them.
    fn take_words(&self, s: &mut State, first: bool, here: &Arc<Frame>, stage: Option<&Stage>) {
        if first {
            if let Some((ledger, reason)) = &s.interrupted {
                let text = format!(
                    "The task before this was interrupted: {reason}\n{}\nCommands that were not done are gone. The user may \
have changed things since, so only the new image counts. Never repeat what was sent unless the image shows that it is needed.",
                    ledger.summary(self.options.os.owner_machine())
                );
                s.history.push(Message::user(text));
            }
        }
        // New words start from what is on the screen now, not from images taken for the old ones.
        if !s.pending.is_empty() {
            s.earlier_screens = EarlierScreens::default();
            s.idle_switches = 0;
            self.hands.are_awaited();
            (s.went, s.gone) = (vec![], vec![]);
        }
        let pending = merge_more(std::mem::take(&mut s.pending));
        for (index, words) in pending.iter().enumerate() {
            let continues = words.is_continue();
            s.verifying = false;
            let opens = first && index == 0 && s.interrupted.is_none();
            // For learning: everything said, and if a new phrase arrived with the task already in progress.
            let has_words = words.text != drawing::NO_WORDS;
            if !continues && has_words {
                match words.said {
                    Said::Whole | Said::Live => {
                        s.draft.corrected |= !s.draft.said.is_empty();
                        s.draft.sentence = s.draft.said.len();
                    }
                    Said::More => {}
                    // It comes whole, and some of the words that were heard first may not be in it.
                    Said::Retold => {
                        let sentence = s.draft.sentence;
                        s.draft.said.truncate(sentence);
                    }
                }
                s.draft.said.push(words.text.clone());
                s.draft.is_searched = false;
            }
            // What time it is for the user, for «tomorrow» or «in ten minutes». It goes with the order: in the instructions, which
            // are the same for all of them, OpenAI would have to read them again each minute.
            let is_new = continues || matches!(words.said, Said::Whole | Said::Live);
            let time = if is_new { (self.options.local_time)() } else { None };
            s.history.extend(time.as_ref().map(|time| Message::user(format!("It is {time}."))));
            let lead = match words.said {
                _ if continues => "The user gives control back: go on with that task.",
                Said::Whole if opens => "Instruction: ",
                Said::Whole => "New words from the user: ",
                Said::Live if opens => "Instruction (from speech; the user may still be talking): ",
                Said::Live => "New words from the user (they may still be talking): ",
                Said::More => "More words from the user (same request; they kept talking): ",
                Said::Retold => "The user's whole sentence, transcribed again: ",
            };
            // Spoken, with where the pointer was meanwhile. What is written in the capsule does not carry it.
            let points = if continues || words.sent.is_some() { vec![] } else { self.trail.of(words.utterance) };
            let pointer = match stage {
                Some(stage) => Trail::describe_on(&points, &stage.geometries()),
                None => Trail::describe(&points, &here.geometry),
            };
            let pointer = self.with_ink(pointer, s, words, stage, here);
            match pointer {
                Some(pointer) => {
                    s.history.push(Message::user(format!("{lead}{}\n{pointer}", words.text)));
                    if let Some(p) = points.last() {
                        s.task_log.write(
                            "words_pointer",
                            json!({"utterance": words.utterance, "x": p.x.round(), "y": p.y.round(), "samples": points.len()}),
                        );
                    }
                }
                None => s.history.push(Message::user(format!("{lead}{}", words.text))),
            }
            // A different instruction is judged by its own actions; continuation, by the whole task. The words
            // following a phrase are the same instruction.
            if continues {
                s.acted = s.posted;
                s.refusal = None;
            } else if !has_words {
                // They are the same words.
            } else if words.said == Said::More {
                s.ledger.told_more(&words.text);
            } else if words.said == Said::Retold {
                s.ledger.told_again(&words.text);
            } else {
                s.acted = false;
                s.refusal = None;
                s.ledger.told(&words.text, time);
            }
            s.utterance = words.utterance;
            s.task_log.write(
                "words_used",
                json!({
                    "utterance": words.utterance,
                    "sent_ms": words.sent.map_or(words.at, |x| x.at),
                    "typed": words.sent.is_some(),
                    "wait_ms": words.sent.map(|x| x.wait_ms),
                    "focus_ready": words.sent.map(|x| x.focus_ready),
                    "speech_end_ms": words.speech_end,
                }),
            );
        }
        if first {
            s.task_start_utterance = None;
        }
        s.interrupted = None;
    }

    fn reader_ended(&self, turn: usize) {
        let mut s = self.lock();
        if s.turn_count == turn {
            s.streaming = false;
        }
    }

    // MARK: A turn

    /// The tests on a PC with someone's stuff: what it did not open does not leave here. It is checked with the image
    /// already taken and before sending anything; what was there, only by class and program (never titles).
    ///
    /// A Store app that starts shows its frame briefly without the app inside, and that frame belongs to the system
    /// (seen with the Media Player). So what is invalid is checked again, with a new image each time, during
    /// `WITHHELD_GRACE_MS`; what remains there stops the task. Meanwhile, nothing leaves.
    ///
    /// With several monitors, all those that the request shows are checked.
    fn allowed_frame(&self, frame: Arc<Frame>, mut stage: Option<&mut Stage>) -> Result<Arc<Frame>, TaskError> {
        let Some(gate) = &self.options.only_new_windows else { return Ok(frame) };
        let start = now_ms();
        let mut frame = frame;
        let mut first: Option<String> = None;
        loop {
            let going_out = stage.as_deref().map_or_else(|| vec![frame.geometry.display], |s| s.outgoing(&frame));
            match going_out.iter().try_for_each(|display| self.desktop.screen_is_new(gate, *display)) {
                Ok(()) => {
                    if let Some(why) = first {
                        let waited = (now_ms() - start).round();
                        self.lock().task_log.write("screen_withheld_passed", json!({"why": why, "waited_ms": waited}));
                    }
                    return Ok(frame);
                }
                Err(why) if now_ms() - start >= WITHHELD_GRACE_MS || self.stopping() => {
                    let waited = (now_ms() - start).round();
                    self.lock().task_log.write("screen_withheld", json!({"why": why, "waited_ms": waited}));
                    return Err(TaskError::Withheld(why));
                }
                Err(why) => {
                    first.get_or_insert(why);
                    sleep_ms(WITHHELD_RETRY_MS);
                    // The images before checking again: the ones sent are never from after the check.
                    if let Some(latest) = self.capture_of(&frame).latest() {
                        frame = latest;
                    }
                    if let Some(stage) = stage.as_deref_mut() {
                        stage.look_again();
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn turn(
        self: &Arc<Self>,
        exec: &mut Executor,
        frame: Arc<Frame>,
        mut stage: Option<&mut Stage>,
    ) -> Result<TurnResult, TaskError> {
        let options = &self.options;
        // The image that the commands are for: another one if the model chooses another screen.
        let mut frame = self.allowed_frame(frame, stage.as_deref_mut())?;
        let mut capture = self.working_on(stage.as_deref());
        // Until when it shows what the user did.
        let mut current_until = capture.latest().filter(|f| f.id != frame.id).map_or_else(now_ms, |f| f.captured_at);
        // What is asked of the system, without the lock.
        let (front, in_front) = self.in_front();
        let focus = self.desktop.focused_element();
        let windows = Arc::new(self.desktop.windows());
        exec.note_own(&windows);
        let app = front.as_ref().and_then(|f| f.name.clone());
        let blocked = is_blocked_app(options.os, app.as_deref());
        let is_check = self.lock().verifying;
        let has_reacted = is_check && exec.has_reacted();
        let is_theirs = is_check && self.is_theirs();
        self.lessons.context.wait_found();

        let mut s = self.lock();
        // The stop can come while it looks at the screen: then nothing of it goes out. Nor if other words ended the task.
        if self.stopping() || s.task_ended {
            return Err(TaskError::Cancelled);
        }
        let mut model = options.model.clone();
        model.effort = s.effort.clone();
        model.context = self.lessons.context.carried();
        let chain = s.chain.take();
        s.draft.steps += 1;
        s.draft.front = app.clone().unwrap_or_default();
        if let Some(app) = app.as_ref().filter(|a| !s.draft.apps.contains(a)) {
            s.draft.apps.push(app.clone());
        }
        let learned = self.memory.is_enabled();
        // Recipes for what the user asks: with the first words and with each new piece. They follow their words, not
        // the fixed block, so the prompt cache does not change.
        if learned && !s.draft.is_searched {
            s.draft.is_searched = true;
            let said = s.draft.said.join(" ");
            let unfit = self.memory.unfit(&said, &s.draft.given);
            let taken_back: Vec<&String> = unfit.iter().map(|r| &r.id).collect();
            s.draft.given.retain(|id| !taken_back.contains(&id));
            s.history.extend(memory::taken_back_text(&unfit).map(Message::user));
            let found = self.memory.search(&said, app.as_deref(), &s.draft.given);
            let ids: Vec<String> = found.recipes.iter().map(|r| r.id.clone()).collect();
            s.task_log.write("recipes_searched", json!({"micros": found.micros, "found": ids, "taken_back": taken_back}));
            if let Some(text) = memory::given_text(&found.recipes, options.os.owner_machine()) {
                s.draft.given.extend(ids);
                s.history.push(Message::user(text));
            }
            if !s.draft.is_held && self.memory.is_held(&said) {
                s.draft.is_held = true;
                s.history.push(Message::user(memory::held_text()));
            }
        }
        s.history.extend(self.lessons.context.found().map(Message::user));
        // Without the chain, the model does not see the previous screens: The app data is given to it again.
        if chain.is_none() {
            s.facts_seen.clear();
            if let Some(stage) = stage.as_deref_mut() {
                stage.forget_images();
            }
        }
        let mut focus_text = String::new();
        if let Some(app) = &app {
            let place = stage.as_deref().map(|stage| stage.front_note(in_front.as_ref())).unwrap_or_default();
            focus_text = format!(" In front: {app}{place}.");
            if let Some(f) = &focus {
                focus_text += &format!(" Keyboard focus: {}.", f.role);
            }
            if learned && s.facts_seen.insert(app.clone()) {
                if let Some(fact) = self.memory.fact_for(app) {
                    focus_text += &format!(" Known about {app} on this {}: {fact}", options.os.owner_machine());
                }
            }
        }
        let mut detail = None;
        // With several monitors, this image can be of another one than the last.
        let is_of = |display: &Rect| stage.is_none() || *display == frame.geometry.display;
        if let Some((region, display)) = s.close_up.take() {
            if options.max_images > 1 {
                if let Some(r) = region {
                    match frame.detail(r.x, r.y, r.w, r.h).ok().filter(|_| is_of(&display)) {
                        Some(d) => {
                            detail = Some(d);
                            s.task_log.write("looked_closer", json!({}));
                        }
                        None => focus_text += " The part you asked for could not be shown.",
                    }
                }
            }
        }
        let notes = s.ledger.notes_block();
        let screen = stage.as_deref().map(Stage::number);
        let mut earlier = if options.max_images > 1 { s.earlier_screens.see(&frame, app.clone(), screen, blocked) } else { vec![] };
        if has_reacted {
            focus_text += behind::ANSWERED;
            // With the chain, no earlier image goes.
            if chain.is_none() && s.earlier_screens.add_kept(&mut earlier) {
                focus_text += behind::AS_IT_WAS;
            }
        }
        // A scroll that moved nothing is how the model knows it reached the end.
        if let Some((old, then)) = s.scrolled_from.take().filter(|(old, _)| is_of(&old.geometry.display)) {
            // Where the captures do not have the app, what changes under it is of the page.
            let is_captured = self.marks.in_captures() || options.app_in_captures;
            let own: Vec<Rect> = then.iter().chain(windows.iter()).filter(|w| is_captured && w.is_own).map(|w| w.bounds).collect();
            if !old.signature.is_empty() && !frame.signature.is_empty() && !frame.differs_out_of(&old, &own) {
                focus_text += " The screen did not change after your last scroll: you may be at the end of it.";
            }
        }
        // The marks that exist, which the image does not show.
        let marks = match stage.as_deref() {
            Some(stage) => self.marks.describe_on(&stage.geometries(), now_ms()),
            None => self.marks.describe(&frame.geometry, now_ms()),
        };
        if let Some(marks) = marks {
            focus_text += &marks;
        }
        // With the user at something of theirs, the check has the image that there was, and nobody hid them for it.
        let are_there = || !self.marks.were_aside(frame.captured_at) && !self.marks.visible(now_ms()).is_empty();
        if is_theirs && self.marks.in_captures() && are_there() {
            focus_text += " Your marks could not be hidden this time: this image can have them.";
        }
        focus_text += &self.ink_since(&s, stage.as_deref(), &frame);
        focus_text += &context::drawn_outside(&self.marks);
        // With the chain, the model still has it from the first request.
        if chain.is_none() {
            focus_text += &self.lessons.context.under_way();
        }
        s.wrote_note = false;
        let utterance = s.utterance;
        s.turn_count += 1;
        let turn = s.turn_count;
        let log = s.task_log.scoped(json!({"request": turn}));
        s.request_log = log.clone();
        s.streaming = true;
        let run = s.run;
        let started = now_ms();
        let scene = stage.as_deref_mut().map(|stage| {
            let (intro, number, notice) = (stage.intro(), stage.number(), stage.take_notice());
            let all = stage.pictures(&frame, started);
            exec.note_windows(&stage.images(), &windows);
            log.write("screens_sent", json!({"screen": number, "images": all.len().max(1)}));
            Scene { intro, notice, number, all }
        });
        let showed_all = scene.as_ref().is_some_and(|scene| !scene.all.is_empty());
        let request = Request {
            options: model,
            instructions: s.instructions.clone(),
            history: s.history.clone(),
            frame: frame.clone(),
            scene,
            chain,
            focus: focus_text,
            detail,
            notes,
            earlier,
            http_only: s.socket_failed,
            // The final check does not continue: its output is not written to the cache.
            cache_tail: !s.verifying,
        };
        let uses_socket = !request.http_only;
        let cancel = Arc::new(AtomicBool::new(false));
        s.reader_cancel = Some(cancel.clone());
        let reply = Arc::new(ReplyBox::default());
        self.emit(&s, Event::new(EventKind::Request, run).turn(turn));
        drop(s);

        // Reading in its own thread keeps the arrival times correct while a command is still running.
        let (tx, rx) = mpsc::channel::<Piece>();
        {
            let model = self.model.clone();
            let log = log.clone();
            let cancel = cancel.clone();
            let reply = reply.clone();
            let me = Arc::downgrade(self);
            std::thread::Builder::new()
                .name(format!("reader-{turn}"))
                .spawn(move || {
                    let mut sink = ChannelSink(tx.clone());
                    let result = model.respond(&request, &log, &cancel, &reply, &mut sink);
                    if let Err(e) = &result {
                        if !cancel.load(Ordering::SeqCst) {
                            log.write("request_failed", json!({"failure": e.code}));
                        }
                    }
                    if let Some(me) = me.upgrade() {
                        me.reader_ended(turn);
                    }
                    let result = if cancel.load(Ordering::SeqCst) { Ok(()) } else { result };
                    let _ = tx.send(Piece::End(result));
                })
                .expect("reader thread");
        }

        let mut said: Vec<String> = vec![];
        let mut results: Vec<String> = vec![];
        let mut ending: Option<Ending> = None;
        let mut is_cancelled = false;
        let mut commands = 0usize;
        let mut pacing = Pacing::default();
        let mut line_count = 0usize;
        let mut skipped = 0usize;
        // With several monitors: how many lines chose one, whether the last one named none that exists, and what the last thing it did
        // was.
        let mut chosen = 0usize;
        let mut is_missing = false;
        let mut acted = Acted::No;
        let mut refused = false;
        // How many of the commands only draw, and the step that the user has to take.
        let mut drawn = 0;
        // How many of them go back to how things were drawn. The same words can be answered twice: it is not counted from one reply to
        // the next one.
        let mut backs = 0;
        let mut await_user: Option<UserStep> = None;
        let mut woke_up = false;
        let mut held_up = false;
        let mut noted = false;
        let mut invalid: Option<&'static str> = None;
        let mut switched = false;
        let mut worked = false;
        // When the last line was a wait that ended early: of what comes after it, only `done` counts, and `click_when`, which
        // looks by itself. If an app was opening, one key too.
        let mut woke_at: Option<f64> = None;
        let mut cut_short = false;
        let mut lost: Option<ModelError> = None;
        let mut looked_at = now_ms();

        loop {
            let asked_at = now_ms();
            let next = rx.recv_timeout(Duration::from_millis(5));
            let now = now_ms();
            if now - asked_at > ASLEEP_MS {
                log.write("app_slept", json!({"ms": (now - asked_at).round()}));
                exec.has_slept();
            }
            if now - looked_at >= LOOK_EVERY_MS {
                looked_at = now;
                capture.checked_at();
            }
            let piece = match next {
                Ok(p) => p,
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::SeqCst) || self.shut.load(Ordering::SeqCst) {
                        break;
                    }
                    if woke_at.is_some_and(|at| now_ms() - at > REPLY_TAIL) && !cut_short {
                        woke_up = true;
                        break;
                    }
                    self.keep_listening();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let (line, arrived) = match piece {
                Piece::End(Ok(())) => {
                    woke_up = woke_at.is_some() && !cut_short;
                    break;
                }
                Piece::End(Err(e)) => {
                    lost = Some(e);
                    break;
                }
                other => {
                    // The user changed the plan, started talking, or stopped: the rest must not run, whether it
                    // arrived or not.
                    let s = self.lock();
                    if has_new_words(&s.pending)
                        || self.stopping()
                        || self.is_speaking_now()
                        || cancel.load(Ordering::SeqCst)
                        || s.run != run
                    {
                        break;
                    }
                    drop(s);
                    match other {
                        Piece::First(at) => {
                            let s = self.lock();
                            let mut event = Event::new(EventKind::FirstDelta, run).turn(turn);
                            event.ms = Some(at - started);
                            self.emit(&s, event);
                            continue;
                        }
                        Piece::Line(line, arrived) => (line, arrived),
                        Piece::End(_) => unreachable!(),
                    }
                }
            };
            // What is drawn counts separately: a guide with its text requests many lines and none sends input.
            if Step::parse(&line).is_ok_and(|s| s.command.draws()) {
                if drawn == MAX_DRAWN_PER_TURN {
                    results.push(format!("only {drawn} drawing commands run per turn"));
                    break;
                }
            } else if commands - drawn >= options.max_commands_per_turn && !says_done(&line) {
                results.push(format!("only {} commands run per turn", commands - drawn));
                break;
            }
            if woke_at.take().is_some() {
                // It sends nothing, and what came of the rest is looked at anyway. With nothing left to be seen, nobody would look
                // at what ended the wait.
                let ends = says_done(&line) && !self.lock().unseen.is_empty();
                let looks = |command: &Command| matches!(command, Command::ClickWhen(_)) || cut_short && command.uses_keyboard();
                if !ends && !Step::parse(&line).is_ok_and(|s| looks(&s.command)) {
                    woke_up = true;
                    break;
                }
                cut_short = false;
                if let Some(last) = results.last_mut() {
                    *last = "wait: sent".into();
                }
            }
            said.push(line.clone());
            line_count += 1;
            // With several monitors, `screen <n>` chooses the one for the commands after it.
            if let Some(stage) = stage.as_deref_mut() {
                // This request had to go without the ones before it: the model has none of their images.
                if reply.starts_over() {
                    stage.forget_older();
                }
                // After a note, one that names none of them is more of the note.
                if let Some(words) = chosen_screen(&line).filter(|w| !noted || stage.find(w) != 0) {
                    let number = stage.find(&words);
                    let choice = stage.choose(number);
                    log.write(
                        "screen_chosen",
                        json!({"screen": number, "seen": matches!(choice, Choice::Seen(..)), "line": line_count, "utterance": utterance}),
                    );
                    chosen += 1;
                    is_missing = choice == Choice::Missing;
                    results.push(match choice {
                        Choice::Seen(image, sent) => {
                            acted = Acted::Chose;
                            capture = stage.current().frames.clone();
                            current_until = capture.latest().filter(|f| f.id != image.id).map_or_else(now_ms, |_| sent);
                            frame = image;
                            continue;
                        }
                        Choice::Unseen => {
                            acted = Acted::Chose;
                            format!("screen: you had no image of screen {number}; this is the new one")
                        }
                        Choice::Missing if words.parse::<usize>().is_ok() => {
                            format!("screen: not done: there is no screen {words}, only {}", stage.numbers())
                        }
                        Choice::Missing => format!("screen: not done: write only its number. There are {}", stage.numbers()),
                    });
                    refused = true;
                    break;
                }
            }
            // A note can quote the screen, so a page could execute its own lines.
            if noted && reads_as_text(&line) && !self.is_own(&line) {
                log.write(
                    "line_rejected",
                    json!({"name": known_name(&line).unwrap_or("other"), "reason": NOT_A_COMMAND, "line": line_count, "utterance": utterance}),
                );
                results.push(
                    "note: a line after it read like more of the note, so nothing from there on was kept or run; write line breaks in a note as \\n"
                        .into(),
                );
                break;
            }
            // The two commands that the user's own service can add.
            if let Some(did) = self.own_command(&line, run, &cancel, &log) {
                commands += 1;
                results.push(did.result);
                if did.ends {
                    (held_up, refused) = (did.was_cut, true);
                    break;
                }
                continue;
            }
            let step = match Step::parse(&line) {
                Ok(step) => step,
                Err(error) => {
                    // Only the fixed name and the code go to the log, never the line.
                    log.write(
                        "line_rejected",
                        json!({"name": known_name(&line).unwrap_or("other"), "reason": error.code, "line": line_count, "utterance": utterance}),
                    );
                    if error.code == NOT_A_COMMAND {
                        // The explanatory text is never executed; the surrounding commands are.
                        skipped += 1;
                        continue;
                    }
                    results.push(error.message);
                    invalid = Some(error.code);
                    let mut s = self.lock();
                    s.refusal = Some(Rejection::Invalid);
                    self.emit(
                        &s,
                        Event::new(EventKind::Rejected, run)
                            .turn(turn)
                            .reason(Rejection::Invalid)
                            .note(concat!("The model wrote a command ", app_name!(), " could not read.")),
                    );
                    drop(s);
                    break;
                }
            };
            // The keys for an app that the response brought to the front do not need a new image. One point is from
            // the previous one.
            if step.has_point() && exec.has_switched_app(turn) {
                results.push(format!(
                    "{}: not done: the point is from the image before the app opened; look at the new image",
                    step.name
                ));
                refused = true;
                commands += 1;
                break;
            }
            // With a mark there, or a step for the user, it no longer waits to see that screen.
            if step.command.draws() || matches!(step.command, Command::WaitUser(_) | Command::WaitKeys) {
                acted = Acted::No;
            }
            self.answer_ink(utterance, &step.command);
            // The screen it chose is the one for an app only if opening it is the first thing it does there.
            if let Some(stage) = stage.as_deref_mut()
                && !matches!(step.command, Command::OpenApp(_) | Command::ListApps | Command::Wait { .. })
            {
                stage.has_acted();
            }
            let mut s = self.lock();
            // The check only looks, until it finds that something is missing. Once the user has been told, that goes for what comes up
            // on their screen too, and what is put right gives way to them.
            let is_felt = behind::is_felt(&step.command);
            if !s.gone.is_empty() && self.hands.told().is_some() {
                let (gone, went) = (s.gone.clone(), s.went.clone());
                drop(s);
                let is_again = self.is_sent_again(&gone, &went, &step, &frame);
                s = self.lock();
                if is_again {
                    ending = Some(Ending::Missing);
                    let why = "not run, that or something just like it was sent already, and the screen answered";
                    results.push(format!("{}: {why}", step.name));
                    break;
                }
            }
            if is_felt && (s.told.is_some() || s.verifying && step.command.sends_input()) {
                let is_as_seen = s.told.is_none() || {
                    drop(s);
                    let is_as_seen = exec.is_as_seen(&frame);
                    s = self.lock();
                    is_as_seen
                };
                if !self.mend(&mut s, is_as_seen) {
                    ending = Some(Ending::Missing);
                    results.push(format!("{}: not run, only looking was allowed", step.name));
                    break;
                }
            }
            if is_felt && self.has_come_back() {
                ending = Some(Ending::Missing);
                results.push(format!("{}: not run, the user has gone on with something else", step.name));
                break;
            }
            match &step.command {
                Command::CancelCurrentTask => {
                    // The newest words decide.
                    is_cancelled = s.pending.is_empty() && !self.stopping() && !self.is_speaking_now() && self.gate.is_current(run);
                }
                Command::Note(text) | Command::RewriteNotes(text) => {
                    commands += 1;
                    noted = true;
                    let kept;
                    if matches!(step.command, Command::Note(_)) {
                        let result = s.ledger.note(text);
                        kept = result != NoteResult::Full;
                        if result == NoteResult::Cut {
                            results.push(format!("note: kept, but cut to {NOTE_LIMIT} characters"));
                        }
                        if result == NoteResult::Full {
                            results.push("note: not kept, notes are full; rewrite them shorter with notes_rewrite first".into());
                        }
                    } else {
                        kept = s.ledger.rewrite_notes(text);
                        results.push(if kept {
                            format!("notes_rewrite: done, {} of {NOTES_LIMIT} characters", s.ledger.notes_length())
                        } else {
                            format!("notes_rewrite: not done, longer than {NOTES_LIMIT} characters")
                        });
                    }
                    if kept && s.ledger.notes_length() >= NOTES_WARNING && matches!(step.command, Command::Note(_)) {
                        results.push(format!("notes: nearly full, {} of {NOTES_LIMIT} characters", s.ledger.notes_length()));
                    }
                    s.wrote_note = s.wrote_note || kept;
                    // A pause in the middle of the response already set the task aside.
                    if s.interrupted.is_some() {
                        let ledger = s.ledger.clone();
                        if let Some(i) = s.interrupted.as_mut() {
                            i.0 = ledger;
                        }
                    }
                    log.write(
                        "note_kept",
                        json!({"name": step.name, "text_length": text.chars().count(), "notes_length": s.ledger.notes_length(), "confirmed": kept}),
                    );
                    continue;
                }
                Command::Learn(text) | Command::RewriteLessons(text) => {
                    commands += 1;
                    noted = true;
                    let kept = if !self.memory.is_enabled() {
                        results.push(format!("{}: not kept, the user has turned learning off", step.name));
                        false
                    } else if matches!(step.command, Command::Learn(_)) {
                        let learned = self.lessons.learn(text);
                        let length = self.lessons.length();
                        results.push(match learned {
                            Learned::Kept => format!("learn: kept for later tasks, {length} of {LESSONS_LIMIT} characters"),
                            Learned::Cut => format!("learn: kept for later tasks, but cut to {LESSON_LIMIT} characters"),
                            Learned::Full => {
                                "learn: not kept, lessons are full; rewrite them shorter with lessons_rewrite first".into()
                            }
                            Learned::Known => "learn: already a lesson".into(),
                        });
                        let kept = matches!(learned, Learned::Kept | Learned::Cut);
                        if kept && length >= LESSONS_WARNING {
                            results.push(format!("lessons: nearly full, {length} of {LESSONS_LIMIT} characters"));
                        }
                        kept
                    } else {
                        let kept = self.lessons.rewrite(text);
                        results.push(if kept {
                            format!("lessons_rewrite: done, {} of {LESSONS_LIMIT} characters", self.lessons.length())
                        } else {
                            format!("lessons_rewrite: not done, longer than {LESSONS_LIMIT} characters")
                        });
                        kept
                    };
                    log.write(
                        "lesson_kept",
                        json!({"name": step.name, "text_length": text.chars().count(), "lessons_length": self.lessons.length(), "confirmed": kept}),
                    );
                    continue;
                }
                // The marks: they are drawn immediately and the response continues, like a note.
                Command::Mark(shape) => {
                    commands += 1;
                    drawn += 1;
                    if !self.marks.available() {
                        results.push(format!("{}: not drawn, this computer cannot draw on the screen", step.name));
                    } else if let Some(on_screen) = shape.to_desktop(&frame.geometry) {
                        self.drawing();
                        let id = self.marks.draw(step.id.as_deref(), on_screen.clone(), drawing::extra(&step, &frame), now_ms());
                        s.acted = true;
                        let mut numbers = on_screen.numbers();
                        numbers["id"] = json!(id);
                        log.write_at("mark", arrived, numbers);
                    } else {
                        results.push(format!("{}: not drawn, it is outside the image", step.name));
                    }
                    continue;
                }
                Command::Glide { .. } | Command::Pen(_) => {
                    commands += 1;
                    drawn += 1;
                    backs += usize::from(matches!(step.command, Command::Pen(PenChange::Undo(_))));
                    // The settings go to the disk, which can take its time.
                    drop(s);
                    match self.draw_more(&step, &frame, utterance, backs, &log) {
                        Ok(news) => {
                            results.extend(news);
                            let mut s = self.lock();
                            s.acted |= s.run == run;
                        }
                        Err(why) => results.push(why),
                    }
                    continue;
                }
                // Live guides: the model declares them and the app paints them, which never sends input for them.
                Command::Erase(id) | Command::Strike(id) => {
                    commands += 1;
                    drawn += 1;
                    let found = if matches!(step.command, Command::Erase(_)) {
                        self.marks.erase(id, now_ms())
                    } else {
                        self.marks.strike(id, now_ms())
                    };
                    if found {
                        s.acted = true;
                    } else {
                        results.push(format!("{}: there is no mark with that id", step.name));
                    }
                    log.write("mark_changed", json!({"name": step.name, "found": found}));
                    continue;
                }
                Command::Follow(area) => {
                    commands += 1;
                    drawn += 1;
                    if !self.marks.available() {
                        results.push("follow: not done, this computer cannot draw on the screen".into());
                    } else if let Some(on_screen) = area_to_desktop(area, &frame.geometry) {
                        self.drawing();
                        self.marks.follow(on_screen, now_ms());
                        s.acted = true;
                        self.start_guide();
                        let area = Shape::Box(on_screen).numbers();
                        log.write_at("follow", arrived, area);
                    } else {
                        results.push("follow: not done, it is outside the image".into());
                    }
                    continue;
                }
                Command::Cue(on, inner) => {
                    commands += 1;
                    drawn += 1;
                    if !self.marks.available() {
                        results.push(format!("{}: not done, this computer cannot draw on the screen", step.name));
                    } else if let Some((trigger, action)) = drawing::cue_on_screen(on, inner, &frame, now_ms()) {
                        let numbers = drawing::cue_numbers(&trigger, &action, now_ms());
                        self.drawing();
                        if self.marks.cue(trigger, action, now_ms()) {
                            s.acted = true;
                            self.start_guide();
                            log.write_at("cue", arrived, json!({"name": step.name, "draws": inner.name, "cue": numbers}));
                        } else {
                            results.push(format!("{}: not done, too many cues already", step.name));
                        }
                    } else {
                        results.push(format!("{}: not done, it is outside the image", step.name));
                    }
                    continue;
                }
                Command::WaitUser(area) => {
                    commands += 1;
                    match area.map(|a| area_to_desktop(&a, &frame.geometry)) {
                        Some(None) => results.push(format!("{}: not done, the area is outside the image", step.name)),
                        inside => {
                            await_user = Some(UserStep::Click(inside.flatten()));
                            s.acted = true;
                        }
                    }
                    break;
                }
                Command::WaitKeys => {
                    commands += 1;
                    await_user = Some(UserStep::Keys);
                    s.acted = true;
                    break;
                }
                Command::KeepMarks => {
                    commands += 1;
                    drawn += 1;
                    let kept = self.marks.keep(now_ms());
                    if kept == 0 {
                        results.push("keep_marks: there are no marks on the screen".into());
                    } else {
                        s.acted = true;
                    }
                    log.write("marks_kept", json!({"marks": kept}));
                    continue;
                }
                Command::ClearMarks => {
                    commands += 1;
                    drawn += 1;
                    let had = self.marks.clear(now_ms());
                    s.acted = true;
                    log.write("marks_cleared", json!({"why": Cleared::Model.code(), "had": had}));
                    continue;
                }
                Command::Done | Command::Finish(..) | Command::AskUser(_) | Command::Answer(..) => {
                    // Nothing is done when the response explained instead of acting.
                    if !(step.command == Command::Done && commands == 0 && skipped > 0) {
                        ending = Some(match &step.command {
                            Command::AskUser(question) => Ending::Asked(short(question, 300)),
                            Command::Finish(FinishKind::Unverified, why) => Ending::Unverified(short(why, 200)),
                            Command::Finish(FinishKind::Stuck, why) => Ending::Stuck(short(why, 200)),
                            Command::Answer(text, at) => {
                                // Two numbers outside the image were the start of the response, not a point.
                                let point = at.and_then(|p| frame.geometry.point(p.x, p.y));
                                let reply = match (at, point) {
                                    (Some(p), None) => format!("{} {} {text}", number(p.x), number(p.y)),
                                    _ => text.clone(),
                                };
                                Ending::Answered(short(&reply, 2000), point)
                            }
                            _ => {
                                let remark = line.split_once(' ').map(|(_, r)| short(r, 200)).filter(|r| !r.is_empty());
                                Ending::Done(remark)
                            }
                        });
                    }
                }
                Command::ListApps => {
                    commands += 1;
                    drop(s);
                    let apps: Vec<String> = self.desktop.apps().into_iter().take(40).collect();
                    s = self.lock();
                    results.push(format!("list_apps: {}", apps.join(", ")));
                }
                Command::Inspect(region) => {
                    commands += 1;
                    s.close_up = Some((*region, frame.geometry.display));
                    results.push("inspect: see the new image".into());
                }
                _ => {}
            }
            // These end the response: what follows would not know its outcome.
            if !step.command.sends_input() && step.name != "wait" {
                break;
            }
            // The user took control while this reply only drew: nothing of it is sent.
            if step.command.sends_input()
                && let Some(reason) = self.marks.reply_over()
            {
                said.pop();
                drop(s);
                self.take_over(reason);
                break;
            }
            // Input changes the screen: marks are removed first. Where they appear in captures, the click check
            // needs a capture that no longer has them.
            if step.command.sends_input() && !self.marks.visible(now_ms()).is_empty() {
                drop(s);
                let cleared_at = now_ms();
                let stop_waiting = || self.shut.load(Ordering::SeqCst);
                let waited = self.marks.clear_then(cleared_at, |since| {
                    let _ = settled(&*capture, since, None, 300.0, &stop_waiting);
                });
                s = self.lock();
                log.write(
                    "marks_cleared",
                    json!({"why": Cleared::Input.code(), "waited_ms": waited.map(|_| (now_ms() - cleared_at).round())}),
                );
            }
            // If it is going to send input, it is no longer a walk: the user can take control again, also if a step that
            // is not on the screen yet was waiting for their click.
            if step.command.sends_input() {
                self.marks.clear(now_ms());
                self.marks.end_walk();
            }
            log.write_at(
                "command_ready",
                arrived,
                json!({"name": step.name, "frame_ms": frame.captured_at, "utterance": utterance}),
            );
            let mut event = Event::new(EventKind::Command, run).turn(turn);
            event.verb = Some(step.verb().to_string());
            // Where the pointer goes on the screen: the own cursor moves now, without waiting for the click.
            event.point = step.coordinates().first().and_then(|p| frame.geometry.point(p.x, p.y));
            self.emit(&s, event);
            let latest = capture.latest();
            let is_for_keys = matches!(step.command, Command::Type(_) | Command::Key(_) | Command::OpenApp(_));
            let is_told_whole = is_for_keys || matches!(step.command, Command::ClickWhen(_));
            let what = if is_told_whole { &line } else { &step.name };
            let action = (step.name != "wait").then(|| s.ledger.queue(what));
            let context = StepContext {
                run,
                turn,
                frame: frame.clone(),
                windows: windows.clone(),
                front: front.as_ref().map(|f| f.pid),
                focus: focus.clone(),
                around: Around {
                    in_front: in_front.clone(),
                    shown: stage.as_deref().map(|stage| stage.images()).unwrap_or_default(),
                    asked_at: started,
                    is_chosen: stage.as_deref().is_some_and(|stage| stage.is_chosen()),
                    open_at: stage.as_deref().and_then(|stage| stage.open_at(&s.open_on)),
                    said: s.ledger.instructions.clone(),
                    tested: if matches!(step.command, Command::OpenApp(_)) {
                        self.memory.tested_steps(&s.draft.given, &s.draft.said.join(" "))
                    } else {
                        vec![]
                    },
                },
            };
            self.command_cancel.store(false, Ordering::SeqCst);
            drop(s);
            let outcome = exec.perform(&step, &context);
            let is_elsewhere = matches!(&outcome, Outcome::Refused { code, .. } if code == "keyboard_elsewhere");
            if outcome.ran() || exec.posted.is_some() {
                if step.command.sends_input() {
                    acted = if is_for_keys { Acted::Keys } else { Acted::Pointer };
                    if let Some(stage) = stage.as_deref_mut().filter(|_| matches!(step.command, Command::OpenApp(_))) {
                        stage.has_opened();
                    }
                }
            } else if is_elsewhere && !context.around.is_chosen {
                // It is for the window in front, which the model has to see first.
                acted = Acted::HeldBack;
            }
            let mut s = self.lock();
            // What was under the pointer, taken from the screen the model saw, so the reflection knows what was
            // pressed. It is copying a slice of the capture: microseconds. From a long task, the first clicks remain,
            // where it went wrong, and the last ones, the path that arrived.
            if learned && outcome.ran() {
                if let Some(view) = step.pressed_at().and_then(|p| frame.view_at(p.x, p.y)) {
                    s.draft.clicks += 1;
                    let screen = stage.as_deref().map(|stage| stage.current().monitor.clone());
                    s.draft.views.push((line.clone(), screen, view));
                    if s.draft.views.len() > reflect::MAX_VIEWS {
                        s.draft.views.remove(reflect::FIRST_VIEWS);
                    }
                }
            }
            let state = match &outcome {
                Outcome::Executed { .. } => ActionState::Sent,
                Outcome::Refused { code, .. } => {
                    if exec.posted.is_some() {
                        ActionState::Partial
                    } else if INTERRUPTIONS.contains(&code.as_str()) {
                        ActionState::Cancelled
                    } else {
                        ActionState::Refused
                    }
                }
            };
            if let Some(action) = action {
                s.ledger.settle(action, state);
                if s.interrupted.is_some() {
                    let ledger = s.ledger.clone();
                    if let Some(i) = s.interrupted.as_mut() {
                        i.0 = ledger;
                    }
                }
                if state == ActionState::Sent || state == ActionState::Partial {
                    let evidence = if state == ActionState::Sent { exec.evidence.clone() } else { Evidence::None };
                    let here = frame.geometry.display;
                    let on = if is_for_keys { exec.keyboard_on().unwrap_or(here) } else { here };
                    let what = behind::sent(&line, exec.clicked.as_deref());
                    let is_nameless = step.command.is_pointer() && exec.clicked.is_none();
                    let at = exec.found_at.or(step.pressed_at().and_then(|p| frame.geometry.point(p.x, p.y)));
                    // To put the cursor in a field sends nothing, not even what was written in another one, and it can go there again.
                    if !exec.is_to_write {
                        s.went.extend(Gone::by(&step, at, exec.clicked.as_deref()));
                    }
                    s.unseen.push(Unseen { action, evidence, on: Some(on), what, is_nameless });
                }
            }
            if exec.posted.is_some() {
                s.last_input_at = Some(now_ms());
            }
            log_command(&log, &step, &outcome, &frame, latest.as_deref(), commands, arrived, action, state, utterance, exec);
            if exec.posted.is_some() {
                s.posted = true;
            }
            match &outcome {
                Outcome::Executed { .. } => {
                    if step.name != "wait" {
                        s.acted = true;
                    }
                    let mut event = Event::new(EventKind::Posted, run).turn(turn);
                    event.verb = Some(step.verb().to_string());
                    event.point = exec.found_at;
                    event.ms = Some(now_ms() - started);
                    event.changed = outcome.changed();
                    self.emit(&s, event);
                }
                Outcome::Refused { code, message, reason, changed, .. } => {
                    // A user interruption is not an action failure, and it leaves no response to continue from.
                    if INTERRUPTIONS.contains(&code.as_str()) {
                        held_up = true;
                    } else {
                        refused = true;
                        s.refusal = Some(*reason);
                    }
                    if self.gate.is_current(run) {
                        let mut event = Event::new(EventKind::Rejected, run).turn(turn).reason(*reason).note(message.clone());
                        event.verb = Some(step.verb().to_string());
                        event.changed = *changed;
                        self.emit(&s, event);
                    }
                    // Without a user watchdog, nothing can be sent; asking the model again does not fix it. With the
                    // session locked, the same: there is nothing to do until it is unlocked.
                    if *reason == Rejection::ListeningLost || *reason == Rejection::SessionLocked {
                        self.stop_task_locked(&mut s, *reason, true, None);
                    }
                }
            }
            let woke_early = step.name == "wait" && outcome.ran() && exec.woke_early;
            let prefix = action.map(|a| format!("#{a} ")).unwrap_or_default();
            let said_back = if woke_early {
                "the screen changed, so the lines after it did not run; look at the new image".to_string()
            } else {
                outcome.for_model()
            };
            results.push(format!("{prefix}{}: {said_back}", step.name));
            // A model that counts in pixels would skip what it wanted to read.
            if outcome.ran() {
                if let Some(asked) = capped_scroll(&line) {
                    results.push(format!(
                        "scroll: amount is in lines, not pixels; {} was cut to 30 lines, more than a screen",
                        asked as i64
                    ));
                }
            }
            commands += 1;
            if outcome.ran() || exec.posted.is_some() {
                if matches!(step.command, Command::OpenApp(_)) {
                    switched = true;
                } else if step.command.sends_input() {
                    worked = true;
                }
            }
            s.scrolled_from = if outcome.ran() && step.name == "scroll" {
                Some((frame.clone(), windows.clone()))
            } else if step.name == "wait" {
                s.scrolled_from.take()
            } else {
                None
            };
            if outcome.ran() && step.name == "wait" {
                pacing.wait = Some(now_ms());
                pacing.click = None;
            } else if outcome.ran() || exec.posted.is_some() {
                // Text written only in part also changed the screen.
                let now = now_ms();
                let is_only = commands == 1 && outcome.ran();
                let pixel = step.coordinates().first().copied();
                let is_captured = self.marks.in_captures() || options.app_in_captures;
                pacing.click = exec.before_click.clone().zip(pixel).filter(|_| is_only).map(|(before, pixel)| {
                    let (then, desktop) = (exec.own_then(), self.desktop.clone());
                    let own = move || {
                        if !is_captured {
                            return vec![];
                        }
                        let windows = desktop.windows();
                        then.iter().copied().chain(windows.iter().filter(|w| w.is_own).map(|w| w.bounds)).collect()
                    };
                    ClickResult { before, pixel, at: now, own: Arc::new(own) }
                });
                pacing.input = Some(now);
            }
            // A rejected command means the plan no longer fits: drop the rest and look again.
            if !outcome.ran() {
                break;
            }
            woke_at = woke_early.then(now_ms);
            cut_short = woke_early && exec.is_opening_app(turn);
        }

        let mut s = self.lock();
        // Speech without words leaves no more trace than a new turn.
        let is_void = |s: &State| {
            cancel.load(Ordering::SeqCst)
                || s.run != run
                || self.stopping()
                || self.is_speaking_now()
                || has_new_words(&s.pending)
                || !self.gate.is_current(run)
        };
        // The rest of a discarded response is usually a few words away. Once it arrives, the next request can
        // continue from there and the model keeps all the images it saw. With several monitors also after looking closer:
        // without them, it would have to look at the other ones again.
        let waits_for_rest = refused || woke_up || stage.is_some();
        if waits_for_rest && !held_up && uses_socket && lost.is_none() && ending.is_none() && !is_void(&s) {
            let end = woke_at.unwrap_or_else(now_ms) + REPLY_TAIL;
            while s.streaming && reply.chain().is_none() && !reply.fell_back() && now_ms() < end && !is_void(&s) {
                drop(s);
                sleep_ms(5.0);
                s = self.lock();
            }
        }
        let cancelled = cancel.load(Ordering::SeqCst) || s.run != run;
        if lost.is_some() {
            // What already ran must reach the next request, or the model would do it again.
            if commands > 0 {
                results.push("The connection was lost, so the rest of your reply did not arrive or run.".into());
            }
        } else if ending.is_none()
            && !is_cancelled
            && commands + chosen == 0
            && !cancelled
            && s.pending.is_empty()
            && !self.stopping()
            && !self.is_speaking_now()
        {
            // A response with nothing to execute is not a response, and it never counts as done.
            s.empty_replies += 1;
            let reason = invalid.unwrap_or(if line_count == 0 {
                "empty_reply"
            } else if skipped > 0 {
                "text_only"
            } else {
                "no_command"
            });
            log.write(
                "no_command",
                json!({"reason": reason, "lines": line_count, "utterance": utterance, "streak": s.empty_replies}),
            );
            if invalid.is_none() {
                self.emit(
                    &s,
                    Event::new(EventKind::Rejected, run)
                        .turn(turn)
                        .reason(Rejection::Invalid)
                        .note("The model replied without a command."),
                );
            }
            results.push(
                concat!("Your reply had no command ", app_name!(), " can run. Reply only with commands from the list, one per line.").into(),
            );
        } else if commands + chosen > 0 {
            // Insisting on a screen that does not exist leads nowhere either.
            s.empty_replies = if is_missing && commands == 0 { s.empty_replies + 1 } else { 0 };
        }
        if !said.is_empty() {
            s.history.push(Message::assistant(said.join("\n")));
        }
        if reply.fell_back() {
            s.socket_failed = true;
        }
        // The next request can carry only the new stuff if the model's memory of this turn is what happened.
        let read = commands + chosen;
        // It did nothing with what it saw, and without a chain it forgets it: it sees every monitor again.
        if let Some(stage) = stage.as_deref_mut().filter(|_| read == 0 && showed_all) {
            stage.show_all();
        }
        if read > 0 && read == line_count && lost.is_none() && !held_up && !is_void(&s) {
            if let Some(mut next) = reply.chain() {
                if next.lines == line_count || (next.lines > line_count && waits_for_rest) {
                    if next.lines > line_count && (refused || !woke_up) {
                        results.push("The lines after that one did not run.".into());
                    }
                    next.from = s.history.len();
                    s.chain = Some(next);
                }
            }
        }
        let switched = switched || (chosen > 0 && commands == 0);
        s.idle_switches = if worked || s.wrote_note { 0 } else { s.idle_switches + usize::from(switched) };
        if s.idle_switches >= MAX_IDLE_SWITCHES {
            s.idle_switches = 0;
            let between = if stage.is_some() { "apps or screens" } else { "apps" };
            results.push(format!(
                "You have switched between {between} several times without doing anything in them. Do not switch again now: work \
on the current screen, or note what you need from it first."
            ));
        }
        if !results.is_empty() {
            s.history.push(Message::user(format!("Results:\n{}", results.join("\n"))));
        }
        let void = is_void(&s);
        // A button left pressed by the response is released here, whatever the outcome.
        cancel.store(true, Ordering::SeqCst);
        s.streaming = false;
        self.gate.release_run(s.run);
        let current_run = s.run;
        drop(s);
        if self.shut.load(Ordering::SeqCst) {
            return Err(TaskError::Cancelled);
        }
        let goes_on = ending.is_none() && !is_cancelled && lost.is_none() && current_run == run;
        let mut held = None;
        if let Some(step) = await_user.filter(|_| goes_on) {
            // The response ended; before the next image, wait for the user to take the step.
            if let Some(at) = self.await_user(step, (&frame, current_until), stage.is_some(), run, turn, &log) {
                pacing = Pacing { input: Some(at), wait: None, click: None };
            }
        } else {
            held = self.marks.reply_over();
        }
        // Speech cancelled this request, so its end is not a task failure.
        if let Some(lost) = lost {
            if ending.is_none() && !is_cancelled && !self.is_speaking_now() && current_run == run {
                return Err(TaskError::Model(lost));
            }
        }
        Ok(TurnResult { ending, cancelled: is_cancelled, is_void: void, pacing, held, frame, acted })
    }

    // MARK: Events

    fn emit(&self, s: &State, event: Event) {
        // Of a check behind the user, they see nothing.
        if s.ended.contains(&event.run) || s.told.is_some() {
            return;
        }
        (self.on_event)(event);
    }

    /// Each turn has at most one final event.
    fn end(&self, s: &mut State, run: u64, mut event: Event, failure: Option<&str>) {
        let told = s.told.take();
        self.hands.are_awaited();
        let is_unseen = told.as_ref().is_some_and(|t| t.is_dropped);
        if let Some(told) = told {
            told.closes(&mut event);
        }
        let stopped = event.kind == EventKind::Stopped && !event.reason.is_some_and(Rejection::is_pause);
        if self.marks.end_task(stopped, now_ms()) {
            s.task_log.write("marks_cleared", json!({"why": Cleared::Ended.code()}));
        }
        let outcome = match event.kind {
            EventKind::Finished if is_unseen => "unverified",
            EventKind::Finished | EventKind::Answered => "finished",
            EventKind::FinishedWithoutAction => {
                if s.posted {
                    "finished"
                } else {
                    "no_action"
                }
            }
            EventKind::FinishedUnverified => "unverified",
            EventKind::Asked => "asked",
            EventKind::Failed => "failed",
            _ => "stopped",
        };
        let note = event.note.as_deref().unwrap_or("").trim();
        let end = match event.kind {
            EventKind::Finished if note.is_empty() || note == "Done" => "done".to_string(),
            EventKind::Finished => format!("done, {note}"),
            EventKind::Answered => format!("you answered \"{note}\""),
            EventKind::Asked => format!("you asked \"{note}\""),
            EventKind::FinishedWithoutAction | EventKind::FinishedUnverified => note.to_string(),
            EventKind::Failed => format!("it was not finished: {note}"),
            _ => format!("it was stopped: {note}"),
        };
        self.close_task(s, outcome, event.reason, failure, end.trim_end_matches('.'));
        let is_first = s.ended.insert(run);
        s.ended.insert(event.run);
        if !is_first {
            return;
        }
        event.posted = s.posted;
        (self.on_event)(event);
    }
}

#[allow(clippy::too_many_arguments)]
fn log_command(
    log: &Log,
    step: &Step,
    outcome: &Outcome,
    frame: &Frame,
    current: Option<&Frame>,
    position: usize,
    ready_at: f64,
    action: Option<usize>,
    state: ActionState,
    utterance: u64,
    exec: &Executor,
) {
    let cells = current.map_or(0, |c| c.changed_cells(frame));
    let stale = current.is_some_and(|c| c.differs_materially(frame));
    let mut fields = json!({
        "name": step.name, "frame_ms": frame.captured_at, "position": position, "stale": stale,
        "changed_cells": cells, "utterance": utterance, "ready_ms": ready_at, "dry_run": false,
        "patch_changed": outcome.changed(), "guard_ms": exec.guard_ms,
        "posted_ms": exec.posted.map(|p| p.0), "posts": exec.posted.map(|p| p.1),
    });
    if let Some(action) = action {
        fields["action"] = json!(action);
        fields["state"] = json!(state.name());
    }
    if let Command::Type(text) = &step.command {
        fields["text_length"] = json!(text.chars().count());
    }
    if let Command::Key(chord) = &step.command {
        fields["keys"] = json!(chord.describe());
    }
    // Where and how it clicks, in the model image, and which app it requests: to see what happened without saving the
    // screen.
    if let Command::Click { x, y, kind } = &step.command {
        fields["at"] = json!([x.round(), y.round()]);
        fields["kind"] = json!(match kind {
            ClickKind::Left => "left",
            ClickKind::Right => "right",
            ClickKind::Double => "double",
        });
        fields["named"] = json!(exec.clicked.is_some());
    }
    if let Some(at) = exec.found_at.map(|at| frame.geometry.to_image(at)) {
        fields["at"] = json!([at.x.round(), at.y.round()]);
    }
    if let Command::OpenApp(asked) = &step.command {
        // What goes in a link is what the user has said: the number of somebody, or a message.
        let (name, link) = app_and_link(asked);
        fields["app_asked"] = json!(name.chars().take(40).collect::<String>());
        if link.is_some() {
            fields["with_link"] = json!(true);
        }
    }
    if matches!(step.command, Command::Wait { .. }) {
        fields["woke_early"] = json!(exec.woke_early);
    }
    // An app that had to be on a given screen: whether it already was, or it was moved.
    if let Some(placed) = exec.placed {
        fields["placed"] = json!(placed.code());
    }
    if exec.unreadable {
        fields["unreadable"] = json!(true);
    }
    if let Some((changed, ms)) = exec.open_wait {
        fields["open_wait"] = json!({"changed": changed, "ms": ms.round()});
    }
    // What was moving on its own (a video) and did not count as a change, and whether a click happened because the
    // element was still the same.
    if let Some(cells) = exec.moving_cells.filter(|c| *c > 0) {
        fields["moving_cells"] = json!(cells);
    }
    if let Some((ms, has_ended)) = exec.silence {
        fields["silence"] = json!({"ms": ms.round(), "ended": has_ended});
    }
    if let Some(refusal) = &exec.looked_again {
        fields["looked_again"] = json!({"reason": refusal.code, "patch_changed": refusal.changed});
    }
    if exec.second_look {
        fields["second_look"] = json!(true);
    }
    if exec.started_again {
        fields["started_again"] = json!(true);
    }
    if let Some((share, still)) = exec.patch_split {
        fields["patch_still_share"] = json!((share * 100.0).round() / 100.0);
        fields["patch_still_changed"] = json!((still * 100.0).round() / 100.0);
    }
    match outcome {
        Outcome::Executed { started_at, finished_at, .. } => {
            fields["started_ms"] = json!(started_at);
            log.write_at("command_executed", *finished_at, fields);
        }
        Outcome::Refused { code, app, .. } => {
            fields["reason"] = json!(code);
            fields["stale"] = json!(stale || code == "stale");
            // Which blocked app prevented it, by process name: no window titles.
            if let Some(app) = app {
                fields["app"] = json!(app);
            }
            log.write("command_refused", fields);
        }
    }
}

pub mod context;
mod drawing;
#[cfg(test)]
mod tests;
