//! Real-time voice (port of `VoiceInput` from OVC): WebSocket transcription and final phrases delivered in the order
//! they were spoken, tied to the gate tickets. With the talk key, the user indicates where a phrase ends; in
//! hands-free mode, the service does. Text lives only in memory: it never goes to the log.
//!
//! Threads: each connection has one that connects and writes in order, and another that reads; each engine has a 50
//! ms clock. The microphone delivers from its own thread. Everything goes through the engine lock, like in the OVC
//! actor; therefore, the destination (`SpeechTarget`) and notifications must never call back into voice, and
//! `AudioSource::stop` must not wait for a delivery to finish.
//!
//! Each provisional chunk is emitted as `VoiceEvent::Partial` with its phrase ticket.

use std::collections::HashSet;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};

use super::reply::{self, error};
use super::spend::{AUDIO_SECOND, Spend};
use super::ws::{Ws, WsError};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::model::ModelError;

pub const ENDPOINT: &str = "wss://api.openai.com/v1/realtime?intent=transcription";

/// The actual connection to OpenAI transcription. `base` is the API URL (`https://…/v1`).
pub fn connector(key: super::key::Key, base: &str) -> Result<Connect, String> {
    let api = super::net::Url::parse(base)?;
    let scheme = if api.tls { "wss" } else { "ws" };
    let url = super::net::Url::parse(&format!(
        "{scheme}://{}{}/realtime?intent=transcription",
        api.authority(),
        api.path.trim_end_matches('/')
    ))?;
    Ok(Arc::new(move || Ws::connect(&url, &[("Authorization", key.bearer().as_str())], 10_000)))
}

/// What OpenAI thinks of the key of a transcription that has just been opened. With a wrong one it opens all the same, and the
/// first thing that it says is that. None if it says nothing, or something else.
pub fn takes_the_key(openai: &Ws) -> Option<bool> {
    let first: Value = serde_json::from_str(&openai.receive(FIRST_WORDS_MS).ok()??).ok()?;
    match first["type"].as_str()? {
        "error" => first["error"]["code"].as_str()?.contains("invalid_api_key").then_some(false),
        _ => Some(true),
    }
}

/// They come some milliseconds after the connection.
const FIRST_WORDS_MS: i32 = if cfg!(test) { 500 } else { 5000 };
const EVENT_PREFIX: &str = "conversation.item.input_audio_transcription.";
/// PCM16 mono at 24 kHz.
pub const BYTES_PER_SECOND: f64 = 48_000.0;
/// Approximately how long the service takes to detect that speech has started (hands-free).
pub(crate) const HAND_OVER_SOUND: f64 = 1.0;
/// A microphone may take time to open, and a cancellation that arrives while handling a later one.
const CANCEL_GRACE: f64 = 50.0;

#[derive(Clone)]
pub struct VoiceOptions {
    /// Push-to-talk: the client indicates where a phrase ends, and this model does not detect turns.
    pub model: String,
    /// Hands-free: the service indicates where a phrase starts and ends.
    pub hands_free_model: String,
    pub prompt: Option<String>,
    /// Expected languages, in ISO 639-1 codes. Empty excludes them.
    pub languages: Vec<String>,
    /// Names that can be spoken (open apps). They never go to the log.
    pub keywords: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// Push-to-talk: the shortest audio worth sending on release, in seconds.
    pub min_commit: f64,
    pub ready_timeout: f64,
    /// No transcription for this long after a phrase ends, so none is expected anymore.
    pub final_timeout: f64,
    /// Hands-free: a phrase the service keeps open this long (music) releases what it was holding.
    pub release_after: f64,
    /// Audio buffered before the service is ready, at most, in seconds.
    pub max_backlog: f64,
    pub tick: f64,
    /// Push-to-talk: nothing is sent or displayed before the talk key is held down this long.
    pub hold_after: f64,
    /// Push-to-talk: the microphone stays open after release, for the end of the last word.
    pub release_tail: f64,
    pub ping_every: f64,
    pub pong_within: f64,
    pub session_length: f64,
    pub expiry_margin: f64,
    pub reconnect_after: f64,
    pub reconnect_most: f64,
    /// Hands-free: a second live ear, to act while speaking. Without it, the phrase arrives whole at the end of
    /// speech, and is transcribed once instead of twice.
    pub ear: bool,
}

impl Default for VoiceOptions {
    fn default() -> VoiceOptions {
        VoiceOptions {
            model: "gpt-live-transcribe".into(),
            hands_free_model: "gpt-transcribe".into(),
            prompt: None,
            languages: vec![],
            keywords: Arc::new(Vec::new),
            min_commit: 0.1,
            ready_timeout: 5000.0,
            final_timeout: 5000.0,
            release_after: 8000.0,
            max_backlog: 30.0,
            tick: 50.0,
            hold_after: 200.0,
            release_tail: 150.0,
            ping_every: 15_000.0,
            pong_within: 5000.0,
            session_length: 3_600_000.0,
            expiry_margin: 300_000.0,
            reconnect_after: 15_000.0,
            reconnect_most: 300_000.0,
            ear: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VoiceStatus {
    Listening,
    Speaking,
    Transcribing,
    Off,
    Failed,
    /// The utterance had no words. Another state follows immediately.
    Unheard,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceEvent {
    Connected,
    SpeechStarted,
    /// The user spoke again while a previous phrase was pending or had just started.
    BargeIn,
    /// What has been transcribed so far of the current phrase, with its ticket. It is shown, and lets safe steps
    /// begin early.
    Partial(String, Option<u64>),
    Final(String, bool),
    Empty,
    /// A chunk or end arrived for a phrase already resolved or unknown; it was ignored.
    DroppedLate,
    Failed(ModelError),
    Closed,
}

/// What drives the voice. The app connects it to the brain; tests, to a recorder. It must never call the voice.
pub trait SpeechTarget: Send + Sync {
    /// Speaking started. Cancels what is running and returns the ticket to the one its words belong to.
    fn hold_for_speech(&self) -> Option<u64>;
    /// The whole phrase. `speech_end` is when speaking stopped, to measure transcription.
    fn submit(&self, text: &str, still_speaking: bool, ticket: Option<u64>, speech_end: Option<f64>) -> bool;
    /// Words that started with `ticket` were lost: what is running must not continue alone.
    fn stop(&self, reason: &str, ticket: Option<u64>);
    /// What started with `ticket` had no words (music, cough, typing): the retained one continues.
    fn heard_nothing(&self, ticket: Option<u64>);
    /// What `heard_nothing` released continues, and at the end there are words: retains again and returns the new
    /// ticket.
    fn hold_again(&self, ticket: Option<u64>) -> Option<u64>;
    /// What has been transcribed so far of the phrase still being spoken, whole each time.
    fn partial(&self, _text: &str, _ticket: Option<u64>) {}
}

/// The microphone: chunks of PCM16 mono at 24 kHz arrive at `sink` from its thread; `None` if it stopped on its own.
pub trait AudioSource: Send + Sync {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String>;
    /// It must not wait for an in-flight delivery to finish.
    fn stop(&self);
}

pub type Connect = Arc<dyn Fn() -> Result<Ws, WsError> + Send + Sync>;

#[derive(Clone)]
pub struct Callbacks {
    pub on_status: Arc<dyn Fn(VoiceStatus) + Send + Sync>,
    pub on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
    pub on_level: Arc<dyn Fn(f64) + Send + Sync>,
}

// MARK: Protocol

/// The service detects the language, aided by the expected ones. `server_turns: false` is push-to-talk: no turn
/// detection, the client closes each phrase. `simplified` drops optional hints after a rejection.
pub fn session_update(
    model: &str,
    server_turns: bool,
    prompt: Option<&str>,
    languages: &[String],
    keywords: &[String],
    simplified: bool,
) -> String {
    let mut transcription = json!({"model": model});
    if !simplified {
        // Only the live model, which has no turn detection, knows `delay`; the other rejects it.
        if !server_turns {
            transcription["delay"] = json!("low");
        }
        if let Some(prompt) = prompt.filter(|p| !p.is_empty()) {
            transcription["prompt"] = json!(prompt);
        }
        if !languages.is_empty() {
            transcription["languages"] = json!(languages);
        }
        // A single word that breaks the service rules would cost all the hints.
        let allowed: Vec<&String> = keywords.iter().filter(|k| !k.is_empty() && !k.contains(['<', '>', '\n', '\r'])).collect();
        if !allowed.is_empty() {
            transcription["keywords"] = json!(allowed);
        }
    }
    let mut input = json!({"format": {"type": "audio/pcm", "rate": 24000}, "transcription": transcription, "turn_detection": null});
    if server_turns {
        input["turn_detection"] = json!({"type": "semantic_vad", "eagerness": "high"});
        input["noise_reduction"] = json!({"type": "near_field"});
    }
    json!({"type": "session.update", "session": {"type": "transcription", "audio": {"input": input}}}).to_string()
}

pub fn append_message(pcm: &[u8]) -> String {
    json!({"type": "input_audio_buffer.append", "audio": base64::engine::general_purpose::STANDARD.encode(pcm)}).to_string()
}

const COMMIT: &str = r#"{"type":"input_audio_buffer.commit"}"#;
const CLEAR: &str = r#"{"type":"input_audio_buffer.clear"}"#;

/// How loud the PCM sounds, 0…1, for the meter. It decides nothing about speech.
pub fn rms(pcm: &[u8]) -> f64 {
    let n = pcm.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = pcm
        .chunks_exact(2)
        .map(|b| {
            let v = f64::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0;
            v * v
        })
        .sum();
    (sum / n as f64).sqrt()
}

/// How long the device has been asleep since the program started, in ms: the wall clock advances during suspension,
/// the monotonic one does not.
fn asleep_ms() -> f64 {
    static START: std::sync::OnceLock<(Instant, SystemTime)> = std::sync::OnceLock::new();
    let (mono, wall) = START.get_or_init(|| (Instant::now(), SystemTime::now()));
    let wall = SystemTime::now().duration_since(*wall).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    (wall - mono.elapsed().as_secs_f64() * 1000.0).max(0.0)
}

fn unix_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn ws_error(e: &WsError) -> ModelError {
    match e {
        WsError::Status(status) => reply::from_status(*status, ""),
        WsError::Connect("timeout") => error("timeout"),
        _ => error("network"),
    }
}

/// Reconnecting before a press does not help: the user must change something.
fn stays_until_fixed(code: &str) -> bool {
    matches!(
        code,
        "missing_key"
            | "invalid_config"
            | "unauthorized"
            | "forbidden"
            | "model_not_found"
            | "quota_exceeded"
            | "rate_limited"
            | "bad_request"
            | "budget_spent"
            | "spend_unreadable"
    )
}

// MARK: Engine

#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Text(String),
    Empty,
    Failed,
}

#[derive(Clone, Debug)]
struct Utterance {
    item_id: Option<String>,
    ticket: Option<u64>,
    committed: bool,
    committed_at: f64,
    partial: String,
    result: Option<Outcome>,
    audio_bytes: usize,
    /// The service said that `item_id` is this phrase.
    confirmed: bool,
    /// It was never sent: a tap, a shortcut, or a sound too short.
    dropped: bool,
    started_at: f64,
    /// It stayed silent for a long time, so what it held back remains. If words arrive at the end, it holds back
    /// again.
    is_released: bool,
    /// When it stopped speaking.
    ended_at: Option<f64>,
}

impl Utterance {
    fn new(ticket: Option<u64>, started_at: f64) -> Utterance {
        Utterance {
            item_id: None,
            ticket,
            committed: false,
            committed_at: 0.0,
            partial: String::new(),
            result: None,
            audio_bytes: 0,
            confirmed: false,
            dropped: false,
            started_at,
            is_released: false,
            ended_at: None,
        }
    }

    fn has_words(&self) -> bool {
        !self.partial.trim().is_empty()
    }
}

enum Outgoing {
    Text(String),
    Ping,
}

struct State {
    outbox: Option<mpsc::Sender<Outgoing>>,
    ws: Option<Arc<Ws>>,
    /// Counts the connections of this engine. Events from a previous one arrive late.
    connection: u64,
    utterances: Vec<Utterance>,
    settled_items: HashSet<String>,
    /// Hands-free: the last moment of sound, for a connection that takes over between two phrases.
    recent: Vec<Vec<u8>>,
    recent_bytes: usize,
    reconnected_at: Option<f64>,
    /// What waits for the service to be ready, in order.
    backlog: Vec<String>,
    backlog_bytes: usize,
    ready: bool,
    is_ending: bool,
    is_over: bool,
    /// A newer connection owns the microphone.
    is_replaced: bool,
    simplified: bool,
    session: String,
    unanswered_hints: usize,
    hints_posted: HashSet<String>,
    heard_at: f64,
    pinged_at: Option<f64>,
    expires_at: f64,
    asleep_at_start: f64,
    /// What ended the connection during a press that may still be a tap.
    lost: Option<ModelError>,
    started_at: f64,
    last_accepted: bool,
    microphone: u64,
    is_microphone_open: bool,
    pressed_at: f64,
    /// Push-to-talk: audio since the key went down while it may still be a tap.
    withheld: Option<Vec<Vec<u8>>>,
    microphone_opened_at: f64,
    released_at: Option<f64>,
    status: VoiceStatus,
}

/// One connection, with one microphone or, for push-to-talk, one per press. A new connection is a new engine, so
/// results from an old one have nowhere to go.
pub struct Engine {
    me: Weak<Engine>,
    target: Arc<dyn SpeechTarget>,
    options: VoiceOptions,
    audio: Arc<dyn AudioSource>,
    connect: Connect,
    pub continuous: bool,
    callbacks: Callbacks,
    on_over: Arc<dyn Fn(&Arc<Engine>, Option<ModelError>) + Send + Sync>,
    spend: Option<Arc<Spend>>,
    state: Mutex<State>,
    over: Condvar,
}

impl Engine {
    #[allow(clippy::too_many_arguments)]
    fn new(
        target: Arc<dyn SpeechTarget>,
        options: VoiceOptions,
        audio: Arc<dyn AudioSource>,
        connect: Connect,
        continuous: bool,
        callbacks: Callbacks,
        spend: Option<Arc<Spend>>,
        on_over: Arc<dyn Fn(&Arc<Engine>, Option<ModelError>) + Send + Sync>,
    ) -> Arc<Engine> {
        Arc::new_cyclic(|me| Engine {
            me: me.clone(),
            target,
            options,
            audio,
            connect,
            continuous,
            callbacks,
            on_over,
            spend,
            state: Mutex::new(State {
                outbox: None,
                ws: None,
                connection: 0,
                utterances: vec![],
                settled_items: HashSet::new(),
                recent: vec![],
                recent_bytes: 0,
                reconnected_at: None,
                backlog: vec![],
                backlog_bytes: 0,
                ready: false,
                is_ending: false,
                is_over: false,
                is_replaced: false,
                simplified: false,
                session: String::new(),
                unanswered_hints: 0,
                hints_posted: HashSet::new(),
                heard_at: 0.0,
                pinged_at: None,
                expires_at: 0.0,
                asleep_at_start: 0.0,
                lost: None,
                started_at: 0.0,
                last_accepted: false,
                microphone: 0,
                is_microphone_open: false,
                pressed_at: 0.0,
                withheld: None,
                microphone_opened_at: 0.0,
                released_at: None,
                status: VoiceStatus::Off,
            }),
            over: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn event(&self, event: VoiceEvent) {
        (self.callbacks.on_event)(event);
    }

    // MARK: Vida

    /// `talking: false` only connects, for a press that may come later.
    pub fn start(&self, talking: bool) -> Result<(), ModelError> {
        let mut s = self.lock();
        if s.outbox.is_some() || s.is_over {
            return Ok(());
        }
        self.use_socket(&mut s);
        let opened = if self.continuous {
            self.open_microphone(&mut s)
        } else if talking {
            self.begin_talking_locked(&mut s).map(|_| ())
        } else {
            Ok(())
        };
        if let Err(e) = opened {
            self.shutdown(&mut s, None);
            return Err(e);
        }
        self.start_ticker();
        // Nothing from this device goes out before the user speaks.
        s.session = self.session_update(&s, self.continuous);
        let session = s.session.clone();
        self.enqueue(&mut s, session);
        if self.continuous {
            self.set_status(&mut s, VoiceStatus::Listening);
        }
        Ok(())
    }

    /// Reads and writes over a new connection from here. What is still in flight over an older one arrives late.
    fn use_socket(&self, s: &mut State) {
        s.connection += 1;
        let id = s.connection;
        let now = now_ms();
        (s.started_at, s.asleep_at_start) = (now, asleep_ms());
        (s.heard_at, s.pinged_at, s.expires_at) = (now, None, now + self.options.session_length);
        let (tx, rx) = mpsc::channel::<Outgoing>();
        s.outbox = Some(tx);
        s.ws = None;
        let (weak, connect) = (self.me.clone(), self.connect.clone());
        let _ = std::thread::Builder::new().name(format!("voice-{id}")).spawn(move || {
            let ws = match connect() {
                Ok(ws) => Arc::new(ws),
                Err(e) => {
                    if let Some(engine) = weak.upgrade() {
                        engine.connection_lost(ws_error(&e), Some(id));
                    }
                    return;
                }
            };
            match weak.upgrade() {
                Some(engine) if engine.attach(id, ws.clone()) => {}
                _ => return ws.close(),
            }
            {
                let (ws, weak) = (ws.clone(), weak.clone());
                let _ = std::thread::Builder::new().name(format!("voice-read-{id}")).spawn(move || {
                    loop {
                        match ws.receive(1000) {
                            Ok(Some(text)) => match weak.upgrade() {
                                Some(engine) => engine.handle(&text, id),
                                None => return ws.close(),
                            },
                            Ok(None) if weak.strong_count() == 0 => return ws.close(),
                            Ok(None) => {}
                            Err(_) => {
                                if let Some(engine) = weak.upgrade() {
                                    engine.connection_lost(error("stream_ended"), Some(id));
                                }
                                return;
                            }
                        }
                    }
                });
            }
            // A single writer keeps everything the client sends in order.
            while let Ok(out) = rx.recv() {
                let sent = match out {
                    Outgoing::Text(text) => ws.send(text),
                    Outgoing::Ping => ws.ping(),
                };
                if sent.is_err() {
                    if let Some(engine) = weak.upgrade() {
                        engine.connection_lost(error("stream_ended"), Some(id));
                    }
                    return;
                }
            }
            ws.close();
        });
    }

    fn attach(&self, id: u64, ws: Arc<Ws>) -> bool {
        let mut s = self.lock();
        if s.is_over || s.connection != id {
            return false;
        }
        s.ws = Some(ws);
        true
    }

    fn start_ticker(&self) {
        let (weak, tick) = (self.me.clone(), self.options.tick);
        let _ = std::thread::Builder::new().name("voice-clock".into()).spawn(move || {
            loop {
                sleep_ms(tick);
                match weak.upgrade() {
                    Some(engine) if !engine.tick() => {}
                    _ => return,
                }
            }
        });
    }

    fn session_update(&self, s: &State, hints: bool) -> String {
        let model = if self.continuous { &self.options.hands_free_model } else { &self.options.model };
        let keywords = if hints { (self.options.keywords)() } else { vec![] };
        let languages: &[String] = if hints { &self.options.languages } else { &[] };
        let prompt = if hints { self.options.prompt.as_deref() } else { None };
        session_update(model, self.continuous, prompt, languages, &keywords, s.simplified)
    }

    /// For the first sentence. Only before any audio of it: a mid-stream update may cost the previous audio. Rejected
    /// items are not resent.
    fn send_hints(&self, s: &mut State) {
        if s.simplified || s.utterances.len() != 1 {
            return;
        }
        let next = self.session_update(s, true);
        if next == s.session {
            return;
        }
        s.session = next.clone();
        s.unanswered_hints += 1;
        s.hints_posted.insert(next.clone());
        self.post(s, next);
    }

    /// Nothing is said or transcribed.
    fn is_idle(&self, s: &State) -> bool {
        !self.continuous && !s.is_ending && s.utterances.is_empty()
    }

    fn open_microphone(&self, s: &mut State) -> Result<(), ModelError> {
        s.microphone += 1;
        let id = s.microphone;
        let weak = self.me.clone();
        let sink = Box::new(move |chunk: Option<Vec<u8>>| {
            if let Some(engine) = weak.upgrade() {
                match chunk {
                    Some(chunk) => engine.append_from(chunk, id),
                    None => engine.microphone_ended(id),
                }
            }
        });
        self.audio.start(sink).map_err(|_| ModelError::new("microphone", "Could not open the microphone."))?;
        s.is_microphone_open = true;
        Ok(())
    }

    fn microphone_ended(&self, id: u64) {
        let mut s = self.lock();
        if id == s.microphone && !s.is_over {
            self.fail(&mut s, ModelError::new("microphone", "The microphone stopped."));
        }
    }

    fn append_from(&self, chunk: Vec<u8>, id: u64) {
        let mut s = self.lock();
        if id == s.microphone {
            self.append_locked(&mut s, chunk);
        }
    }

    fn close_microphone(&self, s: &mut State) {
        s.microphone += 1;
        // A newer connection may already be using it.
        if !s.is_microphone_open {
            return;
        }
        s.is_microphone_open = false;
        self.audio.stop();
        (self.callbacks.on_level)(0.0);
    }

    /// Key release: closes the microphone (after the queue) and sends what was said. Hands-free closes the microphone
    /// now, ends the sentence being spoken, delivers what was said, and closes.
    pub fn finish(&self) {
        let mut s = self.lock();
        if s.is_over || s.is_ending {
            return;
        }
        if !self.continuous {
            if Self::open_index(&s).is_none() || s.released_at.is_some() {
                return;
            }
            self.admit(&mut s);
            if s.is_over {
                return;
            }
            let now = now_ms();
            s.released_at = Some(now);
            if let Some(i) = Self::open_index(&s) {
                s.utterances[i].ended_at = Some(now);
            }
            return self.set_status(&mut s, VoiceStatus::Transcribing);
        }
        self.close_microphone(&mut s);
        self.end_open_turn(&mut s);
        self.deliver_the_rest(&mut s);
    }

    /// Hands-free loses its microphone: it delivers what they had finished saying and closes, but not the sentence that was being spoken, since nobody
    /// will say how it ends. The ticket of that one, which the target does not hear of any more.
    pub fn cut_off(&self) -> Option<u64> {
        let mut s = self.lock();
        if s.is_over || s.is_ending || !self.continuous {
            return None;
        }
        self.close_microphone(&mut s);
        self.drop_open(&mut s);
        let cut = s.utterances.pop_if(|u| u.dropped).and_then(|u| u.ticket);
        self.deliver_the_rest(&mut s);
        cut
    }

    fn deliver_the_rest(&self, s: &mut State) {
        s.is_ending = true;
        (s.recent, s.recent_bytes) = (vec![], 0);
        if !s.utterances.is_empty() {
            self.set_status(s, VoiceStatus::Transcribing);
        }
        self.drain(s);
    }

    fn commit_or_drop(&self, s: &mut State) {
        let Some(i) = Self::open_index(s) else { return };
        if s.utterances[i].audio_bytes as f64 >= self.options.min_commit * BYTES_PER_SECOND {
            self.commit_open(s);
        } else {
            self.drop_open(s);
            self.set_status(s, VoiceStatus::Unheard);
        }
    }

    // MARK: Hands-free Each audio chunk goes to the service as it arrives. The service decides where a sentence
    // starts and ends, and closes it itself; nothing here decides by volume.

    fn stream(&self, s: &mut State, chunk: Vec<u8>) {
        s.recent_bytes += chunk.len();
        s.recent.push(chunk.clone());
        while s.recent_bytes as f64 > HAND_OVER_SOUND * BYTES_PER_SECOND && s.recent.len() > 1 {
            s.recent_bytes -= s.recent.remove(0).len();
        }
        self.upload(s, chunk);
    }

    /// Holds immediately, before knowing a word. One sentence at a time; none starts with the microphone closed.
    fn turn_started(&self, s: &mut State, id: Option<String>) {
        if s.is_ending || Self::open_index(s).is_some() || id.is_none() {
            return;
        }
        self.speech_started(s);
        if let Some(i) = Self::open_index(s) {
            s.utterances[i].item_id = id;
        }
    }

    /// Its transcription has `final_timeout` from here.
    fn turn_ended(&self, s: &mut State, id: Option<String>) {
        let Some(i) = Self::open_index(s) else { return };
        if s.utterances[i].item_id != id {
            return;
        }
        self.end_turn(s, i);
        self.set_status(s, VoiceStatus::Transcribing);
        self.drain(s);
    }

    /// The audio up to this point belongs to this phrase, so a new connection never receives it again.
    fn end_turn(&self, s: &mut State, i: usize) {
        let now = now_ms();
        let u = &mut s.utterances[i];
        (u.committed, u.committed_at) = (true, now);
        u.ended_at.get_or_insert(now);
        (s.recent, s.recent_bytes) = (vec![], 0);
    }

    /// An item that did not start here as a phrase is audio after closing the microphone, or after a self-initiated
    /// close that ended the previous phrase. None of it counts.
    fn turn_committed(&self, s: &mut State, id: String) {
        let Some(i) = s.utterances.iter().position(|u| u.item_id.as_deref() == Some(id.as_str())) else {
            s.settled_items.insert(id);
            return;
        };
        if !s.utterances[i].committed {
            self.end_turn(s, i);
        }
        s.utterances[i].confirmed = true;
        self.drain(s);
    }

    /// The microphone closed mid-phrase: what was said so far is that phrase.
    fn end_open_turn(&self, s: &mut State) {
        let Some(i) = Self::open_index(s) else { return };
        self.end_turn(s, i);
        self.post(s, COMMIT.into());
    }

    fn hands_free_tick(&self, s: &mut State, now: f64) {
        if s.is_over {
            return;
        }
        // Music and similar sources may keep a phrase open for a long time. The retained audio continues; a stop or
        // new words still count.
        if let Some(i) = Self::open_index(s) {
            if !s.utterances[i].is_released && now - s.utterances[i].started_at >= self.options.release_after {
                s.utterances[i].is_released = true;
                self.target.heard_nothing(s.utterances[i].ticket);
            }
        }
        if s.ready && !s.is_ending && s.utterances.is_empty() && self.is_spent(s) {
            self.replace_connection(s);
        }
    }

    /// Once, and again only after a while: a lost connection while nothing was being said or transcribed.
    fn may_connect_again(&self, s: &State, lost: &ModelError) -> bool {
        if !(self.continuous && s.ready && !s.is_ending && s.utterances.is_empty() && !stays_until_fixed(&lost.code)) {
            return false;
        }
        if self.is_spent(s) {
            return true;
        }
        s.reconnected_at.is_none_or(|at| now_ms() + asleep_ms() - at >= self.options.reconnect_most)
    }

    /// Between two phrases, a new connection takes over and the old one closes. The new one first receives the last
    /// moment of audio, in case a phrase was starting; the microphone stays as it is.
    fn replace_connection(&self, s: &mut State) {
        s.outbox = None;
        if let Some(ws) = s.ws.take() {
            ws.close();
        }
        (s.ready, s.backlog, s.backlog_bytes, s.unanswered_hints) = (false, vec![], 0, 0);
        s.hints_posted.clear();
        self.use_socket(s);
        s.session = self.session_update(s, true);
        let session = s.session.clone();
        self.enqueue(s, session);
        for chunk in s.recent.clone() {
            self.upload(s, chunk);
        }
    }

    // MARK: Press to talk

    /// False when this connection cannot handle another phrase, or may have left without notice.
    pub fn begin_talking(&self) -> Result<bool, ModelError> {
        let mut s = self.lock();
        self.begin_talking_locked(&mut s)
    }

    fn begin_talking_locked(&self, s: &mut State) -> Result<bool, ModelError> {
        if self.continuous || s.is_over || s.is_ending {
            return Ok(false);
        }
        // Pressed again before the last chunk of the previous phrase arrived.
        if s.released_at.is_some() {
            self.end_talking(s);
        }
        if s.is_over {
            return Ok(false);
        }
        if Self::open_index(s).is_some() {
            return Ok(true);
        }
        if let Some(ws) = &s.ws {
            s.heard_at = s.heard_at.max(ws.heard_at());
        }
        if s.utterances.is_empty()
            && (self.is_spent(s) || now_ms() - s.heard_at >= self.options.ping_every + self.options.pong_within)
        {
            return Ok(false);
        }
        (s.pressed_at, s.withheld) = (now_ms(), Some(vec![]));
        // Retains before opening the microphone, which may take time.
        self.speech_started(s);
        if let Err(e) = self.open_microphone(s) {
            self.cancel_talking_locked(s);
            return Err(e);
        }
        s.microphone_opened_at = now_ms();
        Ok(true)
    }

    /// The key was only touched or was part of a shortcut. Nothing from this press is delivered.
    pub fn cancel_talking(&self) {
        let mut s = self.lock();
        self.cancel_talking_locked(&mut s);
    }

    fn cancel_talking_locked(&self, s: &mut State) {
        // What was released is already a complete phrase.
        if self.continuous || s.is_over || Self::open_index(s).is_none() || s.released_at.is_some() {
            return;
        }
        self.close_microphone(s);
        s.withheld = None;
        self.drop_open(s);
        self.drain(s);
    }

    pub fn is_catching_the_last_word(&self) -> bool {
        let s = self.lock();
        !s.is_over && s.released_at.is_some()
    }

    pub fn retire(&self) {
        let mut s = self.lock();
        if self.continuous || s.is_over {
            return;
        }
        self.cancel_talking_locked(&mut s);
        s.is_ending = true;
        self.drain(&mut s);
    }

    fn may_admit(&self, s: &State) -> bool {
        let now = now_ms();
        now - s.pressed_at >= self.options.hold_after && now - s.microphone_opened_at >= CANCEL_GRACE
    }

    /// It is no longer a touch.
    fn admit(&self, s: &mut State) {
        let Some(sound) = s.withheld.take() else { return };
        if let Some(lost) = s.lost.clone() {
            return self.fail(s, lost);
        }
        self.send_hints(s);
        for chunk in sound {
            self.upload(s, chunk);
        }
        self.set_status(s, VoiceStatus::Speaking);
    }

    fn end_talking(&self, s: &mut State) {
        s.released_at = None;
        // Closing some microphones takes time, and transcription does not have to wait.
        self.commit_or_drop(s);
        self.close_microphone(s);
        self.drain(s);
    }

    /// It keeps its place in the order, so what it held ends only when the previous phrases were delivered.
    fn drop_open(&self, s: &mut State) {
        let Some(i) = Self::open_index(s) else { return };
        if s.utterances[i].audio_bytes > 0 {
            self.post(s, CLEAR.into());
            // What was sent was already heard (the live model transcribes as it arrives) even if the phrase is not
            // requested: it is logged, estimated in seconds because the server does not report its usage. This way,
            // the hands-free live ear also counts.
            self.count(&s.utterances[i], None);
        }
        if let Some(id) = s.utterances[i].item_id.take() {
            s.settled_items.insert(id);
        }
        let u = &mut s.utterances[i];
        (u.committed, u.dropped, u.result) = (true, true, Some(Outcome::Empty));
    }

    /// Writes down what a phrase costs: what the server says or, if it says nothing, its seconds.
    fn count(&self, u: &Utterance, usage: Option<&Value>) {
        if let Some(spend) = &self.spend {
            let model = if self.continuous { &self.options.hands_free_model } else { &self.options.model };
            spend.add_audio(model, u.audio_bytes as f64 / BYTES_PER_SECOND, usage);
        }
    }

    /// Whether what is heard can still be paid for. A phrase is written down when it ends, and it can take hours: what has been sent of it
    /// counts already.
    fn may_go_on(&self, s: &State) -> Result<(), ModelError> {
        let Some(spend) = &self.spend else { return Ok(()) };
        let sent: usize = s.utterances.iter().filter(|u| u.result.is_none()).map(|u| u.audio_bytes).sum();
        spend.allow_after(sent as f64 / BYTES_PER_SECOND * AUDIO_SECOND)
    }

    /// The limit is reached with the microphone open: it closes here. What was said whole is paid for already, and it is delivered. Half a
    /// sentence is no order, and as it could have been a stop, what was under way stops.
    fn stop_paying(&self, s: &mut State, why: ModelError) {
        if s.utterances.is_empty() || Self::open_index(s).is_some() {
            return self.fail(s, why);
        }
        (s.is_ending, s.lost) = (true, Some(why));
        self.close_microphone(s);
    }

    /// The device has been sleeping since it opened, or it is about to expire.
    fn is_spent(&self, s: &State) -> bool {
        asleep_ms() - s.asleep_at_start > 1000.0 || s.expires_at - now_ms() <= self.options.expiry_margin
    }

    /// Between two phrases. Ask if it is still there, and keep the connection if the last question had no answer.
    fn keep_alive(&self, s: &mut State) {
        if !s.ready {
            return;
        }
        if self.is_spent(s) {
            return self.close(s, None);
        }
        if let Some(ws) = &s.ws {
            if ws.heard_at() > s.heard_at {
                (s.heard_at, s.pinged_at) = (ws.heard_at(), None);
            }
        }
        let now = now_ms();
        if let Some(pinged) = s.pinged_at {
            if now - pinged >= self.options.pong_within {
                self.close(s, Some(error("stream_ended")));
            }
            return;
        }
        if now - s.heard_at >= self.options.ping_every {
            s.pinged_at = Some(now);
            if let Some(outbox) = &s.outbox {
                let _ = outbox.send(Outgoing::Ping);
            }
        }
    }

    fn heard(&self, s: &mut State) {
        (s.heard_at, s.pinged_at) = (now_ms(), None);
    }

    /// True when it is waiting for the transcription of its last phrase. Otherwise, it closes.
    pub fn give_way(&self) -> bool {
        let mut s = self.lock();
        if !s.is_ending || s.is_over {
            drop(s);
            self.abort();
            return false;
        }
        s.is_replaced = true;
        true
    }

    pub fn abort(&self) {
        let mut s = self.lock();
        if s.is_over {
            return;
        }
        self.shutdown(&mut s, None);
        self.set_status(&mut s, VoiceStatus::Off);
        self.event(VoiceEvent::Closed);
    }

    fn fail(&self, s: &mut State, failure: ModelError) {
        if s.is_over {
            return;
        }
        // Nothing is lost with the connection between two presses. The next press opens another one.
        if !self.continuous && s.utterances.is_empty() {
            return self.close(s, Some(failure));
        }
        // Nor with a touch or a shortcut. When it is no longer the case, `admit` says so.
        if s.withheld.is_some() && s.utterances.len() == 1 {
            s.lost.get_or_insert(failure);
            return;
        }
        let held = s.utterances.last().map(|u| u.ticket);
        self.shutdown(s, Some(failure.clone()));
        // Something the user said may have been lost, and it may have been a correction or a stop.
        if let Some(ticket) = held {
            self.target.stop("Voice input failed.", ticket);
        }
        self.event(VoiceEvent::Failed(failure));
        self.set_status(s, VoiceStatus::Failed);
        self.event(VoiceEvent::Closed);
    }

    fn close(&self, s: &mut State, failure: Option<ModelError>) {
        if s.is_over {
            return;
        }
        self.shutdown(s, failure);
        self.set_status(s, VoiceStatus::Off);
        self.event(VoiceEvent::Closed);
    }

    fn shutdown(&self, s: &mut State, failure: Option<ModelError>) {
        s.is_over = true;
        s.outbox = None;
        if let Some(ws) = s.ws.take() {
            ws.close();
        }
        self.close_microphone(s);
        (s.backlog, s.backlog_bytes, s.recent, s.recent_bytes) = (vec![], 0, vec![], 0);
        (s.withheld, s.released_at) = (None, None);
        // What is cut half way was sent all the same. Until the service is ready, nothing goes out.
        for u in s.utterances.iter().filter(|u| s.ready && u.result.is_none() && u.audio_bytes > 0) {
            self.count(u, None);
        }
        s.utterances.clear();
        // Also, so that whoever receives it can call this engine.
        if let Some(me) = self.me.upgrade() {
            let on_over = self.on_over.clone();
            let _ = std::thread::Builder::new().name("voice-end".into()).spawn(move || on_over(&me, failure));
        }
        self.over.notify_all();
    }

    pub fn is_over(&self) -> bool {
        self.lock().is_over
    }

    pub fn until_over(&self) {
        let mut s = self.lock();
        while !s.is_over {
            s = self.over.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// `id` names the lost connection; `None` is the one in use.
    fn connection_lost(&self, lost: ModelError, id: Option<u64>) {
        let mut s = self.lock();
        if s.is_over || id.is_some_and(|id| id != s.connection) {
            return;
        }
        let lost = if lost.code == "cancelled" || lost.code == "network" { error("stream_ended") } else { lost };
        // A connection that the device passed sleeping, or about to expire, is swapped the same way; that is not
        // reconnecting.
        if self.may_connect_again(&s, &lost) {
            if !self.is_spent(&s) {
                s.reconnected_at = Some(now_ms() + asleep_ms());
            }
            return self.replace_connection(&mut s);
        }
        self.fail(&mut s, lost);
    }

    // MARK: Audio

    /// A chunk of the microphone (or of a test).
    pub fn append(&self, chunk: Vec<u8>) {
        let mut s = self.lock();
        self.append_locked(&mut s, chunk);
    }

    fn append_locked(&self, s: &mut State, chunk: Vec<u8>) {
        if s.is_over || s.is_ending || chunk.is_empty() {
            return;
        }
        (self.callbacks.on_level)(rms(&chunk));
        if !self.continuous {
            if Self::open_index(s).is_none() {
                return;
            }
            match s.withheld.as_mut() {
                Some(withheld) => withheld.push(chunk),
                None => self.upload(s, chunk),
            }
            // Chunks from before releasing may arrive later, so only time says when the last word is.
            if s.released_at.is_none() && self.may_admit(s) {
                self.admit(s);
            }
            return;
        }
        self.stream(s, chunk);
    }

    fn open_index(s: &State) -> Option<usize> {
        let last = s.utterances.len().checked_sub(1)?;
        (!s.utterances[last].committed).then_some(last)
    }

    fn speech_started(&self, s: &mut State) {
        if Self::open_index(s).is_some() {
            return;
        }
        let barge_in = s.last_accepted || !s.utterances.is_empty();
        s.last_accepted = false;
        // Hold first, without waiting for the network.
        let ticket = self.target.hold_for_speech();
        s.utterances.push(Utterance::new(ticket, now_ms()));
        if barge_in {
            self.event(VoiceEvent::BargeIn);
        }
        self.event(VoiceEvent::SpeechStarted);
        if self.continuous {
            self.set_status(s, VoiceStatus::Speaking);
        }
    }

    fn upload(&self, s: &mut State, pcm: Vec<u8>) {
        if let Some(i) = Self::open_index(s) {
            s.utterances[i].audio_bytes += pcm.len();
        }
        self.post(s, append_message(&pcm));
        if s.ready {
            return;
        }
        s.backlog_bytes += pcm.len();
        if s.backlog_bytes as f64 > self.options.max_backlog * BYTES_PER_SECOND {
            self.fail(s, error("timeout"));
        }
    }

    fn commit_open(&self, s: &mut State) {
        let Some(i) = Self::open_index(s) else { return };
        (s.utterances[i].committed, s.utterances[i].committed_at) = (true, now_ms());
        self.post(s, COMMIT.into());
        self.set_status(s, VoiceStatus::Transcribing);
        // A final may have arrived before the close was recorded.
        self.drain(s);
    }

    /// Wait for the service to accept the session.
    fn post(&self, s: &mut State, text: String) {
        if s.ready {
            self.enqueue(s, text);
        } else {
            s.backlog.push(text);
        }
    }

    fn enqueue(&self, s: &mut State, text: String) {
        if s.is_over {
            return;
        }
        if let Some(outbox) = &s.outbox {
            let _ = outbox.send(Outgoing::Text(text));
        }
    }

    // MARK: Server events

    fn handle(&self, text: &str, id: u64) {
        let mut s = self.lock();
        if s.is_over || id != s.connection {
            return;
        }
        self.heard(&mut s);
        let Ok(event) = serde_json::from_str::<Value>(text) else { return };
        if let Some(expiry) = event["session"]["expires_at"].as_f64() {
            let left = expiry * 1000.0 - unix_ms();
            // Hands-free already swaps a spent connection, so a zero-margin expiry from a bad clock would swap it
            // again and again.
            if !self.continuous || left > self.options.expiry_margin {
                s.expires_at = now_ms() + left;
            }
        }
        let item = event["item_id"].as_str().map(str::to_string);
        let kind = event["type"].as_str().unwrap_or("");
        match kind {
            "session.updated" => {
                if s.ready {
                    s.unanswered_hints = s.unanswered_hints.saturating_sub(1);
                    return;
                }
                s.ready = true;
                for text in std::mem::take(&mut s.backlog) {
                    self.enqueue(&mut s, text);
                }
                s.backlog_bytes = 0;
                // The service only holds pending phrases now, so its transcriptions have them from now on.
                let now = now_ms();
                for u in s.utterances.iter_mut().filter(|u| u.committed) {
                    u.committed_at = now;
                }
                self.event(VoiceEvent::Connected);
            }
            "input_audio_buffer.speech_started" if self.continuous => self.turn_started(&mut s, item),
            "input_audio_buffer.speech_stopped" if self.continuous => self.turn_ended(&mut s, item),
            "input_audio_buffer.committed" => {
                let Some(id) = item else { return };
                if self.continuous {
                    self.turn_committed(&mut s, id);
                } else {
                    Self::confirm(&mut s, id);
                }
            }
            "error" => {
                let code = reply::error_code(&event).unwrap_or_default();
                self.handle_error(&mut s, &code);
            }
            _ => match kind.strip_prefix(EVENT_PREFIX) {
                Some("delta") => {
                    let Some(i) = item.and_then(|id| Self::index_for(&mut s, id)) else {
                        return self.event(VoiceEvent::DroppedLate);
                    };
                    s.utterances[i].partial.push_str(event["delta"].as_str().unwrap_or(""));
                    let last = s.utterances.len() - 1;
                    // A newer phrase already holds everything on its own.
                    if s.utterances[i].is_released && s.utterances[i].has_words() && i == last {
                        s.utterances[i].is_released = false;
                        if let Some(ticket) = self.target.hold_again(s.utterances[i].ticket) {
                            s.utterances[i].ticket = Some(ticket);
                        }
                    }
                    if i == last {
                        self.target.partial(&s.utterances[i].partial, s.utterances[i].ticket);
                        self.event(VoiceEvent::Partial(s.utterances[i].partial.clone(), s.utterances[i].ticket));
                    }
                }
                Some("completed") => {
                    let transcript = event["transcript"].as_str().unwrap_or("").trim().to_string();
                    let outcome = if transcript.is_empty() { Outcome::Empty } else { Outcome::Text(transcript) };
                    self.settle(&mut s, item, outcome, event.get("usage"));
                }
                Some("failed") => self.settle(&mut s, item, Outcome::Failed, None),
                _ => {}
            },
        }
    }

    /// The service names elements in the order of closes, so an unknown one belongs to the oldest phrase that still
    /// has no name. Resolved ones arrive late.
    fn index_for(s: &mut State, id: String) -> Option<usize> {
        if let Some(i) = s.utterances.iter().position(|u| u.item_id.as_deref() == Some(id.as_str())) {
            return Some(i);
        }
        if s.settled_items.contains(&id) {
            return None;
        }
        let i = s.utterances.iter().position(|u| u.item_id.is_none() && u.result.is_none())?;
        s.utterances[i].item_id = Some(id);
        Some(i)
    }

    /// Closes are answered in order, so this name is safe. A late chunk of discarded audio may have given it a wrong
    /// one earlier.
    fn confirm(s: &mut State, id: String) {
        if let Some(i) = s.utterances.iter().position(|u| u.item_id.as_deref() == Some(id.as_str())) {
            s.utterances[i].confirmed = true;
            return;
        }
        if s.settled_items.contains(&id) {
            return;
        }
        let Some(i) = s.utterances.iter().position(|u| u.committed && !u.confirmed && u.result.is_none()) else { return };
        if let Some(wrong) = s.utterances[i].item_id.take() {
            s.settled_items.insert(wrong);
            s.utterances[i].partial.clear();
        }
        (s.utterances[i].item_id, s.utterances[i].confirmed) = (Some(id), true);
    }

    fn settle(&self, s: &mut State, id: Option<String>, outcome: Outcome, usage: Option<&Value>) {
        let index = id.and_then(|id| Self::index_for(s, id));
        let Some(i) = index.filter(|i| s.utterances[*i].result.is_none()) else {
            return self.event(VoiceEvent::DroppedLate);
        };
        self.count(&s.utterances[i], usage);
        s.utterances[i].result = Some(outcome);
        self.drain(s);
    }

    fn handle_error(&self, s: &mut State, code: &str) {
        if code.contains("invalid_api_key") {
            return self.fail(s, error("unauthorized"));
        }
        if code.contains("insufficient_quota") {
            return self.fail(s, error("quota_exceeded"));
        }
        if code.contains("model_not_found") {
            return self.fail(s, error("model_not_found"));
        }
        if !s.ready && !s.simplified {
            // Optional hints were rejected: remove them once and try again.
            s.simplified = true;
            let posted = std::mem::take(&mut s.hints_posted);
            s.backlog.retain(|text| !posted.contains(text));
            s.unanswered_hints = 0;
            s.session = self.session_update(s, false);
            let session = s.session.clone();
            return self.enqueue(s, session);
        }
        if code == "input_audio_buffer_commit_empty" {
            // Hands-free only closes a phrase the service heard start; the buffer was empty because it closed it.
            if self.continuous {
                return;
            }
            // A confirmed phrase had audio, so the error is from a later one.
            if let Some(i) = s.utterances.iter().position(|u| u.committed && !u.confirmed && u.result.is_none()) {
                s.utterances[i].result = Some(Outcome::Empty);
                self.drain(s);
            }
            return;
        }
        // Responses arrive in order and hints come before audio, so this is from them.
        if s.unanswered_hints > 0 {
            s.unanswered_hints -= 1;
            return;
        }
        self.fail(s, ModelError::new("invalid_response", "The transcription service returned an error."));
    }

    // MARK: Order

    /// Deliver finished phrases in the order they were spoken. One whose final never arrives fails after
    /// `final_timeout`, to avoid holding the newest ones forever.
    fn drain(&self, s: &mut State) {
        let now = now_ms();
        while let Some(head) = s.utterances.first() {
            if !head.committed {
                break;
            }
            let mut outcome = head.result.clone();
            if outcome.is_none() && s.ready && now - head.committed_at >= self.options.final_timeout {
                // A late transcription would pass through the next phrase, so push-to-talk still uses a new
                // connection.
                if !self.continuous {
                    return self.fail(s, error("timeout"));
                }
                outcome = Some(Outcome::Failed);
            }
            let Some(outcome) = outcome else { break };
            let head = s.utterances.remove(0);
            if let Some(id) = &head.item_id {
                s.settled_items.insert(id.clone());
            }
            self.deliver(s, head, outcome);
            if s.is_over {
                return;
            }
        }
        if s.utterances.is_empty() {
            if s.is_ending || s.lost.is_some() {
                return match s.lost.clone() {
                    // Nobody has turned hands-free off: it is told.
                    Some(lost) if self.continuous => self.fail(s, lost),
                    lost => self.close(s, lost),
                };
            }
            self.set_status(s, VoiceStatus::Listening);
        }
    }

    fn deliver(&self, s: &mut State, u: Utterance, outcome: Outcome) {
        match outcome {
            Outcome::Text(text) => {
                let still_speaking = self.continuous && Self::open_index(s).is_some();
                // Released as sound without words, and the words arrive all at once: they hold first. A newer phrase
                // already holds.
                let ticket = if u.is_released && s.utterances.is_empty() { self.target.hold_again(u.ticket) } else { u.ticket };
                let accepted = self.target.submit(&text, still_speaking, ticket, u.ended_at);
                s.last_accepted = accepted;
                self.event(VoiceEvent::Final(text, accepted));
            }
            Outcome::Empty => {
                self.event(VoiceEvent::Empty);
                // The sound of a tap or shortcut was never speech. Words seen in a partial were spoken, and they were
                // lost.
                let had_words = !u.dropped && u.has_words();
                if !u.dropped && !had_words {
                    self.set_status(s, VoiceStatus::Unheard);
                }
                // A newer phrase decides on its own what happens next.
                if s.utterances.is_empty() {
                    if had_words {
                        self.target.stop("Speech without recognizable words.", u.ticket);
                    } else {
                        self.target.heard_nothing(u.ticket);
                    }
                }
            }
            Outcome::Failed => {
                // Lost words may be a correction or a stop, so what was running does not continue.
                self.event(VoiceEvent::Failed(ModelError::new("invalid_response", "Could not transcribe a sentence.")));
                self.target.stop("A sentence could not be transcribed.", u.ticket);
            }
        }
    }

    // MARK: Clock

    /// True when the engine finished.
    fn tick(&self) -> bool {
        let mut s = self.lock();
        if s.is_over {
            return true;
        }
        let now = now_ms();
        // A press on a connection that is still opening is as good as one that opens its own.
        if !s.ready && now - s.started_at.max(s.pressed_at) >= self.options.ready_timeout {
            self.fail(&mut s, error("timeout"));
            return s.is_over;
        }
        if self.is_idle(&s) {
            self.keep_alive(&mut s);
            return s.is_over;
        }
        // Here, and not with each chunk of sound. The last word of a key that has been let go is still heard.
        if s.is_microphone_open && s.released_at.is_none() {
            if let Err(why) = self.may_go_on(&s) {
                self.stop_paying(&mut s, why);
                if s.is_over {
                    return true;
                }
            }
        }
        if let Some(released) = s.released_at {
            if now - released >= self.options.release_tail {
                self.end_talking(&mut s);
            }
        } else if s.withheld.is_some() && self.may_admit(&s) {
            self.admit(&mut s);
        }
        self.drain(&mut s);
        if self.continuous {
            self.hands_free_tick(&mut s, now);
        }
        s.is_over
    }

    fn set_status(&self, s: &mut State, next: VoiceStatus) {
        if next == s.status {
            return;
        }
        s.status = next;
        // The state belongs to the microphone, so from an old connection only a loss is news.
        if !s.is_replaced || next == VoiceStatus::Failed {
            (self.callbacks.on_status)(next);
        }
    }
}

// MARK: Control

struct Control {
    engine: Option<Arc<Engine>>,
    opened_at: f64,
    /// Changed or removed, but perhaps still waiting for the transcription of their last phrase.
    ending: Vec<Arc<Engine>>,
    is_aborted: bool,
    /// While holding a ready connection: if one can be opened before a press.
    may_connect: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    reopening: u64,
    pause: f64,
}

/// The app's voice: with the talk key, a ready connection before each press; in hands-free, its own.
pub struct VoiceInput {
    me: Weak<VoiceInput>,
    target: Arc<dyn SpeechTarget>,
    options: VoiceOptions,
    audio: Arc<dyn AudioSource>,
    connect: Connect,
    callbacks: Callbacks,
    spend: Option<Arc<Spend>>,
    control: Mutex<Control>,
}

impl VoiceInput {
    pub fn new(
        target: Arc<dyn SpeechTarget>,
        options: VoiceOptions,
        audio: Arc<dyn AudioSource>,
        connect: Connect,
        callbacks: Callbacks,
        spend: Option<Arc<Spend>>,
    ) -> Arc<VoiceInput> {
        Arc::new_cyclic(|me| VoiceInput {
            me: me.clone(),
            target,
            options,
            audio,
            connect,
            callbacks,
            spend,
            control: Mutex::new(Control {
                engine: None,
                opened_at: 0.0,
                ending: vec![],
                is_aborted: false,
                may_connect: None,
                reopening: 0,
                pause: 0.0,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps a ready connection for push-to-talk until `retire` or `abort`. Does not open the microphone or send
    /// sound or cues. `allowed` is asked before opening each one.
    pub fn keep_ready(&self, allowed: impl Fn() -> bool + Send + Sync + 'static) {
        {
            let mut c = self.lock();
            if c.is_aborted {
                return;
            }
            c.may_connect = Some(Arc::new(allowed));
        }
        self.open_ahead();
    }

    /// What is said is paid for as well: at the limit nothing opens, neither a connection nor the microphone.
    pub fn may_spend(&self) -> Result<(), ModelError> {
        self.spend.as_ref().map_or(Ok(()), |spend| spend.allow())
    }

    fn open_ahead(&self) {
        if self.may_spend().is_err() {
            // The next press asks again, and tells the user.
            return;
        }
        let engine = {
            let mut c = self.lock();
            let allowed = c.may_connect.clone();
            if c.engine.is_some() || c.is_aborted || !allowed.is_some_and(|a| a()) {
                return;
            }
            self.make_engine(&mut c, false)
        };
        // If it cannot open, `ended` is notified.
        let _ = engine.start(false);
    }

    /// The current one from here, so a press, a cancellation, and the next connection see it at the same time.
    fn make_engine(&self, c: &mut Control, continuous: bool) -> Arc<Engine> {
        let weak = self.me.clone();
        let on_over = Arc::new(move |engine: &Arc<Engine>, failure: Option<ModelError>| {
            if let Some(input) = weak.upgrade() {
                input.ended(engine, failure);
            }
        });
        let next = Engine::new(
            self.target.clone(),
            self.options.clone(),
            self.audio.clone(),
            self.connect.clone(),
            continuous,
            self.callbacks.clone(),
            self.spend.clone(),
            on_over,
        );
        (c.engine, c.opened_at) = (Some(next.clone()), now_ms() + asleep_ms());
        next
    }

    fn ended(&self, old: &Arc<Engine>, failure: Option<ModelError>) {
        let (pause, generation) = {
            let mut c = self.lock();
            c.ending.retain(|e| !Arc::ptr_eq(e, old));
            if !c.engine.as_ref().is_some_and(|e| Arc::ptr_eq(e, old)) {
                return;
            }
            c.engine = None;
            c.reopening += 1;
            // The next press retries and tells the user.
            if c.may_connect.is_none() || failure.as_ref().is_some_and(|f| stays_until_fixed(&f.code)) {
                return;
            }
            let lasted = now_ms() + asleep_ms() - c.opened_at >= self.options.reconnect_most;
            c.pause = if lasted { 0.0 } else { (c.pause * 2.0).max(self.options.reconnect_after).min(self.options.reconnect_most) };
            (c.pause, c.reopening)
        };
        let weak = self.me.clone();
        let _ = std::thread::Builder::new().name("voice-reopen".into()).spawn(move || {
            sleep_ms(pause);
            if let Some(input) = weak.upgrade() {
                if input.lock().reopening == generation {
                    input.open_ahead();
                }
            }
        });
    }

    /// Opens the microphone and a connection. `continuous: false` is push-to-talk: input is held from now until the
    /// speech is transcribed.
    pub fn start(&self, continuous: bool) -> Result<(), ModelError> {
        self.may_spend()?;
        if !continuous {
            let current = self.lock().engine.clone();
            if let Some(engine) = current {
                self.ending_gives_way();
                if self.lock().is_aborted {
                    return Err(ModelError::new("cancelled", ""));
                }
                if engine.begin_talking()? {
                    return Ok(());
                }
            }
        }
        let next = {
            let mut c = self.lock();
            if c.is_aborted {
                return Err(ModelError::new("cancelled", ""));
            }
            if let Some(engine) = c.engine.take() {
                c.ending.push(engine);
            }
            self.make_engine(&mut c, continuous)
        };
        self.ending_gives_way();
        next.start(true)
    }

    /// A connection that only waits for its last phrases may end on its own; one still listening is closed, so there
    /// are never two microphones at once.
    fn ending_gives_way(&self) {
        let ending = self.lock().ending.clone();
        for other in ending {
            if !other.give_way() {
                self.lock().ending.retain(|e| !Arc::ptr_eq(e, &other));
            }
        }
    }

    pub fn finish(&self) {
        let engine = self.lock().engine.clone();
        if let Some(engine) = engine {
            engine.finish();
        }
    }

    /// The same, and nothing opens after it: not even the microphone that was about to.
    pub fn finish_for_good(&self) {
        {
            let mut c = self.lock();
            c.is_aborted |= c.engine.is_none();
        }
        self.finish();
    }

    /// The same when the microphone is taken away: what was being said is not delivered, and this is its ticket.
    pub fn cut_off(&self) -> Option<u64> {
        let engine = {
            let mut c = self.lock();
            c.is_aborted |= c.engine.is_none();
            c.engine.clone()
        };
        engine.and_then(|engine| engine.cut_off())
    }

    pub fn cancel_speaking(&self) {
        let engine = self.lock().engine.clone();
        if let Some(engine) = engine {
            engine.cancel_talking();
        }
    }

    /// Returns when all connections ended: their last phrases delivered or given up as lost, and closed.
    pub fn until_over(&self) {
        let all: Vec<Arc<Engine>> = {
            let c = self.lock();
            c.ending.iter().cloned().chain(c.engine.clone()).collect()
        };
        for engine in all {
            engine.until_over();
        }
    }

    /// Push-to-talk releases the microphone, closed on return. What was released is still delivered; then the
    /// connection closes and no list is held.
    pub fn retire(&self) {
        self.stop_keeping();
        let Some(engine) = self.lock().engine.clone() else { return };
        while engine.is_catching_the_last_word() {
            sleep_ms(10.0);
        }
        {
            let mut c = self.lock();
            if c.engine.as_ref().is_some_and(|e| Arc::ptr_eq(e, &engine)) {
                c.ending.push(engine.clone());
                c.engine = None;
            }
        }
        engine.retire();
    }

    /// Closes now. Anything arriving after is discarded.
    pub fn abort(&self) {
        let all: Vec<Arc<Engine>> = {
            let mut c = self.lock();
            c.is_aborted = true;
            c.may_connect = None;
            c.reopening += 1;
            let current = c.engine.take();
            c.ending.drain(..).chain(current).collect()
        };
        for engine in all {
            engine.abort();
        }
    }

    fn stop_keeping(&self) {
        let mut c = self.lock();
        c.may_connect = None;
        c.reopening += 1;
    }

    pub fn is_hands_free(&self) -> bool {
        self.lock().engine.as_ref().is_some_and(|e| e.continuous)
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
