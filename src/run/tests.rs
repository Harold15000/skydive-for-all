//! The whole session with fake parts: desktop, capture, input, and scripted model.

use std::sync::{Arc, Mutex};

use super::*;
use crate::core::clock::sleep_ms;
use crate::core::event::EventKind;
use crate::core::model::ScriptedModel;
use crate::core::os::Os;
use crate::core::testkit::{FakeDesktop, Frames, Recorder};

pub(crate) struct Session {
    pub run: Arc<Run>,
    sink: Arc<Recorder>,
    desktop: Arc<FakeDesktop>,
    pub events: Arc<Mutex<Vec<Event>>>,
}

impl Session {
    fn new(replies: &[&str]) -> Session {
        Session::with_voice(replies, None)
    }

    fn with_voice(replies: &[&str], voice: Option<VoiceParts>) -> Session {
        // Responds in order, one response per request; then `done`.
        let replies: Vec<String> = replies.iter().map(|r| r.to_string()).collect();
        let next = Mutex::new(0usize);
        let script = move |_: &crate::core::model::Request| {
            let mut n = next.lock().unwrap();
            let reply = replies.get(*n).cloned().unwrap_or_else(|| "done".into());
            *n += 1;
            reply.lines().map(str::to_string).collect()
        };
        Session::scripted(script, voice)
    }

    fn scripted(
        script: impl Fn(&crate::core::model::Request) -> Vec<String> + Send + Sync + 'static,
        voice: Option<VoiceParts>,
    ) -> Session {
        Session::over(Arc::new(ScriptedModel::new(script)), voice, Arc::new(Memory::in_memory(Os::Windows)))
    }

    pub fn over(model: Arc<dyn Model>, voice: Option<VoiceParts>, memory: Arc<Memory>) -> Session {
        let sink = Arc::new(Recorder::default());
        let desktop = Arc::new(FakeDesktop::notepad(7));
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let mut options = BrainOptions::new(Os::Windows);
        options.settle = 10.0;
        let parts = Parts {
            options,
            model,
            frames: Arc::new(Frames::grey()),
            desktop: desktop.clone(),
            sink: sink.clone(),
            gate: Arc::new(Gate::new()),
            lessons: Arc::new(Lessons::in_memory()),
            memory,
            marks: crate::core::marks::Board::new(),
            log: Log::none(),
            on_event: Arc::new(move |e| seen.lock().unwrap().push(e)),
            voice,
        };
        Session { run: Run::start(parts), sink, desktop, events }
    }

    pub fn wait_for(&self, kind: EventKind) -> Event {
        for _ in 0..400 {
            if let Some(e) = self.events.lock().unwrap().iter().find(|e| e.kind == kind) {
                return e.clone();
            }
            sleep_ms(10.0);
        }
        panic!("{kind:?} did not arrive: {:?}", self.events.lock().unwrap());
    }
}

#[test]
fn typed_words_run_a_task() {
    let s = Session::new(&["click 100 50\nwait 50", "done"]);
    s.run.submit("haz clic en el botón");
    let end = s.wait_for(EventKind::Finished);
    assert!(end.posted);
    let actions = s.sink.0.lock().unwrap().clone();
    assert!(actions.iter().any(|a| matches!(a, crate::core::gate::InputAction::Click(p, 1) if p.x == 100.0 && p.y == 50.0)));
    s.run.shutdown();
}

/// A phone writes later than it is asked to, and only it knows what it has not written.
#[test]
fn how_much_is_not_written_is_asked_of_what_writes() {
    struct Late(Option<usize>);
    impl InputSink for Late {
        fn perform(&self, _: &InputAction) -> Result<(), Rejection> {
            Ok(())
        }

        fn unwritten(&self) -> Option<usize> {
            self.0
        }
    }
    for lost in [None, Some(3)] {
        let input = GivesWay { sink: Arc::new(Late(lost)), marks: crate::core::marks::Board::new() };
        assert_eq!(input.unwritten(), lost);
    }
}

#[test]
fn a_takeover_pauses_and_continue_goes_on() {
    let s = Session::new(&["wait 2000", "click 20 20", "done"]);
    s.run.submit("espera");
    s.wait_for(EventKind::Command);
    s.run.bridge.stop(Rejection::TakeoverClick);
    let stopped = s.wait_for(EventKind::Stopped);
    assert_eq!(stopped.reason, Some(Rejection::TakeoverClick));
    // The task closes when its in-progress command is cancelled.
    for _ in 0..200 {
        if s.run.can_continue() {
            break;
        }
        sleep_ms(10.0);
    }
    assert!(s.run.can_continue());
    s.events.lock().unwrap().clear();
    s.run.continue_task();
    s.wait_for(EventKind::Finished);
    s.run.shutdown();
}

/// Too short to act while it is being said, or without the live words: it comes whole, and acts with another number.
#[test]
fn a_sentence_that_comes_whole_says_what_the_pointer_did() {
    use crate::core::geometry::Point;
    for parts in [&["Translate", "Translate this"][..], &[]] {
        let model = Arc::new(ScriptedModel::new(|_| vec!["answer that".into()]));
        let s = Session::over(model.clone(), None, Arc::new(Memory::in_memory(Os::Windows)));
        let at = |turn: f64| {
            let a = turn * std::f64::consts::TAU;
            *s.desktop.pointer.lock().unwrap() = Some(Point::new(150.0 + 60.0 * a.cos(), 90.0 + 30.0 * a.sin()));
        };
        at(0.0);
        let ticket = s.run.bridge.hold_for_speech(true);
        for i in 0..=50 {
            at(f64::from(i) / 50.0);
            sleep_ms(14.0);
        }
        for part in parts {
            s.run.bridge.partial(part, ticket, true);
        }
        assert!(s.run.bridge.submit("Translate this.", ticket, true, None));
        s.wait_for(EventKind::Answered);
        let asked = model.requests.lock().unwrap()[0].to_string();
        assert!(asked.contains("Translate this.\\n(Meanwhile they went round this area with the pointer: "), "{asked}");
        s.run.shutdown();
    }
}

/// The hands of the user, with the settings as they come: what they do goes all the way, from what the system hears.
struct Hands {
    watch: super::watch::Watch,
    shell: Arc<crate::app::Shell>,
    desktop: Arc<FakeDesktop>,
}

impl Hands {
    fn of(s: &Session) -> Hands {
        let shell = crate::app::Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
        shell.attach(s.run.clone());
        let watch = super::watch::Watch::new(None, 27, crate::config::Config::default().only_escape);
        Hands { watch, shell, desktop: s.desktop.clone() }
    }

    fn do_this(&mut self, raw: super::watch::Raw) {
        use super::watch::Reaction;
        for reaction in self.watch.take(raw, now_ms()) {
            match reaction {
                Reaction::Stop(why) => self.shell.takeover(why),
                Reaction::Input(what) => self.shell.user_input(what),
                Reaction::Talk(_) => {}
            }
        }
    }

    /// They go round something with the mouse, once, while `meanwhile` happens. Each step is long enough to take control. Returns
    /// the longest that one took.
    fn go_round(&mut self, meanwhile: impl Fn(i32)) -> f64 {
        let (mut last, mut longest) = (now_ms(), 0.0f64);
        for i in 0..=25 {
            let a = f64::from(i) / 25.0 * std::f64::consts::TAU;
            let at = crate::core::geometry::Point::new(200.0 + 150.0 * a.cos(), 100.0 + 60.0 * a.sin());
            *self.desktop.pointer.lock().unwrap() = Some(at);
            self.do_this(super::watch::Raw::Move { at, own: false });
            meanwhile(i);
            sleep_ms(20.0);
            let now = now_ms();
            (last, longest) = (now, longest.max(now - last));
        }
        longest
    }
}

/// A sentence that is still being said and already acts, answered like this.
fn saying(replies: &[&str]) -> (Session, Hands, Option<u64>) {
    let s = Session::new(replies);
    let hands = Hands::of(&s);
    let ticket = s.run.bridge.hold_for_speech(true);
    (s, hands, ticket)
}

#[test]
fn what_they_go_round_while_they_talk_goes_with_their_words_and_stops_nothing() {
    let model = Arc::new(ScriptedModel::new(|_| vec!["answer that".into()]));
    let s = Session::over(model.clone(), None, Arc::new(Memory::in_memory(Os::Windows)));
    let mut hands = Hands::of(&s);
    let ticket = s.run.bridge.hold_for_speech(true);
    // The first words act when their hand is half way.
    hands.go_round(|i| {
        if i == 8 {
            s.run.bridge.partial("What is this", ticket, true);
        }
    });
    assert!(s.run.bridge.submit("What is this?", ticket, true, None));
    assert!(until(|| s.events.lock().unwrap().iter().any(|e| e.kind.is_terminal())));
    let end = s.events.lock().unwrap().iter().find(|e| e.kind.is_terminal()).cloned().unwrap();
    assert_eq!((end.kind, end.reason), (EventKind::Answered, None));
    let requests = model.requests.lock().unwrap().iter().map(|r| r.to_string()).collect::<Vec<_>>();
    assert!(requests.last().unwrap().contains("they went round this area with the pointer: "), "{requests:?}");
    s.run.shutdown();
}

#[test]
fn once_they_have_said_it_moving_the_mouse_takes_control() {
    // The model gets the sentence again when it is over, with what they went round.
    let (s, mut hands, ticket) = saying(&["wait 9000", "wait 9000"]);
    s.run.bridge.partial("Wait for this.", ticket, true);
    s.wait_for(EventKind::Command);
    hands.go_round(|_| {});
    assert!(s.events.lock().unwrap().iter().all(|e| !e.kind.is_terminal()), "{:?}", s.events.lock().unwrap());
    assert!(s.run.bridge.submit("Wait for this.", ticket, true, None));
    hands.go_round(|_| {});
    assert_eq!(s.wait_for(EventKind::Stopped).reason, Some(Rejection::TakeoverMove));
    s.run.shutdown();
}

/// Without a key to hold down, or on Windows, where the apps do not see it, a click can go out while they are still talking.
#[test]
fn what_is_clicked_for_them_waits_until_the_hand_that_goes_round_something_rests() {
    // Also when only Esc stops: two hands on the same pointer are too many all the same.
    for only_escape in [false, true] {
        let (s, mut hands, ticket) = saying(&["click 100 50\ndone"]);
        hands.watch = super::watch::Watch::new(None, 27, only_escape);
        let first = hands.go_round(|i| {
            if i == 4 {
                s.run.bridge.partial("Click on this.", ticket, true);
            }
        });
        let pause = first.max(hands.go_round(|_| {}));
        s.wait_for(EventKind::Instruction);
        // On a computer with too much to do, their hand may have stopped half way.
        if pause < crate::core::marks::HAND_RESTS_MS / 2.0 {
            assert!(s.sink.0.lock().unwrap().is_empty(), "only Esc {only_escape}: {:?}", s.sink.0.lock().unwrap());
        }
        // It is still, and the sentence is not over.
        assert!(until(|| !s.sink.0.lock().unwrap().is_empty()), "{:?}", s.events.lock().unwrap());
        assert!(s.run.bridge.gate.is_speaking());
        s.run.bridge.submit("Click on this.", ticket, true, None);
        s.wait_for(EventKind::Finished);
        s.run.shutdown();
    }
}

/// Round something small, or slowly, no move is long enough to take control: only where the pointer is says that they move it.
#[test]
fn what_is_clicked_for_them_waits_for_a_hand_that_goes_round_something_small_or_goes_slowly() {
    use std::f64::consts::TAU;
    let round = |ms: f64| (10.0 * (ms / 700.0 * TAU).cos(), 10.0 * (ms / 700.0 * TAU).sin());
    let along = |ms: f64| (0.04 * ms, 0.0);
    let does_wait = |way: &dyn Fn(f64) -> (f64, f64)| {
        let (s, mut hands, ticket) = saying(&["click 100 50\ndone"]);
        let (start, mut is_said) = (now_ms(), false);
        while now_ms() - start < 1_400.0 {
            let ms = now_ms() - start;
            let at = crate::core::geometry::Point::new(200.0 + way(ms).0, 100.0 + way(ms).1);
            *s.desktop.pointer.lock().unwrap() = Some(at);
            hands.do_this(super::watch::Raw::Move { at, own: false });
            if ms > 500.0 && !std::mem::replace(&mut is_said, true) {
                s.run.bridge.partial("Click on this.", ticket, true);
            }
            sleep_ms(16.0);
        }
        s.wait_for(EventKind::Instruction);
        let does_wait = s.sink.0.lock().unwrap().is_empty();
        // It is still, and the sentence is not over.
        assert!(until(|| !s.sink.0.lock().unwrap().is_empty()), "{:?}", s.events.lock().unwrap());
        s.run.bridge.submit("Click on this.", ticket, true, None);
        s.wait_for(EventKind::Finished);
        s.run.shutdown();
        does_wait
    };
    for way in [&round as &dyn Fn(f64) -> (f64, f64), &along] {
        // A computer with too much to do may not look at the pointer for that long, but not always.
        assert!((0..4).any(|_| does_wait(way)));
    }
}

/// Nobody goes round anything after the sentence. From then on, their hand takes control if it goes on.
#[test]
fn what_is_clicked_for_them_does_not_wait_for_their_hand_once_they_have_said_it() {
    use super::watch::Raw;
    let is_soon = |_| {
        // The model gets the sentence again when it is over, with what they went round.
        let (s, mut hands, ticket) = saying(&["click 100 50\ndone", "click 100 50\ndone"]);
        hands.go_round(|i| {
            if i == 4 {
                s.run.bridge.partial("Click on this.", ticket, true);
            }
        });
        let moved = now_ms();
        hands.do_this(Raw::Move { at: crate::core::geometry::Point::new(250.0, 150.0), own: false });
        s.run.bridge.submit("Click on this.", ticket, true, None);
        assert!(until(|| !s.sink.0.lock().unwrap().is_empty()), "{:?}", s.events.lock().unwrap());
        let is_soon = now_ms() - moved < crate::core::marks::HAND_RESTS_MS;
        s.wait_for(EventKind::Finished);
        s.run.shutdown();
        is_soon
    };
    // A computer with too much to do can take that long by itself, but not always.
    assert!((0..5).any(is_soon));
}

#[test]
fn while_they_talk_anything_else_that_they_do_takes_control() {
    use super::watch::Raw;
    let others = [
        (Raw::Button { own: false }, Rejection::TakeoverClick),
        (Raw::Wheel { own: false }, Rejection::TakeoverScroll),
        (Raw::Key { code: 65, down: true, own: false }, Rejection::TakeoverKey),
    ];
    for (raw, reason) in others {
        let (s, mut hands, ticket) = saying(&["wait 5000", "done"]);
        s.run.bridge.partial("Wait for this", ticket, true);
        s.wait_for(EventKind::Command);
        hands.do_this(raw);
        assert_eq!(s.wait_for(EventKind::Stopped).reason, Some(reason));
        s.run.shutdown();
    }
}

/// What the app drags would go with their hand.
#[test]
fn with_the_button_held_down_for_them_moving_the_mouse_takes_control_though_they_talk() {
    use crate::core::gate::InputAction;
    let (s, mut hands, ticket) = saying(&["hold 100 50\nwait 5000", "done"]);
    s.run.bridge.partial("Take this and", ticket, true);
    assert!(until(|| s.run.bridge.gate.is_holding()), "{:?}", s.events.lock().unwrap());
    hands.go_round(|_| {});
    assert_eq!(s.wait_for(EventKind::Stopped).reason, Some(Rejection::TakeoverMove));
    assert!(matches!(s.sink.0.lock().unwrap().last(), Some(InputAction::DragUp(_))));
    s.run.shutdown();
}

#[test]
fn holding_the_key_gives_a_task() {
    use crate::core::talk::TalkGesture;
    use crate::openai::fake_voice::{self, Mic};
    use crate::openai::voice::VoiceEvent;

    let (fake, _) = fake_voice::transcriber(&["haz clic en el botón"], true);
    let mic = Arc::new(Mic::default());
    let heard = Arc::new(Mutex::new(Vec::<VoiceEvent>::new()));
    let seen = heard.clone();
    let talk = Arc::new(Mutex::new(Vec::<TalkKeyEvent>::new()));
    let told = talk.clone();
    let voice = VoiceParts {
        options: VoiceOptions::default(),
        audio: mic.clone(),
        connect: fake_voice::connect(&fake),
        callbacks: Callbacks {
            on_status: Arc::new(|_| {}),
            on_event: Arc::new(move |e| seen.lock().unwrap().push(e)),
            on_level: Arc::new(|_| {}),
        },
        spend: None,
        may_listen: Arc::new(|| true),
        notify: Arc::new(move |e| told.lock().unwrap().push(e)),
    };
    // A half-sentence has nothing to do; with «botón», it does. The final phrase may arrive before or after the first
    // request, so it responds according to what is asked.
    let script = |r: &crate::core::model::Request| -> Vec<String> {
        let last = r.history.iter().rev().find(|m| m.role == "user").map(|m| m.content.clone()).unwrap_or_default();
        if last.contains("botón") { vec!["click 100 50".into(), "done".into()] } else { vec!["done".into()] }
    };
    let s = Session::scripted(script, Some(voice));
    // The talk key has a ready connection before pressing it.
    for _ in 0..300 {
        if heard.lock().unwrap().contains(&VoiceEvent::Connected) {
            break;
        }
        sleep_ms(10.0);
    }
    assert!(heard.lock().unwrap().contains(&VoiceEvent::Connected));
    s.run.bridge.talk(TalkGesture::Pressed);
    for _ in 0..300 {
        if mic.is_open() {
            break;
        }
        sleep_ms(5.0);
    }
    mic.speak(0.4, true);
    s.run.bridge.talk(TalkGesture::Released);
    // The task starts with the first finished words, before the final phrase.
    let words = s.wait_for(EventKind::Instruction);
    let first = words.note.unwrap_or_default();
    assert!(first.split_whitespace().count() >= 2 && "haz clic en el botón".starts_with(&first), "{first}");
    let end = s.wait_for(EventKind::Finished);
    assert!(end.posted);
    assert!(talk.lock().unwrap().iter().all(|e| matches!(e, TalkKeyEvent::Voice(_))));
    s.run.shutdown();
    drop(fake);
}

#[test]
fn a_tap_of_the_key_changes_nothing() {
    use crate::core::talk::TalkGesture;
    use crate::openai::fake_voice::{self, Mic};

    let (fake, sent) = fake_voice::transcriber(&["nada"], true);
    let mic = Arc::new(Mic::default());
    let voice = VoiceParts {
        options: VoiceOptions::default(),
        audio: mic.clone(),
        connect: fake_voice::connect(&fake),
        callbacks: Callbacks { on_status: Arc::new(|_| {}), on_event: Arc::new(|_| {}), on_level: Arc::new(|_| {}) },
        spend: None,
        may_listen: Arc::new(|| true),
        notify: Arc::new(|_| {}),
    };
    let s = Session::with_voice(&["done"], Some(voice));
    s.run.bridge.talk(TalkGesture::Pressed);
    sleep_ms(60.0);
    s.run.bridge.talk(TalkGesture::Tapped);
    sleep_ms(200.0);
    assert!(s.events.lock().unwrap().iter().all(|e| e.kind != EventKind::Instruction));
    assert!(!sent.lock().unwrap().iter().any(|b| b["type"] == "input_audio_buffer.commit"));
    // The gate no longer holds: what is written after runs.
    s.run.submit("haz algo");
    s.wait_for(EventKind::FinishedWithoutAction);
    s.run.shutdown();
}

#[test]
fn without_a_task_a_takeover_does_nothing() {
    let s = Session::new(&["done"]);
    s.run.bridge.stop(Rejection::TakeoverKey);
    sleep_ms(50.0);
    assert!(s.events.lock().unwrap().is_empty());
    s.run.shutdown();
}

/// The app on hold: the task stops as when the user takes over, and can go on later.
#[test]
fn a_task_interrupted_by_a_pause_can_go_on_later() {
    let s = Session::new(&["wait 2000", "click 20 20", "done"]);
    s.run.submit("espera");
    s.wait_for(EventKind::Command);
    s.run.interrupt(Rejection::AppPaused);
    assert_eq!(s.wait_for(EventKind::Stopped).reason, Some(Rejection::AppPaused));
    assert!(until(|| s.run.can_continue()));
    s.events.lock().unwrap().clear();
    s.run.continue_task();
    s.wait_for(EventKind::Finished);
    s.run.shutdown();
}

/// What was sent a moment before the pause does not start a task after it.
#[test]
fn words_on_their_way_are_dropped_by_a_pause() {
    let s = Session::new(&["click 20 20", "done"]);
    s.run.submit("haz clic");
    s.run.interrupt(Rejection::AppPaused);
    // On a busy computer, the whole task can fit before the pause. What counts is that nothing comes behind it.
    let sent = s.sink.0.lock().unwrap().len();
    assert!(until(|| !s.run.is_task_open()), "{:?}", s.events.lock().unwrap());
    sleep_ms(400.0);
    let after = (s.run.is_task_open(), s.sink.0.lock().unwrap().len());
    assert_eq!(after, (false, sent), "{:?}", s.events.lock().unwrap());
    s.run.shutdown();
}

pub(crate) fn until(done: impl Fn() -> bool) -> bool {
    for _ in 0..400 {
        if done() {
            return true;
        }
        sleep_ms(10.0);
    }
    false
}

/// The voice of a run, with its fake service: the microphone, what was sent and how many connections are ready.
pub(crate) struct FakeVoice {
    pub parts: VoiceParts,
    pub mic: Arc<crate::openai::fake_voice::Mic>,
    pub sent: Arc<Mutex<Vec<serde_json::Value>>>,
    pub connected: Arc<AtomicUsize>,
    pub talk: Arc<Mutex<Vec<TalkKeyEvent>>>,
    _service: crate::openai::fake::Fake,
}

pub(crate) fn fake_voice(texts: &[&str], languages: &[&str]) -> FakeVoice {
    use crate::openai::fake_voice::{self, Mic};
    use crate::openai::voice::VoiceEvent;

    let (service, sent) = fake_voice::transcriber(texts, true);
    let mic = Arc::new(Mic::default());
    let connected = Arc::new(AtomicUsize::new(0));
    let (count, talk) = (connected.clone(), Arc::new(Mutex::new(Vec::new())));
    let told = talk.clone();
    let parts = VoiceParts {
        options: VoiceOptions { languages: languages.iter().map(|l| l.to_string()).collect(), ..VoiceOptions::default() },
        audio: mic.clone(),
        connect: fake_voice::connect(&service),
        callbacks: Callbacks {
            on_status: Arc::new(|_| {}),
            on_event: Arc::new(move |e| {
                if e == VoiceEvent::Connected {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            }),
            on_level: Arc::new(|_| {}),
        },
        spend: None,
        may_listen: Arc::new(|| true),
        notify: Arc::new(move |e| told.lock().unwrap().push(e)),
    };
    FakeVoice { parts, mic, sent, connected, talk, _service: service }
}

/// From the microphone to the capsule. With a higher limit it is turned on again, and nothing has to start again.
#[test]
fn the_limit_turns_hands_free_off_until_it_is_higher() {
    use crate::app::{Shell, voice_callbacks};
    use crate::core::talk::TalkGesture;
    use crate::openai::spend::Spend;

    let (voice, spend) = (fake_voice(&["una"], &[]), Arc::new(Spend::in_memory(5.0)));
    let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), None, "Right Ctrl");
    let told = shell.clone();
    let parts = VoiceParts {
        callbacks: voice_callbacks(&shell),
        spend: Some(spend.clone()),
        notify: Arc::new(move |e| told.talk_key(e)),
        ..voice.parts.clone()
    };
    let s = Session::with_voice(&["done"], Some(parts));
    shell.attach(s.run.clone());
    let why = Rejection::BudgetSpent.user_text(crate::locale::ui());
    let says_why = || shell.status()["detail"] == why;
    shell.set_hands_free(true);
    assert!(until(|| voice.mic.is_open()));
    spend.add_audio("gpt-transcribe", 60_000.0, None);
    assert!(until(|| !shell.is_hands_free() && !voice.mic.is_open() && says_why()), "{}", shell.status());
    let opened = voice.mic.opened.load(Ordering::SeqCst);
    // The key is also part of standard shortcuts, and whoever uses one goes on reading.
    shell.event(&Event::new(EventKind::Answered, 999).note("It is ten"));
    for gesture in [TalkGesture::Tapped, TalkGesture::Cancelled] {
        s.run.bridge.talk(TalkGesture::Pressed);
        s.run.bridge.talk(gesture);
    }
    sleep_ms(150.0);
    assert_eq!(shell.status()["detail"], "It is ten");
    // Turned on again, or with the key, over what there is to read of a task: it opens nothing and says why.
    let tries: [&dyn Fn(); 2] = [&|| shell.set_hands_free(true), &|| {
        s.run.bridge.talk(TalkGesture::Pressed);
        s.run.bridge.talk(TalkGesture::Released);
    }];
    for (run, talk) in (1_000..).zip(tries) {
        shell.event(&Event::new(EventKind::Answered, run).note("It is ten"));
        assert!(!says_why());
        talk();
        assert!(until(|| says_why() && !shell.is_hands_free()), "{}", shell.status());
    }
    assert_eq!(voice.mic.opened.load(Ordering::SeqCst), opened);
    // As the settings do it.
    spend.set_cap(10.0);
    shell.mend();
    shell.set_hands_free(true);
    assert!(until(|| voice.mic.is_open() && shell.status()["phase"] == "listening" && !says_why()), "{}", shell.status());
    assert!(shell.is_hands_free());
    shell.set_hands_free(false);
    s.run.shutdown();
}

#[test]
fn the_voice_can_be_taken_away_and_given_back() {
    use crate::core::talk::TalkGesture;

    let first = fake_voice(&["una"], &["es"]);
    let s = Session::with_voice(&["done"], Some(first.parts.clone()));
    assert!(until(|| first.connected.load(Ordering::SeqCst) == 1));
    s.run.set_voice(None);
    assert!(!s.run.has_voice());
    s.run.bridge.talk(TalkGesture::Pressed);
    sleep_ms(80.0);
    s.run.bridge.talk(TalkGesture::Released);
    assert_eq!(s.run.start_voice(s.run.stop_voice(), Arc::new(|_| {})).unwrap_err().code, "missing_key");
    sleep_ms(200.0);
    assert_eq!(first.mic.opened.load(Ordering::SeqCst), 0, "no microphone");
    assert_eq!(first.connected.load(Ordering::SeqCst), 1, "and no new connection");

    // With other settings: they count from the next sentence, without restarting the app.
    let second = fake_voice(&["haz clic en el botón"], &["fr", "de"]);
    s.run.set_voice(Some(second.parts.clone()));
    assert!(s.run.has_voice());
    assert!(until(|| second.connected.load(Ordering::SeqCst) == 1));
    s.run.bridge.talk(TalkGesture::Pressed);
    assert!(until(|| second.mic.is_open()));
    second.mic.speak(0.4, true);
    s.run.bridge.talk(TalkGesture::Released);
    s.wait_for(EventKind::Instruction);
    let languages = |b: &serde_json::Value| b["session"]["audio"]["input"]["transcription"]["languages"].clone();
    assert!(second.sent.lock().unwrap().iter().any(|b| languages(b) == serde_json::json!(["fr", "de"])));
    assert!(second.talk.lock().unwrap().iter().all(|e| matches!(e, TalkKeyEvent::Voice(_))));
    s.run.shutdown();
    assert!(!second.mic.is_open());
}

/// With the key held down, taking the voice away closes the microphone and lets go of what it was holding back.
#[test]
fn losing_the_voice_half_way_leaves_nothing_waiting() {
    use crate::core::talk::TalkGesture;

    let voice = fake_voice(&["una"], &[]);
    let s = Session::with_voice(&["done"], Some(voice.parts.clone()));
    assert!(until(|| voice.connected.load(Ordering::SeqCst) == 1));
    s.run.bridge.talk(TalkGesture::Pressed);
    assert!(until(|| voice.mic.is_open()));
    assert!(s.run.bridge.gate.is_holding_speech());
    s.run.set_voice(None);
    assert!(!voice.mic.is_open(), "closed on return");
    assert!(!s.run.bridge.gate.is_holding_speech());
    s.run.submit("haz algo");
    s.wait_for(EventKind::FinishedWithoutAction);
    s.run.shutdown();
}

/// Whatever has the microphone, the pause closes it: whoever pauses does not have to know which one was open.
#[test]
fn a_pause_closes_the_microphone() {
    use crate::core::talk::TalkGesture;

    let voice = fake_voice(&["una"], &[]);
    let s = Session::with_voice(&["done"], Some(voice.parts.clone()));
    s.run.start_voice(s.run.stop_voice(), Arc::new(|_| {})).unwrap();
    assert!(until(|| voice.mic.is_open()));
    s.run.interrupt(Rejection::AppPaused);
    assert!(until(|| !voice.mic.is_open()) && !s.run.is_hands_free());
    // Asked for before the pause, it gets there after it: it opens nothing.
    let (asked, opened) = (s.run.stop_voice(), voice.mic.opened.load(Ordering::SeqCst));
    s.run.interrupt(Rejection::AppPaused);
    assert_eq!(s.run.start_voice(asked, Arc::new(|_| {})).unwrap_err().code, "cancelled");
    assert_eq!(voice.mic.opened.load(Ordering::SeqCst), opened);
    s.run.bridge.talk(TalkGesture::Pressed);
    assert!(until(|| voice.mic.is_open()));
    s.run.interrupt(Rejection::AppPaused);
    assert!(until(|| !voice.mic.is_open() && !s.run.bridge.gate.is_holding_speech()));
    s.run.shutdown();
}

/// Hands-free turned on twice almost at once: the first one, if it is the last to be ready, finds the other in place.
#[test]
fn whoever_is_late_leaves_the_microphone_of_the_other_in_place() {
    let voice = fake_voice(&["una"], &[]);
    let s = Session::with_voice(&["done"], Some(voice.parts.clone()));
    let first = s.run.stop_voice();
    let start = |request: u64| s.run.start_voice(request, Arc::new(|_| {}));
    start(s.run.stop_voice()).unwrap();
    let p = voice.parts.clone();
    let ear = Ear::new(s.run.bridge.clone(), p.options.clone(), p.connect.clone(), p.callbacks.on_event.clone(), None);
    let late = VoiceInput::new(ear.target(), p.options, p.audio, p.connect, p.callbacks, None);
    assert!(!s.run.put_in_place(first, &late, &ear));
    // One that does not open does not take away the one that does.
    late.abort();
    assert!(late.start(true).is_err() && s.run.is_hands_free());
    s.run.stop_voice();
    assert!(until(|| !voice.mic.is_open()) && !s.run.is_hands_free());
    s.run.shutdown();
}

#[test]
fn hands_free_ends_with_the_voice_and_never_comes_back_alone() {
    let voice = fake_voice(&["una"], &[]);
    let s = Session::with_voice(&["done"], Some(voice.parts.clone()));
    let status = Arc::new(Mutex::new(Vec::new()));
    let seen = status.clone();
    s.run.start_voice(s.run.stop_voice(), Arc::new(move |st| seen.lock().unwrap().push(st))).unwrap();
    assert!(until(|| voice.mic.is_open()));
    s.run.set_voice(None);
    assert!(!voice.mic.is_open() && !s.run.is_hands_free());
    assert_eq!(status.lock().unwrap().last(), Some(&VoiceStatus::Off));
    // Turning it on and taking the voice away at the same time, in any order, never leaves a microphone open.
    for i in 0..20 {
        s.run.set_voice(Some(voice.parts.clone()));
        let run = s.run.clone();
        let starting = std::thread::spawn(move || run.start_voice(run.stop_voice(), Arc::new(|_| {})).is_ok());
        sleep_ms(f64::from(i % 5));
        s.run.set_voice(None);
        let _ = starting.join().unwrap();
        assert!(until(|| !voice.mic.is_open() && !s.run.is_hands_free()), "round {i}");
        sleep_ms(10.0);
        assert!(!voice.mic.is_open(), "round {i}");
    }
    s.run.shutdown();
}

/// Without a key and without live words, a sentence of more than some seconds stops holding what is going on, and it holds again
/// when its words come: what they went round meanwhile goes with them.
#[test]
fn a_long_sentence_says_what_the_pointer_did() {
    use crate::core::geometry::Point;
    let model = Arc::new(ScriptedModel::new(|_| vec!["answer that".into()]));
    let s = Session::over(model.clone(), None, Arc::new(Memory::in_memory(Os::Windows)));
    let point_at = |turn: f64| {
        let a = turn * std::f64::consts::TAU;
        *s.desktop.pointer.lock().unwrap() = Some(Point::new(150.0 + 60.0 * a.cos(), 90.0 + 30.0 * a.sin()));
    };
    point_at(0.0);
    let held = s.run.bridge.hold_for_speech(true);
    for i in 0..=50 {
        point_at(f64::from(i) / 50.0);
        sleep_ms(14.0);
    }
    s.run.bridge.heard_nothing(held, true);
    sleep_ms(50.0);
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(300.0, 150.0));
    let again = s.run.bridge.hold_again(held, true);
    assert!(again.is_some() && again != held);
    assert!(s.run.bridge.submit("Translate this.", again, true, None));
    s.wait_for(EventKind::Answered);
    let asked: String = model.requests.lock().unwrap().iter().map(|r| r.to_string()).collect();
    s.run.shutdown();
    for told in ["Meanwhile they went round", "(After going round that, the user's pointer went to 300 150.)"] {
        assert!(asked.contains(told), "{told}: {asked}");
    }
}
