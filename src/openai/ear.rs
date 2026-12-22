//! Hands-free with live words.
//!
//! The hands-free voice (`gpt-transcribe` with the service VAD) returns the phrase only when the service closes it.
//! The live key model (`gpt-live-transcribe`) returns chunks while speaking, but does not know where a phrase starts
//! or ends. The live ear combines both: a second voice, like the key's, that listens to the same microphone only
//! while the hands-free service indicates speech. Its chunks go to the brain and the capsule with the hands-free
//! phrase ticket. The full phrase remains the hands-free one; the ear's is not requested.
//!
//! If the live ear fails, hands-free continues as before: no chunks, phrase at the end.
//!
//! Locks, always in this order: a voice engine → the live ear → the bridge or the capsule. The live ear never calls
//! an engine while holding its lock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use super::spend::Spend;
use super::voice::{
    AudioSource, BYTES_PER_SECOND, Callbacks, Connect, HAND_OVER_SOUND, SpeechTarget, VoiceEvent, VoiceInput, VoiceOptions,
};

type Sink = Arc<dyn Fn(Option<Vec<u8>>) + Send + Sync>;

/// The live ear microphone: the sound passed by the hands-free one.
#[derive(Default)]
struct Relay {
    sink: Mutex<Option<Sink>>,
}

impl Relay {
    fn push(&self, chunk: Vec<u8>) {
        let sink = self.sink.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(sink) = sink {
            sink(Some(chunk));
        }
    }
}

impl AudioSource for Relay {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        *self.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::from(sink));
        Ok(())
    }

    fn stop(&self) {
        *self.sink.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[derive(Default)]
struct State {
    /// The last sound moment: the phrase started slightly before the service heard it.
    recent: VecDeque<Vec<u8>>,
    recent_bytes: usize,
    /// A new hands-free phrase: the live ear starts it with the next sound, on the microphone thread, so that
    /// previous and current data arrive in order.
    starting: Option<u64>,
    /// The phrase the live ear is currently hearing.
    listening: Option<u64>,
    /// The hands-free service said that phrase has just been spoken.
    stopped: bool,
    /// The last output the live ear gave for that phrase.
    heard: Option<String>,
    closed: bool,
}

pub struct Ear {
    inner: Arc<dyn SpeechTarget>,
    input: Arc<VoiceInput>,
    relay: Arc<Relay>,
    on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
    state: Mutex<State>,
}

impl Ear {
    /// `inner` receives hands-free data and live ear chunks; `on_event`, chunks for the capsule. `options` are the
    /// voice ones: the live ear uses its key model.
    pub fn new(
        inner: Arc<dyn SpeechTarget>,
        options: VoiceOptions,
        connect: Connect,
        on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
        spend: Option<Arc<Spend>>,
    ) -> Arc<Ear> {
        Arc::new_cyclic(|me: &Weak<Ear>| {
            let relay = Arc::new(Relay::default());
            let target = Arc::new(LiveTarget { ear: me.clone() });
            let weak = me.clone();
            let callbacks = Callbacks {
                on_status: Arc::new(|_| {}),
                on_event: Arc::new(move |e| {
                    if let Some(ear) = weak.upgrade() {
                        ear.live_event(e);
                    }
                }),
                on_level: Arc::new(|_| {}),
            };
            // Like the key, but without waiting to know if it is a tap or the last word queue: the hands-free service
            // defines where the phrase starts and ends.
            let options = VoiceOptions { hold_after: 0.0, release_tail: 0.0, ..options };
            let input = VoiceInput::new(target, options, relay.clone(), connect, callbacks, spend);
            Ear { inner, input, relay, on_event, state: Mutex::new(State::default()) }
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A live ear connection ready before the first phrase, like the key's.
    pub fn keep_ready(&self) {
        self.input.keep_ready(|| true);
    }

    /// The hands-free microphone, which also passes what it hears to the live ear.
    pub fn audio(self: &Arc<Self>, mic: Arc<dyn AudioSource>) -> Arc<dyn AudioSource> {
        Arc::new(EarAudio { ear: Arc::downgrade(self), mic })
    }

    /// The hands-free destination: the usual one, which also starts and ends what the live ear hears.
    pub fn target(self: &Arc<Self>) -> Arc<dyn SpeechTarget> {
        Arc::new(HandsFreeTarget { ear: self.clone() })
    }

    /// The hands-free service says the phrase has just been spoken. The live ear continues until the final phrase:
    /// its last chunks may still bring the final word.
    pub fn speech_stopped(&self) {
        let mut s = self.lock();
        if s.listening.is_some() || s.starting.is_some() {
            s.stopped = true;
        }
    }

    /// Hands-free turned off: the live ear too, now.
    pub fn close(&self) {
        {
            let mut s = self.lock();
            s.closed = true;
            (s.starting, s.listening, s.heard) = (None, None, None);
            (s.recent, s.recent_bytes) = (VecDeque::new(), 0);
        }
        self.input.abort();
    }

    fn begin(&self, ticket: u64) {
        let mut s = self.lock();
        if s.closed {
            return;
        }
        (s.starting, s.stopped) = (Some(ticket), false);
    }

    /// A hands-free audio chunk, on the microphone thread.
    fn feed(&self, chunk: &[u8]) {
        let (begin, push, cancel) = {
            let mut s = self.lock();
            if s.closed {
                return;
            }
            s.recent_bytes += chunk.len();
            s.recent.push_back(chunk.to_vec());
            while s.recent_bytes as f64 > HAND_OVER_SOUND * BYTES_PER_SECOND && s.recent.len() > 1 {
                if let Some(old) = s.recent.pop_front() {
                    s.recent_bytes -= old.len();
                }
            }
            if let Some(ticket) = s.starting.take() {
                // A phrase the live ear was still hearing is dropped: the new one starts with the previous audio,
                // including this.
                let cancel = s.listening.replace(ticket).is_some();
                s.heard = None;
                (true, s.recent.iter().cloned().collect::<Vec<_>>(), cancel)
            } else if s.listening.is_some() {
                (false, vec![chunk.to_vec()], false)
            } else {
                return;
            }
        };
        if cancel {
            self.input.cancel_speaking();
        }
        if begin && self.input.start(false).is_err() {
            // No live ear this time: hands-free still has no chunks.
            self.lock().listening = None;
            return;
        }
        for chunk in push {
            self.relay.push(chunk);
        }
    }

    /// The `ticket` phrase ended: the live ear stops hearing it and yields nothing more of it.
    fn end(&self, ticket: Option<u64>) {
        let cancel = {
            let mut s = self.lock();
            if ticket.is_some() && s.starting == ticket {
                s.starting = None;
            }
            if ticket.is_none() || s.listening != ticket {
                return;
            }
            (s.listening, s.heard, s.stopped) = (None, None, false);
            true
        };
        if cancel {
            self.input.cancel_speaking();
        }
    }

    /// What the live ear heard of `ticket`, if its phrase has finished being spoken. It finishes what it hears.
    fn words_if_stopped(&self, ticket: Option<u64>) -> Option<String> {
        let words = {
            let s = self.lock();
            if ticket.is_none() || s.listening != ticket || !s.stopped {
                return None;
            }
            s.heard.clone()
        };
        self.end(ticket);
        words
    }

    fn mic_closed(&self) {
        let listening = self.lock().listening;
        self.end(listening);
        let mut s = self.lock();
        s.starting = None;
        (s.recent, s.recent_bytes) = (VecDeque::new(), 0);
    }

    /// What the live ear's voice reports: only its chunks of the phrase it hears, for the capsule.
    fn live_event(&self, e: VoiceEvent) {
        let VoiceEvent::Partial(_, ticket) = &e else { return };
        let s = self.lock();
        if s.closed || ticket.is_none() || s.listening != *ticket {
            return;
        }
        // With the lock: the final phrase, which arrives after `end`, is shown after this.
        (self.on_event)(e);
    }
}

/// The hands-free microphone, which also passes each chunk to the live ear.
struct EarAudio {
    ear: Weak<Ear>,
    mic: Arc<dyn AudioSource>,
}

impl AudioSource for EarAudio {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        let ear = self.ear.clone();
        self.mic.start(Box::new(move |chunk: Option<Vec<u8>>| {
            if let (Some(ear), Some(c)) = (ear.upgrade(), chunk.as_ref()) {
                ear.feed(c);
            }
            sink(chunk);
        }))
    }

    fn stop(&self) {
        self.mic.stop();
        if let Some(ear) = self.ear.upgrade() {
            ear.mic_closed();
        }
    }
}

/// Hands-free goes to the usual destination; additionally, each phrase starts and ends what the live ear hears.
struct HandsFreeTarget {
    ear: Arc<Ear>,
}

impl SpeechTarget for HandsFreeTarget {
    fn hold_for_speech(&self) -> Option<u64> {
        let ticket = self.ear.inner.hold_for_speech();
        if let Some(t) = ticket {
            self.ear.begin(t);
        }
        ticket
    }

    fn submit(&self, text: &str, still_speaking: bool, ticket: Option<u64>, speech_end: Option<f64>) -> bool {
        self.ear.end(ticket);
        self.ear.inner.submit(text, still_speaking, ticket, speech_end)
    }

    fn stop(&self, reason: &str, ticket: Option<u64>) {
        self.ear.end(ticket);
        self.ear.inner.stop(reason, ticket);
    }

    fn heard_nothing(&self, ticket: Option<u64>) {
        // For hands-free the phrase ended without words, but the live ear did hear them, and they may already be
        // acting: they are the phrase.
        if let Some(words) = self.ear.words_if_stopped(ticket) {
            self.ear.inner.submit(&words, false, ticket, None);
            return;
        }
        self.ear.inner.heard_nothing(ticket);
    }

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        let next = self.ear.inner.hold_again(ticket);
        // With another ticket, the live ear starts over: what it already gave was from the previous one.
        if next != ticket {
            self.ear.end(ticket);
            if let Some(t) = next {
                self.ear.begin(t);
            }
        }
        next
    }

    fn partial(&self, text: &str, ticket: Option<u64>) {
        self.ear.inner.partial(text, ticket);
    }
}

/// The destination of the live ear's voice: only its chunks count, with the hands-free phrase ticket.
struct LiveTarget {
    ear: Weak<Ear>,
}

impl SpeechTarget for LiveTarget {
    fn hold_for_speech(&self) -> Option<u64> {
        self.ear.upgrade().and_then(|ear| ear.lock().listening)
    }

    /// Its full phrase is not requested (it is cancelled): the hands-free one takes precedence.
    fn submit(&self, _text: &str, _still_speaking: bool, _ticket: Option<u64>, _speech_end: Option<f64>) -> bool {
        true
    }

    /// If the live ear misses something, hands-free still provides the phrase.
    fn stop(&self, _reason: &str, _ticket: Option<u64>) {}

    fn heard_nothing(&self, _ticket: Option<u64>) {}

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        ticket
    }

    fn partial(&self, text: &str, ticket: Option<u64>) {
        let Some(ear) = self.ear.upgrade() else { return };
        let text = text.trim();
        let mut s = ear.lock();
        if s.closed || text.is_empty() || ticket.is_none() || s.listening != ticket {
            return;
        }
        s.heard = Some(text.to_string());
        // With the lock: an `end` arriving now waits for this to finish, so nothing from the live ear passes after
        // the final phrase.
        ear.inner.partial(text, ticket);
    }
}
