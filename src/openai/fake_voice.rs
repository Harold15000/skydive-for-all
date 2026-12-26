//! A fake microphone and transcription service for voice and session tests.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde_json::{Value, json};

use super::fake::Fake;
use super::net::Url;
use super::voice::{AudioSource, BYTES_PER_SECOND, Connect, rms};
use super::ws::Ws;
use crate::core::clock::sleep_ms;

const EVENT_PREFIX: &str = "conversation.item.input_audio_transcription.";

type Sink = Arc<dyn Fn(Option<Vec<u8>>) + Send + Sync>;

#[derive(Default)]
pub struct Mic {
    sink: Mutex<Option<Sink>>,
    pub opened: AtomicU64,
    /// What it takes to open, in milliseconds.
    pub slow: AtomicU64,
}

impl Mic {
    /// `seconds` of audio, loud or silent, in 20 ms chunks.
    pub fn speak(&self, seconds: f64, loud: bool) {
        let chunks = (seconds / 0.02).round() as usize;
        for i in 0..chunks {
            let sink = self.sink.lock().unwrap().clone();
            let Some(sink) = sink else { return };
            let sample: i16 = if loud { if i % 2 == 0 { 8000 } else { -8000 } } else { 0 };
            let chunk: Vec<u8> = (0..480).flat_map(|_| sample.to_le_bytes()).collect();
            sink(Some(chunk));
            sleep_ms(20.0);
        }
    }

    pub fn is_open(&self) -> bool {
        self.sink.lock().unwrap().is_some()
    }
}

impl AudioSource for Mic {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        sleep_ms(self.slow.load(Ordering::SeqCst) as f64);
        *self.sink.lock().unwrap() = Some(Arc::from(sink));
        Ok(())
    }

    fn stop(&self) {
        *self.sink.lock().unwrap() = None;
    }
}

struct Transcriber {
    audio: usize,
    items: usize,
    texts: VecDeque<String>,
    open: Option<String>,
    hands_free: bool,
    /// Like the live model: with the talk key, one word per `LIVE_CHUNKS` audio chunks, before closing.
    live: bool,
    /// The live phrase: its element, its words, how many it has emitted, and the chunks heard.
    current: Option<(String, Vec<String>, usize, usize)>,
    /// What it takes to say what it has heard, in milliseconds.
    late: f64,
}

const LIVE_CHUNKS: usize = 5;

fn delta(id: &str, text: &str) -> Value {
    json!({"type": format!("{EVENT_PREFIX}delta"), "item_id": id, "delta": text})
}

/// The `i`-th word of a live phrase, with the preceding space if it is not the first.
fn word(words: &[String], i: usize) -> String {
    if i == 0 { words[0].clone() } else { format!(" {}", words[i]) }
}

fn finish(state: &mut Transcriber, id: String, finals: bool, hands_free: bool) -> Vec<Value> {
    let text = state.texts.pop_front().unwrap_or_default();
    let seconds = state.audio as f64 / BYTES_PER_SECOND;
    state.audio = 0;
    let mut events = vec![];
    if hands_free {
        events.push(json!({"type": "input_audio_buffer.speech_stopped", "item_id": id}));
    }
    events.push(json!({"type": "input_audio_buffer.committed", "item_id": id}));
    if finals {
        events.push(json!({"type": "_wait", "ms": state.late}));
        let (a, b) = text.split_at(text.find(' ').unwrap_or(text.len()));
        events.push(json!({"type": format!("{EVENT_PREFIX}delta"), "item_id": id, "delta": a}));
        events.push(json!({"type": format!("{EVENT_PREFIX}delta"), "item_id": id, "delta": b}));
        events.push(json!({"type": format!("{EVENT_PREFIX}completed"), "item_id": id, "transcript": text,
            "usage": {"type": "duration", "seconds": seconds}}));
    }
    events
}

/// A fake transcription service. In hands-free mode, loud audio opens a phrase and silence closes it. Without
/// `finals`, the transcription never arrives. Also returns what it received.
pub fn transcriber(texts: &[&str], finals: bool) -> (Fake, Arc<Mutex<Vec<Value>>>) {
    transcriber_with(texts, finals, false, 0.0)
}

/// The same, but it takes `ms` to say what it has heard.
pub fn late_transcriber(texts: &[&str], ms: f64) -> (Fake, Arc<Mutex<Vec<Value>>>) {
    transcriber_with(texts, true, false, ms)
}

/// Like the talk key live model: words arrive as audio arrives, without waiting for the close.
pub fn live_transcriber(texts: &[&str]) -> (Fake, Arc<Mutex<Vec<Value>>>) {
    transcriber_with(texts, true, true, 0.0)
}

fn transcriber_with(texts: &[&str], finals: bool, live: bool, late: f64) -> (Fake, Arc<Mutex<Vec<Value>>>) {
    let state = Arc::new(Mutex::new(Transcriber {
        audio: 0,
        items: 0,
        texts: texts.iter().map(|t| t.to_string()).collect(),
        open: None,
        hands_free: false,
        live,
        current: None,
        late,
    }));
    let fake = Fake::start(true, move |body| {
        let mut st = state.lock().unwrap();
        match body["type"].as_str() {
            Some("session.update") => {
                st.hands_free = !body["session"]["audio"]["input"]["turn_detection"].is_null();
                vec![json!({"type": "session.updated", "session": {}})]
            }
            Some("input_audio_buffer.append") => {
                let pcm = base64::engine::general_purpose::STANDARD.decode(body["audio"].as_str().unwrap_or("")).unwrap();
                st.audio += pcm.len();
                if st.live && !st.hands_free {
                    if st.current.is_none() {
                        st.items += 1;
                        let id = format!("item_{}", st.items);
                        let text = st.texts.pop_front().unwrap_or_default();
                        st.current = Some((id, text.split_whitespace().map(str::to_string).collect(), 0, 0));
                    }
                    let Some((id, words, given, chunks)) = st.current.as_mut() else { return vec![] };
                    *chunks += 1;
                    if *chunks % LIVE_CHUNKS == 0 && *given < words.len() {
                        *given += 1;
                        return vec![delta(id, &word(words, *given - 1))];
                    }
                    return vec![];
                }
                if st.hands_free {
                    let loud = rms(&pcm) > 0.01;
                    if loud && st.open.is_none() {
                        st.items += 1;
                        let id = format!("item_{}", st.items);
                        st.open = Some(id.clone());
                        return vec![json!({"type": "input_audio_buffer.speech_started", "item_id": id})];
                    }
                    if !loud {
                        if let Some(id) = st.open.take() {
                            return finish(&mut st, id, finals, true);
                        }
                    }
                }
                vec![]
            }
            Some("input_audio_buffer.commit") => {
                if st.hands_free {
                    return st.open.take().map_or(vec![], |id| finish(&mut st, id, finals, false));
                }
                if let Some((id, words, given, _)) = st.current.take() {
                    st.audio = 0;
                    let mut events = vec![json!({"type": "input_audio_buffer.committed", "item_id": id})];
                    events.extend((given..words.len()).map(|i| delta(&id, &word(&words, i))));
                    events.push(json!({"type": format!("{EVENT_PREFIX}completed"), "item_id": id, "transcript": words.join(" ")}));
                    return events;
                }
                st.items += 1;
                let id = format!("item_{}", st.items);
                finish(&mut st, id, finals, false)
            }
            Some("input_audio_buffer.clear") => {
                st.audio = 0;
                st.current = None;
                vec![]
            }
            _ => vec![],
        }
    });
    let sent = fake.seen.socket.clone();
    (fake, sent)
}

/// Connects to the fake transcriber.
pub fn connect(fake: &Fake) -> Connect {
    let url = Url::parse(&format!("ws://127.0.0.1:{}/v1/realtime?intent=transcription", fake.port)).unwrap();
    Arc::new(move || Ws::connect(&url, &[("Authorization", "Bearer not-a-real-key")], 2000))
}
