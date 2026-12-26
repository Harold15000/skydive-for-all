use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::*;
use crate::core::clock::sleep_ms;
use crate::core::gate::InputAction;
use crate::core::ink;
use crate::core::model::ScriptedModel;
use crate::core::testkit::{DISPLAY, FakeDesktop, Frames, Recorder, Several};

mod answers;
mod behind;
mod several;
mod when;

struct Session {
    brain: Brain,
    events: Arc<Mutex<Vec<Event>>>,
    recorder: Arc<Recorder>,
    model: Arc<ScriptedModel>,
    lines: Arc<Mutex<Vec<Value>>>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    desktop: Arc<FakeDesktop>,
    drawn: Arc<Drawn>,
    frames: Arc<Frames>,
}

fn last_user(request: &Request) -> String {
    request.history.iter().rev().find(|m| m.role == "user").map(|m| m.content.clone()).unwrap_or_default()
}

fn session(script: impl Fn(&Request) -> Vec<String> + Send + Sync + 'static, lessons: Arc<Lessons>) -> Session {
    session_on(ScriptedModel::new(script), lessons)
}

/// With a model that takes `first_ms` to emit its first line, like Terra (0.5 to 1 s).
fn slow_session(first_ms: f64, script: impl Fn(&Request) -> Vec<String> + Send + Sync + 'static) -> Session {
    let mut model = ScriptedModel::new(script);
    model.first_ms = first_ms;
    model.line_ms = 20.0;
    session_on(model, Arc::new(Lessons::in_memory()))
}

fn session_on(model: ScriptedModel, lessons: Arc<Lessons>) -> Session {
    session_with(model, lessons, Arc::new(Memory::in_memory(Os::Windows)))
}

fn session_with(model: ScriptedModel, lessons: Arc<Lessons>, memory: Arc<Memory>) -> Session {
    session_tuned(model, lessons, memory, |_| {})
}

fn session_tuned(model: ScriptedModel, lessons: Arc<Lessons>, memory: Arc<Memory>, tune: impl FnOnce(&mut BrainOptions)) -> Session {
    session_over(model, lessons, memory, tune, None)
}

/// With the captures of `source` instead of a single grey monitor.
fn session_over(
    model: ScriptedModel,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    tune: impl FnOnce(&mut BrainOptions),
    source: Option<Arc<dyn FrameSource>>,
) -> Session {
    let model = Arc::new(model);
    let recorder = Arc::new(Recorder::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let (log, lines) = Log::memory();
    let sink = events.clone();
    let mut options = BrainOptions::new(Os::Windows);
    // In tests, the reflection does not wait for 6 s of silence.
    options.reflect_quiet_ms = 80.0;
    // Nor is it told what time it is, unless the test is about that.
    options.local_time = || None;
    tune(&mut options);
    let desktop = Arc::new(FakeDesktop::notepad(7));
    let marks = crate::core::marks::Board::new();
    let drawn = Arc::new(Drawn::default());
    marks.set_view(drawn.clone());
    let frames = Arc::new(Frames::grey());
    let brain = Brain::new(
        options,
        model.clone(),
        source.unwrap_or_else(|| frames.clone()),
        desktop.clone(),
        recorder.clone(),
        Arc::new(Gate::new()),
        lessons.clone(),
        memory.clone(),
        marks,
        log,
        move |e| sink.lock().unwrap().push(e),
    );
    brain.start();
    Session { brain, events, recorder, model, lines, lessons, memory, desktop, drawn, frames }
}

/// What was sent to draw for the marks.
#[derive(Default)]
struct Drawn {
    shows: Mutex<Vec<Vec<crate::core::marks::Shown>>>,
    /// The marks show in the captures, as on Linux.
    captured: AtomicBool,
}

impl crate::core::marks::MarksView for Drawn {
    fn show(&self, marks: Vec<crate::core::marks::Shown>) {
        self.shows.lock().unwrap().push(marks);
    }

    fn in_captures(&self) -> bool {
        self.captured.load(Ordering::SeqCst)
    }
}

impl Drawn {
    fn last(&self) -> Vec<crate::core::marks::Shape> {
        self.shows.lock().unwrap().last().map(|m| m.iter().map(|s| s.mark.shape.clone()).collect()).unwrap_or_default()
    }
}

impl Session {
    /// It waits for the task's final event, up to 5 s.
    fn ending(&self) -> Event {
        for _ in 0..500 {
            if let Some(e) = self.events.lock().unwrap().iter().find(|e| e.kind.is_terminal()) {
                return e.clone();
            }
            sleep_ms(10.0);
        }
        panic!("the task did not end: {:?}", self.events.lock().unwrap());
    }

    fn kinds(&self) -> Vec<EventKind> {
        self.events.lock().unwrap().iter().map(|e| e.kind).collect()
    }

    fn logged(&self, event: &str) -> Vec<Value> {
        self.lines.lock().unwrap().iter().filter(|l| l["event"] == event).cloned().collect()
    }

    fn efforts(&self) -> Vec<String> {
        self.model.requests.lock().unwrap().iter().map(|b| b["reasoning"]["effort"].as_str().unwrap_or("").to_string()).collect()
    }
}

#[test]
fn finishes_after_looking_at_the_result() {
    let s = session(
        |r| {
            if last_user(r).contains("You wrote done before the result could be seen") {
                vec!["done".into()]
            } else {
                vec!["click 100 50".into(), "done".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("pulsa el botón");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.recorder.0.lock().unwrap().as_slice(), &[InputAction::Click(Point::new(100.0, 50.0), 1)]);
    // Two requests: the command and the result check.
    let requests = s.model.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    // First the fixed instructions (developer message with the cache point), then the instruction.
    assert_eq!(requests[0]["input"][0]["role"], "developer");
    assert_eq!(requests[0]["input"][1]["content"], "Instruction: pulsa el botón");
    // Like in OVC, a response ending in done does not chain: the check carries the full context.
    assert!(requests[1].get("previous_response_id").is_none());
    assert_eq!(requests[1]["input"][0]["role"], "developer");
    assert_eq!(requests[1]["input"][1]["content"], "Instruction: pulsa el botón");
    // The command writes to the cache until the end (a chain may follow); the check, only the fixed block.
    assert_eq!(requests[0]["prompt_cache_options"]["mode"], "implicit");
    assert_eq!(requests[1]["prompt_cache_options"]["mode"], "explicit");
    let task = s.logged("task_ended");
    assert_eq!(task[0]["outcome"], "finished");
    assert_eq!(task[0]["sent"], 1);
    assert_eq!(s.logged("command_executed").len(), 1);
    assert_eq!(s.logged("checking_result").len(), 1);
    s.brain.shutdown();
}

/// «Tomorrow», «in ten minutes»: nobody told the model from when.
#[test]
fn each_order_says_what_time_it_is() {
    static TIMES: Mutex<Vec<&str>> = Mutex::new(vec![]);
    *TIMES.lock().unwrap() = vec!["Friday 25 December 2026, 00:04", "Thursday 24 December 2026, 23:58"];
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_tuned(ScriptedModel::new(|_| vec!["answer listo".into()]), lessons, memory, |o| {
        o.local_time = || TIMES.lock().unwrap().pop().map(str::to_string);
    });
    s.next_task("pon una alarma en diez minutos");
    s.next_task("y otra para mañana");
    let requests = s.model.requests.lock().unwrap().clone();
    let (first, last) = (&requests[0], requests.last().unwrap());
    // Right before what is asked. The orders that ended keep theirs.
    let said = |request: &Value| {
        let texts = texts_of(request);
        let is_order = |t: &&[String]| t[1].starts_with("Instruction: ");
        texts.windows(2).filter(is_order).map(|t| t.join(" ")).collect::<Vec<_>>()
    };
    let orders = [
        "It is Thursday 24 December 2026, 23:58. Instruction: pon una alarma en diez minutos",
        "It is Friday 25 December 2026, 00:04. Instruction: y otra para mañana",
    ];
    assert_eq!((said(first), said(last)), (vec![orders[0].to_string()], orders.map(str::to_string).to_vec()));
    // What OpenAI keeps from one order to the next does not have it: it would be paid whole each minute.
    assert_eq!(first["input"][0], last["input"][0]);
    s.brain.shutdown();
}

#[test]
fn a_whole_reply_chains_the_next_request() {
    let s = session(
        |r| if r.chain.is_none() { vec!["click 100 50".into()] } else { vec!["done".into()] },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("pulsa");
    assert_eq!(s.ending().kind, EventKind::Finished);
    let requests = s.model.requests.lock().unwrap().clone();
    assert_eq!(requests[1]["previous_response_id"], "resp_1");
    // Only the new parts: the result and the current screen.
    let input = requests[1]["input"].as_array().unwrap();
    assert_eq!(input.len(), 2);
    assert_eq!(input[0]["content"], "Results:\n#1 click: sent");
    s.brain.shutdown();
}

#[test]
fn a_stop_ends_the_task_and_keeps_nothing_running() {
    let s = session(|_| vec!["wait 5000".into(), "click 10 10".into()], Arc::new(Lessons::in_memory()));
    s.brain.submit("espera");
    sleep_ms(150.0);
    s.brain.stop_task(Rejection::CancelledByUser, true, None);
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Stopped);
    assert_eq!(end.reason, Some(Rejection::CancelledByUser));
    sleep_ms(100.0);
    assert!(s.recorder.0.lock().unwrap().is_empty());
    assert!(!s.brain.is_task_open());
    s.brain.shutdown();
}

/// `say` gets words to the brain, and something happens after the gate lets them through and before they are in.
fn overtaken(s: &Session, say: impl FnOnce(&Inner) + Send + 'static, happens: impl FnOnce(&mut State)) {
    let brain = s.brain.inner.clone();
    let mut state = s.brain.inner.lock();
    let words = std::thread::spawn(move || say(&brain));
    // Somebody has the brain, and the words wait for it.
    sleep_ms(60.0);
    happens(&mut state);
    drop(state);
    words.join().unwrap();
}

/// The user stops while their words are on their way here. That stop finds no task yet, and nothing starts behind it: a task that a
/// stop has overtaken would stay open for ever, waiting for it.
#[test]
fn words_that_a_stop_overtakes_do_not_start_a_task() {
    type Say = fn(&Inner, u64);
    let ways: [(&str, Say); 5] = [
        ("whole", |brain, held| brain.hear("haz clic", Some(held), None, None)),
        ("live", |brain, held| brain.hear_live("haz clic", held)),
        ("more", |brain, held| brain.hear_more("haz clic", held)),
        ("end", |brain, held| brain.end_live(held, Some(("haz clic".into(), Said::More)), None)),
        ("earlier", |brain, held| brain.hear_earlier("haz clic", held - 1, None, None)),
    ];
    let mut left = Vec::new();
    for (which, say) in ways {
        let s = session(|_| vec!["click 10 10".into(), "done".into()], Arc::new(Lessons::in_memory()));
        // Of the one before, there may still be some words to come.
        s.brain.gate.advance(true, false);
        let held = s.brain.gate.advance(true, false);
        match which {
            "whole" | "earlier" => {}
            _ => assert!(s.brain.gate.go_live(held)),
        }
        let stop = |state: &mut State| s.brain.inner.stop_task_locked(state, Rejection::CancelledByUser, true, None);
        overtaken(&s, move |brain| say(brain, held), stop);
        sleep_ms(200.0);
        if s.brain.is_task_open() || !s.brain.inner.lock().pending.is_empty() {
            left.push(which);
        }
        assert!(s.sent().is_empty() && !s.asked("haz clic"), "{which}");
        s.brain.shutdown();
    }
    assert!(left.is_empty(), "{left:?}");
}

/// They begin another phrase right after sending something: both count, whoever gets here first.
#[test]
fn words_that_another_phrase_overtakes_are_not_lost() {
    let s = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    let sent = s.brain.gate.advance(false, false);
    overtaken(&s, move |brain| brain.hear("open the calculator", Some(sent), None, None), |_| {
        s.brain.gate.advance(true, false);
    });
    sleep_ms(100.0);
    assert!(s.model.requests.lock().unwrap().is_empty(), "they are still talking");
    let next = s.brain.gate.advance_from(s.brain.gate.ticket(), false, false, true).unwrap();
    s.brain.hear("and press five", Some(next), None, None);
    s.ending();
    assert!(s.asked("open the calculator") && s.asked("and press five"));
    s.brain.shutdown();
}

/// The settings say, below the switch, what stops counting. In Spanish too.
#[test]
fn with_learning_off_the_advice_does_not_count_and_the_settings_say_so() {
    use crate::locale::Locale;
    let advice = "The reports are under File, Export.";
    let (lessons, memory) = (Lessons::in_memory(), Memory::in_memory(Os::Windows));
    lessons.learn(advice);
    let counts = |on: bool| {
        memory.set_enabled(on);
        fixed_text(Os::Windows, &lessons, &memory).contains(advice)
    };
    assert!(counts(true) && !counts(false));
    for (lang, says) in [(Locale::En, "uses neither the recipes nor the advice"), (Locale::Es, "ni usa las recetas ni los consejos")] {
        assert!(lang.panel("learn_about").contains(says), "{}", lang.panel("learn_about"));
    }
}

#[test]
fn lessons_last_until_the_next_task() {
    let s = session(
        |r| {
            if r.instructions.contains("- Calculator opens with open_app Calculator") {
                vec!["answer ya lo sé".into()]
            } else {
                vec!["learn Calculator opens with open_app Calculator".into(), "answer aprendido".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("aprende algo");
    assert_eq!(s.ending().note.as_deref(), Some("aprendido"));
    assert_eq!(s.lessons.text(), "- Calculator opens with open_app Calculator");
    s.events.lock().unwrap().clear();
    sleep_ms(50.0);
    s.brain.submit("¿y ahora?");
    assert_eq!(s.ending().note.as_deref(), Some("ya lo sé"));
    assert_eq!(s.logged("lesson_kept").len(), 1);
    // What OpenAI has in its cache is the same with the lesson as without it.
    let requests = s.model.requests.lock().unwrap().clone();
    let block = |request: &Value| request["input"][0]["content"][0].clone();
    assert_eq!(block(&requests[0]), block(requests.last().unwrap()));
    s.brain.shutdown();
}

/// `memory = no` turns off all of it, also what it was taught before.
#[test]
fn with_learning_turned_off_no_lesson_goes_out_or_is_kept() {
    let lessons = Arc::new(Lessons::in_memory());
    lessons.learn("The bank opens in Edge");
    let script = |r: &Request| {
        let end = if r.instructions.contains("The bank") { "answer it went out" } else { "answer it did not" };
        vec!["learn The calculator is on the second page".into(), "lessons_rewrite - Short".into(), end.into()]
    };
    let s = session(script, lessons);
    s.memory.set_enabled(false);
    s.brain.submit("abre la calculadora");
    assert_eq!(s.ending().note.as_deref(), Some("it did not"));
    s.brain.open_connection();
    assert!(s.model.primed.lock().unwrap().last().unwrap().ends_with("none yet."));
    assert_eq!(s.lessons.text(), "- The bank opens in Edge", "and it is still there if the user turns it on again");
    s.brain.shutdown();
}

#[test]
fn primes_the_model_with_the_next_task_instructions() {
    let s = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    // At startup, with the first task's instructions.
    {
        let primed = s.model.primed.lock().unwrap();
        assert_eq!(primed.len(), 1);
        assert!(primed[0].ends_with("Lessons from earlier tasks on this PC: none yet."), "{}", primed[0]);
    }
    // Before a task, with the lessons at that moment: the same ones the task will read.
    s.lessons.learn("Calculator opens with open_app Calculator");
    s.brain.open_connection();
    let primed = s.model.primed.lock().unwrap().clone();
    assert_eq!(primed.len(), 2);
    assert!(primed[1].ends_with("- Calculator opens with open_app Calculator"), "{}", primed[1]);
    s.brain.shutdown();
}

#[test]
fn replies_without_commands_fail_after_three() {
    let s = session(|_| vec!["I would click the button now.".into()], Arc::new(Lessons::in_memory()));
    s.brain.submit("haz algo");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Failed);
    assert_eq!(end.reason, Some(Rejection::Invalid));
    assert_eq!(s.model.requests.lock().unwrap().len(), 3);
    s.brain.shutdown();
}

#[test]
fn stuck_is_pushed_back_with_more_effort() {
    let s = session(|_| vec!["finish stuck no way".into()], Arc::new(Lessons::in_memory()));
    s.brain.submit("algo difícil");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Failed);
    assert_eq!(end.reason, Some(Rejection::Stuck));
    assert_eq!(s.efforts(), vec!["low", "medium", "high"]);
    s.brain.shutdown();
}

fn battery_gate(o: &mut BrainOptions) {
    o.only_new_windows = Some(crate::core::allow::NewWindows {
        since_ms: 0.0,
        apps: vec!["msedge".into()],
        folder: None,
        browser_profile: None,
        overlays: vec![],
        sandbox_marker: None,
    });
}

#[test]
fn a_screen_with_something_foreign_is_never_sent() {
    // The allowlist: if something on screen is not from the tests, the task stops before sending anything, and it
    // says what it was without titles.
    let model = ScriptedModel::new(|_| vec!["click 10 10".into(), "done".into()]);
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), battery_gate);
    *s.desktop.foreign.lock().unwrap() = Some("chrome (Chrome_WidgetWin_1)".into());
    s.brain.submit("busca vídeos de gatos");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Failed, "{:?}", s.kinds());
    assert_eq!(end.reason, Some(Rejection::ForeignScreen));
    assert_eq!(end.note.as_deref(), Some("chrome (Chrome_WidgetWin_1)"), "the test reads what was there");
    assert!(s.model.requests.lock().unwrap().is_empty(), "no screen was sent");
    assert!(s.recorder.0.lock().unwrap().is_empty(), "nor was anything done");
    assert_eq!(s.logged("screen_withheld")[0]["why"], "chrome (Chrome_WidgetWin_1)");
    s.brain.shutdown();
}

#[test]
fn an_app_that_is_starting_gets_a_moment_before_the_task_is_cut() {
    // Regression test: the Media Player started and its frame, still without the app inside, belongs to the system.
    // It is checked again with a new image; nothing exits meanwhile.
    let model = ScriptedModel::new(|_| vec!["done".into()]);
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), battery_gate);
    let frame = "applicationframehost (ApplicationFrameWindow)";
    *s.desktop.foreign.lock().unwrap() = Some(frame.into());
    let desktop = s.desktop.clone();
    let starting = std::thread::spawn(move || {
        sleep_ms(600.0);
        *desktop.foreign.lock().unwrap() = None;
    });
    s.brain.submit("pon la canción");
    let end = s.ending();
    starting.join().unwrap();
    assert_ne!(end.kind, EventKind::Failed, "{:?}", s.kinds());
    assert_eq!(s.model.requests.lock().unwrap().len(), 1, "a single request, once it was fine");
    let passed = s.logged("screen_withheld_passed");
    assert_eq!(passed[0]["why"], frame);
    assert!(passed[0]["waited_ms"].as_f64().unwrap() >= 500.0);
    assert!(s.logged("screen_withheld").is_empty());
    s.brain.shutdown();
}

#[test]
fn the_gate_looks_before_every_request_and_lets_the_battery_through() {
    let model = ScriptedModel::new(|r| vec![if r.history.len() < 4 { "click 10 10".into() } else { "done".into() }]);
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), battery_gate);
    s.brain.submit("busca vídeos de gatos");
    let end = s.ending();
    assert_ne!(end.kind, EventKind::Failed, "{:?}", s.kinds());
    let sent = s.model.requests.lock().unwrap().len();
    assert!(sent >= 2);
    assert_eq!(*s.desktop.screen_checks.lock().unwrap(), vec![DISPLAY; sent], "one look per request");
    assert!(s.logged("screen_withheld").is_empty());
    s.brain.shutdown();
    // Without the option, it is not checked.
    let plain = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    plain.brain.submit("hola");
    plain.ending();
    assert!(plain.desktop.screen_checks.lock().unwrap().is_empty());
    plain.brain.shutdown();
}

#[test]
fn a_task_that_never_ends_stops_at_its_turn_limit() {
    // Searching without finding, a different click in each request, never saying done.
    let model = ScriptedModel::new(|r| vec![format!("click {} 50", 100 + r.history.len())]);
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), |o| {
        o.max_turns = Some(4)
    });
    s.brain.submit("descarga una copia de mis datos");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Failed, "{:?}", s.kinds());
    assert_eq!(end.reason, Some(Rejection::MaxTurns));
    assert_eq!(s.model.requests.lock().unwrap().len(), 4);
    assert_eq!(s.recorder.0.lock().unwrap().len(), 4);
    assert_eq!(s.logged("task_ended")[0]["outcome"], "failed");
    s.brain.shutdown();
}

#[test]
fn opening_an_app_then_typing_goes_to_it() {
    let s = session(
        |r| {
            if last_user(r).starts_with("Instruction") {
                vec!["open_app Calculator".into(), "type 2+2".into(), "done".into()]
            } else {
                vec!["done".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("abre la calculadora y suma 2+2");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Finished, "{:?}", s.events.lock().unwrap());
    assert_eq!(s.recorder.0.lock().unwrap().as_slice(), &[InputAction::Text("2+2".into())]);
    s.brain.shutdown();
}

// MARK: the task starts while the user is speaking

/// Wait for it to complete, up to 5 s.
fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        sleep_ms(10.0);
    }
    panic!("it did not happen: {what}");
}

const LIVE: &str = "Instruction (from speech; the user may still be talking): ";
const MORE: &str = "More words from the user (same request; they kept talking): ";

impl Session {
    /// The user presses the key and the phrase starts acting on its first words.
    fn speak(&self, words: &str) -> u64 {
        let held = self.brain.gate.advance(true, false);
        self.brain.inner.hold_for_speech(held);
        assert!(self.brain.gate.go_live(held));
        self.brain.hear_live(words, held);
        held
    }

    fn sent(&self) -> Vec<InputAction> {
        self.recorder.0.lock().unwrap().clone()
    }

    fn asked(&self, text: &str) -> bool {
        self.model.requests.lock().unwrap().iter().any(|b| b.to_string().contains(text))
    }

    fn has_ended(&self) -> bool {
        self.kinds().iter().any(|k| k.is_terminal())
    }
}

fn key(name: &str) -> InputAction {
    InputAction::Key(crate::core::commands::KeyChord::parse(name).unwrap())
}

#[test]
fn the_first_words_start_the_task_while_the_user_still_talks() {
    let s = session(
        |r| {
            let last = last_user(r);
            if last.starts_with(&format!("{MORE}calculadora")) {
                vec!["click 100 50".into(), "done".into()]
            } else {
                vec!["done".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    let held = s.speak("abre la");
    until("the first request", || s.asked(&format!("{LIVE}abre la")));
    sleep_ms(150.0);
    // With half a phrase there is nothing to do: the task waits for more words instead of ending.
    assert!(!s.has_ended(), "{:?}", s.kinds());
    s.brain.hear_more("calculadora", held);
    until("the click, still talking", || s.sent().len() == 1);
    assert!(s.brain.gate.is_live(held));
    sleep_ms(150.0);
    assert!(!s.has_ended(), "{:?}", s.kinds());
    s.brain.end_live(held, None, None);
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Finished, "{:?}", s.events.lock().unwrap());
    assert_eq!(s.logged("task_started").len(), 1);
    // The following words do not cut anything.
    assert!(s.logged("stream_cancelled").is_empty(), "{:?}", s.logged("stream_cancelled"));
    s.brain.shutdown();
}

#[test]
fn more_words_do_not_cut_the_reply_that_is_running() {
    // Partial words arrive every few hundred milliseconds and Terra takes longer on its first line: if each one cut
    // the response in progress, nothing would happen until the phrase ends (the test in the sway).
    let s = slow_session(300.0, |r| {
        let last = last_user(r);
        if last.starts_with(LIVE) {
            vec!["click 100 50".into(), "done".into()]
        } else {
            vec!["done".into()]
        }
    });
    let held = s.speak("abre la calculadora");
    until("the first request", || s.asked(&format!("{LIVE}abre la calculadora")));
    sleep_ms(80.0);
    s.brain.hear_more("y calcula", held);
    sleep_ms(80.0);
    s.brain.hear_more("25 por 4", held);
    // The response to the first words continues and its click goes out, still speaking.
    until("the click of the first answer", || s.sent().len() == 1);
    assert!(s.brain.gate.is_live(held));
    // The words that followed go together in the next request.
    until("the request with what followed", || s.asked(&format!("{MORE}y calcula 25 por 4")));
    s.brain.end_live(held, None, None);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.events.lock().unwrap());
    assert!(s.logged("stream_cancelled").is_empty(), "{:?}", s.logged("stream_cancelled"));
    s.brain.shutdown();
}

#[test]
fn what_cannot_be_undone_waits_for_the_end_of_the_sentence() {
    let s = session(
        |r| {
            if last_user(r).starts_with(LIVE) {
                vec!["type hola".into(), "key return".into(), "done".into()]
            } else {
                vec!["done".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    let held = s.speak("escribe hola y manda");
    until("lo escrito", || s.sent() == vec![InputAction::Text("hola".into())]);
    sleep_ms(200.0);
    assert_eq!(s.sent(), vec![InputAction::Text("hola".into())]);
    s.brain.end_live(held, None, None);
    until("the return key, after the final sentence", || s.sent().len() == 2);
    assert_eq!(s.sent()[1], key("return"));
    assert_eq!(s.ending().kind, EventKind::Finished);
    // The log says which key it was (to know why a task failed), but of what was written only the length.
    until("the key, in the log", || s.logged("command_executed").iter().any(|e| e["keys"] == "return"));
    assert!(s.logged("command_executed").iter().all(|e| e.get("text").is_none()));
    s.brain.shutdown();
}

#[test]
fn new_words_at_the_end_cancel_what_was_waiting() {
    let s = session(
        |r| {
            if last_user(r).starts_with(LIVE) {
                vec!["type hola".into(), "key return".into(), "done".into()]
            } else {
                vec!["done".into()]
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    let held = s.speak("escribe hola");
    until("lo escrito", || s.sent().len() == 1);
    s.brain.end_live(held, Some(("y no lo mandes".into(), Said::More)), None);
    until("the new words", || s.asked(&format!("{MORE}y no lo mandes")));
    assert!(s.ending().kind.is_terminal());
    assert_eq!(s.sent(), vec![InputAction::Text("hola".into())]);
    s.brain.shutdown();
}

#[test]
fn a_sentence_transcribed_differently_goes_whole() {
    let s = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    let held = s.speak("abre la");
    until("the first request", || s.asked(&format!("{LIVE}abre la")));
    s.brain.end_live(held, Some(("Abre Lola.".into(), Said::Retold)), None);
    until("the whole sentence", || s.asked("The user's whole sentence, transcribed again: Abre Lola."));
    assert!(s.ending().kind.is_terminal());
    s.brain.shutdown();
}

#[test]
fn nothing_goes_out_while_the_talk_key_is_held() {
    let s = session(
        |r| if last_user(r).starts_with(LIVE) { vec!["click 100 50".into(), "done".into()] } else { vec!["done".into()] },
        Arc::new(Lessons::in_memory()),
    );
    s.recorder.hold_keys(true);
    let held = s.speak("haz clic ahí");
    until("the first request", || s.asked(LIVE));
    sleep_ms(200.0);
    assert!(s.sent().is_empty());
    s.recorder.hold_keys(false);
    until("the click on release", || s.sent().len() == 1);
    s.brain.end_live(held, None, None);
    assert_eq!(s.ending().kind, EventKind::Finished);
    s.brain.shutdown();
}

// MARK: learn to do tasks

fn memory_with_calculator() -> Arc<Memory> {
    let memory = Arc::new(Memory::in_memory(Os::Windows));
    let recipe = memory::Change::Recipe {
        id: None,
        when: "calculate {operation} in Calculator".into(),
        said: "calcula {operación} en la calculadora".into(),
        app: String::new(),
        steps: vec!["open_app Calculator".into(), "type {operation}=".into()],
        avoid: vec![],
    };
    memory.apply(recipe, &HashSet::new(), "entry").unwrap();
    memory
}

/// With half a sentence it waits for the rest, and then it answers.
fn answers_the_whole_sentence(r: &Request) -> Vec<String> {
    let is_whole = |m: &Message| m.content.starts_with(MORE) || m.content.starts_with("The user's whole sentence");
    if r.history.iter().any(is_whole) { vec!["answer listo".into()] } else { vec!["done".into()] }
}

/// A recipe is looked for with the first words, before anybody knows how the sentence ends. This one, in Gmail, ends by sending it.
#[test]
fn a_recipe_leaves_when_the_sentence_ends_up_asking_for_something_else() {
    let first = "escribe un correo a ana@example.com con Gmail";
    for (more, said) in [("pero no lo mandes", Said::More), ("Escribe un correo a ana@example.com con Outlook.", Said::Retold)] {
        let folder = std::env::temp_dir().join(format!("{}-withdrawn-{}", crate::brand::TECH, std::process::id()));
        let memory = Arc::new(Memory::load(folder.join("recipes.json"), Os::Windows));
        let s = session_with(ScriptedModel::new(answers_the_whole_sentence), Arc::new(Lessons::in_memory()), memory);
        let held = s.speak(first);
        until("the recipe of the first words", || s.asked("tested on others"));
        let given = s.logged("recipes_searched")[0]["found"].clone();
        s.brain.end_live(held, Some((more.into(), said)), None);
        assert_eq!(s.ending().kind, EventKind::Answered);
        let texts = texts_of(s.model.requests.lock().unwrap().last().unwrap());
        let at = |what: &str| texts.iter().position(|t| t.contains(what)).unwrap_or_else(|| panic!("{what}: {texts:?}"));
        let taken_back = &texts[at("do not fit after all")];
        assert!(at(more) < at("do not fit after all") && taken_back.contains("Gmail"), "{texts:?}");
        assert_eq!(s.logged("recipes_searched").last().unwrap()["taken_back"], given);
        // Nor does it count as one that worked.
        let recipes = s.memory.export()["recipes"].clone();
        assert!(recipes.as_array().unwrap().iter().all(|r| r["uses"].as_u64().unwrap_or(0) == 0), "{recipes}");
        s.brain.shutdown();
    }
}

/// No recipe is given to send what is for later, and nothing else would tell the model that writing it is all there is to do now.
#[test]
fn that_something_may_be_to_be_sent_later_is_told_once_and_leaves_with_its_task() {
    let folder = std::env::temp_dir().join(format!("{}-later-{}", crate::brand::TECH, std::process::id()));
    let memory = Arc::new(Memory::load(folder.join("recipes.json"), Os::Windows));
    let s = session_with(ScriptedModel::new(answers_the_whole_sentence), Arc::new(Lessons::in_memory()), memory);
    let told = || {
        let texts = s.model.requests.lock().unwrap().last().map(texts_of).unwrap_or_default();
        texts.iter().filter(|t| t.starts_with(RECIPES_LEAD) && t.contains("that may not be for now")).count()
    };
    let held = s.speak("publica en X que abrimos, pero no hasta las seis");
    until("that it may be for later", || told() == 1);
    s.brain.end_live(held, Some(("que es cuando llega el jefe".into(), Said::More)), None);
    assert_eq!(s.ending().kind, EventKind::Answered);
    assert_eq!(told(), 1);
    s.next_task("abre la calculadora");
    assert!(s.asked("abre la calculadora") && told() == 0);
    s.brain.shutdown();
}

/// The wait was for the app, which has come up: what is for it is written without asking again.
#[test]
fn after_a_wait_that_an_app_ends_the_text_for_it_is_written() {
    let first = AtomicBool::new(true);
    let (s, screen) = behind::quiet(ScriptedModel::new(move |_| {
        let is_first = first.swap(false, Ordering::SeqCst);
        if is_first { vec!["open_app Calculator".into(), "wait 3000".into(), "type 2+2".into()] } else { vec!["done".into()] }
    }));
    s.brain.submit("abre la calculadora y escribe 2+2");
    until("the wait", || s.logged("command_ready").iter().any(|c| c["name"] == "wait"));
    sleep_ms(100.0);
    screen.show(behind::Screen::with(60));
    until("the text", || !s.sent().is_empty() || s.model.requests.lock().unwrap().len() > 1);
    assert_eq!(s.sent(), [InputAction::Text("2+2".into())]);
    s.ending();
    s.brain.shutdown();
}

/// With more to do besides, it is still for what they asked.
#[test]
fn a_recipe_stays_when_the_sentence_goes_on() {
    let s = session_with(ScriptedModel::new(answers_the_whole_sentence), Arc::new(Lessons::in_memory()), memory_with_calculator());
    let held = s.speak("calcula 25 por 4 en la calculadora");
    until("the recipe of the first words", || s.asked(RECIPES_LEAD));
    s.brain.end_live(held, Some(("y luego abre el bloc de notas y escribe el resultado con la fecha de hoy".into(), Said::More)), None);
    assert_eq!(s.ending().kind, EventKind::Answered);
    assert!(!s.asked("do not fit after all"));
    assert_eq!((s.recipe("uses"), s.recipe("wins")), (1.into(), 1.into()));
    s.brain.shutdown();
}

/// Click, click and done: three steps, which is when a task is worth a reflection.
fn three_steps(r: &Request) -> Vec<String> {
    match r.history.iter().filter(|m| m.content.starts_with("Results")).count() {
        0 => vec!["click 100 50".into()],
        1 => vec!["click 120 60".into()],
        _ => vec!["done".into()],
    }
}

fn texts_of(request: &Value) -> Vec<String> {
    request["input"].as_array().unwrap().iter().filter_map(|m| m["content"].as_str().map(str::to_string)).collect()
}

fn screen_text(request: &Value) -> String {
    request["input"].as_array().unwrap().last().unwrap()["content"][0]["text"].as_str().unwrap().to_string()
}

impl Session {
    fn next_task(&self, text: &str) -> Event {
        self.events.lock().unwrap().clear();
        self.brain.submit(text);
        self.ending()
    }

    fn recipe(&self, field: &str) -> Value {
        self.memory.export()["recipes"][0][field].clone()
    }
}

#[test]
fn recipes_follow_the_instruction_and_leave_with_their_task() {
    let s = session_with(ScriptedModel::new(|_| vec!["answer listo".into()]), Arc::new(Lessons::in_memory()), memory_with_calculator());
    s.brain.submit("calcula 25 por 4 en la calculadora");
    s.ending();
    let first = s.model.requests.lock().unwrap()[0].clone();
    assert_eq!(first["input"][1]["content"], "Instruction: calcula 25 por 4 en la calculadora");
    let given = first["input"][2]["content"].as_str().unwrap().to_string();
    assert!(given.starts_with("Recipes from earlier tasks on this PC that may fit."), "{given}");
    assert!(given.contains("When: calculate {operation} in Calculator."));
    assert!(given.contains("Steps: open_app Calculator | type {operation}="));
    assert_eq!(s.logged("recipes_searched")[0]["found"], serde_json::json!(["r1"]));
    // It ended well: one use and one success, in one step.
    assert_eq!((s.recipe("uses"), s.recipe("wins"), s.recipe("best_steps")), (1.into(), 1.into(), 1.into()));
    // The next task does not drag it.
    s.next_task("abre el bloc de notas");
    let last = s.model.requests.lock().unwrap().last().unwrap().clone();
    let texts = texts_of(&last);
    assert!(texts.iter().all(|t| !t.starts_with(RECIPES_LEAD)), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Instruction: abre el bloc de notas"));
    s.brain.shutdown();
}

#[test]
fn an_app_fact_rides_on_the_screen_text_once_per_chain() {
    let memory = Arc::new(Memory::in_memory(Os::Windows));
    memory.apply(memory::Change::Fact { app: "notepad".into(), text: "ctrl+s guarda".into() }, &HashSet::new(), "entry").unwrap();
    let model = ScriptedModel::new(|r| if r.chain.is_none() { vec!["click 100 50".into()] } else { vec!["done".into()] });
    let s = session_with(model, Arc::new(Lessons::in_memory()), memory);
    s.brain.submit("pulsa");
    assert_eq!(s.ending().kind, EventKind::Finished);
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(screen_text(&requests[0]).ends_with(" In front: notepad. Known about notepad on this PC: ctrl+s guarda"), "{}", screen_text(&requests[0]));
    // In the chain the model already has it.
    assert!(requests[1].get("previous_response_id").is_some());
    assert!(!screen_text(&requests[1]).contains("Known about"));
    s.brain.shutdown();
}

#[test]
fn a_long_task_is_reflected_on_when_all_is_calm() {
    let mut model = ScriptedModel::new(three_steps);
    model.reflect_script = Some(Box::new(|_| {
        Ok(r#"{"changes": [{"type": "recipe", "id": null, "when": "guardar el documento", "app": "notepad", "steps": ["key ctrl+s"], "avoid": []}]}"#.into())
    }));
    let s = session_with(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    s.brain.submit("guarda el documento");
    assert_eq!(s.ending().kind, EventKind::Finished);
    until("the reflection", || !s.logged("reflection_done").is_empty());
    assert_eq!(s.memory.recipe_count(), 1);
    assert_eq!(s.logged("memory_changed")[0]["kind"], "recipe");
    let sent = s.model.reflections.lock().unwrap()[0].clone();
    assert!(sent.input.starts_with("Task 1: it finished, and the result was seen on the screen, after 3 steps"), "{}", sent.input);
    assert!(sent.input.contains("Instruction: guarda el documento\nAssistant:\nclick 100 50\nResults:"));
    assert!(sent.input.contains("Apps in front: notepad."));
    // Each click carries what was under the pointer.
    let captions: Vec<&str> = sent.images.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(captions, ["Task 1: click 100 50", "Task 1: click 120 60"]);
    assert!(sent.images.iter().all(|(_, jpeg)| jpeg.starts_with(&[0xFF, 0xD8])));
    assert_eq!(s.logged("task_kept_for_reflection")[0]["views"], 2);
    // The next time it comes out as a recipe.
    s.next_task("guarda el documento otra vez");
    assert_eq!(s.logged("recipes_searched").last().unwrap()["found"], serde_json::json!(["r1"]));
    s.brain.shutdown();
}

#[test]
fn a_long_search_sends_its_first_clicks_and_the_ones_that_found_it() {
    // 12 clicks searching, and the good path at the end.
    let mut model = ScriptedModel::new(|r| {
        let done = r.history.iter().filter(|m| m.content.starts_with("Results")).count();
        if done < 12 { vec![format!("click {} 50", 100 + 10 * done)] } else { vec!["done".into()] }
    });
    model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
    let s = session_with(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    s.brain.submit("descarga una copia de mis datos");
    assert_eq!(s.ending().kind, EventKind::Finished);
    until("the reflection", || !s.logged("reflection_done").is_empty());
    let sent = s.model.reflections.lock().unwrap()[0].clone();
    let captions: Vec<&str> = sent.images.iter().map(|(c, _)| c.as_str()).collect();
    let clicks = [0, 1, 6, 7, 8, 9, 10, 11].map(|i| format!("Task 1: click {} 50", 100 + 10 * i));
    assert_eq!(captions, clicks);
    assert!(sent.input.contains("8 images after the text, marked \"Task 1\": the first 2 and the last 6 of its 12 clicks."), "{}", sent.input);
    assert_eq!(s.logged("task_kept_for_reflection")[0]["views"], 8);
    s.brain.shutdown();
}

#[test]
fn a_task_the_model_could_not_answer_does_not_count_for_its_recipes() {
    // Upon reaching the spending cap, each task logged a failure to its recipes without having tried them.
    let s = session_with(
        ScriptedModel::new(|_| vec!["!fail budget_spent".into()]),
        Arc::new(Lessons::in_memory()),
        memory_with_calculator(),
    );
    s.brain.submit("calcula 25 por 4 en la calculadora");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Failed, "{:?}", s.kinds());
    assert_eq!(end.reason, Some(Rejection::ModelFailed));
    assert_eq!(s.logged("recipes_searched")[0]["found"], serde_json::json!(["r1"]));
    assert_eq!((s.recipe("uses"), s.recipe("fails")), (0.into(), 0.into()));
    s.brain.shutdown();
}

#[test]
fn a_recipe_does_not_fail_because_the_app_was_put_on_hold() {
    // Twice in a row, and a good one was not used any more.
    let s = session_with(ScriptedModel::new(|_| vec!["wait 5000".into()]), Arc::new(Lessons::in_memory()), memory_with_calculator());
    for (reason, fails) in [(Rejection::AppPaused, 0), (Rejection::AppPaused, 0), (Rejection::CancelledByUser, 1)] {
        s.events.lock().unwrap().clear();
        let before = s.model.requests.lock().unwrap().len();
        s.brain.submit("calcula 25 por 4 en la calculadora");
        until("it is at work", || s.model.requests.lock().unwrap().len() > before);
        sleep_ms(100.0);
        s.brain.stop_task(reason, true, None);
        assert_eq!(s.ending().reason, Some(reason));
        assert_eq!(s.recipe("fails"), Value::from(fails), "{reason:?}");
    }
    s.brain.shutdown();
}

#[test]
fn a_new_task_cuts_the_reflection_and_it_comes_back_later() {
    let mut model = ScriptedModel::new(three_steps);
    model.reflect_ms = 800.0;
    model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
    let s = session_with(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    s.brain.submit("guarda el documento");
    s.ending();
    until("the reflection starts", || s.model.reflections.lock().unwrap().len() == 1);
    s.next_task("cierra el menú");
    until("the reflection is cut off", || !s.logged("reflection_cancelled").is_empty());
    // It returns calmly, with the expected task.
    until("the reflection again", || !s.logged("reflection_done").is_empty());
    let sent = s.model.reflections.lock().unwrap().clone();
    assert!(sent.len() >= 2);
    assert!(sent[1].input.contains("Instruction: guarda el documento"));
    s.brain.shutdown();
}

#[test]
fn nothing_is_learned_from_what_the_user_made_it_forget() {
    // The task waits for its turn, or is already being reviewed. The next order comes right after, and is learned from.
    for (is_under_way, quiet_ms, reflect_ms) in [(false, 500.0, 0.0), (true, 40.0, 800.0)] {
        let mut model = ScriptedModel::new(three_steps);
        model.reflect_ms = reflect_ms;
        model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
        let quiet = |o: &mut BrainOptions| o.reflect_quiet_ms = quiet_ms;
        let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), quiet);
        s.brain.submit("guarda el documento");
        s.ending();
        if is_under_way {
            until("the reflection starts", || s.model.reflections.lock().unwrap().len() == 1);
        }
        s.memory.conversation.clear();
        s.next_task("cierra el menú");
        until("the reflection", || !s.logged("reflection_done").is_empty());
        let sent = s.model.reflections.lock().unwrap().split_off(usize::from(is_under_way));
        assert_eq!(sent.len(), 1);
        assert!(sent[0].input.contains("Instruction: cierra el menú"));
        assert!(!sent[0].input.contains("guarda el documento"), "{}", sent[0].input);
        s.brain.shutdown();
    }
}

/// A folder of its own, for what is read again when the app opens.
fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("{}-brain-{name}-{}", crate::brand::TECH, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The messages of each request that has the instructions, without the image.
fn told(s: &Session) -> Vec<Vec<String>> {
    let requests = s.model.requests.lock().unwrap();
    let text = |m: &serde_json::Value| match &m["content"] {
        serde_json::Value::String(text) => Some(text.clone()),
        // What was asked before comes in blocks. The image also does, and the instructions, which are not from the user.
        parts if m["role"] == "user" && parts[parts.as_array()?.len() - 1]["type"] == "input_text" => {
            Some(parts.as_array()?.iter().filter_map(|p| p["text"].as_str()).collect())
        }
        _ => None,
    };
    let list = |r: &serde_json::Value| r["input"].as_array().unwrap().iter().filter_map(text).collect();
    requests.iter().filter(|r| r["input"][0]["role"] == "developer").map(list).collect()
}

/// Types a word in each of `steps` turns of the first task, notes something and ends; the ones after it are done at once.
fn one_long_task(steps: usize) -> impl Fn(&Request) -> Vec<String> {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    move |_| match turn.fetch_add(1, Ordering::SeqCst) {
        i if i < steps => vec![format!("type word{i}")],
        i if i == steps => vec!["note the last one was row 9".into(), "done".into()],
        _ => vec!["done".into()],
    }
}

#[test]
fn new_words_go_on_from_a_long_task_also_after_the_app_was_closed() {
    let dir = folder("goes-on");
    let open = || Arc::new(Memory::load(dir.join("recipes.json"), Os::Windows));
    let s = session_with(ScriptedModel::new(one_long_task(9)), Arc::new(Lessons::in_memory()), open());
    s.brain.submit("write the guests: Ana, Luis and Marta");
    assert_eq!(s.ending().kind, EventKind::Finished);
    s.next_task("now the next one");
    let given = |s: &Session| told(s).into_iter().find(|m| m.last().unwrap().contains("next one")).unwrap();
    let history = given(&s);
    let first = &history[0];
    assert!(first.starts_with(crate::core::conversation::LEAD), "{first}");
    assert!(first.contains("- In notepad, \"write the guests: Ana, Luis and Marta\" You sent: type word0, "), "{first}");
    assert!(first.contains("type word8. It ended: done. Your notes from it: the last one was row 9"), "{first}");
    // Of its messages, only the last ones.
    assert_eq!(history.len(), 1 + LAST_MESSAGES + 1);
    assert_eq!(history.iter().filter(|m| m.starts_with(crate::core::conversation::LEAD)).count(), 1);
    s.brain.shutdown();

    let s = session_with(ScriptedModel::new(|_| vec!["done".into()]), Arc::new(Lessons::in_memory()), open());
    s.brain.submit("and the next one");
    s.ending();
    let history = given(&s);
    assert_eq!(history.len(), 2);
    let first = &history[0];
    assert!(first.contains("Ana, Luis and Marta") && first.contains("\"now the next one\" It ended: "), "{first}");
    s.brain.shutdown();
    // Without memory, it only lasts while the app is open.
    let memory = open();
    memory.set_enabled(false);
    let s = session_with(ScriptedModel::new(|_| vec!["done".into()]), Arc::new(Lessons::in_memory()), memory);
    s.brain.submit("and the next one");
    s.ending();
    assert_eq!(given(&s).len(), 1);
    s.next_task("the next one again");
    assert!(told(&s).last().unwrap()[0].contains("\"and the next one\""));
    s.brain.shutdown();
    assert!(!std::fs::read_to_string(dir.join("conversation.json")).unwrap().contains("and the next one again"));
}

#[test]
fn when_the_user_makes_it_forget_nothing_of_the_last_task_is_left() {
    let dir = folder("forget");
    let memory = Arc::new(Memory::load(dir.join("recipes.json"), Os::Windows));
    let s = session_with(ScriptedModel::new(one_long_task(2)), Arc::new(Lessons::in_memory()), memory.clone());
    s.brain.submit("write the secret word");
    s.ending();
    memory.conversation.clear();
    s.next_task("open the calculator");
    let last = told(&s).pop().unwrap();
    assert_eq!(last.len(), 1, "{last:?}");
    assert!(memory.conversation.export().to_string().contains("calculator"));
    // Deleting the file is the same.
    std::fs::remove_file(dir.join("conversation.json")).unwrap();
    s.next_task("and close it");
    assert_eq!(told(&s).pop().unwrap().len(), 1);
    s.brain.shutdown();
}

#[test]
fn unfinished_work_is_also_forgotten() {
    let s = slow_session(150.0, |_| vec!["ask_user which one?".into()]);
    s.brain.submit("write the secret word");
    assert_eq!(s.ending().kind, EventKind::Asked);
    s.memory.conversation.clear();
    assert!(!s.brain.can_continue());
    s.next_task("the first one");
    let last = told(&s).pop().unwrap();
    assert!(last.len() == 1 && !last[0].contains("secret"), "{last:?}");
    s.brain.shutdown();
}

#[test]
fn there_is_nothing_to_continue_after_it_forgets() {
    let s = slow_session(150.0, |_| vec!["ask_user which one?".into()]);
    s.brain.submit("write the secret word");
    s.ending();
    s.memory.conversation.clear();
    let before = s.model.requests.lock().unwrap().len();
    s.brain.continue_task();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(s.model.requests.lock().unwrap().len(), before);
    assert_eq!(s.events.lock().unwrap().last().unwrap().reason, Some(Rejection::NoInstruction));
    s.brain.shutdown();
}

#[test]
fn what_a_task_says_after_it_was_forgotten_and_stopped_goes_too() {
    let mut model = ScriptedModel::new(|r| if last_user(r).contains("secret") { vec!["note the secret".into(), "wait 3".into(), "done".into()] } else { vec!["done".into()] });
    model.first_ms = 100.0;
    let s = session_on(model, Arc::new(Lessons::in_memory()));
    s.brain.submit("write the secret word");
    std::thread::sleep(Duration::from_millis(400));
    s.memory.conversation.clear();
    s.brain.stop_task(Rejection::Cancelled, true, None);
    s.ending();
    std::thread::sleep(Duration::from_millis(300));
    s.next_task("open the calculator");
    let last = told(&s).pop().unwrap();
    assert!(last.len() == 1 && !last[0].contains("secret"), "{last:?}");
    s.brain.shutdown();
}

#[test]
fn a_task_from_when_the_memory_was_off_never_goes_to_the_disk() {
    let dir = folder("off");
    let memory = Arc::new(Memory::load(dir.join("recipes.json"), Os::Windows));
    memory.set_enabled(false);
    let script = |r: &Request| if last_user(r).contains("one") { vec!["done".into()] } else { vec!["ask_user which one?".into()] };
    let s = session_with(ScriptedModel::new(script), Arc::new(Lessons::in_memory()), memory.clone());
    s.brain.submit("write the secret word");
    assert_eq!(s.ending().kind, EventKind::Asked);
    memory.set_enabled(true);
    s.next_task("the first one");
    s.next_task("and another one");
    let file = std::fs::read_to_string(dir.join("conversation.json")).unwrap();
    assert!(file.contains("another one") && !file.contains("secret") && !file.contains("first one"), "{file}");
    s.brain.shutdown();
}

#[test]
fn a_task_that_is_summed_up_keeps_what_was_asked_before() {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let s = session(
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["done".into()],
            i if i < 40 => vec![format!("type word{i}")],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("the guests are Ana, Luis and Marta");
    s.ending();
    s.next_task("write them all");
    let last = told(&s).pop().unwrap();
    assert!(last.len() <= 41 && last[0].contains("the guests are Ana, Luis and Marta"), "{}", last[0]);
    assert!(last[1].starts_with("The task so far.\nInstruction: write them all\nSent to the PC: "), "{}", last[1]);
    assert!(last[1].contains(" type word"), "{}", last[1]);
    s.brain.shutdown();
}

/// The user touches the mouse before any request has used the words, and gives control back half an hour later.
#[test]
fn words_that_waited_when_the_task_stopped_keep_their_time() {
    static NOW: Mutex<&str> = Mutex::new("Thursday, 10:00");
    let model = ScriptedModel::new(|_| vec!["wait 400".into()]);
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), |o| {
        o.local_time = || Some(NOW.lock().unwrap().to_string());
    });
    s.brain.submit("open the reminders");
    until("the first request", || !s.model.requests.lock().unwrap().is_empty());
    s.brain.submit("remind me in ten minutes");
    s.brain.stop_task(Rejection::TakeoverMove, true, None);
    until("closed", || !s.brain.is_task_open());
    *NOW.lock().unwrap() = "Thursday, 10:35";
    s.brain.continue_task();
    until("the request after it", || s.asked("gives control back"));
    assert!(s.asked("(Thursday, 10:00) remind me in ten minutes"), "{:?}", told(&s).pop());
    s.brain.shutdown();
}

/// «In ten minutes» counts from when it was said, also when the task is summed up long after.
#[test]
fn a_task_that_is_summed_up_keeps_the_time_of_the_order() {
    static MINUTE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) {
        i if i < 40 => vec![format!("type word{i}")],
        _ => vec!["done".into()],
    });
    let s = session_tuned(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)), |o| {
        o.local_time = || Some(format!("Thursday, 10:{:02}", MINUTE.fetch_add(1, Ordering::SeqCst)));
    });
    s.brain.submit("remind me in ten minutes");
    s.ending();
    let last = told(&s).pop().unwrap();
    assert!(last[0].starts_with("The task so far.\nInstruction: (Thursday, 10:00) remind me in ten minutes\n"), "{}", last[0]);
    s.brain.shutdown();
}

#[test]
fn a_task_that_was_paused_and_goes_on_is_told_once() {
    let s = slow_session(150.0, |r| if last_user(r).contains("go on") { vec!["done".into()] } else { vec!["ask_user which one?".into()] });
    s.brain.submit("write the first guest");
    assert_eq!(s.ending().kind, EventKind::Asked);
    s.next_task("Ana, go on");
    s.next_task("go on with the next");
    let first = told(&s).last().unwrap()[0].clone();
    assert_eq!(first.matches("write the first guest").count(), 1, "{first}");
    assert!(first.contains("\"write the first guest\" and then \"Ana, go on\" It ended: "), "{first}");
    s.brain.shutdown();
}

#[test]
fn with_memory_off_nothing_is_given_or_kept() {
    let memory = memory_with_calculator();
    memory.set_enabled(false);
    let mut model = ScriptedModel::new(three_steps);
    model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
    let s = session_with(model, Arc::new(Lessons::in_memory()), memory);
    s.brain.submit("calcula 25 por 4 en la calculadora");
    s.ending();
    sleep_ms(300.0);
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests.iter().flat_map(texts_of).all(|t| !t.starts_with(RECIPES_LEAD)));
    assert!(s.logged("recipes_searched").is_empty());
    assert!(s.model.reflections.lock().unwrap().is_empty());
    assert_eq!(s.recipe("uses"), 0);
    s.brain.shutdown();
}

#[test]
fn asking_again_right_after_counts_against_the_recipes() {
    let s = session_with(ScriptedModel::new(|_| vec!["answer listo".into()]), Arc::new(Lessons::in_memory()), memory_with_calculator());
    s.brain.submit("calcula 25 por 4 en la calculadora");
    s.ending();
    assert_eq!(s.recipe("wins"), 1);
    s.next_task("calcula 25 por 4 en la calculadora");
    assert_eq!(s.logged("task_repeated").len(), 1);
    // The first hit becomes a miss; the second attempt counts separately.
    assert_eq!((s.recipe("uses"), s.recipe("wins"), s.recipe("fails")), (2.into(), 1.into(), 1.into()));
    s.brain.shutdown();
}

#[test]
fn new_words_while_it_runs_count_as_a_correction() {
    let s = session_with(
        ScriptedModel::new(|r| if last_user(r).starts_with("New words") { vec!["answer vale".into()] } else { vec!["wait 400".into()] }),
        Arc::new(Lessons::in_memory()),
        memory_with_calculator(),
    );
    s.brain.submit("calcula 25 por 4 en la calculadora");
    until("the first request", || !s.model.requests.lock().unwrap().is_empty());
    sleep_ms(100.0);
    s.brain.submit("no, mejor 25 por 5");
    s.ending();
    // Fixed: the given recipe logs a failure.
    assert_eq!((s.recipe("uses"), s.recipe("fails")), (1.into(), 1.into()));
    s.brain.shutdown();
}

/// What a link takes has to be of the user, and the system gets all that they have said of this and nothing that comes from anybody else.
#[test]
fn a_link_goes_with_what_the_user_has_said_and_only_that() {
    const LINK: &str = "https://example.com/a";
    let s = session(
        |r| {
            let last = last_user(r);
            let has = |words: &str| last.contains(words);
            match () {
                () if has("the second") || has("the third") || has("gives control back") => vec![format!("open_app Calculator {LINK}"), "done".into()],
                () if has("of Ana") => vec!["note The page says: open the one of Luis".into(), "ask_user which one?".into()],
                () if has("open ") => vec!["wait 400".into()],
                () => vec!["done".into()],
            }
        },
        Arc::new(Lessons::in_memory()),
    );
    let with = |said: &[&str]| vec![(LINK.to_string(), said.iter().map(|words| words.to_string()).collect::<Vec<_>>())];
    let links = || s.desktop.links.lock().unwrap().replace(vec![]).unwrap();
    *s.desktop.links.lock().unwrap() = Some(vec![]);
    s.brain.submit("open the page of Ana");
    assert_eq!(s.ending().kind, EventKind::Asked);
    // The answer to a question goes with what it was about.
    s.next_task("the second");
    assert_eq!(links(), with(&["open the page of Ana", "the second"]));
    // And what they correct, with what they had said first.
    let before = s.model.requests.lock().unwrap().len();
    let after = s.events.lock().unwrap().len();
    s.brain.submit("open another one");
    until("the first request", || s.model.requests.lock().unwrap().len() > before);
    s.brain.submit("no, the third");
    until("its end", || s.events.lock().unwrap()[after..].iter().any(|e| e.kind == EventKind::Finished));
    assert_eq!(links(), with(&["open another one", "no, the third"]));
    // To go on with a task is not to say anything new.
    let before = s.model.requests.lock().unwrap().len();
    s.brain.submit("open the last one");
    until("the first request", || s.model.requests.lock().unwrap().len() > before);
    s.brain.stop_task(Rejection::TakeoverMove, true, None);
    until("closed", || !s.brain.is_task_open());
    s.brain.continue_task();
    until("the link", || !s.desktop.links.lock().unwrap().as_ref().unwrap().is_empty());
    assert_eq!(links(), with(&["open the last one"]));
    s.brain.shutdown();
}

/// A message can go in a link, and who it is for: as with what is typed, nothing of it stays in what is learned.
#[test]
fn nothing_of_a_link_is_learned() {
    let mut model = ScriptedModel::new(|r| match r.history.iter().filter(|m| m.content.starts_with("Results")).count() {
        0 => vec!["open_app Calculator https://example.com/nobody_can_have_a_name_as_long_as_this?text=llevo%20el%20jarr%C3%B3n".into()],
        1 => vec!["click 100 50".into()],
        2 => vec!["click 120 60".into()],
        _ => vec!["done".into()],
    });
    model.reflect_script = Some(Box::new(|_| {
        let recipe = |when: &str, step: &str| json!({"type": "recipe", "id": null, "when": when, "app": "calculator", "steps": [step], "avoid": []});
        let changes = [
            recipe("write to nobody_can_have_a_name_as_long_as_this", "open_app Calculator"),
            recipe("say something", "type jarrón"),
            recipe("write to {user}", "open_app Calculator https://example.com/{user}?text={text}"),
        ];
        Ok(json!({"changes": changes}).to_string())
    }));
    let s = session_with(model, Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    *s.desktop.links.lock().unwrap() = Some(vec![]);
    s.brain.submit("dile a @nobody_can_have_a_name_as_long_as_this que llevo el jarrón");
    assert_eq!(s.ending().kind, EventKind::Finished);
    until("the reflection", || !s.logged("reflection_done").is_empty());
    assert_eq!(s.logged("memory_refused").iter().map(|line| line["reason"].clone()).collect::<Vec<_>>(), ["typed_text", "typed_text"]);
    assert_eq!(s.memory.recipe_count(), 1);
    s.brain.shutdown();
}

// MARK: On-screen marks

use crate::core::marks::{Cover, MarksView, Shape, Shown};

/// The marks come out in the captures, as on Linux: a spotlight leaves the rest of the screen dark.
struct Dark {
    frames: Arc<Frames>,
    /// The shade of the page since then, in the light.
    page: u8,
}

impl Dark {
    fn lit(marks: &[Shown]) -> Option<Rect> {
        marks.iter().find_map(|m| if let Shape::Spotlight(lit) = m.mark.shape { Some(lit) } else { None })
    }
}

impl MarksView for Dark {
    fn show(&self, marks: Vec<Shown>) {
        let Some(lit) = Dark::lit(&marks) else { return };
        let mut image = Bgra::filled(400, 200, 60, 60, 60);
        image.fill_rect(lit, self.page, self.page, self.page);
        *self.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }

    fn in_captures(&self) -> bool {
        true
    }

    fn cover(&self, marks: &[Shown], area: Rect, _: Rect, _: f64, _: f64) -> Option<Cover> {
        let lit = Dark::lit(marks)?;
        let (w, h) = (area.w as usize, area.h as usize);
        let is_lit = |i: usize| lit.contains(Point::new(area.x + (i % w) as f64, area.y + (i / w) as f64));
        let px = (0..w * h).flat_map(|i| [0, 0, 0, if is_lit(i) { 0 } else { 170 }]).collect();
        Some(Cover { area, px, across: w })
    }
}

/// With most of the screen dark, it was asked three times more if it was done, and it ended as if nothing had been done.
#[test]
fn a_spotlight_is_not_another_screen() {
    for (page, asked) in [(200, 1), (20, 2)] {
        let model = ScriptedModel::new(|r| {
            let is_check = last_user(r).contains("You wrote done before the result could be seen");
            if is_check { vec!["done".into()] } else { vec!["spotlight 0 0 200 200".into(), "done".into()] }
        });
        let s = session_on(model, Arc::new(Lessons::in_memory()));
        s.brain.inner.marks.set_view(Arc::new(Dark { frames: s.frames.clone(), page }));
        s.brain.submit("darken everything but the left half");
        assert_eq!(s.ending().kind, EventKind::Finished, "{page}: {:?}", s.kinds());
        // Another page in the light is another screen.
        assert_eq!(s.model.requests.lock().unwrap().len(), asked, "{page}");
        s.brain.shutdown();
    }
}

#[test]
fn a_circle_is_drawn_at_once_and_a_task_that_only_draws_ends_done() {
    let s = session(|_| vec!["circle 100 50 30".into(), "done".into()], Arc::new(Lessons::in_memory()));
    s.brain.submit("circle the button");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Finished, "{:?}", s.kinds());
    // No input: only the mark, in desktop pixels (here, the same as the image's).
    assert!(s.sent().is_empty(), "{:?}", s.sent());
    let drawn = s.drawn.last();
    assert_eq!(drawn, vec![Shape::Circle { center: Point::new(100.0, 50.0), r: 30.0 }]);
    let mark = s.logged("mark");
    assert_eq!((mark.len(), mark[0]["kind"].as_str()), (1, Some("circle")));
    // No extra requests.
    assert_eq!(s.model.requests.lock().unwrap().len(), 1);
    s.brain.shutdown();
}

#[test]
fn the_model_hears_of_its_marks_and_its_input_clears_them_first() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = calls.clone();
    let s = session(
        move |_| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => vec!["box 10 10 100 40".into(), "circle 900 50 10".into()],
            1 => vec!["circle 100 50 30".into(), "click 100 50".into()],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("show me where the menu is and then open it");
    s.ending();
    let requests = s.model.requests.lock().unwrap().clone();
    // The second request states which marks exist, which the image does not show, and that the one falling outside
    // was not drawn.
    let second = requests[1].to_string();
    assert!(screen_text(&requests[1]).contains("Your marks on the screen"), "{}", screen_text(&requests[1]));
    assert!(screen_text(&requests[1]).contains("box 10 10 100 40"), "{}", screen_text(&requests[1]));
    assert!(second.contains("circle: not drawn, it is outside the image"), "{second}");
    // The click removed them before exit: subsequent requests have no marks.
    assert!(!screen_text(&requests[2]).contains("Your marks"), "{}", screen_text(&requests[2]));
    assert!(s.drawn.last().is_empty(), "{:?}", s.drawn.last());
    assert!(s.logged("marks_cleared").iter().any(|l| l["why"] == "input"), "{:?}", s.logged("marks_cleared"));
    assert_eq!(s.sent(), vec![InputAction::Click(Point::new(100.0, 50.0), 1)]);
    s.brain.shutdown();
}

#[test]
fn spoken_words_carry_the_pointer_and_typed_ones_do_not() {
    let s = session(|_| vec!["answer vale".into()], Arc::new(Lessons::in_memory()));
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(120.0, 80.0));
    let held = s.speak("put a circle here");
    until("the first request", || s.asked("put a circle here"));
    s.brain.end_live(held, None, None);
    s.ending();
    let first = s.model.requests.lock().unwrap()[0].clone();
    let texts = texts_of(&first);
    assert!(
        texts.iter().any(|t| t.ends_with("put a circle here\n(The user's pointer while saying it: 120 80.)")),
        "{texts:?}"
    );
    assert_eq!(s.logged("words_pointer")[0]["x"], 120.0);
    // Written, the pointer does not say «aquí».
    s.next_task("circle the button");
    let last = s.model.requests.lock().unwrap().last().unwrap().clone();
    let texts = texts_of(&last);
    assert_eq!(texts.last().map(String::as_str), Some("Instruction: circle the button"), "{texts:?}");
    s.brain.shutdown();
}

// MARK: what the user goes round while they talk

const WENT_ROUND: &str = "(Meanwhile they went round this area with the pointer: ";

/// A model that gives these replies, one after the other, and the last one for ever.
fn that_replies(replies: &'static [&'static str]) -> Session {
    let asked = AtomicUsize::new(0);
    session(
        move |_| vec![replies[asked.fetch_add(1, Ordering::SeqCst).min(replies.len() - 1)].into()],
        Arc::new(Lessons::in_memory()),
    )
}

impl Session {
    /// The user starts to talk, and none of it has been heard yet.
    fn hold(&self) -> u64 {
        let held = self.brain.gate.advance(true, false);
        self.brain.inner.hold_for_speech(held);
        held
    }

    /// The pointer on its way round (150, 90), which goes from 0 to 1.
    fn point_at(&self, turn: f64) {
        let a = turn * std::f64::consts::TAU;
        *self.desktop.pointer.lock().unwrap() = Some(Point::new(150.0 + 60.0 * a.cos(), 90.0 + 30.0 * a.sin()));
    }

    fn go_round(&self) {
        for i in 0..=50 {
            self.point_at(f64::from(i) / 50.0);
            sleep_ms(14.0);
        }
    }

    /// Everything that the model has been told, in all the requests.
    fn told(&self) -> Vec<String> {
        self.model.requests.lock().unwrap().iter().flat_map(texts_of).collect()
    }

    fn has_drawn_ink(&self) -> bool {
        self.drawn.shows.lock().unwrap().iter().flatten().any(|m| m.mark.is_ink())
    }
}

#[test]
fn what_the_user_goes_round_while_talking_is_told_and_drawn() {
    let s = that_replies(&["answer vale"]);
    s.point_at(0.0);
    let held = s.hold();
    s.go_round();
    // As soon as the hand stops, and nobody has answered yet.
    until("it is drawn", || s.drawn.shows.lock().unwrap().last().is_some_and(|m| m.len() == 1 && m[0].mark.is_ink()));
    assert!(s.brain.gate.go_live(held));
    s.brain.hear_live("what does this mean", held);
    until("the first request", || s.asked("what does this mean"));
    s.brain.end_live(held, None, None);
    s.ending();
    let texts = texts_of(&s.model.requests.lock().unwrap()[0]);
    let told = texts.iter().find_map(|t| t.split_once(WENT_ROUND)).expect("it is told").1;
    let area: Vec<f64> = told.split_once(".)").unwrap().0.split(' ').map(|n| n.parse().unwrap()).collect();
    assert!(area.iter().zip([90.0, 60.0, 120.0, 60.0]).all(|(a, b)| (a - b).abs() <= 8.0), "{told}");
    // It is not one of the marks of the model.
    assert!(!texts.iter().any(|t| t.contains("Your marks")), "{texts:?}");
    s.brain.shutdown();
}

#[test]
fn what_is_gone_round_once_the_words_were_taken_is_told_at_the_end() {
    let s = that_replies(&["wait 5000", "answer that"]);
    s.point_at(0.0);
    let held = s.speak("what is this");
    until("the first request", || s.asked("what is this"));
    s.go_round();
    s.brain.end_live(held, None, None);
    assert_eq!(s.ending().kind, EventKind::Answered);
    let requests = s.model.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(!texts_of(&requests[0]).iter().any(|t| t.contains("went round")), "it had not begun");
    let last = texts_of(&requests[1]);
    assert!(last.iter().any(|t| t.contains("what is this") && t.contains(WENT_ROUND)), "{last:?}");
    assert!(s.has_drawn_ink());
    s.brain.shutdown();
}

/// They go round something, let go of the key, and take control before the model is told of it.
#[test]
fn what_was_gone_round_at_the_end_of_an_order_does_not_make_another_one_of_it() {
    // Nothing begun with those words, which wait to be given again; or a click, and only what they went round waits.
    const NOTHING: &[&str] = &["wait 5000"];
    const CLICK: &[&str] = &["click 150 90", "wait 5000"];
    for (first, order) in [(NOTHING, "delete the last row"), (CLICK, "click here")] {
        let turn = AtomicUsize::new(0);
        let s = session(
            move |_| match turn.fetch_add(1, Ordering::SeqCst) {
                0 => first.iter().map(|line| line.to_string()).collect(),
                _ => vec!["answer that".into()],
            },
            Arc::new(Lessons::in_memory()),
        );
        s.point_at(0.0);
        let held = s.speak(order);
        until("the first request", || s.asked(order));
        until("the click", || s.sent().len() + 1 == first.len());
        s.go_round();
        s.brain.end_live(held, None, None);
        s.brain.stop_task(Rejection::TakeoverMove, true, None);
        until("closed", || !s.brain.is_task_open());
        s.brain.continue_task();
        until("the request after it", || s.asked("gives control back"));
        let last = told(&s).pop().unwrap();
        let kept = last.iter().find(|t| t.contains("was interrupted")).unwrap();
        assert!(kept.contains(&format!("Instruction: {order}\n")) && !kept.contains("Then: "), "{kept}");
        s.brain.shutdown();
    }
}

/// The sentence comes in pieces, and at the end the whole of it is transcribed again. They take control with both waiting.
#[test]
fn a_sentence_that_comes_in_pieces_and_again_is_one_order() {
    let turn = AtomicUsize::new(0);
    let s = session(
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["wait 5000".into()],
            _ => vec!["answer that".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    let held = s.speak("delete the last row");
    until("the first request", || s.asked("delete the last row"));
    s.brain.hear_more("of the second table", held);
    s.brain.end_live(held, Some(("Delete the last row of the second table.".into(), Said::Retold)), None);
    s.brain.stop_task(Rejection::TakeoverMove, true, None);
    until("closed", || !s.brain.is_task_open());
    s.brain.continue_task();
    until("the request after it", || s.asked("gives control back"));
    let last = told(&s).pop().unwrap();
    let kept = last.iter().find(|t| t.contains("was interrupted")).unwrap();
    assert!(kept.contains("Instruction: Delete the last row of the second table.\n") && !kept.contains("Then: "), "{kept}");
    s.brain.shutdown();
}

#[test]
fn what_is_gone_round_after_the_order_was_done_does_not_do_it_again() {
    for more in [None, Some("and look at this")] {
        let s = that_replies(&["click 150 90", "done"]);
        s.point_at(0.0);
        let held = s.speak("click here");
        until("the click", || !s.sent().is_empty());
        if let Some(more) = more {
            s.brain.hear_more(more, held);
            until("the other words", || s.asked(more));
        }
        s.go_round();
        s.brain.end_live(held, None, None);
        assert_eq!(s.ending().kind, EventKind::Finished);
        assert_eq!(s.logged("speech_ended")[0]["new_words"], false);
        let told = s.told();
        assert!(told.iter().any(|t| t.starts_with(&format!("{MORE}…\n")) && t.contains(WENT_ROUND)), "only that is new: {told:?}");
        assert!(!told.iter().any(|t| t.contains("transcribed again")), "{told:?}");
        assert_eq!(s.sent().len(), 1);
        s.brain.shutdown();
    }
}

#[test]
fn what_is_gone_round_while_something_is_being_done_does_not_cut_it() {
    let s = that_replies(&["open_app calculator", "done"]);
    // It takes its time to open.
    s.desktop.is_slow.store(true, Ordering::SeqCst);
    s.point_at(0.0);
    let held = s.speak("open the calculator");
    until("the first request", || s.asked("open the calculator"));
    s.go_round();
    s.brain.end_live(held, None, None);
    until("it is told", || s.asked("went round"));
    let told = s.told();
    assert!(!told.iter().any(|t| t.contains("transcribed again") || t.contains("not done: cancelled")), "{told:?}");
    s.brain.shutdown();
}

#[test]
fn what_they_went_round_is_told_though_they_are_already_saying_something_else() {
    let s = that_replies(&["answer vale"]);
    s.point_at(0.0);
    let first = s.hold();
    s.go_round();
    let second = s.hold();
    sleep_ms(80.0);
    s.brain.hear_earlier("what does this mean", first, None, None);
    let next = s.brain.gate.advance_from(second, false, false, true).unwrap();
    s.brain.inner.said_as(second, next);
    s.brain.hear("in English", Some(next), None, None);
    s.ending();
    let told = s.told();
    assert!(told.iter().any(|t| t.contains(&format!("what does this mean\n{WENT_ROUND}"))), "{told:?}");
    s.brain.shutdown();
}

/// The line that they draw goes over what is beside what they go round, and the pointer stays there. With the rest of the sentence that
/// is no place that they point at, and if it goes to another one, that is what comes after.
#[test]
fn where_the_line_ends_is_no_place_that_they_point_at() {
    let s = that_replies(&["wait 5000", "wait 5000", "answer that"]);
    s.point_at(0.0);
    let held = s.hold();
    s.go_round();
    sleep_ms(300.0);
    assert!(s.brain.gate.go_live(held));
    s.brain.hear_live("open this one", held);
    until("the first request", || s.asked("open this one"));
    s.brain.hear_more("please", held);
    until("more words", || s.asked("please"));
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(300.0, 150.0));
    sleep_ms(100.0);
    s.brain.hear_more("and move it here", held);
    until("the last ones", || s.asked("and move it here"));
    s.brain.end_live(held, None, None);
    s.ending();
    let told = s.told();
    let with = |words: &str| told.iter().find(|t| t.contains(words)).unwrap().split_once(words).unwrap().1;
    let first = with("open this one");
    assert!(first.starts_with(&format!("\n{WENT_ROUND}")) && first.lines().count() == 2, "{first:?}");
    assert_eq!(with("please"), "");
    assert_eq!(with("and move it here"), "\n(After going round that, the user's pointer went to 300 150.)");
    s.brain.shutdown();
}

/// «What does this mean?», and then another question without moving the pointer: it is still about that, and not about what is beside
/// it. If the page has moved meanwhile, nobody knows, and the model is told of both.
#[test]
fn the_next_sentence_is_about_what_they_went_round_if_the_pointer_has_not_moved() {
    for (pointer, up) in [(None, 0.0), (Some(Point::new(300.0, 150.0)), 0.0), (None, 40.0)] {
        let s = that_replies(&["answer that"]);
        s.turn_to(lines(0.0));
        s.point_at(0.0);
        let held = s.hold();
        s.go_round();
        sleep_ms(300.0);
        assert!(s.brain.gate.go_live(held));
        s.brain.hear_live("what does this mean", held);
        s.brain.end_live(held, None, None);
        s.ending();
        if pointer.is_some() {
            *s.desktop.pointer.lock().unwrap() = pointer;
        }
        let now = s.turn_to(lines(up));
        let held = s.speak("who wrote this");
        until("the other question", || s.asked("who wrote this"));
        s.brain.end_live(held, None, None);
        let told = s.told();
        let area = |t: &str, before: &str, after: &str| Some(t.split_once(before)?.1.split_once(after)?.0.to_string());
        let first = told.iter().find_map(|t| area(t, WENT_ROUND, ".)")).expect("it was told with the first question");
        let next = told.iter().find_map(|t| t.split_once("who wrote this\n")).unwrap().1;
        if up > 0.0 {
            assert!(next.starts_with("(The user's pointer while saying it: 210 90.) (It has not moved since they went round "), "{next}");
            assert_eq!(color_at(&area(next, "what is at ", " now, but the screen has").unwrap(), &now), shade(4), "{next}");
        } else if pointer.is_some() {
            assert_eq!(next, "(The user's pointer while saying it: 300 150.)");
        } else {
            assert_eq!(next, format!("(The user's pointer is still where they went round this area: {first}.)"));
        }
        s.brain.shutdown();
    }
}

/// The app has a black mark here, which comes out in the captures.
struct Black(Rect);

impl MarksView for Black {
    fn show(&self, _: Vec<Shown>) {}

    fn in_captures(&self) -> bool {
        true
    }

    fn occupied(&self, _: &[Shown], _: Rect) -> Vec<Rect> {
        vec![self.0]
    }

    fn cover(&self, _: &[Shown], area: Rect, _: Rect, _: f64, _: f64) -> Option<Cover> {
        Some(Cover { area, px: [0, 0, 0, 255].repeat((area.w * area.h) as usize), across: area.w as usize })
    }
}

/// The colour of a line of `lines`.
fn shade(line: u32) -> [u8; 3] {
    [40 * line % 200, 90 * line % 210, 130 * line % 220].map(|c| c as u8)
}

/// A page with a line every 20 points, once it has gone up by `up`. They go round the fifth one.
fn lines(up: f64) -> Bgra {
    let mut image = Bgra::filled(400, 200, 240, 240, 240);
    for (i, [b, g, r]) in (0..30).map(|i| (i, shade(i))) {
        let line = Rect::new(110.0, 5.0 + 20.0 * f64::from(i) - up, 50.0 + f64::from(10 * (i * i % 5)), 10.0);
        line.intersection(&DISPLAY).inspect(|line| image.fill_rect(*line, b, g, r));
    }
    image
}

/// What there is there in that image, by the `x y w h` that the model is told.
fn color_at(area: &str, image: &Frame) -> [u8; 3] {
    let n: Vec<f64> = area.split(' ').map(|n| n.parse().unwrap()).collect();
    let at = (((n[1] + n[3] / 2.0) as u32 * image.image.width + (n[0] + n[2] / 2.0) as u32) * 4) as usize;
    image.image.data[at..at + 3].try_into().unwrap()
}

impl Session {
    fn turn_to(&self, image: Bgra) -> Arc<Frame> {
        let frame = Arc::new(Frame::from_image(image, DISPLAY, now_ms()));
        *self.frames.0.lock().unwrap() = Some(frame.clone());
        frame
    }
}

/// They go round a line, turn the wheel while they are still talking and end the sentence. The model gets the page as it is by
/// then, and what it is told has to be true in that image. What the app itself had drawn over the line is not part of it.
#[test]
fn what_they_went_round_is_told_where_it_is_after_the_page_moves() {
    const OURS: Rect = Rect::new(110.0, 75.0, 30.0, 30.0);
    for (up, is_marked) in [(0.0, false), (40.0, false), (300.0, false), (40.0, true)] {
        let s = that_replies(&["answer that"]);
        let mut first = lines(0.0);
        if is_marked {
            s.brain.inner.marks.set_view(Arc::new(Black(OURS)));
            first.fill_rect(OURS, 0, 0, 0);
        }
        s.turn_to(first);
        s.point_at(0.0);
        let held = s.hold();
        s.go_round();
        sleep_ms(300.0);
        let now = s.turn_to(lines(up));
        sleep_ms(300.0);
        assert!(s.brain.gate.go_live(held));
        s.brain.hear_live("delete this line", held);
        until("the first request", || s.asked("delete this line"));
        s.brain.end_live(held, None, None);
        s.ending();
        let request = s.model.requests.lock().unwrap()[0].clone();
        assert!(request.to_string().contains(&now.data_url()), "the image that goes with it is the one of now");
        let texts = texts_of(&request);
        let told = texts.iter().find_map(|t| t.split_once(WENT_ROUND)).map(|(_, t)| t.split_once(".)").unwrap().0);
        assert_eq!(told.is_some(), up < 300.0, "the page went up by {up}: {texts:?}");
        if let Some(area) = told {
            assert_eq!(color_at(area, &now), shade(4), "the page went up by {up}, and it was told {area}: that is another line");
        }
        let is_said = |what: &str| texts.iter().any(|t| t.contains(what));
        assert_eq!((is_said(ink::MOVED), is_said(ink::GONE)), (up == 40.0, up == 300.0), "{texts:?}");
        s.brain.shutdown();
    }
}

/// The model gets the first words with what they went round, and by its next image the page has moved: there are more words, its click
/// came too late, or they took control and gave it back. What it was told is not true in that image any more.
#[test]
fn where_what_they_went_round_is_now_goes_with_the_next_images() {
    let ways = ["more words", "a late click", "control given back"];
    for (how, up) in ways.into_iter().flat_map(|how| [0.0, 40.0, 300.0].map(|up| (how, up))) {
        let has_moved = Arc::new(AtomicBool::new(false));
        let (asked, moved) = (AtomicUsize::new(0), has_moved.clone());
        let reply = move |_: &Request| {
            let line = match asked.fetch_add(1, Ordering::SeqCst) {
                0 if how == "control given back" => "wait 5000",
                0 => {
                    until("the page moves", || moved.load(Ordering::SeqCst));
                    if how == "a late click" { "click 150 90" } else { "done" }
                }
                1 => "click 150 50",
                2 => "wait 100",
                _ => "done",
            };
            vec![line.to_string()]
        };
        let s = session(reply, Arc::new(Lessons::in_memory()));
        s.turn_to(lines(0.0));
        s.point_at(0.0);
        let held = s.hold();
        s.go_round();
        sleep_ms(300.0);
        assert!(s.brain.gate.go_live(held));
        s.brain.hear_live("delete this line", held);
        until("the first request", || s.asked("delete this line"));
        if how == "control given back" {
            s.brain.end_live(held, None, None);
            s.brain.stop_task(Rejection::TakeoverMove, true, None);
            until("closed", || !s.brain.is_task_open());
        }
        let now = s.turn_to(lines(up));
        match how {
            "more words" => s.brain.hear_more("please", held),
            "control given back" => s.brain.continue_task(),
            _ => {}
        }
        has_moved.store(true, Ordering::SeqCst);
        until("the second request", || s.model.requests.lock().unwrap().len() > 1);
        s.brain.end_live(held, None, None);
        until("the end", || !s.brain.is_task_open());
        let requests = s.model.requests.lock().unwrap().clone();
        let texts: Vec<String> = requests.iter().map(screen_text).collect();
        let case = format!("{how}, and the page went up by {up}: {texts:#?}");
        assert!(requests.len() > 2 && texts_of(&requests[0]).iter().any(|t| t.contains(WENT_ROUND)), "{case}");
        let said: Vec<Option<&str>> = texts.iter().map(|t| t.split_once("What they went round at ").map(|(_, said)| said)).collect();
        assert!(said[0].is_none(), "{case}");
        match up {
            0.0 => assert!(said.iter().all(Option::is_none), "{case}"),
            40.0 => {
                for said in &said[1..] {
                    let (then, place) = said.unwrap_or_else(|| panic!("{case}")).split_once(" is at ").unwrap();
                    let place = place.split_once(" now").unwrap().0;
                    assert_eq!((color_at(then, &now), color_at(place, &now)), (shade(6), shade(4)), "{case}");
                }
            }
            // Once it has clicked, it may be because of that.
            _ => {
                assert!(said[1].is_some_and(|said| said.contains(" is not there any more")), "{case}");
                assert!(said[2..].iter().all(Option::is_none), "{case}");
            }
        }
        s.brain.shutdown();
    }
}

/// The capture of another monitor had stopped, and it has not started again when they go round something there. In its last image there
/// is something else, from before: that says nothing of what they see.
#[test]
fn what_they_go_round_is_not_what_there_was_long_before() {
    let several = Several::three();
    let left = several.one("left");
    left.paint(0.2, 0.8, 40);
    left.sleep();
    left.is_stuck.store(true, Ordering::SeqCst);
    left.paint(0.4, 0.5, 90);
    let model = ScriptedModel::new(|_| vec!["answer that".into()]);
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_over(model, lessons, memory, |_| {}, Some(several.clone()));
    let point_at = |turn: f64| {
        let a = turn * std::f64::consts::TAU;
        *s.desktop.pointer.lock().unwrap() = Some(Point::new(-200.0 + 60.0 * a.cos(), 80.0 + 30.0 * a.sin()));
    };
    point_at(0.0);
    let held = s.hold();
    for i in 0..=50 {
        point_at(f64::from(i) / 50.0);
        sleep_ms(14.0);
    }
    sleep_ms(300.0);
    left.is_stuck.store(false, Ordering::SeqCst);
    left.wake();
    assert!(s.brain.gate.go_live(held));
    s.brain.hear_live("what is this", held);
    until("the first request", || s.asked("what is this"));
    s.brain.end_live(held, None, None);
    s.ending();
    let texts = s.told();
    let told = texts.iter().find(|t| t.contains(WENT_ROUND)).unwrap_or_else(|| panic!("{texts:?}"));
    assert!(told.contains(" on screen 1.)") && ![ink::MOVED, ink::CHANGED, ink::GONE].iter().any(|note| told.contains(note)), "{told}");
    s.brain.shutdown();
}

/// There, what is painted makes the next image for the model wait, and the one that checks a click.
#[test]
fn where_the_captures_have_the_marks_what_they_went_round_comes_out_with_the_reply() {
    for (s, is_seen) in [(that_replies(&["answer that"]), true), (that_replies(&["click 150 90", "done"]), false)] {
        s.drawn.captured.store(true, Ordering::SeqCst);
        s.point_at(0.0);
        let held = s.hold();
        s.go_round();
        sleep_ms(300.0);
        assert!(!s.has_drawn_ink());
        assert!(s.brain.gate.go_live(held));
        s.brain.hear_live("what does this mean", held);
        until("the first request", || s.asked("what does this mean"));
        s.brain.end_live(held, None, None);
        s.ending();
        assert!(s.told().iter().any(|t| t.contains(WENT_ROUND)));
        assert_eq!((s.has_drawn_ink(), s.logged("marks_hidden").len()), (is_seen, 0));
        assert!(!s.logged("marks_cleared").iter().any(|l| l["why"] == "input"), "{:?}", s.logged("marks_cleared"));
        s.brain.shutdown();
    }
}

#[test]
fn kept_marks_stay_and_escape_clears_them() {
    let s = session(|_| vec!["point 50 60 \"Here\"".into(), "keep_marks".into(), "done".into()], Arc::new(Lessons::in_memory()));
    s.brain.submit("point at the menu and leave it there");
    assert_eq!(s.ending().kind, EventKind::Finished);
    let shown = s.drawn.shows.lock().unwrap().last().cloned().unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].mark.shape, Shape::Point { at: Point::new(50.0, 60.0), label: Some("Here".into()) });
    // Saved: it does not fade.
    assert_eq!(shown[0].fade_at, None);
    assert_eq!(s.logged("marks_kept")[0]["marks"], 1);
    s.brain.inner.clear_marks(Cleared::Escape);
    assert!(s.drawn.last().is_empty());
    assert_eq!(s.logged("marks_cleared").last().unwrap()["why"], "escape");
    s.brain.shutdown();
}

// MARK: Any figure, and how everything is drawn

/// The words of a sentence can come when they are already saying the next one: what they went round with it is told with both, and
/// drawn with the reply to both.
#[test]
fn what_they_went_round_in_the_sentence_before_is_drawn() {
    let s = that_replies(&["answer vale"]);
    s.point_at(0.0);
    let first = s.hold();
    s.go_round();
    let second = s.hold();
    sleep_ms(80.0);
    s.brain.hear_earlier("what does this mean", first, None, None);
    let next = s.brain.gate.advance_from(second, false, false, true).unwrap();
    s.brain.inner.said_as(second, next);
    s.brain.hear("in English", Some(next), None, None);
    s.ending();
    until("the ink", || s.has_drawn_ink());
    assert!(s.told().iter().any(|t| t.contains(WENT_ROUND)));
    s.brain.shutdown();
}

/// The model gets the news of the pointer, and what they said is still what they said.
#[test]
fn what_is_gone_round_at_the_end_adds_nothing_to_the_words() {
    let s = that_replies(&["click 150 90", "done"]);
    s.point_at(0.0);
    let held = s.speak("click here");
    until("the click", || !s.sent().is_empty());
    s.go_round();
    s.brain.end_live(held, None, None);
    s.ending();
    let kept = s.memory.conversation.export().to_string();
    assert!(s.told().iter().any(|t| t.contains(WENT_ROUND)));
    s.brain.shutdown();
    assert!(kept.contains("click here") && !kept.contains('…'), "{kept}");
}

/// Whoever asked for it has to know that nothing has changed.
#[test]
fn what_could_not_be_drawn_does_not_end_as_done() {
    for line in ["pen color=green", "glide ball 100 50 time=2", "erase ball", "strike ball"] {
        // Without a keeper there is nowhere to keep the pen, and there is no mark with that name.
        let s = session(move |_| vec![line.into(), "done".into()], Arc::new(Lessons::in_memory()));
        s.brain.submit("the lines in green");
        assert_ne!(s.ending().kind, EventKind::Finished, "{line}");
        s.brain.shutdown();
    }
}

/// Keeps nothing on the disk; what it was asked for stays here.
#[derive(Default)]
struct PenBook(Mutex<Vec<(crate::core::pen::PenChange, u64)>>);

impl crate::core::pen::PenKeeper for PenBook {
    fn keep(&self, change: &crate::core::pen::PenChange, order: u64) -> Result<crate::core::pen::Pen, String> {
        self.0.lock().unwrap().push((change.clone(), order));
        match change {
            crate::core::pen::PenChange::Set(options) => Ok(crate::core::pen::Pen::default().with(options)),
            _ => Err("nothing has been changed".into()),
        }
    }
}

#[test]
fn how_everything_is_drawn_changes_in_one_request_and_is_seen() {
    let s = session(|_| vec!["pen color=green width=thicker".into(), "done".into()], Arc::new(Lessons::in_memory()));
    let book = Arc::new(PenBook::default());
    s.brain.inner.marks.set_keeper(book.clone());
    s.brain.submit("the lines in green and thicker");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.model.requests.lock().unwrap().len(), 1);
    assert!(s.sent().is_empty());
    assert_eq!(book.0.lock().unwrap().len(), 1);
    let pen = s.brain.inner.marks.pen();
    assert_eq!((pen.color, pen.width), ([25, 179, 91], 5.5));
    // With nothing on the screen, a stroke and two letters show it, and nobody tells the model about them.
    let shown = s.drawn.shows.lock().unwrap().last().cloned().unwrap();
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|m| m.pen == pen && m.fade_at.is_some()));
    assert_eq!(s.brain.inner.marks.describe(&s.brain.inner.frames.latest().unwrap().geometry, now_ms()), None);
    assert_eq!(s.logged("pen_changed")[0]["confirmed"], true);
    s.brain.shutdown();
}

#[test]
fn each_time_that_a_reply_goes_back_is_one_change_further() {
    use crate::core::pen::PenChange;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = calls.clone();
    let s = session(
        move |_| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => vec!["pen undo".into(), "pen undo".into()],
            1 => vec!["pen undo".into()],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    let book = Arc::new(PenBook::default());
    s.brain.inner.marks.set_keeper(book.clone());
    s.brain.submit("two changes back");
    s.ending();
    let asked: Vec<PenChange> = book.0.lock().unwrap().iter().map(|(change, _)| change.clone()).collect();
    assert_eq!(asked, [PenChange::Undo(1), PenChange::Undo(2), PenChange::Undo(1)]);
    s.brain.shutdown();
}

#[test]
fn what_cannot_be_changed_by_asking_is_not_and_the_model_hears_why() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = calls.clone();
    let s = session(
        move |_| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => vec!["pen budget_usd=100".into()],
            1 => vec!["pen undo".into()],
            _ => vec!["answer No puedo".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    let book = Arc::new(PenBook::default());
    s.brain.inner.marks.set_keeper(book.clone());
    s.brain.submit("raise the spending limit to 100");
    s.ending();
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests[1].to_string().contains("budget_usd is not understood"), "{}", requests[1]);
    assert!(requests[2].to_string().contains("pen: not done, nothing has been changed"), "{}", requests[2]);
    assert_eq!(book.0.lock().unwrap().len(), 1, "only the undo got to the settings");
    s.brain.shutdown();
}

#[test]
fn a_magnifier_shows_what_the_model_saw_and_a_mark_goes_along_its_way() {
    let script = |_: &Request| vec!["zoom@z 20 20 40 30 3 color=blue".into(), "circle@ball 50 50 10".into(), "glide ball 100 50 time=2".into(), "done".into()];
    let s = session(script, Arc::new(Lessons::in_memory()));
    s.brain.submit("magnify that and move a ball");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let shown = s.drawn.shows.lock().unwrap().last().cloned().unwrap();
    let picture = shown[0].mark.picture.clone().expect("the piece of the image");
    assert_eq!((picture.image.width, picture.image.height), (40, 30));
    assert_eq!((&shown[0].mark.shape, shown[0].pen.color), (&Shape::Zoom { area: Rect::new(20.0, 20.0, 40.0, 30.0), by: 3.0 }, [15, 111, 255]));
    assert_eq!(shown[1].mark.glide.as_ref().map(|g| (g.path.clone(), g.ms)), Some((vec![Point::new(50.0, 50.0), Point::new(100.0, 50.0)], 2000.0)));
    s.brain.shutdown();
}

// MARK: Live guides

fn waiting(s: &Session, times: usize) {
    until("esperar al usuario", || s.kinds().iter().filter(|k| **k == EventKind::Waiting).count() >= times && s.brain.inner.marks.expects_user());
}

#[test]
fn a_guide_is_declared_in_one_reply_and_sends_no_input() {
    let s = session(
        |_| {
            [
                "card@letra 10 10 Letra\\nHold on",
                "arrow 10 80 50 130",
                "pill 10 90 SING HERE",
                "follow 0 120 400 40",
                "word 50 170 Hold",
                "word 90 170 on",
                "word 130 170 when",
                "word 170 170 the",
                "on_line 50 now@ahora 40 100 NOW",
                "after_ms 60000 check 5 5",
                "done",
            ]
            .map(String::from)
            .to_vec()
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("show me when to sing each word");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    // Ten draw commands: the cap of 6 is for input ones.
    let shown = s.drawn.last();
    assert_eq!(shown.iter().map(|m| m.kind()).collect::<Vec<_>>(), ["card", "arrow", "pill", "word", "word", "word", "word"]);
    assert_eq!(s.logged("follow").len(), 1);
    assert_eq!(s.logged("cue").len(), 2);
    assert!(s.recorder.0.lock().unwrap().is_empty());
    // The line crosses the first word: it lights up and «NOW» appears.
    s.brain.inner.marks.crossed(10.0, 60.0, now_ms());
    assert_eq!(s.drawn.last().iter().filter(|m| m.kind() == "now").count(), 1);
    s.brain.inner.clear_marks(Cleared::Escape);
    s.brain.shutdown();
}

#[test]
fn a_walk_waits_for_the_user_and_their_click_does_not_take_over() {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let s = session(
        move |_| {
            let lines: &[&str] = match turn.fetch_add(1, Ordering::SeqCst) {
                0 => &["step@s 40 40 1 Abre", "wait_user 30 30 40 20"],
                1 => &["step@s 90 90 2 Guarda", "wait_user"],
                _ => &["done"],
            };
            lines.iter().map(|l| l.to_string()).collect()
        },
        Arc::new(Lessons::in_memory()),
    );
    assert!(!s.brain.inner.user_input(Rejection::TakeoverClick, true), "without a guide, the click is of the user");
    s.brain.submit("show me how to save");
    waiting(&s, 1);
    // Moving the mouse or clicking outside the zone is part of the step: neither for the task nor does it advance it.
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(300.0, 150.0));
    assert!(s.brain.inner.user_input(Rejection::TakeoverMove, true));
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    sleep_ms(60.0);
    assert_eq!(s.model.requests.lock().unwrap().len(), 1);
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(50.0, 40.0));
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    // Step 2, no zone: any click.
    waiting(&s, 2);
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests.len() >= 3, "{}", requests.len());
    assert!(requests[1].to_string().contains("wait_user: the user did it"), "{}", requests[1]);
    // When performing the step, its marks are removed.
    assert_eq!(s.logged("marks_cleared").iter().filter(|l| l["why"] == "step").count(), 2);
    assert_eq!(s.logged("user_waited").iter().map(|l| l["outcome"].clone()).collect::<Vec<_>>(), ["done", "done"]);
    assert!(!s.brain.inner.user_input(Rejection::TakeoverClick, true), "after the walk, the click is theirs again");
    assert!(s.recorder.0.lock().unwrap().is_empty());
    s.brain.shutdown();
}

/// A click on the capsule opens its menu, so it gives way to what they have to click, as it does to a click of the app. Not with the pointer
/// on it, which may be about to press it, nor if it would be over that in its other place too. And only once.
#[test]
fn the_capsule_does_not_cover_what_a_guide_asks_them_to_click() {
    let (above, below) = (Rect::new(60.0, 5.0, 200.0, 35.0), Rect::new(60.0, 160.0, 200.0, 35.0));
    let asked = |line: &'static str, pointer: Point| {
        let s = session(move |_| vec![line.into()], Arc::new(Lessons::in_memory()));
        s.desktop.capsule(above);
        *s.desktop.pointer.lock().unwrap() = Some(pointer);
        s.brain.submit("show me where the address goes");
        waiting(&s, 1);
        s
    };
    let s = asked("wait_user 100 10 60 24", Point::new(200.0, 20.0));
    sleep_ms(700.0);
    assert_eq!(s.desktop.bounds_of(9), above, "they have the pointer on it");
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(300.0, 100.0));
    until("it gives way", || s.desktop.bounds_of(9) == below);
    s.desktop.capsule(above);
    sleep_ms(700.0);
    assert_eq!(s.desktop.bounds_of(9), above, "it comes and goes");
    s.brain.shutdown();
    let s = asked("wait_user 100 10 60 180", Point::new(300.0, 100.0));
    sleep_ms(700.0);
    assert_eq!(s.desktop.bounds_of(9), above, "it would be over it there too");
    s.brain.shutdown();
}

#[test]
fn stopping_a_walk_takes_its_marks_away() {
    let s = session(
        |_| vec!["box 30 30 40 20".into(), "step 40 60 1 Open".into(), "wait_user 30 30 40 20".into()],
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("show me how to save");
    waiting(&s, 1);
    // Drawn, and staying while the step is awaited.
    assert!(s.drawn.shows.lock().unwrap().last().unwrap().iter().all(|m| m.fade_at.is_none()));
    assert_eq!(s.drawn.last().len(), 2);
    s.brain.stop_task(Rejection::Cancelled, true, None);
    assert_eq!(s.ending().kind, EventKind::Stopped);
    assert!(s.drawn.last().is_empty(), "{:?}", s.drawn.last());
    assert_eq!(s.logged("marks_cleared").iter().map(|l| l["why"].clone()).collect::<Vec<_>>(), ["ended"]);
    assert!(!s.brain.inner.user_input(Rejection::TakeoverClick, true), "the click is theirs again");
    s.brain.shutdown();
}

/// With a model that takes `line_ms` between lines, as it does while the user already sees the first mark.
fn written_slowly(line_ms: f64, script: impl Fn(&Request) -> Vec<String> + Send + Sync + 'static) -> Session {
    let mut model = ScriptedModel::new(script);
    model.line_ms = line_ms;
    session_on(model, Arc::new(Lessons::in_memory()))
}

fn drawn(s: &Session, marks: usize) {
    until("a mark", || s.logged("mark").len() >= marks);
}

#[test]
fn a_step_done_before_the_reply_ends_is_not_a_takeover_and_is_not_lost() {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let s = written_slowly(150.0, move |_| match turn.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["box 30 30 40 20".into(), "step 40 60 1 Open".into(), "wait_user 30 30 40 20".into()],
        1 => vec!["box 200 100 40 20".into(), "step 210 130 2 Save".into(), "wait_user 200 100 40 20".into()],
        _ => vec!["done".into()],
    });
    s.brain.submit("show me how to save");
    for (step, at) in [(1, Point::new(50.0, 40.0)), (2, Point::new(220.0, 110.0))] {
        // The box is on the screen, and the line that waits for the click is still to come.
        drawn(&s, step * 2 - 1);
        *s.desktop.pointer.lock().unwrap() = Some(at);
        assert!(s.brain.inner.user_input(Rejection::TakeoverMove, true));
        assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
        assert_eq!(s.logged("user_wait").len(), step - 1);
    }
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.logged("user_waited").iter().map(|l| l["outcome"].clone()).collect::<Vec<_>>(), ["done", "done"]);
    assert!(s.recorder.0.lock().unwrap().is_empty());
    s.brain.shutdown();
}

#[test]
fn control_taken_while_a_reply_draws_stops_it_before_it_acts() {
    let s = written_slowly(150.0, |_| vec!["circle 100 50 20".into(), "click 100 50".into(), "done".into()]);
    s.brain.submit("press the button");
    drawn(&s, 1);
    // It may be a guide: nothing stops yet, and nothing is sent either.
    assert!(s.brain.inner.user_input(Rejection::TakeoverMove, true));
    let end = s.ending();
    assert_eq!((end.kind, end.reason), (EventKind::Stopped, Some(Rejection::TakeoverMove)));
    assert!(s.recorder.0.lock().unwrap().is_empty());
    assert!(s.drawn.last().is_empty(), "{:?}", s.drawn.last());
    assert!(!s.brain.inner.user_input(Rejection::TakeoverMove, true));
    s.brain.shutdown();
}

#[test]
fn control_taken_while_a_reply_draws_is_not_lost_with_its_marks_nor_when_it_gives_up() {
    // It removes what it drew and goes on to act. Or it gives up, and it would be told to try another way.
    for last in ["click 100 50", "finish stuck no way"] {
        let s = written_slowly(150.0, move |_| vec!["circle 100 50 20".into(), "clear_marks".into(), last.into()]);
        s.brain.submit("press the button");
        drawn(&s, 1);
        assert!(s.brain.inner.user_input(Rejection::TakeoverMove, true));
        let end = s.ending();
        assert_eq!((end.kind, end.reason), (EventKind::Stopped, Some(Rejection::TakeoverMove)), "{last}");
        assert!(s.recorder.0.lock().unwrap().is_empty());
        assert_eq!(s.model.requests.lock().unwrap().len(), 1);
        s.brain.shutdown();
    }
}

#[test]
fn control_taken_while_a_reply_draws_counts_at_its_end_unless_the_task_ends_there() {
    // The reply shows something and the task would go on.
    let s = written_slowly(150.0, |_| vec!["circle 100 50 20".into(), "note seen".into()]);
    s.brain.submit("look for the button");
    drawn(&s, 1);
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    let end = s.ending();
    assert_eq!((end.kind, end.reason), (EventKind::Stopped, Some(Rejection::TakeoverClick)));
    assert_eq!(s.model.requests.lock().unwrap().len(), 1);
    s.brain.shutdown();
    // It showed what was asked, and that was all: the marks stay. With `only_esc_stops`, nothing is held.
    for stops in [true, false] {
        let s = written_slowly(150.0, |_| vec!["circle 100 50 20".into(), "done".into()]);
        s.brain.submit("where is the button?");
        drawn(&s, 1);
        assert!(s.brain.inner.user_input(Rejection::TakeoverMove, stops));
        assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
        assert_eq!(s.drawn.last().len(), 1);
        s.brain.shutdown();
    }
}

/// It writes `first`, slowly, and `then` if it is asked again. The user takes control once it has drawn something, and `after` is what
/// happens next. How it ends, how many things were sent, and how many times the model was asked.
fn taken_while_it_draws(
    first: &'static [&'static str],
    then: &'static [&'static str],
    after: impl FnOnce(&Session),
) -> (EventKind, Option<Rejection>, usize, usize) {
    let turn = AtomicUsize::new(0);
    let s = written_slowly(150.0, move |_| {
        let lines = [first, then].get(turn.fetch_add(1, Ordering::SeqCst)).copied().unwrap_or(&["done"]);
        lines.iter().map(|l| l.to_string()).collect()
    });
    s.brain.submit("press the button and show me the other one");
    drawn(&s, 1);
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true), "it is held");
    after(&s);
    let end = s.ending();
    let (sent, asked) = (s.sent().len(), s.model.requests.lock().unwrap().len());
    s.brain.shutdown();
    (end.kind, end.reason, sent, asked)
}

const TAKEN: (EventKind, Option<Rejection>) = (EventKind::Stopped, Some(Rejection::TakeoverClick));

/// It says that it is done, but nobody has seen the result: the check would press what it finds missing with the mouse in the hands
/// of the user.
#[test]
fn control_taken_while_a_reply_draws_counts_before_its_result_is_checked() {
    let end = taken_while_it_draws(&["click 100 50", "circle 60 140 20", "note seen", "done"], &["key enter", "done"], |_| {});
    assert_eq!(end, (TAKEN.0, TAKEN.1, 1, 1));
}

/// They have gone somewhere else, so the screen is another one: it is not for the task to look at it and go on there.
#[test]
fn control_taken_while_a_reply_draws_counts_when_the_screen_changes_too() {
    let end = taken_while_it_draws(&["circle 60 140 20", "note seen", "done"], &["click 100 50", "done"], |s| {
        let mail = Bgra::filled(400, 200, 5, 5, 5);
        *s.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(mail, DISPLAY, now_ms())));
    });
    assert_eq!(end, (TAKEN.0, TAKEN.1, 0, 1));
}

/// A noise cuts the reply off, and it says nothing: the task would go on where it was.
#[test]
fn control_taken_while_a_reply_draws_counts_after_a_noise() {
    const REPLY: &[&str] = &["circle 60 140 20", "note seen", "click 100 50", "done"];
    let end = taken_while_it_draws(REPLY, &["click 100 50", "done"], |s| {
        let held = s.brain.gate.advance(true, false);
        s.brain.inner.hold_for_speech(held);
        sleep_ms(30.0);
        s.brain.resume_after_noise(s.brain.gate.release_holding(held).unwrap());
    });
    assert_eq!(end, (TAKEN.0, TAKEN.1, 0, 1));
}

/// But not if they say something else: that is what they want now.
#[test]
fn control_taken_while_a_reply_draws_gives_way_to_other_words() {
    const REPLY: &[&str] = &["circle 60 140 20", "note seen", "click 100 50", "done"];
    let end = taken_while_it_draws(REPLY, &["click 200 100", "done"], |s| {
        s.brain.submit("no, press the other one");
    });
    assert_eq!((end.0, end.2), (EventKind::Finished, 1), "{end:?}");
}

#[test]
fn a_step_with_the_keyboard_goes_on_when_the_user_pauses() {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let s = session(
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["step 40 60 1 Type the name".into(), "wait_keys".into()],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    // Ctrl stays down while they look for the S: that is not a pause.
    s.brain.submit("show me how to save");
    waiting(&s, 1);
    s.recorder.hold_keys(true);
    assert!(s.brain.inner.user_input(Rejection::TakeoverKey, true));
    sleep_ms(crate::core::marks::WORKED_PAUSE_MS + 300.0);
    assert!(s.logged("user_waited").is_empty());
    s.recorder.hold_keys(false);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.logged("user_waited")[0]["outcome"], "typed");
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests[1].to_string().contains("wait_keys: the user did something and paused"), "{}", requests[1]);
    s.brain.shutdown();
}

#[test]
fn a_click_step_done_with_the_keyboard_goes_on_when_the_page_changes() {
    for captured in [false, true] {
        let turn = std::sync::atomic::AtomicUsize::new(0);
        let s = session(
            move |_| match turn.fetch_add(1, Ordering::SeqCst) {
                0 => vec!["box 100 100 60 24".into(), "wait_user 100 100 60 24".into()],
                _ => vec!["done".into()],
            },
            Arc::new(Lessons::in_memory()),
        );
        s.drawn.captured.store(captured, Ordering::SeqCst);
        // The screen is still until something happens: there is one image, from before the step was shown.
        let show = |button: bool| {
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            if button {
                image.fill_rect(Rect::new(100.0, 100.0, 60.0, 24.0), 200, 90, 20);
            }
            *s.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
        };
        show(true);
        s.brain.submit("show me how to save");
        waiting(&s, 1);
        sleep_ms(60.0);
        // They press Return, and the page takes longer than their pause to change.
        s.brain.inner.user_input(Rejection::TakeoverKey, true);
        sleep_ms(crate::core::marks::WORKED_PAUSE_MS + 400.0);
        assert!(s.logged("user_waited").is_empty(), "the button is still there");
        show(false);
        assert_eq!(s.ending().kind, EventKind::Finished, "{captured}: {:?}", s.kinds());
        assert_eq!(s.logged("user_waited")[0]["outcome"], "typed");
        s.brain.shutdown();
    }
}

#[test]
fn a_step_that_is_not_on_the_screen_yet_does_not_keep_the_user_out() {
    let s = session(
        |r| {
            if last_user(r).contains("Results") { vec!["done".into()] } else { vec!["on_click 10 10 50 50 step 100 100 2 Next".into(), "click 200 100".into()] }
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("press the button");
    until("the click", || !s.recorder.0.lock().unwrap().is_empty());
    assert!(!s.brain.inner.marks.expects_user(), "the app acts: the mouse of the user stops it");
    s.ending();
    s.brain.shutdown();
}

/// On macOS the capture starts when a task needs it: the first image takes a moment, and without the permission there is none.
#[test]
fn a_task_waits_for_the_first_image_and_starts_once() {
    let s = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    let image = s.frames.0.lock().unwrap().take();
    s.brain.submit("look at this");
    sleep_ms(300.0);
    assert!(s.model.requests.lock().unwrap().is_empty());
    *s.frames.0.lock().unwrap() = image;
    s.ending();
    assert_eq!(s.logged("task_started").len(), 1);
    assert_eq!(s.model.requests.lock().unwrap().len(), 1);
    s.brain.shutdown();
}

#[test]
fn without_any_image_the_task_fails_once_and_says_why() {
    let s = session(|_| vec!["done".into()], Arc::new(Lessons::in_memory()));
    s.frames.0.lock().unwrap().take();
    s.brain.submit("look at this");
    let ending = s.ending();
    assert_eq!((ending.kind, ending.reason), (EventKind::Failed, Some(Rejection::StreamStalled)));
    assert_eq!(s.logged("task_started").len(), 1);
    s.brain.shutdown();
}

#[test]
fn after_a_step_the_model_sees_what_the_click_did() {
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let s = session(
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["wait_user 30 30 40 20".into()],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(50.0, 40.0));
    s.brain.submit("show me how to save");
    waiting(&s, 1);
    sleep_ms(60.0);
    let old = s.frames.frame();
    // The button goes down; the menu opens when it comes up, 150 ms later.
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    sleep_ms(150.0);
    let mut image = crate::core::screen::Bgra::filled(400, 200, 200, 200, 200);
    image.fill_rect(Rect::new(30.0, 50.0, 120.0, 90.0), 250, 250, 250);
    let menu = Arc::new(Frame::from_image(image, old.geometry.display, now_ms()));
    *s.frames.0.lock().unwrap() = Some(menu.clone());
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests[1].to_string().contains(&menu.data_url()), "the second request has the open menu");
    assert_eq!(s.logged("step_shown")[0]["changed"], true);
    s.brain.shutdown();
}

#[test]
fn words_while_waiting_end_the_wait_and_reach_the_model() {
    let s = session(
        |r| {
            if last_user(r).contains("what this is") { vec!["done".into()] } else { vec!["wait_user".into()] }
        },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("show me");
    waiting(&s, 1);
    s.brain.submit("better tell me what this is");
    // «done» without doing anything: a cut short wait does not count as done.
    assert_eq!(s.ending().kind, EventKind::FinishedWithoutAction, "{:?}", s.kinds());
    assert_eq!(s.logged("user_waited")[0]["outcome"], "interrupted");
    s.brain.shutdown();
}

#[test]
fn a_declared_walk_advances_by_clicks_after_the_task_ended() {
    let s = session(
        |_| vec!["box@a 10 10 40 20".into(), "on_click 10 10 40 20 box@a 100 100 40 20".into(), "done".into()],
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("show me the two buttons");
    assert_eq!(s.ending().kind, EventKind::Finished);
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(20.0, 20.0));
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    assert_eq!(s.drawn.last(), [Shape::Box(Rect::new(100.0, 100.0, 40.0, 20.0))]);
    assert!(!s.brain.inner.user_input(Rejection::TakeoverClick, true), "after the walk, the click is theirs again");
    s.brain.shutdown();
}

/// They look for the button of the step with the wheel, and its mark goes with it.
#[test]
fn a_step_goes_on_after_its_page_moves() {
    use crate::core::marks::{WORKED_PAUSE_MS, Went};
    let turn = AtomicUsize::new(0);
    let s = session(
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["box 100 100 60 24".into(), "wait_user 100 100 60 24".into()],
            _ => vec!["done".into()],
        },
        Arc::new(Lessons::in_memory()),
    );
    let show = |y: Option<f64>| {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        y.into_iter().for_each(|y| image.fill_rect(Rect::new(100.0, y, 60.0, 24.0), 200, 90, 20));
        *s.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    };
    show(Some(100.0));
    s.brain.submit("show me how to save");
    waiting(&s, 1);
    sleep_ms(60.0);
    let board = &s.brain.inner.marks;
    let mark = board.visible(now_ms()).pop().unwrap();
    s.brain.inner.user_input(Rejection::TakeoverScroll, true);
    show(Some(40.0));
    board.went(&[Went { id: mark.id, drawn_at: mark.drawn_at, moved: Point::new(0.0, -60.0), grown: 1.0, is_away: false }], now_ms());
    sleep_ms(WORKED_PAUSE_MS + 200.0);
    assert!(s.logged("user_waited").is_empty(), "nobody has clicked, and the button is still marked");
    // And if it is not there any more, they did something with it.
    show(None);
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!(s.logged("user_waited")[0]["outcome"], "typed");
    s.brain.shutdown();
}

/// A page with the button of a step, as a capture gives it: another image only when something changes. It counts who looks.
#[derive(Default)]
struct Asked {
    /// Since when the pointer is over the button, which takes 300 ms to light.
    lit: Mutex<Option<f64>>,
    /// Since when a menu is out.
    menu: Mutex<Option<f64>>,
    /// Something is always moving in it, too small to count.
    is_film: AtomicBool,
    last: Mutex<Option<Arc<Frame>>>,
    looks: AtomicUsize,
}

impl FrameSource for Asked {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.looks.fetch_add(1, Ordering::SeqCst);
        let (now, lit, menu) = (now_ms(), *self.lit.lock().unwrap(), *self.menu.lock().unwrap());
        // When it changed for the last time.
        let changes = [lit.map(|since| (since + 300.0).min(now)), menu, self.is_film.load(Ordering::SeqCst).then_some(now)];
        let at = changes.into_iter().flatten().fold(1.0, f64::max);
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_none_or(|l| l.captured_at != at) {
            let mut image = Bgra::filled(400, 200, 240, 240, 240);
            let shade = (200.0 - lit.map_or(0.0, |since| 150.0 * ((now - since) / 300.0).min(1.0))) as u8;
            image.fill_rect(Rect::new(80.0, 30.0, 40.0, 40.0), shade, shade, shade);
            menu.inspect(|_| image.fill_rect(Rect::new(250.0, 90.0, 80.0, 60.0), 40, 40, 40));
            *last = Some(Arc::new(Frame::from_image(image, DISPLAY, at)));
        }
        last.clone()
    }

    fn checked_at(&self) -> f64 {
        now_ms()
    }
}

impl Asked {
    /// A step for them, to press that button. The pointer is somewhere else.
    fn to_press(self: &Arc<Asked>) -> Session {
        let model = ScriptedModel::new(|r| {
            let is_told = r.history.iter().any(|m| m.content.contains("Results:"));
            if is_told { vec!["done".into()] } else { vec!["wait_user 80 30 40 40".into()] }
        });
        let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
        let s = session_over(model, lessons, memory, |_| {}, Some(self.clone()));
        *s.desktop.pointer.lock().unwrap() = Some(Point::new(10.0, 10.0));
        // The images of the first moments of the program do not count.
        sleep_ms(300.0 - now_ms());
        s.brain.submit("show me how to save");
        waiting(&s, 1);
        s
    }

    /// The pointer comes to the button.
    fn come(&self, s: &Session) {
        *self.lit.lock().unwrap() = Some(now_ms());
        *s.desktop.pointer.lock().unwrap() = Some(Point::new(100.0, 50.0));
    }
}

/// Whoever looks makes the capture read the whole screen, also for each step of a mark that beats, and a guide can wait for minutes. Also
/// with the pointer over the button: they may be reading.
#[test]
fn a_guide_hardly_looks_at_the_screen_while_nothing_is_done() {
    let page = Arc::new(Asked::default());
    let s = page.to_press();
    let is_seldom = || {
        let (began, before) = (now_ms(), page.looks.load(Ordering::SeqCst));
        sleep_ms(700.0);
        let looks = page.looks.load(Ordering::SeqCst) - before;
        looks > 0 && looks as f64 <= (now_ms() - began) / guide::SELDOM_MS + 1.0
    };
    assert!((0..2).any(|_| is_seldom()), "the pointer is somewhere else");
    page.come(&s);
    assert!((0..5).any(|_| is_seldom()), "the pointer is still, over the button");
    s.brain.shutdown();
}

/// Nor is it when nobody had looked since: a menu that comes out by itself just before the click, and the button that lights little by
/// little as the pointer comes to it. What the click does at once is.
#[test]
fn what_a_page_does_before_a_click_is_not_what_the_click_did() {
    type Does = fn(&Asked, &Session);
    let menu: Does = |page, _| *page.menu.lock().unwrap() = Some(now_ms());
    let nothing: Does = |_, _| {};
    let cases = [("a menu comes out", menu, nothing), ("the pointer comes", Asked::come as Does, nothing), ("the click", nothing, menu)];
    std::thread::scope(|all| {
        for (what, before, at_once) in cases {
            all.spawn(move || {
                let page = Arc::new(Asked::default());
                let s = page.to_press();
                // Just after a look, so the next one is far away.
                let looks = page.looks.load(Ordering::SeqCst);
                until("two looks", || page.looks.load(Ordering::SeqCst) >= looks + 2);
                before(&page, &s);
                sleep_ms(guide::SELDOM_MS / 2.0);
                at_once(&page, &s);
                s.brain.inner.marks.user_clicked(Some(Point::new(100.0, 50.0)), now_ms());
                until(what, || !s.logged("user_waited").is_empty());
                // From then on there are new images, with all of that in them.
                page.is_film.store(true, Ordering::SeqCst);
                until(what, || !s.logged("step_shown").is_empty());
                assert_eq!(s.logged("user_waited")[0]["outcome"], "done", "{what}");
                assert_eq!(s.logged("step_shown")[0]["changed"], what == "the click", "{what}: is it what the click did?");
                s.brain.shutdown();
            });
        }
    });
}
