//! What the service is told of the orders when something goes wrong with it, and what it is never told.

use super::*;

/// What the orders were of which it was told.
fn told(fake: &Fake) -> Vec<String> {
    fake.asked("/done").iter().map(|d| d["asked"][0].as_str().unwrap().to_string()).collect()
}

/// An app that keeps its things in `folder`.
fn opened(folder: &std::path::Path, url: &str) -> Session {
    let memory = Memory::load(folder.join("recipes.json"), Os::Linux);
    memory.start(true);
    session_with(folder.to_path_buf(), &format!("context_service = {url}"), ScriptedModel::new(done), memory)
}

impl Session {
    /// Closes the app and leaves its folder.
    fn close(self) {
        self.brain.shutdown();
        std::mem::forget(self);
    }

    fn untold(&self) -> Vec<&'static str> {
        self.brain.lessons.context.lock().untold.iter().map(|(path, _)| *path).collect()
    }

    /// Until nothing is being told.
    fn quiet(&self) {
        self.until("quiet", || !self.brain.lessons.context.lock().telling);
    }
}

#[test]
fn one_line_that_the_service_cannot_take_does_not_hold_the_others() {
    // 422: it will never want it. 500: maybe another time.
    for (status, times) in [(422, 1), (500, 4)] {
        let fake = Fake::start(move |path, body| match path {
            "/done" if body["asked"][0] == "bad one" => (status, json!({"error": "too long"})),
            _ => full(path, json!([])),
        });
        let s = session(folder(&format!("told-bad-{status}")), &format!("context_service = {}", fake.url), done);
        for words in ["bad one", "second", "third", "fourth"] {
            s.order(words);
            s.quiet();
        }
        let told = told(&fake);
        assert!(["second", "third", "fourth"].iter().all(|w| told.iter().filter(|t| t == w).count() == 1), "{status}: {told:?}");
        assert_eq!(told.iter().filter(|t| *t == "bad one").count(), times, "{status}: {told:?}");
        assert_eq!(s.untold().len(), usize::from(status == 500));
    }
}

#[test]
fn a_service_that_cannot_forget_still_hears_of_the_orders() {
    for status in [405, 400, 500] {
        let fake = Fake::start(move |path, _| if path == "/forget" { (status, json!({})) } else { full(path, json!([])) });
        let s = session(folder(&format!("told-forget-{status}")), &format!("context_service = {}", fake.url), done);
        s.order("first");
        s.quiet();
        s.memory.conversation.clear();
        for words in ["second", "third"] {
            s.order(words);
            s.quiet();
        }
        assert_eq!(told(&fake), ["first", "second", "third"], "{status}");
        let forget = fake.asked("/forget");
        assert_eq!(forget.len() > 1, status == 500, "{status}: {}", forget.len());
        // It can come after the orders that are not to be forgotten, so it says until when.
        let until = forget.last().unwrap()["until_ms"].as_f64().unwrap();
        let at: Vec<f64> = fake.asked("/done").iter().map(|d| d["at_ms"].as_f64().unwrap()).collect();
        assert!(at[0] <= until && until <= at[1], "{at:?} {until}");
    }
}

#[test]
fn what_it_has_to_forget_is_told_also_when_the_app_was_closed_meanwhile() {
    let up = Arc::new(AtomicBool::new(false));
    let is_up = up.clone();
    let fake = Fake::start(move |path, _| if path == "/forget" && !is_up.load(Ordering::SeqCst) { (503, json!({})) } else { full(path, json!([])) });
    let folder = folder("told-closed");
    let s = opened(&folder, &fake.url);
    s.order("something to forget");
    s.quiet();
    s.memory.conversation.clear();
    s.brain.lessons.context.forget();
    // It is written before it is asked: the app can be closed at once.
    let kept = std::fs::read_to_string(folder.join(TO_FORGET_FILE)).unwrap();
    s.until("the try", || !fake.asked("/forget").is_empty());
    s.quiet();
    let asked = fake.asked("/forget")[0].clone();
    assert_eq!(serde_json::from_str::<Value>(&kept).unwrap(), json!({"until_ms": asked["until_ms"]}), "only until when");
    s.close();

    up.store(true, Ordering::SeqCst);
    let before = fake.asked("/forget").len();
    let s = opened(&folder, &fake.url);
    s.press();
    s.until("that it forgets", || fake.asked("/forget").len() > before);
    s.quiet();
    let last = fake.asked("/forget").last().unwrap().clone();
    assert!(last["until_ms"].as_f64() >= asked["until_ms"].as_f64(), "{last}");
    // With the time that it is here when it is asked, for a service whose clock is another one.
    assert!(last["now_ms"].as_f64() > asked["now_ms"].as_f64() && asked["now_ms"].as_f64() >= asked["until_ms"].as_f64(), "{asked} {last}");
    assert!(s.untold().is_empty() && !folder.join(TO_FORGET_FILE).exists());
}

#[test]
fn what_is_deleted_before_closing_the_app_is_forgotten_too() {
    let fake = Fake::start(|path, _| full(path, json!([])));
    let folder = folder("told-deleted-closed");
    let s = opened(&folder, &fake.url);
    s.order("something to forget");
    s.quiet();
    std::fs::remove_file(folder.join("conversation.json")).unwrap();
    s.close();
    let s = opened(&folder, &fake.url);
    s.order("open the door");
    s.until("that it forgets", || !fake.asked("/forget").is_empty());
    s.quiet();
    let (until, done) = (fake.asked("/forget")[0]["until_ms"].as_f64().unwrap(), fake.asked("/done"));
    assert!(done[0]["at_ms"].as_f64().unwrap() <= until && until <= done.last().unwrap()["at_ms"].as_f64().unwrap());
}

#[test]
fn a_file_that_is_away_for_a_moment_when_the_app_closes_was_not_deleted() {
    let is_tried = |n: usize| {
        let fake = Fake::start(|path, _| full(path, json!([])));
        let folder = folder(&format!("told-away-closed-{n}"));
        let s = opened(&folder, &fake.url);
        s.order("open the shop");
        s.quiet();
        if !away_for_a_moment(&folder.join("conversation.json"), || s.close()) {
            return false;
        }
        let s = opened(&folder, &fake.url);
        s.order("open the door");
        s.until("the lines", || told(&fake).len() == 2);
        s.quiet();
        assert!(fake.asked("/forget").is_empty());
        true
    };
    assert!((0..20).any(is_tried), "the moment is always too long");
}

#[test]
fn a_line_whose_turn_comes_while_the_file_is_away_for_a_moment_goes_without_waiting_for_another_order() {
    let is_tried = |n: usize| {
        let fake = Fake::start(|path, _| full(path, json!([])));
        let folder = folder(&format!("told-away-{n}"));
        let s = opened(&folder, &fake.url);
        s.order("open the shop");
        s.quiet();
        let ends = || s.brain.lessons.context.ended(Some(json!({"asked": ["open the door"]})));
        if !away_for_a_moment(&folder.join("conversation.json"), ends) {
            return false;
        }
        s.until("the line", || told(&fake) == ["open the shop", "open the door"]);
        true
    };
    assert!((0..20).any(is_tried), "the moment is always too long");
}

#[test]
fn a_service_that_is_out_of_the_settings_for_a_while_forgets_when_it_is_back() {
    let fake = Fake::start(|path, _| full(path, json!([])));
    let folder = folder("told-out");
    let settings = format!("context_service = {}", fake.url);
    let s = session(folder.clone(), &settings, done);
    s.order("something to forget");
    s.quiet();
    std::fs::write(folder.join(crate::brand::CONFIG_FILE), "# nothing\n").unwrap();
    s.order("what time is it");
    s.memory.conversation.clear();
    s.brain.lessons.context.forget();
    assert!(folder.join(TO_FORGET_FILE).exists());
    std::fs::write(folder.join(crate::brand::CONFIG_FILE), &settings).unwrap();
    s.order("open the door");
    s.until("that it forgets", || !fake.asked("/forget").is_empty());
    s.quiet();
    assert!(!folder.join(TO_FORGET_FILE).exists());

    // An app that never had one writes nothing.
    let s = session(self::folder("told-none"), "", done);
    s.order("open the door");
    s.brain.lessons.context.forget();
    assert!(!s.folder.join(TO_FORGET_FILE).exists() && s.untold().is_empty());
}

#[test]
fn what_waits_for_a_service_that_is_not_there_goes_in_its_order() {
    let fake = Fake::start(|path, _| full(path, json!([])));
    let folder = folder("told-order");
    // Nobody listens there, and then the service does.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let s = session(folder.clone(), &format!("context_service = http://127.0.0.1:{port}"), done);
    for words in ["first", "second", "third"] {
        s.order(words);
        s.quiet();
    }
    let context = &s.brain.lessons.context;
    let waiting: Vec<Value> = context.lock().untold.iter().map(|(_, line)| line["asked"][0].clone()).collect();
    assert_eq!(waiting, ["first", "second", "third"]);
    context.lock().settings = Settings::parse(&format!("context_service = {}", fake.url), &folder, None);
    context.tell();
    s.quiet();
    assert_eq!(told(&fake), ["first", "second", "third"]);
}

#[test]
fn what_one_service_was_not_told_is_not_for_another() {
    let refuses = |path: &str, _: &Value| if path == "/done" { (500, json!({})) } else { full(path, json!([])) };
    let (old, new) = (Fake::start(refuses), Fake::start(|path, _| full(path, json!([]))));
    let folder = folder("told-other");
    let s = session(folder.clone(), &format!("context_service = {}", old.url), done);
    s.order("only for the first one");
    s.quiet();
    // The same one with another key is the same one.
    std::fs::write(folder.join(KEY_FILE), "another").unwrap();
    s.press();
    s.quiet();
    assert_eq!(s.untold(), ["/done"]);
    // Nor is it another one while its settings are being written: the file is empty, or cannot be read.
    let settings = folder.join(crate::brand::CONFIG_FILE);
    let context = &s.brain.lessons.context;
    std::fs::write(&settings, "").unwrap();
    assert!(context.settings().service.is_none());
    std::fs::write(&settings, format!("context_service = {}", old.url)).unwrap();
    assert!(context.settings().service.is_some());
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    assert!(context.settings().service.is_some());
    assert_eq!(s.untold(), ["/done"]);
    std::fs::remove_dir(&settings).unwrap();
    std::fs::write(&settings, format!("context_service = {}", new.url)).unwrap();
    s.press();
    s.order("for the new one");
    s.until("the new line", || !new.asked("/done").is_empty());
    s.quiet();
    assert_eq!(told(&new), ["for the new one"]);
}

#[test]
fn an_order_that_began_with_the_memory_off_is_told_to_nobody() {
    let fake = Fake::start(|path, _| full(path, json!([])));
    let folder = folder("told-off");
    let memory = Memory::load(folder.join("recipes.json"), Os::Linux);
    memory.start(true);
    let mut model = ScriptedModel::new(done);
    model.first_ms = 150.0;
    let s = session_with(folder.clone(), &format!("context_service = {}", fake.url), model, memory);
    s.memory.set_enabled(false);
    s.brain.submit("something secret");
    s.until("the request", || !s.model.requests.lock().unwrap().is_empty());
    s.memory.set_enabled(true);
    s.until("the end", || s.ends() > 0 && !s.brain.is_task_open());
    s.order("open the door");
    s.until("the line", || !fake.asked("/done").is_empty());
    assert_eq!(told(&fake), ["open the door"]);
    assert!(!std::fs::read_to_string(folder.join("conversation.json")).unwrap().contains("secret"));
}

#[test]
fn an_address_that_cannot_be_used_is_in_the_log() {
    for (n, address) in ["http://nas.local:8080", "127.0.0.1:8080", "http://8.8.8.8"].iter().enumerate() {
        let s = session(folder(&format!("address-{n}")), &format!("context_service = {address}"), done);
        s.order("open the shop");
        s.press();
        let logged: Vec<Value> = s.logged("context_failed").iter().map(|l| json!([l["what"], l["why"]])).collect();
        assert_eq!(logged, [json!(["settings", "address"])], "once: {address}");
    }
}
