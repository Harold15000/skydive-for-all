//! Voice against a fake transcriber: no microphone, no network, no cost.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::*;
use crate::openai::fake::Fake;
use crate::openai::fake_voice::{self, Mic, transcriber};
use crate::run::tests::until;

#[derive(Default)]
struct Recorder {
    log: Mutex<Vec<String>>,
    next: AtomicU64,
    /// Also logs the fragments (live ear tests).
    partials: std::sync::atomic::AtomicBool,
}

impl Recorder {
    fn lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn wait_for(&self, prefix: &str) -> String {
        for _ in 0..300 {
            if let Some(line) = self.lines().into_iter().find(|l| l.starts_with(prefix)) {
                return line;
            }
            sleep_ms(10.0);
        }
        panic!("“{prefix}” did not arrive: {:?}", self.lines());
    }
}

impl SpeechTarget for Recorder {
    fn hold_for_speech(&self) -> Option<u64> {
        let ticket = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        self.log.lock().unwrap().push(format!("hold {ticket}"));
        Some(ticket)
    }

    fn submit(&self, text: &str, still_speaking: bool, ticket: Option<u64>, speech_end: Option<f64>) -> bool {
        let end = if speech_end.is_some() { "with_end" } else { "without_end" };
        self.log.lock().unwrap().push(format!("submit {text} | {still_speaking} {ticket:?} {end}"));
        true
    }

    fn stop(&self, reason: &str, ticket: Option<u64>) {
        self.log.lock().unwrap().push(format!("stop {reason} {ticket:?}"));
    }

    fn heard_nothing(&self, ticket: Option<u64>) {
        self.log.lock().unwrap().push(format!("nothing {ticket:?}"));
    }

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        self.log.lock().unwrap().push(format!("again {ticket:?}"));
        ticket
    }

    fn partial(&self, text: &str, ticket: Option<u64>) {
        if self.partials.load(Ordering::SeqCst) {
            self.log.lock().unwrap().push(format!("partial {text} {ticket:?}"));
        }
    }
}

/// Hands-free with its live ear: one transcriber for each.
struct EarSetup {
    hands: Arc<VoiceInput>,
    ear: Arc<crate::openai::ear::Ear>,
    target: Arc<Recorder>,
    mic: Arc<Mic>,
    /// What reaches the capsule: hands-free events and live ear fragments.
    events: Arc<Mutex<Vec<VoiceEvent>>>,
    live_sent: Arc<Mutex<Vec<Value>>>,
    /// What the live ear spends, apart from hands-free.
    ear_spend: Arc<Spend>,
    _fakes: (Fake, Fake),
}

impl EarSetup {
    fn new(finals: &[&str], live: &[&str]) -> EarSetup {
        let (hands_fake, _) = transcriber(finals, true);
        let (live_fake, live_sent) = fake_voice::live_transcriber(live);
        let target = Arc::new(Recorder::default());
        target.partials.store(true, Ordering::SeqCst);
        let mic = Arc::new(Mic::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync> = Arc::new(move |e| seen.lock().unwrap().push(e));
        let spend = Arc::new(Spend::in_memory(0.0));
        let ear_spend = Arc::new(Spend::in_memory(0.0));
        let ear = crate::openai::ear::Ear::new(
            target.clone(),
            VoiceOptions::default(),
            fake_voice::connect(&live_fake),
            on_event.clone(),
            Some(ear_spend.clone()),
        );
        let stopped = ear.clone();
        let callbacks = Callbacks {
            on_status: Arc::new(move |status| {
                if status == VoiceStatus::Transcribing {
                    stopped.speech_stopped();
                }
            }),
            on_event,
            on_level: Arc::new(|_| {}),
        };
        let hands = VoiceInput::new(
            ear.target(),
            VoiceOptions::default(),
            ear.audio(mic.clone()),
            fake_voice::connect(&hands_fake),
            callbacks,
            Some(spend),
        );
        EarSetup { hands, ear, target, mic, events, live_sent, ear_spend, _fakes: (hands_fake, live_fake) }
    }

    fn start(&self) {
        self.ear.keep_ready();
        self.hands.start(true).unwrap();
        for _ in 0..300 {
            if self.events.lock().unwrap().iter().filter(|e| **e == VoiceEvent::Connected).count() >= 1 {
                break;
            }
            sleep_ms(10.0);
        }
        // The live ear connection, ready.
        sleep_ms(100.0);
    }

    fn live_kinds(&self) -> Vec<String> {
        self.live_sent.lock().unwrap().iter().map(|b| b["type"].as_str().unwrap_or("").to_string()).collect()
    }

    fn close(&self) {
        self.hands.finish();
        self.hands.until_over();
        self.ear.close();
    }
}

#[test]
fn hands_free_hears_the_words_while_they_are_said() {
    let s = EarSetup::new(&["abre la calculadora"], &["abre la calculadora"]);
    s.start();
    s.mic.speak(0.6, true);
    // While speaking, live ear words already arrive, with the hands-free phrase ticket.
    let first = s.target.wait_for("partial");
    assert!(first.starts_with("partial abre") && first.ends_with("Some(1)"), "{first}");
    assert!(!s.target.lines().iter().any(|l| l.starts_with("submit")));
    assert!(s.events.lock().unwrap().iter().any(|e| matches!(e, VoiceEvent::Partial(t, Some(1)) if t.starts_with("abre"))));
    s.mic.speak(0.1, false);
    assert_eq!(s.target.wait_for("submit"), "submit abre la calculadora | false Some(1) with_end");
    // Its full phrase is not requested: it is left, and nothing from it arrives after the hands-free one.
    for _ in 0..100 {
        if s.live_kinds().iter().any(|k| k == "input_audio_buffer.clear") {
            break;
        }
        sleep_ms(10.0);
    }
    let kinds = s.live_kinds();
    assert_eq!(kinds.first().map(String::as_str), Some("session.update"));
    assert!(kinds.iter().any(|k| k == "input_audio_buffer.clear"), "{kinds:?}");
    assert!(!kinds.iter().any(|k| k == "input_audio_buffer.commit"), "{kinds:?}");
    // What it heard was sent and transcribed even if its phrase is left: it is logged, estimated by seconds.
    assert!(s.ear_spend.total() > 0.0);
    let session = &s.live_sent.lock().unwrap()[0];
    assert_eq!(session["session"]["audio"]["input"]["transcription"]["model"], "gpt-live-transcribe");
    let lines = s.target.lines();
    let submitted = lines.iter().position(|l| l.starts_with("submit")).unwrap();
    sleep_ms(150.0);
    assert!(
        !s.target.lines()[submitted + 1..].iter().any(|l| l.starts_with("partial") && l.ends_with("Some(1)")),
        "{:?}",
        s.target.lines()
    );
    // The next phrase is heard live again, with its ticket.
    s.mic.speak(0.6, true);
    s.mic.speak(0.1, false);
    s.target.wait_for("hold 2");
    s.close();
}

#[test]
fn if_hands_free_hears_no_words_the_live_ones_are_the_sentence() {
    // Hands-free transcribes nothing; the live ear did hear words, which may already act.
    let s = EarSetup::new(&[""], &["pon música"]);
    s.start();
    s.mic.speak(0.6, true);
    s.target.wait_for("partial pon");
    s.mic.speak(0.1, false);
    let submit = s.target.wait_for("submit");
    assert!(submit.starts_with("submit pon") && submit.contains("Some(1)"), "{submit}");
    assert!(!s.target.lines().iter().any(|l| l.starts_with("nothing")));
    s.close();
}

struct Setup {
    input: Arc<VoiceInput>,
    target: Arc<Recorder>,
    mic: Arc<Mic>,
    events: Arc<Mutex<Vec<VoiceEvent>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    spend: Arc<Spend>,
    _fake: Fake,
}

impl Setup {
    fn new(texts: &[&str], finals: bool, options: VoiceOptions) -> Setup {
        let (fake, sent) = transcriber(texts, finals);
        let connect = fake_voice::connect(&fake);
        let target = Arc::new(Recorder::default());
        let mic = Arc::new(Mic::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let callbacks = Callbacks {
            on_status: Arc::new(|_| {}),
            on_event: Arc::new(move |e| seen.lock().unwrap().push(e)),
            on_level: Arc::new(|_| {}),
        };
        let spend = Arc::new(Spend::in_memory(0.0));
        let input = VoiceInput::new(target.clone(), options, mic.clone(), connect, callbacks, Some(spend.clone()));
        Setup { input, target, mic, events, sent, spend, _fake: fake }
    }

    fn wait_event(&self, wanted: impl Fn(&VoiceEvent) -> bool) -> VoiceEvent {
        for _ in 0..300 {
            if let Some(e) = self.events.lock().unwrap().iter().find(|e| wanted(e)) {
                return e.clone();
            }
            sleep_ms(10.0);
        }
        panic!("the event did not arrive: {:?}", self.events.lock().unwrap());
    }

    fn kinds(&self) -> Vec<String> {
        self.sent.lock().unwrap().iter().map(|b| b["type"].as_str().unwrap_or("").to_string()).collect()
    }
}

#[test]
fn hold_to_talk_delivers_the_sentence() {
    let s = Setup::new(&["abre la calculadora"], true, VoiceOptions::default());
    s.input.keep_ready(|| true);
    s.wait_event(|e| *e == VoiceEvent::Connected);
    s.input.start(false).unwrap();
    assert_eq!(s.target.lines(), ["hold 1"]);
    s.mic.speak(0.4, true);
    s.input.finish();
    let line = s.target.wait_for("submit");
    assert_eq!(line, "submit abre la calculadora | false Some(1) with_end");
    assert!(matches!(s.wait_event(|e| matches!(e, VoiceEvent::Final(..))), VoiceEvent::Final(t, true) if t == "abre la calculadora"));
    assert!(s.events.lock().unwrap().iter().any(|e| matches!(e, VoiceEvent::Partial(t, Some(1)) if t == "abre")));
    let kinds = s.kinds();
    assert_eq!(kinds.first().map(String::as_str), Some("session.update"));
    assert_eq!(kinds.last().map(String::as_str), Some("input_audio_buffer.commit"));
    assert!(kinds.iter().filter(|k| *k == "input_audio_buffer.append").count() >= 15);
    let session = s.sent.lock().unwrap()[0].clone();
    let transcription = &session["session"]["audio"]["input"]["transcription"];
    assert_eq!(transcription["model"], "gpt-live-transcribe");
    assert_eq!(transcription["delay"], "low");
    assert!(session["session"]["audio"]["input"]["turn_detection"].is_null());
    assert!(s.spend.total() > 0.0);
    // The connection remains ready for the next press.
    s.input.start(false).unwrap();
    assert_eq!(s.target.lines().last().map(String::as_str), Some("hold 2"));
    s.input.abort();
}

#[test]
fn a_tap_sends_nothing() {
    // Far longer than the tap, also on a busy machine.
    let s = Setup::new(&["no"], true, VoiceOptions { hold_after: 5_000.0, ..VoiceOptions::default() });
    s.input.keep_ready(|| true);
    s.wait_event(|e| *e == VoiceEvent::Connected);
    s.input.start(false).unwrap();
    s.mic.speak(0.06, true);
    s.input.cancel_speaking();
    s.target.wait_for("nothing");
    sleep_ms(100.0);
    assert_eq!(s.target.lines(), ["hold 1", "nothing Some(1)"]);
    assert_eq!(s.kinds(), ["session.update"]);
    s.input.abort();
    assert_eq!(s.spend.total(), 0.0);
}

/// Putting the app on hold cuts what the user is saying, or waiting for.
#[test]
fn what_is_cut_half_way_is_counted() {
    for (released, last) in [(false, "input_audio_buffer.append"), (true, "input_audio_buffer.commit")] {
        let s = Setup::new(&["perdida"], false, VoiceOptions::default());
        s.input.keep_ready(|| true);
        s.wait_event(|e| *e == VoiceEvent::Connected);
        s.input.start(false).unwrap();
        s.mic.speak(0.4, true);
        if released {
            s.input.finish();
        }
        assert!(until(|| s.kinds().iter().any(|k| k == last)));
        assert_eq!(s.spend.total(), 0.0);
        s.input.abort();
        assert!(s.spend.total() > 0.0, "released: {released}");
    }
}

/// Hands-free can be turned off when its microphone is still about to open.
#[test]
fn what_ends_before_it_opens_does_not_open() {
    let s = Setup::new(&["una"], true, VoiceOptions::default());
    s.input.finish_for_good();
    s.input.until_over();
    assert_eq!(s.input.start(true).unwrap_err().code, "cancelled");
    assert_eq!(s.mic.opened.load(Ordering::SeqCst), 0);
}

#[test]
fn hands_free_hears_each_sentence() {
    let s = Setup::new(&["pon un vídeo", "más alto"], true, VoiceOptions::default());
    s.input.start(true).unwrap();
    s.wait_event(|e| *e == VoiceEvent::Connected);
    let session = s.sent.lock().unwrap()[0].clone();
    assert_eq!(session["session"]["audio"]["input"]["turn_detection"]["type"], "semantic_vad");
    assert_eq!(session["session"]["audio"]["input"]["transcription"]["model"], "gpt-transcribe");
    s.mic.speak(0.3, true);
    s.mic.speak(0.1, false);
    assert_eq!(s.target.wait_for("submit"), "submit pon un vídeo | false Some(1) with_end");
    s.mic.speak(0.3, true);
    s.mic.speak(0.1, false);
    s.target.wait_for("submit más alto");
    assert_eq!(s.target.lines()[..2], ["hold 1".to_string(), "submit pon un vídeo | false Some(1) with_end".to_string()]);
    assert!(s.input.is_hands_free());
    s.input.finish();
    s.input.until_over();
}

#[test]
fn a_lost_transcript_stops_what_runs() {
    let options = VoiceOptions { final_timeout: 300.0, ..VoiceOptions::default() };
    let s = Setup::new(&["perdida"], false, options);
    s.input.keep_ready(|| true);
    s.wait_event(|e| *e == VoiceEvent::Connected);
    s.input.start(false).unwrap();
    s.mic.speak(0.4, true);
    s.input.finish();
    assert_eq!(s.target.wait_for("stop"), "stop Voice input failed. Some(1)");
    assert!(matches!(s.wait_event(|e| matches!(e, VoiceEvent::Failed(_))), VoiceEvent::Failed(e) if e.code == "timeout"));
    s.input.abort();
}

#[test]
fn hints_never_break_the_rules() {
    let text = session_update("m", false, Some(""), &["es".into()], &["Bloc de notas".into(), "<mal>".into(), String::new()], false);
    let v: Value = serde_json::from_str(&text).unwrap();
    let t = &v["session"]["audio"]["input"]["transcription"];
    assert_eq!(t["keywords"], json!(["Bloc de notas"]));
    assert_eq!(t["languages"], json!(["es"]));
    assert!(t.get("prompt").is_none());
    let simple: Value = serde_json::from_str(&session_update("m", true, Some("x"), &["es".into()], &[], true)).unwrap();
    assert_eq!(simple["session"]["audio"]["input"]["transcription"], json!({"model": "m"}));
}
