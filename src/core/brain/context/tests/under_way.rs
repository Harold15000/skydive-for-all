//! What the model and the user know of a job from when it is given until its answer is there, and what stops it on its way.

use super::jobs::{read, waits};
use super::*;
use crate::run::hud::Hud;

/// All that the model has in a request, with what goes with the image.
fn all_of(request: &Request) -> String {
    read(request) + &request.focus
}

fn told(body: &Value) -> String {
    messages(body, "user").into_iter().find(|m| m.starts_with(conversation::LEAD)).unwrap_or_default()
}

impl Session {
    /// What the user was shown that did not come from an order.
    fn news(&self) -> Vec<String> {
        let events = self.events.lock().unwrap();
        events.iter().filter(|e| e.kind == EventKind::Answered).map(|e| e.note.clone().unwrap_or_default()).collect()
    }

    fn capsule(&self) -> Hud {
        let mut hud = Hud::default();
        self.events.lock().unwrap().iter().for_each(|e| hud.apply(e));
        hud
    }
}

/// A model that gives the job to what starts with "prepare", and does nothing else.
fn prepares(r: &Request) -> Vec<String> {
    let is_new = r.history.last().unwrap().content.starts_with("Instruction: prepare");
    if is_new { vec!["hand_over The report.".into(), "done".into()] } else { vec!["done".into()] }
}

#[test]
fn a_job_does_not_go_out_if_the_user_went_on_while_the_app_was_connecting() {
    type GoOn = fn(&Session);
    let ways: [(&str, GoOn); 5] = [
        ("nothing", |_| {}),
        ("stop", |s| s.brain.stop_task(Rejection::CancelledByUser, true, None)),
        ("Esc", |s| {
            let ticket = s.brain.gate.take_over(true).unwrap();
            s.brain.stop_task(Rejection::TakeoverEscape, false, Some(ticket));
        }),
        ("new words", |s| s.brain.submit("no, not to everybody")),
        ("their voice", |s| {
            let ticket = s.brain.gate.advance(true, false);
            s.brain.inner.hold_for_speech(ticket);
        }),
    ];
    for (name, go_on) in ways {
        let s = session(folder("way-connecting"), "", |r| if r.chain.is_none() { vec!["wait 3000".into()] } else { vec!["done".into()] });
        s.brain.submit("send the report to everybody");
        s.until("the wait", || s.events.lock().unwrap().iter().any(|e| e.kind == EventKind::Command));
        let (run, action) = {
            let mut state = s.brain.inner.lock();
            (state.run, state.ledger.queue("hand_over The report."))
        };
        go_on(&s);
        let goes = s.brain.inner.lets_go("The report.", (1, 1), action, run, &AtomicBool::new(false));
        assert_eq!(goes, name == "nothing", "{name}");
        // Only one that went is known as sent, and as under way.
        let is_under_way = s.brain.lessons.context.under_way().contains("The report.");
        assert_eq!((s.brain.inner.lock().ledger.sent().contains("hand_over"), is_under_way), (goes, goes), "{name}");
        // It is asked once: what was taken back meanwhile does not go later.
        assert!(!s.brain.inner.lets_go("The report.", (1, 1), action, run, &AtomicBool::new(false)), "{name}");
    }
    // And when it does not go, not one byte of it does.
    let fake = Fake::start(|path, _| full(path, json!([])));
    let service = Settings::parse(&format!("context_service = {}", fake.url), std::path::Path::new("/data"), None).service.unwrap();
    assert_eq!(service.ask_if("/job", &json!({"job": "x"}), 500, &|| false), Err(service::NOT_SENT));
    service.ask("/context", &json!({}), 500).unwrap();
    assert_eq!(fake.asked("/job"), Vec::<Value>::new());
}

#[test]
fn the_model_knows_of_a_job_until_its_answer_is_there() {
    let ready = Arc::new(AtomicBool::new(false));
    let fake = waits(&ready);
    let turn = AtomicUsize::new(0);
    let s = session(folder("way-long"), &format!("context_service = {}", fake.url), move |r| {
        let n = turn.fetch_add(1, Ordering::SeqCst);
        // It gives it whenever nothing says that it was given.
        if !all_of(r).contains("The report of Nardo.") {
            return vec!["hand_over The report of Nardo.".into()];
        }
        if n > 45 { vec!["done".into()] } else { vec![format!("click {} {}", 20 + n * 3, 20 + n)] }
    });
    s.order("give Otto the report of Nardo, and then fill in the boxes");
    // Those that fill in a form after it leave no trace of it in what was sent, and these orders are not about it either.
    for words in ["open the door", "open the window", "what time is it", "and the report?"] {
        let first = s.order(words)[0].clone();
        assert!(first.to_string().contains("no answer yet: \\\"The report of Nardo.\\\""), "{words}: {first}");
    }
    assert_eq!(fake.asked("/job").len(), 1);
    ready.store(true, Ordering::SeqCst);
    s.until("the answer", || s.news().len() == 1);
    let next = s.order("thanks")[0].clone();
    assert!(!next.to_string().contains("no answer yet") && told(&next).contains("The report is in the folder."), "{next}");
}

#[test]
fn the_same_job_is_not_given_twice_in_one_order() {
    let fake = waits(&Arc::default());
    let s = session(folder("way-twice"), &format!("context_service = {}", fake.url), |r| {
        if prepares(r).len() == 1 { vec!["done".into()] } else { vec!["hand_over The report.".into(), "hand_over the report.".into(), "done".into()] }
    });
    let requests = s.order("prepare the report");
    assert_eq!(fake.asked("/job").len(), 1);
    assert!(messages(&requests[1], "user")[0].contains("hand_over: not done, that one was already given in this order"), "{requests:?}");
    // In the next one, it is because the user asked for it again.
    s.order("prepare the report again");
    assert_eq!(fake.asked("/job").len(), 2);
}

#[test]
fn that_nobody_knows_if_a_job_was_taken_is_not_that_it_was_not() {
    let fake = Fake::start(|path, _| {
        if path == "/job" {
            sleep_ms(200.0);
            return (500, json!({"error": "it is written down, and then it broke"}));
        }
        full(path, json!([]))
    });
    let s = session(folder("way-unknown"), &format!("context_service = {}", fake.url), prepares);
    s.brain.submit("prepare the report");
    s.until("the job", || !fake.asked("/job").is_empty());
    s.brain.submit("open the door");
    s.until("the news", || s.news().len() == 1);
    assert_eq!(s.news(), ["The report.: nobody said that they took it"]);
    let next = s.order("thanks")[0].clone();
    assert!(told(&next).contains("nobody knows if what you had handed over was taken, so do not repeat it"), "{next}");
    assert!(!next.to_string().contains("was not taken"), "{next}");
}

#[test]
fn the_capsule_shows_the_answer_also_after_a_phrase_that_was_dropped() {
    let ready = Arc::new(AtomicBool::new(false));
    let fake = waits(&ready);
    let s = session(folder("way-dropped"), &format!("context_service = {}", fake.url), |r| {
        if read(r).contains("fill in the form") { vec!["wait 3000".into()] } else { prepares(r) }
    });
    s.order("prepare the report");
    s.brain.submit("fill in the form");
    s.until("its wait", || s.model.requests.lock().unwrap().len() > 1);
    let ticket = s.brain.gate.take_over(false).unwrap();
    s.brain.stop_task(Rejection::TakeoverClick, false, Some(ticket));
    s.until("the pause", || !s.brain.is_task_open());
    // They hold the talk key and press Esc.
    let ticket = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(ticket);
    let ticket = s.brain.gate.take_over(true).unwrap();
    s.brain.stop_task(Rejection::TakeoverEscape, false, Some(ticket));
    ready.store(true, Ordering::SeqCst);
    s.until("the answer", || s.news().len() == 1);
    assert_eq!((s.capsule().phase_name(), s.capsule().detail()), ("answered", Some("The report is in the folder.")));
    // The order that was left half way can still go on.
    assert!(s.capsule().is_resumable() && s.brain.can_continue());
    let before = s.model.requests.lock().unwrap().len();
    s.brain.continue_task();
    s.until("that it goes on", || s.model.requests.lock().unwrap().len() > before);
}

#[test]
fn a_job_that_ends_with_nothing_to_read_is_told_too() {
    // It says that it is over, or that it has no such job: it was closed meanwhile, and lost it.
    for (name, status, answer) in [("empty", 200, json!({"done": true, "text": " "})), ("lost", 404, json!({}))] {
        let fake = Fake::start(move |path, _| if path == "/job/result" { (status, answer.clone()) } else { full(path, json!([])) });
        let s = session(folder(&format!("way-{name}")), &format!("context_service = {}", fake.url), prepares);
        s.order("prepare the report");
        let started = now_ms();
        while s.news().is_empty() && now_ms() - started < 12_000.0 {
            sleep_ms(20.0);
        }
        assert_eq!(s.news(), ["The report.: it ended without an answer"], "{name}");
        assert_eq!(fake.asked("/job/result").len(), if status == 200 { 1 } else { 3 });
        let next = s.order("thanks")[0].clone();
        assert!(told(&next).contains("what you had handed over ended without an answer") && !next.to_string().contains("no answer yet"), "{next}");
    }
}

#[test]
fn an_answer_that_waited_for_its_turn_does_not_show_after_the_user_made_it_forget() {
    let ready = Arc::new(AtomicBool::new(false));
    let fake = waits(&ready);
    let s = session(folder("way-forgotten"), &format!("context_service = {}", fake.url), prepares);
    s.order("prepare the report");
    s.until("that it is waited for", || !fake.asked("/job/result").is_empty());
    // The brain is busy for a moment while the answer comes, and in that moment the user makes it forget.
    let held = s.brain.inner.lock();
    ready.store(true, Ordering::SeqCst);
    let before = fake.asked("/job/result").len();
    s.until("the answer in the app", || fake.asked("/job/result").len() > before);
    sleep_ms(150.0);
    s.memory.conversation.clear();
    s.brain.lessons.context.forget();
    drop(held);
    sleep_ms(300.0);
    assert_eq!(s.news(), Vec::<String>::new());
    let next = s.order("thanks")[0].to_string();
    assert!(!next.contains("prepare the report") && !next.contains("The report"), "{next}");
}

#[test]
fn a_file_that_another_program_takes_away_for_a_moment_is_not_a_deleted_one() {
    let ready = Arc::new(AtomicBool::new(false));
    let fake = waits(&ready);
    let folder = folder("way-away");
    let memory = Memory::load(folder.join("recipes.json"), Os::Linux);
    memory.start(true);
    let s = session_with(folder.clone(), &format!("context_service = {}", fake.url), ScriptedModel::new(prepares), memory);
    s.order("prepare the report");
    s.until("the line", || !fake.asked("/done").is_empty());
    let (file, aside) = (folder.join("conversation.json"), folder.join("aside"));
    std::fs::rename(&file, &aside).unwrap();
    sleep_ms(200.0);
    std::fs::rename(&aside, &file).unwrap();
    ready.store(true, Ordering::SeqCst);
    s.until("the answer", || s.news().len() == 1);
    s.order("open the door");
    assert!(fake.asked("/forget").is_empty());
    assert!(std::fs::read_to_string(&file).unwrap().contains("prepare the report"));

    // One that does not come back was deleted, and then no answer of before shows.
    ready.store(false, Ordering::SeqCst);
    s.order("prepare the report");
    std::fs::remove_file(&file).unwrap();
    ready.store(true, Ordering::SeqCst);
    sleep_ms(1_500.0);
    assert_eq!(s.news().len(), 1);
    s.order("open the door");
    s.until("that it forgets", || fake.asked("/forget").len() == 1);
}

#[test]
fn a_file_that_is_not_there_when_an_order_starts_but_comes_back_was_not_deleted() {
    let is_tried = |n: usize| {
        let fake = Fake::start(|path, _| full(path, json!([])));
        let folder = folder(&format!("way-instant-{n}"));
        let memory = Memory::load(folder.join("recipes.json"), Os::Linux);
        memory.start(true);
        let s = session_with(folder.clone(), &format!("context_service = {}", fake.url), ScriptedModel::new(done), memory);
        s.order("open the shop");
        let file = folder.join("conversation.json");
        s.until("the first line", || file.exists() && fake.asked("/done").len() == 1);
        if !away_for_a_moment(&file, || drop(s.order("open the door"))) {
            return false;
        }
        s.until("the line", || fake.asked("/done").len() == 2);
        assert!(fake.asked("/forget").is_empty());
        assert!(std::fs::read_to_string(&file).unwrap().contains("open the shop"));
        true
    };
    assert!((0..20).any(is_tried), "the moment is always too long");
}

#[test]
fn a_job_that_is_given_up_on_is_not_under_way_for_ever() {
    let ready = Arc::new(AtomicBool::new(false));
    let fake = waits(&ready);
    let folder = folder("way-given-up");
    let memory = Memory::load(folder.join("recipes.json"), Os::Linux);
    memory.start(true);
    let s = session_with(folder.clone(), &format!("context_service = {}", fake.url), ScriptedModel::new(prepares), memory);
    s.order("prepare the report");
    s.until("the line", || !fake.asked("/done").is_empty());
    let (file, aside) = (folder.join("conversation.json"), folder.join("aside"));
    std::fs::rename(&file, &aside).unwrap();
    s.until("that it gives it up", || s.brain.lessons.context.lock().under_way.is_empty());
    std::fs::rename(&aside, &file).unwrap();
    let next = s.order("open the door")[0].to_string();
    assert!(!next.contains("Already handed over") && next.contains("prepare the report"), "{next}");
}
