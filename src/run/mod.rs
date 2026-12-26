//! A running session: capture, brain, input watcher, real input, and voice. Port of `LiveBrainRun` from OVC (MIT,
//! commit f343f64), with no system-specific code: each system puts its pieces in `Parts`.

pub mod bridge;
pub mod hold;
pub mod hud;
pub mod watch;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;

use crate::core::brain::{Brain, BrainOptions, Sent};
use crate::core::clock::now_ms;
use crate::core::desktop::Desktop;
use crate::core::event::Event;
use crate::core::gate::{Gate, InputAction, InputSink};
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::model::{Model, ModelError};
use crate::core::rejection::Rejection;
use crate::core::screen::FrameSource;
use crate::core::talk::TalkGesture;
use crate::openai::ear::Ear;
use crate::openai::spend::Spend;
use crate::openai::voice::{AudioSource, Callbacks, Connect, SpeechTarget, VoiceInput, VoiceOptions, VoiceStatus};
use bridge::{Bridge, HeldSpeech};
use hold::{HoldToTalk, MayListen, Notify, TalkKeyEvent};

/// What is needed for voice. Without a key there is no voice: only typing.
#[derive(Clone)]
pub struct VoiceParts {
    pub options: VoiceOptions,
    pub audio: Arc<dyn AudioSource>,
    pub connect: Connect,
    pub callbacks: Callbacks,
    pub spend: Option<Arc<Spend>>,
    pub may_listen: MayListen,
    pub notify: Notify,
}

pub struct Parts {
    pub options: BrainOptions,
    pub model: Arc<dyn Model>,
    pub frames: Arc<dyn FrameSource>,
    pub desktop: Arc<dyn Desktop>,
    pub sink: Arc<dyn InputSink>,
    pub gate: Arc<Gate>,
    pub lessons: Arc<Lessons>,
    /// Recipes and app data.
    pub memory: Arc<Memory>,
    /// The marks on the screen: the system applies its layer.
    pub marks: Arc<crate::core::marks::Board>,
    pub log: Log,
    pub on_event: Arc<dyn Fn(Event) + Send + Sync>,
    pub voice: Option<VoiceParts>,
}

/// Hands-free.
#[derive(Default)]
struct Hands {
    voice: Option<Arc<VoiceInput>>,
    /// The last startup or shutdown. A startup that finds a newer one yields.
    request: u64,
    /// Shutdown, with phrases still in flight. It waits until they finish so they arrive.
    finishing: Vec<Arc<VoiceInput>>,
    /// Closes each removed microphone in order and waits for what they still deliver.
    closing: Option<JoinHandle<()>>,
    /// The live ear of each hands-free microphone: it closes when its microphone is fully done.
    ears: Vec<(Arc<VoiceInput>, Arc<Ear>)>,
}

/// What becomes of what was being said to hands-free when it closes.
#[derive(Clone, Copy, PartialEq)]
enum Closing {
    /// It ends there, and is delivered.
    Finishing,
    /// It has no end, and is not. What they had finished saying is.
    CutOff,
    /// Nothing said counts from here, and every microphone closes right away.
    Dropping,
}

impl Hands {
    fn ear_of(&mut self, input: &Arc<VoiceInput>) -> Option<Arc<Ear>> {
        let i = self.ears.iter().position(|(v, _)| Arc::ptr_eq(v, input))?;
        Some(self.ears.remove(i).1)
    }
}

/// The voice in use: what it is made of, and the talk key that listens with it.
#[derive(Clone)]
struct Voice {
    parts: VoiceParts,
    hold: Arc<HoldToTalk>,
}

impl Voice {
    fn start(parts: VoiceParts, bridge: &Arc<Bridge>, log: &Log) -> Voice {
        let speech = Arc::new(HeldSpeech::new(bridge.clone(), log.clone()));
        let notify = parts.notify.clone();
        let key_status =
            Callbacks { on_status: Arc::new(move |status| notify(TalkKeyEvent::Voice(status))), ..parts.callbacks.clone() };
        let v = parts.clone();
        let input = VoiceInput::new(speech.clone(), v.options, v.audio, v.connect, key_status, v.spend);
        let hold = HoldToTalk::new(input, speech, v.may_listen, log.clone(), v.notify);
        let weak = Arc::downgrade(&hold);
        bridge.set_talk(Some(Arc::new(move |gesture| {
            if let Some(hold) = weak.upgrade() {
                hold.take(gesture);
            }
        })));
        Voice { parts, hold }
    }
}

/// The input of the app, which gives way to the hand of the user. While they talk they can go round something with the mouse, and
/// what is clicked for them then waits until it is still, as it waits for a key that they hold down.
struct GivesWay {
    sink: Arc<dyn InputSink>,
    marks: Arc<crate::core::marks::Board>,
}

impl InputSink for GivesWay {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        use InputAction::{Click, DragDown, DragMove, DragUp, Move, RightClick, Scroll};
        if let Click(to, _) | RightClick(to) | Move(to) | DragDown(to) | DragMove(to) | DragUp(to) | Scroll(to, _) = action {
            self.marks.takes_pointer(*to);
        }
        self.sink.perform(action)
    }

    fn check_listening(&self) -> Result<(), Rejection> {
        self.sink.check_listening()
    }

    fn keys_held(&self) -> bool {
        self.sink.keys_held() || self.marks.is_pointing(now_ms())
    }

    fn unwritten(&self) -> Option<usize> {
        self.sink.unwritten()
    }
}

pub struct Run {
    me: Weak<Run>,
    brain: Brain,
    pub bridge: Arc<Bridge>,
    pub marks: Arc<crate::core::marks::Board>,
    frames: Arc<dyn FrameSource>,
    log: Log,
    /// It can change, or go away, while the app runs.
    voice: Mutex<Option<Voice>>,
    hands: Mutex<Hands>,
    closed: AtomicBool,
    /// Typed words still waiting for the keyboard to return to the user's app.
    sending: AtomicUsize,
}

impl Run {
    /// Starts the brain and, with voice, the talk key. The system input watcher calls `bridge`.
    pub fn start(parts: Parts) -> Arc<Run> {
        let on_event = parts.on_event.clone();
        let frames = parts.frames.clone();
        let marks = parts.marks.clone();
        crate::core::glue::start(&marks, frames.clone());
        parts.gate.tell(parts.sink.clone());
        let brain = Brain::new(
            parts.options,
            parts.model,
            parts.frames,
            parts.desktop,
            Arc::new(GivesWay { sink: parts.sink, marks: marks.clone() }),
            parts.gate.clone(),
            parts.lessons,
            parts.memory,
            parts.marks,
            parts.log.clone(),
            move |e| on_event(e),
        );
        let bridge = Arc::new(Bridge::new(parts.gate, Arc::downgrade(&brain.inner)));
        brain.start();
        let voice = parts.voice.map(|v| Voice::start(v, &bridge, &parts.log));
        Arc::new_cyclic(|me| Run {
            me: me.clone(),
            brain,
            bridge,
            marks,
            frames,
            log: parts.log,
            voice: Mutex::new(voice),
            hands: Mutex::new(Hands::default()),
            closed: AtomicBool::new(false),
            sending: AtomicUsize::new(0),
        })
    }

    fn hands(&self) -> MutexGuard<'_, Hands> {
        self.hands.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn voice(&self) -> MutexGuard<'_, Option<Voice>> {
        self.voice.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hold(&self) -> Option<Arc<HoldToTalk>> {
        self.voice().as_ref().map(|v| v.hold.clone())
    }

    /// Whether the user has where to press the talk key now.
    pub fn set_at_hand(&self, is: bool) {
        if let Some(hold) = self.hold() {
            hold.set_at_hand(is);
        }
    }

    pub fn has_voice(&self) -> bool {
        self.voice().is_some()
    }

    /// Changes the voice: other languages, another key or, with None, no voice at all: from here the talk key and
    /// hands-free do nothing. What was being said ends. On return, the microphones of the old one are closed.
    pub fn set_voice(&self, parts: Option<VoiceParts>) {
        self.bridge.set_talk(None);
        let old = self.voice().take();
        if let Some(old) = &old {
            // The key first: closed, it opens nothing when hands-free gives it the microphone back.
            old.hold.close();
        }
        self.close_voice(Closing::Dropping);
        let closing = self.hands().closing.take();
        if let Some(closing) = closing {
            let _ = closing.join();
        }
        if old.is_some() {
            self.bridge.release_speech();
        }
        if let Some(parts) = parts
            && !self.closed.load(Ordering::SeqCst)
        {
            let new = Voice::start(parts, &self.bridge, &self.log);
            *self.voice() = Some(new);
        }
    }

    /// On hold the screen is not captured, not even for the seconds that a capture stays open by itself.
    pub fn hold_capture(&self, on: bool) {
        self.frames.hold(on);
    }

    pub fn is_task_open(&self) -> bool {
        self.brain.is_task_open()
    }

    pub fn can_continue(&self) -> bool {
        self.brain.can_continue()
    }

    /// How many tasks wait to be learned from, and whether it is learning from some now.
    pub fn learning(&self) -> (usize, bool) {
        self.brain.reflection_state()
    }

    /// Typed words. What was said before is voided by its ticket, even if its end arrives later; what was running for
    /// this, and a stop or a takeover from now on, also drops these words.
    pub fn submit(self: &Arc<Self>, text: &str) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let sent_at = now_ms();
        let ticket = self.brain.hold_for_typing();
        self.sending.fetch_add(1, Ordering::SeqCst);
        let (run, text) = (self.clone(), text.to_string());
        let _ = std::thread::Builder::new().name("typed".into()).spawn(move || {
            // The first look must see the app the user names, with the keyboard already back in it.
            let start = now_ms();
            let ready = run.brain.wait_for_focus(start, ticket);
            run.sending.fetch_sub(1, Ordering::SeqCst);
            let sent = Sent { at: sent_at, wait_ms: now_ms() - sent_at, focus_ready: ready };
            if run.closed.load(Ordering::SeqCst) {
                return run.brain.log_dropped(Some(sent), Rejection::Cancelled);
            }
            match run.brain.gate.advance_from(ticket, false, false, true) {
                Some(next) => run.brain.hear(&text, Some(next), Some(sent), None),
                // The newest typed words speak for themselves; a stop must be shown.
                None if run.brain.gate.was_stopped_since(ticket) => run.brain.report_dropped(run.bridge.last_stop(), Some(sent)),
                // The user pressed the key right after Send and is already talking: both count.
                None => run.brain.hear_earlier(&text, ticket, Some(sent), None),
            }
        });
    }

    pub fn stop(&self) {
        self.end(Rejection::Cancelled);
    }

    /// Requests to the model per task at most, starting from the next task; 0 is unlimited.
    pub fn set_max_turns(&self, turns: usize) {
        self.brain.set_max_turns(turns);
    }

    pub fn max_turns(&self) -> usize {
        self.brain.max_turns()
    }

    pub fn open_connection(&self) {
        if !self.closed.load(Ordering::SeqCst) {
            self.brain.open_connection();
        }
    }

    pub fn pause_for_typing(&self) {
        if self.brain.is_task_open() {
            self.end(Rejection::Typing);
        }
    }

    /// Nothing goes on from here: no microphone stays open, and neither the open task nor the words on their way continue.
    /// With a reason that is a pause, the task can go on later.
    pub fn interrupt(&self, reason: Rejection) {
        self.bridge.talk(TalkGesture::Cancelled);
        self.close_voice(Closing::Dropping);
        self.end(reason);
    }

    /// The recently sent words keep the task paused on their own.
    pub fn continue_task(&self) {
        if !self.closed.load(Ordering::SeqCst) && self.sending.load(Ordering::SeqCst) == 0 {
            self.brain.continue_task();
        }
    }

    fn end(&self, reason: Rejection) {
        self.bridge.note(reason);
        self.brain.stop_task(reason, true, None);
    }

    pub fn is_hands_free(&self) -> bool {
        self.hands().voice.is_some()
    }

    /// Starts hands-free in its own thread: any previous microphone is closed first, and nothing said counts until
    /// the new one is open. `request` is what `stop_voice` has returned: if something stops the voice after that, or
    /// starts it again, this one opens nothing. `on_status` receives the state of its microphone.
    pub fn start_voice(self: &Arc<Self>, request: u64, on_status: Arc<dyn Fn(VoiceStatus) + Send + Sync>) -> Result<(), ModelError> {
        let Some(Voice { parts, hold }) = self.voice().clone() else {
            return Err(ModelError::new("missing_key", "Voice needs an OpenAI API key."));
        };
        hold.hand_over(request);
        let closing = {
            let mut hands = self.hands();
            // Of a newer one, that one waits for it.
            if request == hands.request { hands.closing.take() } else { None }
        };
        if let Some(closing) = closing {
            let _ = closing.join();
        }
        if request != self.hands().request || self.closed.load(Ordering::SeqCst) {
            // The close may have arrived before the talk key sent it.
            hold.hands_free_ended(request);
            return Err(ModelError::new("cancelled", ""));
        }
        self.bridge.set_hearing(true);
        // Live words also in hands-free: a live ear with the talk key's model, which listens only while the service
        // says speech is happening.
        let ear = Ear::new(self.bridge.clone(), parts.options.clone(), parts.connect.clone(), parts.callbacks.on_event.clone(), parts.spend.clone());
        // With `live_ear = no`, the live ear does not connect or hear anything: hands-free is as it was before the
        // live ear.
        let hearing = parts.options.ear;
        if hearing {
            ear.keep_ready();
        }
        let (weak, key, stopped) = (Arc::downgrade(self), hold.clone(), ear.clone());
        let callbacks = Callbacks {
            on_status: Arc::new(move |status| {
                if status == VoiceStatus::Transcribing {
                    stopped.speech_stopped();
                }
                if status == VoiceStatus::Failed {
                    key.hands_free_ended(request);
                    // It finished, so a start or close afterwards must not treat it as a microphone mid-sentence.
                    // Note: this is inside the voice engine lock, and `close_voice` takes the two in reverse.
                    if let Some(run) = weak.upgrade() {
                        let _ = std::thread::Builder::new().name("voice-failure".into()).spawn(move || {
                            let failed = {
                                let mut hands = run.hands();
                                if hands.request == request { hands.voice.take() } else { None }
                            };
                            if let Some(input) = failed {
                                run.close_ear(&input);
                            }
                        });
                    }
                }
                on_status(status);
            }),
            ..parts.callbacks.clone()
        };
        let (target, audio): (Arc<dyn SpeechTarget>, _) =
            if hearing { (ear.target(), ear.audio(parts.audio)) } else { (self.bridge.clone(), parts.audio) };
        let input = VoiceInput::new(target, parts.options, audio, parts.connect, callbacks, parts.spend);
        if !self.put_in_place(request, &input, &ear) {
            ear.close();
            hold.hands_free_ended(request);
            return Err(ModelError::new("cancelled", ""));
        }
        if let Err(e) = input.start(true) {
            // What is in place now can be a newer one.
            self.hands().voice.take_if(|v| Arc::ptr_eq(v, &input));
            hold.hands_free_ended(request);
            self.close_ear(&input);
            return Err(e);
        }
        if request != self.hands().request {
            // It closed while opening; the close may have arrived before there was anything to close.
            input.abort();
            self.close_ear(&input);
            return Err(ModelError::new("cancelled", ""));
        }
        Ok(())
    }

    /// From here on, whoever turns hands-free off finds this one and closes it. False if its turn has passed, because it was
    /// turned off or on again meanwhile: in the place of a newer one, it would leave that one open for ever.
    fn put_in_place(&self, request: u64, input: &Arc<VoiceInput>, ear: &Arc<Ear>) -> bool {
        let mut hands = self.hands();
        let is_its_turn = request == hands.request;
        if is_its_turn {
            hands.voice = Some(input.clone());
            hands.ears.push((input.clone(), ear.clone()));
        }
        is_its_turn
    }

    /// The live ear of a hands-free microphone that already finished. Outside the hands-free lock: closing it
    /// notifies from inside its engine.
    fn close_ear(&self, input: &Arc<VoiceInput>) {
        let ear = self.hands().ear_of(input);
        if let Some(ear) = ear {
            ear.close();
        }
    }

    /// Turning off hands-free closes its microphone immediately. A phrase said before, or one currently being said,
    /// is delivered as usual; nothing said after is heard. It returns what `start_voice` needs to open another one.
    pub fn stop_voice(&self) -> u64 {
        self.close_voice(Closing::Finishing)
    }

    /// The microphone of hands-free has been taken away, and nobody has turned it off. A phrase said before is delivered as usual, but not one currently
    /// being said.
    pub fn lose_voice(&self) {
        self.close_voice(Closing::CutOff);
    }

    /// Nobody waits here for the microphone to close: one that is still opening can take seconds.
    fn close_voice(&self, how: Closing) -> u64 {
        let finishing = how != Closing::Dropping;
        if !finishing {
            self.bridge.set_hearing(false);
        }
        let mut hands = self.hands();
        let request = hands.request;
        hands.request += 1;
        let input = hands.voice.take();
        let turned_off = if finishing { vec![] } else { hands.finishing.clone() };
        if input.is_none() && turned_off.is_empty() {
            drop(hands);
            if let Some(hold) = self.hold() {
                hold.hands_free_ended(request);
            }
            return request + 1;
        }
        if finishing {
            hands.finishing.extend(input.clone());
        }
        // The new thread is stored under the same lock, so closes happen in order.
        let earlier = hands.closing.take();
        let hold = self.hold();
        let me = self.me.clone();
        hands.closing = std::thread::Builder::new()
            .name("voice-close".into())
            .spawn(move || {
                // The one of before waits for what these were still delivering.
                turned_off.iter().for_each(|other| other.abort());
                if let Some(earlier) = earlier {
                    let _ = earlier.join();
                }
                match (&input, how) {
                    (None, _) => {}
                    (Some(input), Closing::Finishing) => input.finish_for_good(),
                    (Some(input), Closing::Dropping) => input.abort(),
                    (Some(input), Closing::CutOff) => {
                        if let (Some(ticket), Some(run)) = (input.cut_off(), me.upgrade()) {
                            run.bridge.cut_off(ticket);
                        }
                    }
                }
                // The talk key may have the microphone back before the last transcription arrives.
                if let Some(hold) = hold {
                    hold.hands_free_ended(request);
                }
                let Some(input) = input else { return };
                input.until_over();
                if let Some(run) = me.upgrade() {
                    run.hands().finishing.retain(|v| !Arc::ptr_eq(v, &input));
                    run.close_ear(&input);
                }
            })
            .ok();
        request + 1
    }

    pub fn shutdown(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.brain.shutdown();
        self.set_voice(None);
        self.log.write("session_ended", serde_json::json!({}));
    }
}

#[cfg(test)]
pub(crate) mod tests;
