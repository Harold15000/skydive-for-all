//! Talk key: the microphone is open only while held. If available, a transcription connection is ready in the
//! meantime, unless hands-free has its own. Port of `HoldToTalk` from OVC (MIT, commit f343f64). Input is held in the
//! watcher thread; the microphone opens in its own thread, so it works even while the interface is busy.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::json;

use super::bridge::HeldSpeech;
use crate::core::clock::now_ms;
use crate::core::log::Log;
use crate::core::model::ModelError;
use crate::core::talk::TalkGesture;
use crate::openai::voice::{VoiceInput, VoiceStatus};

/// What the talk key means for the app.
#[derive(Clone, Debug, PartialEq)]
pub enum TalkKeyEvent {
    /// From the microphone that is open while the key is held.
    Voice(VoiceStatus),
    ToggleHandsFree,
    /// The user held the key, but the microphone is unavailable.
    NeedsMicrophone,
    Failed(ModelError),
}

pub type Notify = Arc<dyn Fn(TalkKeyEvent) + Send + Sync>;
pub type MayListen = Arc<dyn Fn() -> bool + Send + Sync>;

enum Work {
    Gesture(TalkGesture, f64, Option<u64>),
    HandOver(mpsc::Sender<()>),
    KeepReady,
    Rest,
}

pub struct HoldToTalk {
    input: Arc<VoiceInput>,
    speech: Arc<HeldSpeech>,
    may_listen: MayListen,
    log: Log,
    notify: Notify,
    queue: Mutex<Option<mpsc::Sender<Work>>>,
    /// The request that enabled hands-free. Its microphone hears everything, so the key does not open another.
    hands_free: Mutex<Option<u64>>,
    /// The user can press it now. If not, no connection waits for them.
    is_at_hand: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl HoldToTalk {
    pub fn new(input: Arc<VoiceInput>, speech: Arc<HeldSpeech>, may_listen: MayListen, log: Log, notify: Notify) -> Arc<HoldToTalk> {
        let (tx, rx) = mpsc::channel::<Work>();
        let hold = Arc::new(HoldToTalk {
            input,
            speech,
            may_listen,
            log,
            notify,
            queue: Mutex::new(Some(tx.clone())),
            hands_free: Mutex::new(None),
            is_at_hand: AtomicBool::new(true),
            worker: Mutex::new(None),
        });
        let weak = Arc::downgrade(&hold);
        let input = hold.input.clone();
        let worker = std::thread::Builder::new()
            .name("talk-key".into())
            .spawn(move || {
                let mut is_open = false;
                while let Ok(work) = rx.recv() {
                    match work {
                        Work::Gesture(gesture, at, ticket) => {
                            let Some(me) = weak.upgrade() else { return };
                            is_open = me.handle(gesture, at, ticket, is_open);
                        }
                        Work::HandOver(done) => {
                            input.retire();
                            is_open = false;
                            let _ = done.send(());
                        }
                        Work::KeepReady => {
                            let Some(me) = weak.upgrade() else { return };
                            if !me.is_hands_free() && me.is_at_hand.load(Ordering::SeqCst) {
                                let may = me.may_listen.clone();
                                input.keep_ready(move || may());
                            }
                        }
                        Work::Rest => {
                            input.retire();
                            is_open = false;
                        }
                    }
                }
            })
            .expect("talk key thread");
        *hold.worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(worker);
        let _ = tx.send(Work::KeepReady);
        hold
    }

    fn send(&self, work: Work) -> bool {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|q| q.send(work).is_ok())
    }

    /// From the watcher thread. Nothing goes to the desktop from here, no matter how long the microphone takes.
    pub fn take(&self, gesture: TalkGesture) {
        let ticket = if gesture == TalkGesture::Pressed && !self.is_hands_free() { self.speech.hold() } else { None };
        self.send(Work::Gesture(gesture, now_ms(), ticket));
    }

    /// From here the key opens nothing. It returns when the microphone it had is closed, in order with previous
    /// presses. A phrase already released is still delivered.
    pub fn hand_over(&self, request: u64) {
        {
            let mut hands_free = self.hands_free.lock().unwrap_or_else(|e| e.into_inner());
            if hands_free.is_none_or(|current| request > current) {
                *hands_free = Some(request);
            }
        }
        let (done, wait) = mpsc::channel();
        if self.send(Work::HandOver(done)) {
            let _ = wait.recv();
        }
    }

    /// Its microphone is closed.
    pub fn hands_free_ended(&self, request: u64) {
        let ended = {
            let mut hands_free = self.hands_free.lock().unwrap_or_else(|e| e.into_inner());
            if *hands_free != Some(request) {
                false
            } else {
                *hands_free = None;
                true
            }
        };
        if ended {
            self.send(Work::KeepReady);
        }
    }

    /// Whether the user has where to press it: in a phone, only while the app is in front. A phrase already released is still delivered.
    pub fn set_at_hand(&self, is: bool) {
        self.is_at_hand.store(is, Ordering::SeqCst);
        self.send(if is { Work::KeepReady } else { Work::Rest });
    }

    fn is_hands_free(&self) -> bool {
        self.hands_free.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Returns whether the microphone is open for the key.
    fn handle(&self, gesture: TalkGesture, at: f64, ticket: Option<u64>, is_open: bool) -> bool {
        match gesture {
            TalkGesture::Pressed => {
                let Some(ticket) = ticket else { return false };
                if self.is_hands_free() || !(self.may_listen)() {
                    self.speech.heard_nothing_now(Some(ticket));
                    return false;
                }
                self.log.write_at("talk_pressed", at, json!({}));
                self.speech.prepare(ticket);
                let started = self.input.start(false);
                // A press that did not become a phrase.
                self.speech.release_prepared();
                if let Err(e) = started {
                    // That there is nothing left to spend is told when the key is let go. In a phone nobody presses it for anything else.
                    if self.input.may_spend().is_ok() || crate::phone::is_here() {
                        (self.notify)(TalkKeyEvent::Failed(e));
                    }
                    return false;
                }
                // Hands-free was enabled while this microphone was opening.
                if !self.is_hands_free() {
                    return true;
                }
                self.input.cancel_speaking();
            }
            TalkGesture::Released => {
                if is_open {
                    self.log.write_at("talk_released", at, json!({}));
                    self.input.finish();
                } else if !self.is_hands_free() {
                    // Only a real press asks: the key is also part of standard shortcuts.
                    if !(self.may_listen)() {
                        (self.notify)(TalkKeyEvent::NeedsMicrophone);
                    } else if let Err(e) = self.input.may_spend() {
                        (self.notify)(TalkKeyEvent::Failed(e));
                    }
                }
            }
            TalkGesture::Tapped | TalkGesture::DoubleTapped | TalkGesture::Cancelled => {
                if is_open {
                    self.log.write_at("talk_cancelled", at, json!({}));
                    self.input.cancel_speaking();
                }
                if gesture == TalkGesture::DoubleTapped {
                    (self.notify)(TalkKeyEvent::ToggleHandsFree);
                }
            }
        }
        false
    }

    pub fn close(&self) {
        // Presses that are still waiting open nothing.
        *self.hands_free.lock().unwrap_or_else(|e| e.into_inner()) = Some(u64::MAX);
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(worker) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = worker.join();
        }
        self.input.abort();
    }
}
