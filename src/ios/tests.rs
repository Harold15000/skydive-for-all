//! What the app of the phone does with the engine, through its door in C, with a made-up phone in the place of a real one
//! (`tests/phone/fake.rs`) and a made-up OpenAI. What the engine keeps belongs to the whole process, as on a phone, so each of these tests
//! runs in one of its own.

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::door::{SkydiveHost, skydive_ask, skydive_free, skydive_start};
use super::{TOO_SOON, words};
use crate::app::NoVoice;
use crate::core::rejection::Rejection;
use crate::http::{Server, listen};
use crate::locale::Locale;
use crate::openai::fake::{Fake as OpenAi, reply_events};
use crate::phone::fake::{Fake, HOME, Item, NOTES, Phone};
use crate::phone::link::Trouble;

const OWN: &str = "org.example.skydive";
const NAME: &str = "Skydive";
/// More than anything here takes.
const LONG: Duration = Duration::from_secs(15);

/// Runs this in a process of its own, which is this program again with this test alone. `name`: the one of the test.
pub fn alone(name: &str, body: impl FnOnce()) {
    const ALONE: &str = "SKYDIVE_ALONE";
    if std::env::var(ALONE).is_ok_and(|one| one == name) {
        return body();
    }
    let said = Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--nocapture"]).env(ALONE, name).output().unwrap();
    let words = [said.stdout, said.stderr].map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).join("\n");
    assert!(said.status.success() && words.contains("1 passed"), "{words}");
}

// MARK: The app

/// What the app has been told, and what it has been asked to do.
#[derive(Default)]
struct Seen {
    told: Mutex<Vec<Value>>,
    keys: Mutex<Vec<String>>,
}

static SEEN: Seen = Seen { told: Mutex::new(Vec::new()), keys: Mutex::new(Vec::new()) };

fn read(text: *const c_char) -> String {
    // SAFETY: it comes from the engine, or it is a text of this test.
    unsafe { CStr::from_ptr(text) }.to_str().unwrap().into()
}

extern "C" fn told(_: *mut c_void, what: *const c_char) {
    SEEN.told.lock().unwrap().push(serde_json::from_str(&read(what)).unwrap());
}

extern "C" fn microphone(_: *mut c_void, _: bool) -> bool {
    true
}

extern "C" fn keep_key(_: *mut c_void, key: *const c_char) -> bool {
    SEEN.keys.lock().unwrap().push(read(key));
    true
}

const HOST: SkydiveHost = SkydiveHost { context: std::ptr::null_mut(), told, microphone, keep_key };

/// Why it does not start, if it does not.
fn start(how: &str) -> Option<String> {
    let how = CString::new(how).unwrap();
    // SAFETY: it is a text of C, and nothing of the host goes away.
    let why = unsafe { skydive_start(how.as_ptr(), HOST) };
    (!why.is_null()).then(|| taken(why))
}

fn ask(what: Value) -> Value {
    let what = CString::new(what.to_string()).unwrap();
    // SAFETY: it is a text of C.
    serde_json::from_str(&taken(unsafe { skydive_ask(what.as_ptr()) })).unwrap()
}

fn taken(text: *mut c_char) -> String {
    let said = read(text);
    // SAFETY: the engine has just given it.
    unsafe { skydive_free(text) };
    said
}

/// The app open in a phone, in front of what the person was doing.
struct App {
    fake: Arc<Fake>,
    folder: PathBuf,
    /// How many things it had been told when the last task began.
    before: Cell<usize>,
    tasks: Cell<usize>,
}

impl App {
    /// The free model, that says what each test writes.
    fn open(lay: impl FnOnce(&mut Phone)) -> App {
        let app = App::closed("model = simulated\nmemory = no\n", lay);
        app.fake.link(&app.folder);
        app.start();
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        app
    }

    /// Everything but the app, which has not been opened yet and has no hand.
    fn closed(settings: &str, lay: impl FnOnce(&mut Phone)) -> App {
        let folder = std::env::temp_dir().join(format!("skydive-ios-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(crate::config::FILE), format!("language = en\n{settings}")).unwrap();
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.slow_as_a_real_one();
            phone.install(OWN, NAME);
            lay(&mut phone);
            phone.open(OWN);
        }
        App { fake, folder, before: Cell::new(0), tasks: Cell::new(0) }
    }

    /// With this made-up OpenAI, and two seconds of noise in the place of the microphone.
    fn that_hears(openai: &OpenAi) -> App {
        App::that_hears_in(openai, notes)
    }

    fn that_hears_in(openai: &OpenAi, lay: impl FnOnce(&mut Phone)) -> App {
        let app = App::closed(&format!("api_url = {}\ntest_voice = said.wav\nmemory = no\n", openai.base), lay);
        std::fs::write(app.folder.join("said.wav"), noise()).unwrap();
        std::fs::write(app.folder.join("key.txt"), "sk-not-a-real-key").unwrap();
        app.fake.link(&app.folder);
        app.start();
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        app
    }

    fn start(&self) {
        self.start_in("en-GB", "en");
    }

    /// With the phone in this language, and the texts of the app in this one.
    fn start_in(&self, language: &str, texts: &str) {
        let how = json!({
            "app": OWN, "name": NAME, "folder": self.folder, "link": self.folder.join("link.json"), "language": language, "texts": texts, "key": "",
        });
        assert_eq!(start(&how.to_string()), None);
        // iOS tells the app when it comes to the front, and a moment after it has left it.
        let fake = self.fake.clone();
        std::thread::spawn(move || {
            let mut was = false;
            loop {
                let is = fake.phone().app().id == OWN;
                if is != was {
                    ask(json!({"what": "front", "is": is}));
                }
                was = is;
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }

    fn phone(&self) -> MutexGuard<'_, Phone> {
        self.fake.phone()
    }

    /// The person writes a task in the app. The model will say this.
    fn task(&self, script: &str) {
        std::fs::write(self.folder.join("script.txt"), script).unwrap();
        self.tasks.set(self.tasks.get() + 1);
        self.mark();
        // The same words again would be the same task.
        assert_eq!(ask(json!({"what": "task", "text": format!("Do number {}", self.tasks.get())})), json!({}));
    }

    /// From here on, what it is told counts.
    fn mark(&self) {
        self.before.set(SEEN.told.lock().unwrap().len());
    }

    fn told(&self) -> Vec<Value> {
        SEEN.told.lock().unwrap()[self.before.get()..].to_vec()
    }

    /// The first thing like this that it is told since the last task began.
    fn until(&self, what: &str, is_so: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + LONG;
        loop {
            if let Some(found) = self.told().into_iter().find(&is_so) {
                return found;
            }
            assert!(Instant::now() < until, "{what} does not come: {:#?}\n{:?}", self.told(), self.fake.done());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// When it shows this title. What goes with it.
    fn shows(&self, title: &str) -> Value {
        self.until(title, |told| told["what"] == "screen" && told["title"] == title)["detail"].clone()
    }

    /// The lines of its log with this event.
    fn logged(&self, event: &str) -> Vec<Value> {
        let days = std::fs::read_dir(self.folder.join("logs")).into_iter().flatten().flatten();
        let text: String = days.filter_map(|day| std::fs::read_to_string(day.path()).ok()).collect();
        text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|line| line["event"] == event).collect()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Notes in front, with a button.
fn notes(phone: &mut Phone) {
    phone.open(NOTES);
    phone.show(vec![Item::text("New note", [130.0, 60.0, 140.0, 44.0]), Item::button("Done", [300.0, 60.0, 80.0, 44.0])]);
}

/// The middle of that button.
const PRESS_DONE: &str = "click@ 340 82";
/// The middle of the icon of Safari in the home screen.
const PRESS_SAFARI: &str = "click@ 154 132";

// MARK: What it is for

#[test]
fn a_task_is_for_what_was_there_before_the_app() {
    alone("ios::tests::a_task_is_for_what_was_there_before_the_app", || {
        let app = App::open(notes);
        app.task(PRESS_DONE);
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
        assert_eq!(app.phone().app().id, NOTES);
        // iOS will not stop it while it is behind.
        assert_eq!(app.phone().kept_awake, [std::process::id()]);
        assert_eq!(ask(json!({"what": "screen"}))["title"], "Done");
    });
}

#[test]
fn with_nothing_before_the_app_the_task_is_for_the_home_screen() {
    alone("ios::tests::with_nothing_before_the_app_the_task_is_for_the_home_screen", || {
        let app = App::open(|_| {});
        app.task(PRESS_SAFARI);
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "home", "tap Safari"]);
    });
}

/// They have said it, and go home by themselves at the same time. From there, the finger that was to take the app away brings it back.
fn go_home_as_it_leaves(answers_ms: f64) {
    let app = App::open(notes);
    app.phone().answers_ms = answers_ms;
    app.phone().before_the_next_order(|phone| {
        phone.answers_ms = 0.0;
        phone.open(HOME);
    });
    app.task(PRESS_SAFARI);
    let end = app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
    assert_eq!(end["title"], "Done", "{end:#}");
    assert!(app.fake.done().ends_with(&["home".into(), "tap Safari".into()]), "{:?}", app.fake.done());
}

#[test]
fn it_is_not_the_person_who_opens_it_while_it_leaves() {
    alone("ios::tests::it_is_not_the_person_who_opens_it_while_it_leaves", || go_home_as_it_leaves(0.0));
}

/// Before it puts a finger, the hand is asked whether the app is still in front, and it can be busy.
#[test]
fn nor_when_the_hand_takes_its_time() {
    alone("ios::tests::nor_when_the_hand_takes_its_time", || go_home_as_it_leaves(1_200.0));
}

#[test]
fn a_password_of_its_own_does_not_keep_it_in_front() {
    alone("ios::tests::a_password_of_its_own_does_not_keep_it_in_front", || {
        let app = App::open(notes);
        {
            let mut phone = app.phone();
            phone.show(vec![Item::password("Key", [16.0, 180.0, 370.0, 44.0])]);
            phone.keyboard_to("Key");
        }
        app.task(PRESS_DONE);
        app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
        assert_eq!(app.phone().app().id, HOME);
        assert!(app.fake.done().starts_with(&["home".into()]), "{:?}", app.fake.done());
    });
}

#[test]
fn the_app_itself_is_neither_seen_nor_opened() {
    alone("ios::tests::the_app_itself_is_neither_seen_nor_opened", || {
        let app = App::open(notes);
        app.task("open_app Skydive");
        app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
        assert_eq!(app.phone().app().id, NOTES);
        assert_eq!(app.fake.done(), ["app of before"], "{:?}", app.logged("command_refused"));
        // Nor by its icon.
        app.phone().open(HOME);
        let [x, y, w, h] = app.phone().item(NAME).frame;
        assert!(app.fake.wait_for_pictures());
        app.task(&format!("click@ {} {}", x + w / 2.0, y + h / 2.0));
        app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
        assert_eq!(app.phone().app().id, HOME);
    });
}

/// What it is doing is seen there, over whatever is in front.
#[test]
fn it_does_not_touch_its_own_island() {
    alone("ios::tests::it_does_not_touch_its_own_island", || {
        let app = App::open(|phone| {
            notes(phone);
            let system = phone.apps[0].pid;
            phone.put(Item { id: format!("{system}.1.1"), ..Item::new("Group", "", [124.0, 14.0, 146.7, 36.7]) });
        });
        app.task("click@ 200 32");
        app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
        assert_eq!(app.fake.done(), ["app of before"]);
        assert_eq!(app.logged("command_refused")[0]["reason"], "own_window");
        assert!(crate::phone::prompt::text().contains("black shape with a blue drop"));
    });
}

#[test]
fn to_open_the_app_stops_what_it_does_and_it_can_go_on() {
    alone("ios::tests::to_open_the_app_stops_what_it_does_and_it_can_go_on", || {
        let app = App::open(notes);
        app.task(&format!("wait 3000\n---\n{PRESS_DONE}"));
        app.shows("Checking");
        assert!(app.fake.wait_for(|phone| phone.app().id == NOTES));
        std::thread::sleep(2 * TOO_SOON);
        app.phone().open(OWN);
        assert_eq!(app.shows("Paused"), "You came back to the app.");
        assert_eq!(ask(json!({"what": "screen"}))["resumable"], true);
        assert_eq!(app.fake.done(), ["app of before"], "nothing is done with the app in front");

        // Nobody touches the button before the app is seen.
        assert!(app.fake.wait_for_pictures());
        app.mark();
        ask(json!({"what": "continue"}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "app of before", "tap Done"]);
    });
}

/// They touch the island to stop it, this long after the app has gone away.
fn stops_for_who_opens_it(after: Duration, lay: impl FnOnce(&App)) {
    let app = App::open(notes);
    lay(&app);
    app.task(&format!("wait 1000\n---\n{PRESS_DONE}"));
    assert!(app.fake.wait_for(|phone| phone.app().id != OWN));
    std::thread::sleep(after);
    app.phone().open(OWN);
    assert_eq!(app.shows("Paused"), "You came back to the app.");
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (vec!["app of before".to_string()], OWN));
}

#[test]
fn to_open_it_as_soon_as_it_has_gone_stops_it_too() {
    alone("ios::tests::to_open_it_as_soon_as_it_has_gone_stops_it_too", || stops_for_who_opens_it(Duration::from_millis(600), |_| {}));
}

/// Until that one is there it is still seen to that this one leaves, but no finger is taking it away any more.
#[test]
fn and_while_the_app_of_before_is_starting() {
    alone("ios::tests::and_while_the_app_of_before_is_starting", || {
        stops_for_who_opens_it(Duration::from_millis(1_200), |app| {
            let mut phone = app.phone();
            phone.opens_ms = 3_000.0;
            phone.before_the_next_order(|phone| phone.later(400.0, |phone| phone.open(HOME)));
        });
    });
}

/// It has done what it was asked, the screen has answered, and it looks at how it is. What it says then, on a phone.
fn checks(app: &App) -> Value {
    app.phone().when_touched("Done", |phone| {
        phone.show(vec![Item::text("One moment", [16.0, 200.0, 370.0, 300.0]), Item::button("Send", [300.0, 60.0, 80.0, 44.0])]);
    });
    app.mark();
    ask(json!({"what": "task", "text": "Press the button that says Done"}));
    let now = app.until("the check", |told| told["told"] == true);
    assert_eq!((app.logged("told_done").len(), app.logged("task_ended").len()), (1, 0), "a computer would have said it already");
    now
}

fn titles(app: &App) -> Vec<String> {
    app.told().iter().filter_map(|told| told["title"].as_str()).map(String::from).collect()
}

/// On a computer it says that it is done as soon as the screen answers, and whoever is there sees whether it goes on. Here they look at something
/// else once they have been told, and there is a notice.
#[test]
fn it_says_that_it_is_done_once_it_has_been_checked() {
    alone("ios::tests::it_says_that_it_is_done_once_it_has_been_checked", || {
        let openai = openai_that(vec!["click 340 82\ndone It is sent", "done"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        let now = checks(&app);
        assert_eq!((&now["title"], &now["detail"], &now["face"]), (&json!("Checking"), &json!("Making sure it worked"), &json!("working")));
        assert_eq!((&now["active"], &now["open"], &now["ends"]), (&json!(true), &json!(true), &json!(0)), "there is something to stop");
        assert_eq!(app.shows("Done"), "It is sent");
        assert_eq!(app.logged("task_ended").len(), 1);
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["title"], &last["tone"], &last["open"], &last["ends"]), (&json!("Done"), &json!("success"), &json!(false), &json!(1)));
    });
}

#[test]
fn if_it_was_not_so_it_has_not_said_it() {
    alone("ios::tests::if_it_was_not_so_it_has_not_said_it", || {
        let unsure = "finish unverified It says nothing";
        let openai = openai_that(vec!["click 340 82\ndone", "click 340 82\ndone", unsure, unsure], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        checks(&app);
        app.shows("Sent · unverified");
        assert_eq!((app.fake.done(), app.logged("told_too_soon").len()), (vec!["app of before".into(), "tap Done".into(), "tap Send".into()], 1));
        assert!(!titles(&app).contains(&"Done".into()), "{:?}", titles(&app));
        assert_eq!(ask(json!({"what": "screen"}))["ends"], 1);
    });
}

/// Nobody has seen how it was, and there is something newer to say.
#[test]
fn a_check_that_is_dropped_does_not_say_that_it_is_done() {
    alone("ios::tests::a_check_that_is_dropped_does_not_say_that_it_is_done", || {
        let openai = openai_that(vec!["click 340 82\ndone", "done", "wait 5000"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        checks(&app);
        ask(json!({"what": "task", "text": "Wait a moment"}));
        app.until("the other one", |told| told["detail"].as_str().is_some_and(|said| said.contains("Wait a moment")));
        assert_eq!(app.logged("check_dropped").len(), 1);
        assert_eq!((titles(&app).contains(&"Done".into()), &ask(json!({"what": "screen"}))["ends"]), (false, &json!(0)), "{:?}", titles(&app));
    });
}

/// It says that it is checking, with a button to stop it.
#[test]
fn told_to_stop_while_it_checks_it_stops_that() {
    alone("ios::tests::told_to_stop_while_it_checks_it_stops_that", || {
        let openai = openai_that(vec!["click 340 82\ndone"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        checks(&app);
        ask(json!({"what": "stop"}));
        app.shows("Stopped");
        std::thread::sleep(Duration::from_millis(500));
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["title"], &last["ends"], &last["hands_free"]), (&json!("Stopped"), &json!(1), &json!(true)), "{last:#}");
        assert!(!titles(&app).contains(&"Done".into()), "{:?}", titles(&app));
    });
}

/// They ask for something in two breaths while it checks what it had done: with the first one it still does not know what they want.
#[test]
fn nor_does_one_that_is_dropped_while_they_go_on_talking() {
    alone("ios::tests::nor_does_one_that_is_dropped_while_they_go_on_talking", || {
        let talks = Arc::new(AtomicUsize::new(0));
        let its = talks.clone();
        let openai = openai_that(vec!["click 340 82\ndone It is sent", "wait 5000", "wait 5000"], move |what, _| match what {
            Sound::Comes if its.compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst).is_ok() => {
                let is_over = json!({"type": "input_audio_buffer.speech_stopped", "item_id": "item_1"});
                vec![begins(1), takes(600), is_over, closed(1), takes(150), begins(2), takes(450), all(1, "Open the settings")]
            }
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        checks(&app);
        talks.store(1, Ordering::SeqCst);
        let until = Instant::now() + LONG;
        while app.logged("check_dropped").is_empty() {
            assert!(Instant::now() < until, "{:?}", titles(&app));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((titles(&app).contains(&"Done".into()), &ask(json!({"what": "screen"}))["ends"]), (false, &json!(0)), "{:?}", titles(&app));
    });
}

/// The model itself leaves it, and nobody has said how it was.
#[test]
fn a_check_that_the_model_leaves_is_not_said_to_be_done_and_ends() {
    alone("ios::tests::a_check_that_the_model_leaves_is_not_said_to_be_done_and_ends", || {
        let openai = openai_that(vec!["click 340 82\ndone It is sent", "cancel_current_task"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        checks(&app);
        let last = app.until("its end", |told| told["ends"] == 1);
        assert_eq!((&last["title"], &last["active"], &last["open"]), (&json!("Sent · unverified"), &json!(false), &json!(false)), "{last:#}");
        assert!(!titles(&app).contains(&"Done".into()), "{:?}", titles(&app));
    });
}

/// Put on hold it is left as well, and nobody goes back to it afterwards.
#[test]
fn nor_is_one_that_was_left_to_put_the_app_on_hold() {
    alone("ios::tests::nor_is_one_that_was_left_to_put_the_app_on_hold", || {
        let openai = openai_that(vec!["click 340 82\ndone It is sent"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        checks(&app);
        let hold = |is: bool| ask(json!({"what": "change", "name": "paused", "value": is}));
        assert_eq!(hold(true)["settings"]["app"]["paused"], true);
        app.until("that it is on hold", |told| told["paused"] == true);
        assert_eq!(app.logged("task_ended").len(), 1);
        assert_eq!(hold(false)["settings"]["app"]["paused"], false);
        std::thread::sleep(Duration::from_millis(500));
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["title"], &last["paused"], &last["open"]), (&json!("Sent · unverified"), &json!(false), &json!(false)), "{last:#}");
        assert!(!titles(&app).contains(&"Done".into()), "{:?}", titles(&app));
    });
}

/// Nobody else is going to say how that one ended.
#[test]
fn if_nothing_is_said_over_a_check_it_says_that_it_is_done_afterwards() {
    alone("ios::tests::if_nothing_is_said_over_a_check_it_says_that_it_is_done_afterwards", || {
        let openai = openai_that(vec!["click 340 82\ndone It is sent"], |what, _| match what {
            Sound::Comes => Vec::new(),
            Sound::Ends => vec![closed(1), all(1, "")],
        });
        let app = App::that_hears(&openai);
        checks(&app);
        ask(json!({"what": "talk", "is": "pressed"}));
        app.until("that it listens", |told| told["face"] == "listening");
        // More than what it takes to check it.
        std::thread::sleep(Duration::from_millis(1_200));
        ask(json!({"what": "talk", "is": "released"}));
        app.until("that nothing was heard", |told| told["title"] == "Ready" && told["open"] == true);
        assert!(app.logged("task_ended").is_empty(), "it still checks it");
        assert_eq!(app.shows("Done"), "It is sent");
        assert_eq!((app.logged("task_ended").len(), app.logged("check_dropped").len()), (1, 0));
        std::thread::sleep(Duration::from_millis(500));
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["title"], &last["open"]), (&json!("Done"), &json!(false)), "it is what there is to read: {last:#}");
    });
}

/// It can say that it could not when it is busy with something else.
#[test]
fn if_the_phone_does_not_take_it_away_it_is_asked_again() {
    alone("ios::tests::if_the_phone_does_not_take_it_away_it_is_asked_again", || {
        let app = App::open(notes);
        // By either of the two ways.
        for _ in 0..2 {
            app.phone().refuse_next(500, "failed");
        }
        app.task(PRESS_DONE);
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

/// iOS ends the apps that nobody looks at when it wants their memory. The one that was there before this one starts again then, and for seconds the
/// phone does not say what is in front, or gives no picture of it. `busy`: how the phone is as soon as this one has gone. `confirms_ms`: how long it
/// takes to say that the gesture is done.
fn starts_again(app: &App, confirms_ms: f64, busy: impl FnOnce(&mut Phone) + Send + 'static) {
    app.phone().before_the_next_order(move |phone| {
        let usual = std::mem::replace(&mut phone.confirms_ms, confirms_ms);
        phone.later(400.0, move |phone| {
            phone.confirms_ms = usual;
            phone.open(NOTES);
            busy(phone);
        });
    });
}

/// More than what the core waits for its first image.
const STARTS_MS: f64 = 4_400.0;
const CONFIRMS_MS: f64 = 235.0;

fn is_done_all_the_same(confirms_ms: f64, busy: impl FnOnce(&mut Phone) + Send + 'static) {
    let app = App::open(notes);
    starts_again(&app, confirms_ms, busy);
    app.task(PRESS_DONE);
    let end = app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
    assert_eq!(end["title"], "Done", "{end:#}\n{:?}", app.logged("phone_order"));
    assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
}

#[test]
fn the_app_of_before_can_have_to_start_again() {
    alone("ios::tests::the_app_of_before_can_have_to_start_again", || is_done_all_the_same(CONFIRMS_MS, |phone| phone.start_for(STARTS_MS)));
}

#[test]
fn and_be_in_front_long_before_there_is_a_picture_of_it() {
    alone("ios::tests::and_be_in_front_long_before_there_is_a_picture_of_it", || {
        is_done_all_the_same(CONFIRMS_MS, |phone| {
            phone.failing = vec!["/v1/screen"];
            phone.later(STARTS_MS, |phone| phone.failing.clear());
        });
    });
}

#[test]
fn or_make_the_phone_late_for_everything() {
    alone("ios::tests::or_make_the_phone_late_for_everything", || is_done_all_the_same(3_400.0, |phone| phone.start_for(STARTS_MS + 1_000.0)));
}

/// The gesture goes from one app to the other in half a second, and a phone with a lot to do takes longer. To press home then would take away from the
/// front what the person was looking at.
#[test]
fn an_app_of_before_that_comes_slowly_is_not_sent_away() {
    alone("ios::tests::an_app_of_before_that_comes_slowly_is_not_sent_away", || {
        let app = App::open(notes);
        app.phone().opens_ms = 900.0;
        app.task(PRESS_DONE);
        app.shows("Done");
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (vec!["app of before".into(), "tap Done".into()], NOTES));
    });
}

/// Until one that iOS had ended is there again, what the phone says that is in front is the home screen.
#[test]
fn nor_is_the_home_screen_taken_for_it_while_it_starts() {
    alone("ios::tests::nor_is_the_home_screen_taken_for_it_while_it_starts", || {
        let app = App::open(notes);
        app.phone().opens_ms = 2_300.0;
        app.phone().before_the_next_order(|phone| phone.later(1_200.0, |phone| phone.open(HOME)));
        app.task(PRESS_DONE);
        app.shows("Done");
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (vec!["app of before".into(), "tap Done".into()], NOTES));
    });
}

/// The person takes their time to write the next task, and nothing has been seen since they opened the app.
#[test]
fn nor_is_it_given_up_if_there_has_been_nothing_to_see_for_long() {
    alone("ios::tests::nor_is_it_given_up_if_there_has_been_nothing_to_see_for_long", || {
        let app = App::open(notes);
        let ends = |script: &str| {
            app.task(script);
            app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready")["title"].clone()
        };
        assert_eq!(ends(PRESS_DONE), "Done");
        app.phone().open(OWN);
        std::thread::sleep(Duration::from_millis(2_500));
        app.phone().failing = vec!["/v1/screen"];
        starts_again(&app, 3_400.0, |phone| phone.start_for(STARTS_MS + 1_000.0));
        assert_eq!(ends(PRESS_DONE), "Done", "{:?}", app.logged("phone_order"));
    });
}

/// It is seen before the hand has said that the gesture is done, and that is enough to begin. To wait for one more picture, of when it is still,
/// would be half a second more in each task.
#[test]
fn an_app_of_before_that_is_seen_as_it_comes_is_not_waited_for() {
    alone("ios::tests::an_app_of_before_that_is_seen_as_it_comes_is_not_waited_for", || {
        const AT_ONCE_MS: f64 = 250.0;
        let app = App::open(notes);
        let mut waits: Vec<f64> = Vec::new();
        // The machine can be busy with something else once.
        while waits.last().is_none_or(|ms| *ms > AT_ONCE_MS) {
            assert!(waits.len() < 5, "{waits:?}");
            app.phone().open(OWN);
            // Nobody writes a task as soon as that.
            std::thread::sleep(Duration::from_millis(300));
            starts_again(&app, 800.0, |_| {});
            app.task(PRESS_DONE);
            app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] == "Done");
            let last = |event: &str, is: Value| app.logged(event).into_iter().rfind(|line| line["what"] == is).unwrap()["t_ms"].as_f64().unwrap();
            waits.push(last("command_ready", Value::Null) - last("phone_order", json!("away")));
        }
    });
}

/// It is not waited for for ever, and the person is told why in their language.
#[test]
fn an_app_of_before_that_never_comes_is_an_end() {
    alone("ios::tests::an_app_of_before_that_never_comes_is_an_end", || {
        let app = App::closed("model = simulated\nmemory = no\nlanguage = auto\n", notes);
        app.fake.link(&app.folder);
        app.start_in("es-ES", "es");
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        starts_again(&app, CONFIRMS_MS, |phone| phone.unanswered = vec!["/v1/state", "/v1/screen", "/v1/at", "/v1/controls"]);
        let since = Instant::now();
        app.task(PRESS_DONE);
        assert_eq!(app.shows("Falló"), "El iPhone no contestó a tiempo.");
        assert!(since.elapsed() < Duration::from_secs(10), "{:?}", since.elapsed());
    });
}

#[test]
fn told_to_stop_it_does_not_wait_for_the_app_of_before() {
    alone("ios::tests::told_to_stop_it_does_not_wait_for_the_app_of_before", || {
        let app = App::open(notes);
        starts_again(&app, CONFIRMS_MS, |phone| phone.start_for(60_000.0));
        app.task(PRESS_DONE);
        assert!(app.fake.wait_for(|phone| phone.app().id == NOTES));
        std::thread::sleep(Duration::from_millis(3_000));
        assert_eq!(ask(json!({"what": "screen"}))["active"], true, "{:#?}", app.told());
        let since = Instant::now();
        ask(json!({"what": "stop"}));
        app.shows("Stopped");
        assert!(since.elapsed() < Duration::from_millis(500), "{:?}", since.elapsed());
    });
}

/// It is still being checked, with how the screen was until the person opened the app.
#[test]
fn to_open_the_app_once_it_is_done_changes_nothing() {
    alone("ios::tests::to_open_the_app_once_it_is_done_changes_nothing", || {
        let openai = openai("", "click 340 82\ndone");
        let app = App::that_hears(&openai);
        app.phone().when_touched("Done", |phone| {
            phone.show(vec![Item::text("It is saved", [16.0, 200.0, 370.0, 300.0])]);
            // It is not at rest until later.
            phone.slide(2_000.0);
        });
        ask(json!({"what": "task", "text": "Press the button that says Done"}));
        app.until("the check", |told| told["told"] == true);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((app.logged("told_done").len(), app.logged("task_ended").len()), (1, 0));
        app.mark();
        app.phone().open(OWN);
        let until = Instant::now() + LONG;
        while app.logged("task_ended").is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        let screen = ask(json!({"what": "screen"}));
        assert_eq!((&screen["title"], &screen["open"], &screen["ends"]), (&json!("Done"), &json!(false), &json!(1)), "{:#?}", app.told());
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (vec!["app of before".into(), "tap Done".into()], OWN));
    });
}

#[test]
fn without_a_key_it_says_so_and_stays_where_it_is() {
    alone("ios::tests::without_a_key_it_says_so_and_stays_where_it_is", || {
        let app = App::closed("memory = no\n", notes);
        app.fake.link(&app.folder);
        app.start();
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        for asked in [json!({"what": "task", "text": "Do something"}), json!({"what": "continue"}), json!({"what": "listen", "is": true})] {
            let why = ask(asked);
            assert_eq!((&why["wrong"], &why["message"]), (&json!("voice"), &json!("Add your OpenAI API key in Settings to start.")));
        }
        std::thread::sleep(Duration::from_millis(1_000));
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (Vec::new(), OWN), "{:#?}", app.told());
    });
}

#[test]
fn told_to_stop_it_stops() {
    alone("ios::tests::told_to_stop_it_stops", || {
        let app = App::open(notes);
        app.task(&format!("wait 5000\n---\n{PRESS_DONE}"));
        app.shows("Checking");
        ask(json!({"what": "stop"}));
        app.shows("Stopped");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!app.fake.done().contains(&"tap Done".into()));
    });
}

#[test]
fn without_a_hand_it_says_so_and_finds_it_once_it_is_there() {
    alone("ios::tests::without_a_hand_it_says_so_and_finds_it_once_it_is_there", || {
        let app = App::closed("model = simulated\nmemory = no\n", notes);
        // The port where a hand usually is belongs to nobody here.
        let nowhere = json!({"place": "local", "port": 9, "token": "0".repeat(32)});
        std::fs::write(app.folder.join("link.json"), nowhere.to_string()).unwrap();
        app.start();
        let hand = app.until("the hand", |told| told["what"] == "hand");
        assert_eq!((&hand["ready"], &hand["why"]), (&json!(false), &json!("The hand is not running. Start it from your Mac.")));
        // A task says it too, and it is an end.
        app.task(PRESS_DONE);
        assert_eq!(app.shows("Failed"), "The hand is not running. Start it from your Mac.");

        app.mark();
        app.fake.link(&app.folder);
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true && told["awake"] == true);
        app.task(PRESS_DONE);
        app.shows("Done");

        // Gone while the person is in another app, it is found out when they come back.
        app.mark();
        app.fake.unplug();
        app.phone().open(OWN);
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == false);
    });
}

/// With a button of the phone or with Siri. iOS starts the app for it, and nobody sees it.
#[test]
fn it_can_be_told_something_without_having_been_opened() {
    alone("ios::tests::it_can_be_told_something_without_having_been_opened", || {
        let app = App::closed("model = simulated\nmemory = no\n", notes);
        app.phone().open(NOTES);
        app.start();
        let hand = ask(json!({"what": "hand"}));
        assert_eq!((&hand["ready"], &hand["awake"]), (&json!(false), &json!(false)), "{hand}");
        assert!(hand["why"].as_str().is_some_and(|why| !why.is_empty()), "{hand}");

        app.fake.link(&app.folder);
        let hand = ask(json!({"what": "hand"}));
        assert_eq!((&hand["ready"], &hand["awake"], &hand["why"]), (&json!(true), &json!(true), &Value::Null));
        assert_eq!(app.phone().kept_awake, [std::process::id()]);
        app.task(PRESS_DONE);
        app.shows("Done");
        assert_eq!(app.fake.done(), ["tap Done"], "there is no app to take away from the front");

        // The hand can have started again since then, and it does not know the app.
        ask(json!({"what": "hand"}));
        assert_eq!(app.phone().kept_awake, [std::process::id(); 2]);
        app.phone().keeps_none = true;
        assert_eq!(ask(json!({"what": "hand"}))["why"], SUSPENDED);
        assert_eq!(ask(json!({"what": "task", "text": "Press it again"}))["wrong"], "awake");
    });
}

const SUSPENDED: &str = "iOS does not let it go on when you leave the app. With Hands-free on, it can.";

#[test]
fn a_hand_that_cannot_keep_it_awake_is_told() {
    alone("ios::tests::a_hand_that_cannot_keep_it_awake_is_told", || {
        let app = App::closed("model = simulated\nmemory = no\n", |phone| phone.keeps_none = true);
        app.fake.link(&app.folder);
        app.start();
        let hand = app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        assert_eq!((&hand["awake"], &hand["why"]), (&json!(false), &json!(SUSPENDED)));
        // It can have been only for a moment, and nobody has to open the app again.
        app.phone().keeps_none = false;
        let hand = app.until("that it can", |told| told["what"] == "hand" && told["ready"] == true && told["awake"] == true);
        assert_eq!(hand["why"], Value::Null);
        assert_eq!(app.logged("phone_awake").iter().map(|line| line["is"].clone()).collect::<Vec<_>>(), [json!(false), json!(true)]);
    });
}

/// iOS would suspend it with the task half way, and the phone would say that it goes on. An app that listens all the time is not suspended.
#[test]
fn what_would_be_left_half_way_does_not_begin() {
    alone("ios::tests::what_would_be_left_half_way_does_not_begin", || {
        let openai = openai("", "click 340 82");
        let app = App::that_hears_in(&openai, |phone| {
            notes(phone);
            phone.keeps_none = true;
        });
        for asked in [json!({"what": "task", "text": "Press Done"}), json!({"what": "talk", "is": "pressed"}), json!({"what": "continue"})] {
            assert_eq!(ask(asked), json!({"wrong": "awake", "message": SUSPENDED}));
        }
        ask(json!({"what": "talk", "is": "released"}));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (Vec::new(), OWN), "{:#?}", app.told());

        assert_eq!(ask(json!({"what": "listen", "is": true})), json!({}));
        assert_eq!(ask(json!({"what": "task", "text": "Press Done"})), json!({}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

// MARK: The voice

/// It hears these words one by one while there is sound, and the model says this the first time that it is asked.
fn openai(words: &'static str, answer: &'static str) -> OpenAi {
    openai_that(vec![answer], move |what, times| match what {
        // A word each tenth of a second.
        Sound::Comes if times % 5 == 0 => words.split_inclusive(' ').nth(times / 5 - 1).map(|word| some(1, word)).into_iter().collect(),
        Sound::Comes => Vec::new(),
        Sound::Ends => vec![closed(1), all(1, words)],
    })
}

/// What the voice gets of the one that is talking.
enum Sound {
    /// Another fiftieth of a second.
    Comes,
    /// The finger is up.
    Ends,
}

/// The model says these things one after the other, and then that it is done. The voice, what `hears` gives for the sound: how many times that
/// has come.
fn openai_that(answers: Vec<&'static str>, hears: impl Fn(Sound, usize) -> Vec<Value> + Send + Sync + 'static) -> OpenAi {
    let [sounds, ends, asked] = std::array::from_fn(|_| AtomicUsize::new(0));
    let once_more = |times: &AtomicUsize| times.fetch_add(1, Ordering::SeqCst) + 1;
    OpenAi::start(true, move |body| match body["type"].as_str() {
        Some("session.update") => vec![json!({"type": "session.updated", "session": {}})],
        Some("input_audio_buffer.append") => hears(Sound::Comes, once_more(&sounds)),
        Some("input_audio_buffer.commit") => hears(Sound::Ends, once_more(&ends)),
        Some("response.create") => {
            let times = once_more(&asked);
            let answer = reply_events(&format!("resp_{times}"), answers.get(times - 1).copied().unwrap_or("done"));
            // After the first one it looks at how it is, and thinks.
            if times == 1 { answer } else { [vec![takes(800)], answer].concat() }
        }
        _ => Vec::new(),
    })
}

/// The voice says that this phrase begins, or that it has ended.
fn begins(phrase: u32) -> Value {
    json!({"type": "input_audio_buffer.speech_started", "item_id": format!("item_{phrase}")})
}

fn closed(phrase: u32) -> Value {
    json!({"type": "input_audio_buffer.committed", "item_id": format!("item_{phrase}")})
}

/// Some words of it, and all of them.
fn some(phrase: u32, words: &str) -> Value {
    json!({"type": "conversation.item.input_audio_transcription.delta", "item_id": format!("item_{phrase}"), "delta": words})
}

fn all(phrase: u32, words: &str) -> Value {
    json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": format!("item_{phrase}"), "transcript": words})
}

/// The next thing that it says comes this much later.
fn takes(ms: u32) -> Value {
    json!({"type": "_wait", "ms": ms})
}

/// Two seconds of noise, as a microphone gives it: a WAV of 24 kHz.
fn noise() -> Vec<u8> {
    let sound: Vec<u8> = (0..48_000).flat_map(|n| (if n % 2 == 0 { 8_000i16 } else { -8_000 }).to_le_bytes()).collect();
    let size = sound.len() as u32;
    let format = [&16u32.to_le_bytes()[..], &[1, 0, 1, 0], &24_000u32.to_le_bytes(), &48_000u32.to_le_bytes(), &[2, 0, 16, 0]].concat();
    [b"RIFF", &(36 + size).to_le_bytes()[..], b"WAVEfmt ", &format, b"data", &size.to_le_bytes(), &sound].concat()
}

#[test]
fn what_is_said_with_a_finger_on_the_button_waits_until_it_is_up() {
    alone("ios::tests::what_is_said_with_a_finger_on_the_button_waits_until_it_is_up", || {
        let openai = openai("Press the button that says Done", "click 340 82");
        let app = App::that_hears(&openai);
        ask(json!({"what": "talk", "is": "pressed"}));
        app.until("the words", |told| told["detail"].as_str().is_some_and(|words| words.contains("button that says")));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (Vec::new(), OWN), "the finger is still there");
        assert!(app.told().iter().all(|told| told["face"] != "thinking" && told["open"] != true), "{:#?}", app.told());

        app.mark();
        ask(json!({"what": "talk", "is": "released"}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
        // There is an activity of iOS from when the finger is up, and it is only one.
        let told: Vec<Value> = app.told().into_iter().filter(|told| told["what"] == "screen").collect();
        let changes = told.windows(2).filter(|both| both[0]["open"] != both[1]["open"]).count();
        let (first, last) = (&told[0], told.last().unwrap());
        assert_eq!((&first["open"], &last["open"], changes, &last["ends"]), (&json!(true), &json!(false), 1, &json!(1)), "{told:#?}");
    });
}

/// On a computer what it has answered stays there while somebody talks over it. Whoever has pressed a button in another app has to see that they are heard.
#[test]
fn over_an_answer_it_says_that_it_listens() {
    alone("ios::tests::over_an_answer_it_says_that_it_listens", || {
        let words = "Press the button that says Done";
        let openai = openai_that(vec!["answer It is ten", "click 340 82"], move |what, times| match (what, times) {
            (Sound::Comes, 40) => vec![some(1, words)],
            (Sound::Ends, _) => vec![closed(1), takes(300), all(1, words)],
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "task", "text": "What time is it?"}));
        assert_eq!(app.shows("Answer"), "It is ten");

        // A touch that does not come to be a phrase: the answer is there again.
        app.mark();
        ask(json!({"what": "talk", "is": "pressed"}));
        let heard = app.until("that it listens", |told| told["face"] == "listening");
        assert_eq!((&heard["title"], &heard["detail"], &heard["active"]), (&json!("Listening"), &json!("It is ten"), &json!(true)));
        app.mark();
        ask(json!({"what": "talk", "is": "cancelled"}));
        assert_eq!(app.shows("Answer"), "It is ten");

        app.mark();
        ask(json!({"what": "talk", "is": "pressed"}));
        app.until("the words", |told| told["title"] == "Listening" && told["detail"].as_str().is_some_and(|heard| heard.contains(words)));
        app.mark();
        ask(json!({"what": "talk", "is": "released"}));
        app.shows("Done");
        assert!(app.told().iter().all(|told| told["title"] != "Answer"), "{:#?}", app.told());
        assert_eq!(app.fake.done().last().map(String::as_str), Some("tap Done"));
    });
}

/// The words can come when the finger is up already, and there can be none. Until that is known it listens: what it had answered is not news.
#[test]
fn over_an_answer_it_listens_until_it_is_known_what_was_said() {
    alone("ios::tests::over_an_answer_it_listens_until_it_is_known_what_was_said", || {
        let words = "Press the button that says Done";
        let openai = openai_that(vec!["answer It is ten", "click 340 82"], move |what, times| match (what, times) {
            (Sound::Ends, 1) => vec![closed(1), takes(700), all(1, "")],
            (Sound::Ends, _) => vec![closed(2), takes(700), all(2, words)],
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "task", "text": "What time is it?"}));
        assert_eq!(app.shows("Answer"), "It is ten");
        let answer = ask(json!({"what": "screen"}));

        let talks = || {
            app.mark();
            ask(json!({"what": "talk", "is": "pressed"}));
            app.until("that it listens", |told| told["face"] == "listening");
            std::thread::sleep(Duration::from_millis(400));
            app.mark();
            ask(json!({"what": "talk", "is": "released"}));
            Instant::now()
        };
        let let_go = talks();
        app.shows("Answer");
        assert!(let_go.elapsed() > Duration::from_millis(600), "{:#?}", app.told());
        let told = app.told();
        let (last, until_then) = told.split_last().unwrap();
        assert!(until_then.iter().all(|told| told["face"] == "listening" && told["active"] == true && told["open"] == true), "{told:#?}");
        // The same one: it has not come to an end again.
        assert_eq!(last, &answer);

        talks();
        app.shows("Done");
        assert!(app.told().iter().all(|told| told["title"] != "Answer"), "{:#?}", app.told());
        assert_eq!(app.fake.done().last().map(String::as_str), Some("tap Done"));
    });
}

/// What was said with the button is still being written down, and there is no task yet.
#[test]
fn to_come_back_before_it_is_understood_drops_what_was_said() {
    alone("ios::tests::to_come_back_before_it_is_understood_drops_what_was_said", || {
        let words = "Press the button that says Done";
        let openai = openai_that(vec!["click 340 82"], move |what, times| match what {
            Sound::Comes if times == 5 => vec![some(1, words)],
            Sound::Comes => Vec::new(),
            Sound::Ends => vec![closed(1), takes(2_000), all(1, words)],
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "talk", "is": "pressed"}));
        app.until("the words", |told| told["detail"].as_str().is_some_and(|heard| heard.contains(words)));
        ask(json!({"what": "talk", "is": "released"}));
        assert!(app.fake.wait_for(|phone| phone.app().id == NOTES), "it has words already, and goes away: {:?}", app.fake.done());

        std::thread::sleep(Duration::from_millis(1_200));
        app.phone().open(OWN);
        std::thread::sleep(Duration::from_millis(3_000));
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (vec!["app of before".into()], OWN), "{:#?}", app.told());
        assert!(app.logged("task_started").is_empty());
        let screen = ask(json!({"what": "screen"}));
        assert_eq!((&screen["active"], &screen["working"]), (&json!(false), &json!(false)), "{screen:#}");
    });
}

/// The first words come when the finger is already on the button again, and those of the second time are none.
#[test]
fn a_task_that_nobody_announces_takes_the_app_away_too() {
    alone("ios::tests::a_task_that_nobody_announces_takes_the_app_away_too", || {
        let openai = openai_that(vec!["click 340 82"], |what, times| match (what, times) {
            (Sound::Ends, 1) => vec![closed(1), takes(500), all(1, "Press the button that says Done")],
            (Sound::Ends, _) => vec![closed(2), all(2, "")],
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        let talk = |is, ms| {
            ask(json!({"what": "talk", "is": is}));
            std::thread::sleep(Duration::from_millis(ms));
        };
        talk("pressed", 600);
        talk("released", 300);
        talk("pressed", 1_200);
        assert_eq!((app.logged("task_started").len(), app.phone().app().id.as_str()), (1, OWN));
        talk("released", 0);
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

/// Whoever has more to say presses the button again, and the app is still there.
#[test]
fn it_does_not_go_away_from_under_a_finger() {
    alone("ios::tests::it_does_not_go_away_from_under_a_finger", || {
        let openai = openai("the button that says Done", "click 340 82");
        let app = App::that_hears(&openai);
        for _ in 0..2 {
            app.phone().refuse_next(500, "failed");
        }
        ask(json!({"what": "task", "text": "Press something"}));
        assert!(app.fake.wait_for_orders(2));
        ask(json!({"what": "talk", "is": "pressed"}));
        std::thread::sleep(Duration::from_millis(1_000));
        assert_eq!((app.fake.done(), app.phone().app().id.as_str()), (Vec::new(), OWN));
        ask(json!({"what": "talk", "is": "released"}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

/// Each new word makes the phone forget what it has not begun, and to go away was one of those things.
#[test]
fn a_phrase_that_ends_at_once_takes_the_app_away_too() {
    alone("ios::tests::a_phrase_that_ends_at_once_takes_the_app_away_too", || {
        let openai = openai_that(vec!["click 340 82"], |what, times| match (what, times) {
            (Sound::Comes, 10) => {
                let over = json!({"type": "input_audio_buffer.speech_stopped", "item_id": "item_1"});
                vec![begins(1), some(1, "Press the button "), over, closed(1), all(1, "Press the button that says Done")]
            }
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        assert_eq!(ask(json!({"what": "listen", "is": true})), json!({}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

/// It is what a button of the phone or Siri asks for, just after opening the app: that has stopped a task, which can have touched something a moment
/// ago.
#[test]
fn it_listens_as_soon_as_it_is_asked_to() {
    alone("ios::tests::it_listens_as_soon_as_it_is_asked_to", || {
        let openai = openai("", "wait 5000");
        let app = App::that_hears(&openai);
        ask(json!({"what": "task", "text": "wait a moment"}));
        app.shows("Checking");
        assert_eq!(ask(json!({"what": "change", "name": "hands_free", "value": true}))["wrong"], "busy", "the settings have their own rule");
        for is in [true, false] {
            assert_eq!(ask(json!({"what": "listen", "is": is})), json!({}));
            assert_eq!(ask(json!({"what": "screen"}))["hands_free"], is);
        }
        assert_eq!(ask(json!({"what": "listen"}))["wrong"], "value");
    });
}

#[test]
fn with_nobody_to_listen_it_does_not_say_that_it_does() {
    alone("ios::tests::with_nobody_to_listen_it_does_not_say_that_it_does", || {
        let app = App::open(notes);
        assert_eq!(ask(json!({"what": "listen", "is": true})), json!({"wrong": "voice", "message": "Simulated model, no voice. Type a task."}));
        assert!(app.told().iter().all(|told| told["hands_free"] != true), "{:#?}", app.told());
        assert_eq!(ask(json!({"what": "listen", "is": false})), json!({}));
    });
}

/// The button to stop is all that there is while another app is in front: without this, nobody could close the microphone from there.
#[test]
fn told_to_stop_with_nothing_to_do_it_stops_listening() {
    alone("ios::tests::told_to_stop_with_nothing_to_do_it_stops_listening", || {
        let openai = openai("", "wait 5000");
        let app = App::that_hears(&openai);
        let hears = || ask(json!({"what": "screen"}))["hands_free"] == true;
        assert_eq!(ask(json!({"what": "change", "name": "hands_free", "value": true}))["settings"]["voice"]["hands_free"], true);
        app.shows("Listening");

        app.mark();
        ask(json!({"what": "task", "text": "wait a moment"}));
        app.shows("Checking");
        ask(json!({"what": "stop"}));
        app.shows("Stopped");
        assert!(hears(), "it is what it was doing that stops");

        let ends = ask(json!({"what": "screen"}))["ends"].clone();
        ask(json!({"what": "stop"}));
        assert!(!hears());
        assert_eq!(ask(json!({"what": "settings"}))["voice"]["hands_free"], false);
        assert_eq!(ask(json!({"what": "screen"}))["ends"], ends, "they know it already");
    });
}

/// A phone in a pocket has no conversation open with nobody at the other end.
#[test]
fn it_is_ready_to_hear_only_while_it_is_in_front() {
    alone("ios::tests::it_is_ready_to_hear_only_while_it_is_in_front", || {
        let openai = openai_that(vec!["click 340 82"], |what, _| match what {
            Sound::Comes => Vec::new(),
            Sound::Ends => vec![closed(1), all(1, "Press the button that says Done")],
        });
        let app = App::that_hears(&openai);
        let voices_are = |how_many: usize| {
            let until = Instant::now() + LONG;
            // That of the model is always there.
            while openai.seen.open.load(Ordering::SeqCst) != 1 + how_many {
                assert!(Instant::now() < until, "{how_many}: {:?} {:?}", openai.seen.open, openai.seen.paths);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        voices_are(1);
        app.phone().open(NOTES);
        voices_are(0);

        // Whoever listens all the time does it from anywhere, with one more for what is said meanwhile. Once it is off, there is nothing again.
        app.phone().open(OWN);
        ask(json!({"what": "listen", "is": true}));
        voices_are(2);
        app.phone().open(NOTES);
        std::thread::sleep(Duration::from_millis(300));
        voices_are(2);
        ask(json!({"what": "stop"}));
        voices_are(0);
        std::thread::sleep(Duration::from_millis(500));
        voices_are(0);

        app.phone().open(OWN);
        voices_are(1);
        ask(json!({"what": "talk", "is": "pressed"}));
        std::thread::sleep(Duration::from_millis(500));
        ask(json!({"what": "talk", "is": "released"}));
        app.shows("Done");
        assert_eq!(app.fake.done(), ["app of before", "tap Done"]);
    });
}

/// A button of the phone also makes it listen in the app itself, and from there they go to where it has to act.
#[test]
fn who_leaves_it_while_they_talk_goes_on_talking() {
    alone("ios::tests::who_leaves_it_while_they_talk_goes_on_talking", || {
        let words = "Press the button that says Done";
        let openai = openai(words, "click 340 82");
        let app = App::that_hears(&openai);
        ask(json!({"what": "talk", "is": "pressed"}));
        app.until("the first word", |told| told["detail"].as_str().is_some_and(|heard| heard.contains("Press")));
        app.phone().open(NOTES);
        app.until("the last one", |told| told["detail"].as_str().is_some_and(|heard| heard.contains(words)));
        ask(json!({"what": "talk", "is": "released"}));
        app.shows("Done");
        assert_eq!(app.fake.done().last().map(String::as_str), Some("tap Done"));

        // Afterwards there is nobody at the other end. That of the model is always there.
        let until = Instant::now() + LONG;
        while openai.seen.open.load(Ordering::SeqCst) != 1 {
            assert!(Instant::now() < until, "{:?} {:?}", openai.seen.open, openai.seen.paths);
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// Here there is none. In a phone, iOS does not give it.
#[test]
fn a_microphone_that_does_not_open_says_what_it_can_be() {
    alone("ios::tests::a_microphone_that_does_not_open_says_what_it_can_be", || {
        let openai = openai("", "");
        let app = App::closed(&format!("api_url = {}\nmemory = no\n", openai.base), notes);
        std::fs::write(app.folder.join("key.txt"), "sk-not-a-real-key").unwrap();
        app.fake.link(&app.folder);
        app.start();
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        for (asked, said) in [
            (json!({"what": "listen", "is": true}), "Hands-free did not start: WHY."),
            (json!({"what": "talk", "is": "pressed"}), "The microphone did not start: WHY. You can type the task."),
        ] {
            app.mark();
            ask(asked);
            let said = said.replace("WHY", "a call may be using the microphone, or you have not let the app listen");
            app.until(&said, |told| told["detail"] == said.as_str() && told["hands_free"] == false);
            assert!(app.told().iter().all(|told| told["face"] != "listening"), "{:#?}", app.told());
        }
    });
}

/// They are in another app, and would go on talking to nobody.
#[test]
fn if_it_does_not_listen_any_more_it_says_so() {
    alone("ios::tests::if_it_does_not_listen_any_more_it_says_so", || {
        // The first time it calls again by itself.
        let openai = openai_that(Vec::new(), |_, times| if times % 10 == 0 { vec![json!({"type": "_close"})] } else { Vec::new() });
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        let last = app.until("the end", |told| told["ends"] == 1);
        assert_eq!((&last["hands_free"], &last["open"], &last["ready"]), (&json!(false), &json!(false), &json!(false)), "{last:#}");
        assert_eq!((&last["title"], &last["detail"]), (&json!("Ready"), &json!("Hands-free stopped. Turn it on again when you want.")));
    });
}

/// What is heard is paid for as well. With a higher limit it listens again.
#[test]
fn at_the_limit_it_does_not_listen_any_more_and_says_why() {
    alone("ios::tests::at_the_limit_it_does_not_listen_any_more_and_says_why", || {
        let openai = openai_that(Vec::new(), |_, _| Vec::new());
        let app = App::that_hears_in(&openai, |phone| {
            notes(phone);
            let folder = std::env::temp_dir().join(format!("skydive-ios-{}", std::process::id()));
            std::fs::write(folder.join("spend.jsonl"), "{\"usd\": 1.0}\n").unwrap();
        });
        let limit = |usd: f64| ask(json!({"what": "change", "name": "limit", "value": usd}));
        ask(json!({"what": "listen", "is": true}));
        assert_eq!(app.shows("Listening"), Value::Null);
        limit(0.5);
        let last = app.until("the end", |told| told["ends"] == 1);
        assert_eq!((&last["hands_free"], &last["open"], &last["face"]), (&json!(false), &json!(false), &json!("worried")), "{last:#}");
        assert_eq!((&last["title"], &last["detail"]), (&json!("Failed"), &json!("Spending limit reached. Raise it in Settings.")));
        assert_eq!(last["lost"], last["detail"]);
        // Neither with a finger on the button.
        app.mark();
        ask(json!({"what": "talk", "is": "pressed"}));
        ask(json!({"what": "talk", "is": "released"}));
        std::thread::sleep(Duration::from_millis(300));
        assert!(app.told().iter().all(|told| told["face"] != "listening"), "{:#?}", app.told());
        limit(5.0);
        ask(json!({"what": "listen", "is": true}));
        assert_eq!(app.shows("Listening"), Value::Null);
        std::thread::sleep(Duration::from_millis(300));
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["title"], &last["hands_free"]), (&json!("Listening"), &json!(true)), "{last:#}");
    });
}

/// It is on the screen since the first time, and whoever asks for it from another app sees nothing new there.
#[test]
fn at_the_limit_whoever_wants_to_talk_is_told_why_every_time() {
    alone("ios::tests::at_the_limit_whoever_wants_to_talk_is_told_why_every_time", || {
        let openai = openai_that(Vec::new(), |_, _| Vec::new());
        let app = App::that_hears_in(&openai, |phone| {
            notes(phone);
            let folder = std::env::temp_dir().join(format!("skydive-ios-{}", std::process::id()));
            std::fs::write(folder.join("spend.jsonl"), "{\"usd\": 6.0}\n").unwrap();
        });
        let why = json!("Spending limit reached. Raise it in Settings.");
        for times in 1..4 {
            let told = ask(json!({"what": "talk", "is": "pressed"}));
            assert!(told["wrong"].is_string() && told["message"] == why, "{times}: {told}");
            let screen = app.until("why", |told| told["what"] == "screen" && told["detail"] == why);
            assert_eq!((&screen["title"], &screen["active"]), (&json!("Failed"), &json!(false)), "{times}: {screen:#}");
            assert_eq!(ask(json!({"what": "talk", "is": if times == 2 { "released" } else { "cancelled" }})), json!({}));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(app.told().iter().all(|told| told["face"] != "listening"), "{:#?}", app.told());
        // With another one they are heard.
        ask(json!({"what": "change", "name": "limit", "value": 50.0}));
        assert_eq!(ask(json!({"what": "talk", "is": "pressed"})), json!({}));
        app.shows("Listening");
    });
}

/// A call takes the microphone away, and nobody has touched anything. What it was doing goes on.
#[test]
fn if_the_microphone_is_taken_away_it_says_so_too() {
    alone("ios::tests::if_the_microphone_is_taken_away_it_says_so_too", || {
        let openai = openai("", "wait 800");
        let app = App::that_hears(&openai);
        assert_eq!(ask(json!({"what": "deafened"})), json!({}), "it was not listening");
        for times in 1..3 {
            app.mark();
            ask(json!({"what": "listen", "is": true}));
            assert_eq!(app.shows("Listening"), Value::Null);
            if times == 2 {
                ask(json!({"what": "task", "text": "wait a moment"}));
                app.shows("Checking");
            }
            assert_eq!(ask(json!({"what": "deafened"})), json!({}));
            let now = ask(json!({"what": "screen"}));
            assert_eq!((&now["hands_free"], &now["working"], &now["open"]), (&json!(false), &json!(times == 2), &json!(times == 2)), "{now:#}");
            let last = app.until("the end", |told| told["ends"] == times);
            let title = if times == 1 { "Ready" } else { "No action taken" };
            assert_eq!((&last["title"], &last["working"], &last["detail"]), (&json!(title), &json!(false), &json!("Hands-free stopped. Turn it on again when you want.")));
        }
        // It is of that time only.
        app.mark();
        ask(json!({"what": "task", "text": "wait once more"}));
        assert_eq!(app.shows("No action taken"), Value::Null);
        // And not so if it hears again when the task ends.
        app.mark();
        ask(json!({"what": "listen", "is": true}));
        app.until("that it hears", |told| told["hands_free"] == true);
        ask(json!({"what": "task", "text": "wait, and hear"}));
        app.shows("Thinking");
        ask(json!({"what": "deafened"}));
        assert_eq!(ask(json!({"what": "listen", "is": true})), json!({}));
        app.mark();
        assert_eq!(app.shows("No action taken"), Value::Null);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(ask(json!({"what": "screen"}))["ends"], 4);
    });
}

/// They have not said how it ended, and half of it is not what they want. What they had asked for before goes on.
#[test]
fn what_a_call_cuts_off_half_said_is_not_an_order() {
    alone("ios::tests::what_a_call_cuts_off_half_said_is_not_an_order", || {
        let openai = openai_that(vec!["click 340 82"], |what, times| match what {
            Sound::Comes if times == 10 => vec![begins(1), some(1, "Press the button")],
            Sound::Comes => Vec::new(),
            Sound::Ends => vec![closed(1), all(1, "Press the button")],
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        app.until("half of it", |told| told["detail"].as_str().is_some_and(|heard| heard.contains("Press the button")));
        app.phone().open(NOTES);
        assert_eq!(ask(json!({"what": "deafened"})), json!({}));
        std::thread::sleep(Duration::from_millis(3_000));
        assert!(!app.fake.done().iter().any(|done| done.starts_with("tap")), "{:?}", app.fake.done());
        let last = ask(json!({"what": "screen"}));
        assert_eq!((&last["hands_free"], &last["working"], &last["open"]), (&json!(false), &json!(false), &json!(false)), "{last:#}");
    });
}

#[test]
fn what_they_had_asked_for_goes_on_after_a_call_that_cuts_them_off() {
    alone("ios::tests::what_they_had_asked_for_goes_on_after_a_call_that_cuts_them_off", || {
        let talks = Arc::new(AtomicUsize::new(0));
        let its = talks.clone();
        let openai = openai_that(vec!["wait 3000", "click 340 82"], move |what, _| match what {
            Sound::Comes if its.compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst).is_ok() => vec![begins(1)],
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        ask(json!({"what": "task", "text": "Press the button that says Done"}));
        app.shows("Checking");
        talks.store(1, Ordering::SeqCst);
        app.until("that they talk", |told| told["title"] == "Listening");
        assert_eq!(ask(json!({"what": "deafened"})), json!({}));
        app.shows("Done");
        assert_eq!(app.fake.done().last().map(String::as_str), Some("tap Done"));
    });
}

/// Of that one they said the end, and it was only being written down.
#[test]
fn what_they_had_finished_saying_before_the_call_is_done() {
    alone("ios::tests::what_they_had_finished_saying_before_the_call_is_done", || {
        let openai = openai_that(vec!["click 340 82"], |what, times| match what {
            Sound::Comes if times == 10 => vec![begins(1), closed(1), takes(1_000), all(1, "Press the button that says Done")],
            _ => Vec::new(),
        });
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        app.until("that they talk", |told| told["title"] == "Listening" && told["hands_free"] == true);
        std::thread::sleep(Duration::from_millis(700));
        app.phone().open(NOTES);
        assert_eq!(ask(json!({"what": "deafened"})), json!({}));
        app.shows("Done");
        assert_eq!(app.fake.done().last().map(String::as_str), Some("tap Done"));
    });
}

/// Whoever is in another app talks to it again when it is done, and reads both things: what it says, and that nobody listens.
#[test]
fn if_a_call_ends_hands_free_while_it_works_it_is_said_with_what_it_answers() {
    alone("ios::tests::if_a_call_ends_hands_free_while_it_works_it_is_said_with_what_it_answers", || {
        let openai = openai_that(vec!["wait 1000", "click 340 82\ndone It is sent"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        app.phone().when_touched("Done", |phone| phone.show(vec![Item::text("One moment", [16.0, 200.0, 370.0, 300.0])]));
        ask(json!({"what": "listen", "is": true}));
        app.mark();
        ask(json!({"what": "task", "text": "Press the button that says Done"}));
        app.shows("Checking");
        assert_eq!(ask(json!({"what": "deafened"})), json!({}));
        let last = app.until("its end", |told| told["ends"] == 1);
        let said = "Hands-free stopped. Turn it on again when you want.\nIt is sent";
        assert_eq!((&last["title"], &last["detail"]), (&json!("Done"), &json!(said)), "{last:#}");
        // Alone it goes apart, for where what it answers cannot be read.
        assert_eq!(last["lost"], "Hands-free stopped. Turn it on again when you want.");
        // It is of that time only.
        app.mark();
        ask(json!({"what": "task", "text": "wait once more"}));
        assert_eq!(app.shows("No action taken"), Value::Null);
        assert_eq!(ask(json!({"what": "screen"}))["lost"], Value::Null);
    });
}

/// With the phone locked the title is all that can be read of how a task ended, and it goes on saying that it is done.
#[test]
fn if_a_call_ends_hands_free_once_it_is_done_that_can_be_read_apart() {
    alone("ios::tests::if_a_call_ends_hands_free_once_it_is_done_that_can_be_read_apart", || {
        let openai = openai_that(vec!["click 340 82"], |_, _| Vec::new());
        let app = App::that_hears(&openai);
        ask(json!({"what": "listen", "is": true}));
        app.until("that it hears", |told| told["hands_free"] == true);
        ask(json!({"what": "task", "text": "Press the button that says Done"}));
        app.shows("Done");
        assert_eq!(ask(json!({"what": "screen"}))["lost"], Value::Null);
        app.mark();
        ask(json!({"what": "deafened"}));
        let last = app.until("the end", |told| told["ends"] == 2);
        assert_eq!((&last["title"], &last["lost"]), (&json!("Done"), &json!("Hands-free stopped. Turn it on again when you want.")), "{last:#}");
    });
}

/// An answer can speak of a computer.
#[test]
fn what_the_model_says_is_not_changed_for_a_phone() {
    alone("ios::tests::what_the_model_says_is_not_changed_for_a_phone", || {
        let said = "The note says: wait for the green light before clicking on Start.";
        let app = App::open(notes);
        for (script, title) in [
            (format!("answer {said}"), "Answer"),
            (format!("ask_user {said}"), "Question"),
            (format!("click@ 340 82\n---\ndone {said}"), "Done"),
            // It is asked to try in another way first.
            (format!("finish stuck {said}\n---\n").repeat(3), "Failed"),
        ] {
            app.mark();
            app.task(&script);
            assert_eq!(app.shows(title), said);
        }
        // Also where the app says something before it.
        app.mark();
        app.task(&format!("done {said}"));
        assert_eq!(app.shows("No action taken"), format!("No action was taken. The model replied: “{said}”"));
    });
}

#[test]
fn only_the_ends_are_told_to_whoever_is_in_another_app() {
    let screen = |title: &str, detail: &str, are: &str| {
        let mut all = json!({"title": title, "detail": Some(detail).filter(|detail| !detail.is_empty())});
        are.split_whitespace().for_each(|key| all[key] = json!(true));
        all
    };
    let works = screen("Thinking", "", "active working");
    let checks = screen("Checking", "Making sure it worked", "active working told");
    let hears = screen("Listening", "", "active hands_free");
    let talks_over = screen("Listening", "", "told active hands_free");
    let ends = [
        (&works, screen("Your turn", "Do what is marked", "active")),
        (&checks, screen("Done", "Sent", "")),
        (&checks, screen("Sent · unverified", "", "")),
        (&talks_over, screen("Done", "Sent", "hands_free")),
        (&screen("Ready", "No words heard.", "told"), screen("Done", "Sent", "")),
        (&hears, screen("Ready", "Hands-free stopped.", "")),
        // The task said it first.
        (&screen("Failed", "Spending limit reached.", "hands_free"), screen("Failed", "Spending limit reached.", "lost")),
    ];
    let others = [
        (&Value::Null, screen("Ready", "How to begin", "ready")),
        (&screen("Listening", "", "active"), screen("Ready", "No words heard.", "")),
        (&works, checks.clone()),
        (&checks, works.clone()),
        (&checks, talks_over.clone()),
        (&talks_over, hears.clone()),
        (&hears, works.clone()),
        (&hears, screen("Ready", "How to begin", "ready")),
        (&screen("Done", "Sent", "hands_free"), screen("Done", "Sent", "")),
    ];
    for (was, is) in &ends {
        assert!(words::is_an_end(was, is), "{was} → {is}");
    }
    for (was, is) in &others {
        assert!(!words::is_an_end(was, is), "{was} → {is}");
    }
}

// MARK: The agent of the person

/// One of theirs, that wants this key.
struct Agent {
    address: String,
    /// The paths that it has been asked for.
    asked: Arc<Mutex<Vec<String>>>,
    _server: Server,
}

impl Agent {
    fn that_wants(key: &'static str) -> Agent {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let noted = asked.clone();
        let server = Server::start(listen(0).unwrap(), move |mut request| {
            let _ = request.text(1 << 20);
            let is_theirs = request.headers("Authorization").next() == Some(&format!("Bearer {key}"));
            let path = request.url().to_string();
            let (status, answer) = match path.strip_prefix("/desk") {
                Some(_) if !is_theirs => (401, json!({})),
                Some("/context") => (200, json!({"files": [{"name": "people", "text": "Alma is the sister."}]})),
                Some(_) => (200, json!({})),
                None => (404, json!({})),
            };
            noted.lock().unwrap().push(path);
            request.answer(status, &[], answer.to_string().as_bytes());
        });
        let server = server.unwrap();
        Agent { address: format!("http://127.0.0.1:{}/desk", server.port()), asked, _server: server }
    }

    fn asked(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|one| one.ends_with(path)).count()
    }
}

#[test]
fn the_agent_of_the_person_is_connected_once_it_has_answered() {
    alone("ios::tests::the_agent_of_the_person_is_connected_once_it_has_answered", || {
        let app = App::open(notes);
        // All the files that have to do with it, wherever they are.
        let kept = || {
            let folders = [app.folder.clone(), crate::phone::folder(&app.folder).unwrap()];
            folders.map(|folder| [crate::config::FILE, "context-key.txt"].map(|name| std::fs::read_to_string(folder.join(name)).ok()))
        };
        let works = || {
            app.task(PRESS_DONE);
            app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] == "Done");
            // Whoever has just acted changes nothing.
            std::thread::sleep(Duration::from_millis(1_500));
        };
        let connect = |address: &str, key: &str| ask(json!({"what": "agent", "address": address, "key": key}));
        let is = |told: Value, address: &str, has_key: bool| assert_eq!((&told["address"], &told["has_key"]), (&json!(address), &json!(has_key)), "{told}");
        let before = kept();
        is(ask(json!({"what": "agent"})), "", false);

        let agent = Agent::that_wants("the key");
        let another = agent.address.replace("/desk", "/other");
        let nobody = format!("http://127.0.0.1:{}", std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port());
        for (address, key, code) in [
            ("http://example.org", "the key", "address"),
            ("127.0.0.1", "the key", "address"),
            (&format!("{}#the key", agent.address), "", "address"),
            (&format!("{}\nmemory = no", agent.address), "the key", "address"),
            (&agent.address, "the\nkey", "address"),
            (&nobody, "the key", "not_there"),
            (&agent.address, "", "key"),
            (&agent.address, "another", "key"),
            (&another, "the key", "not_an_agent"),
        ] {
            let told = connect(address, key);
            assert!(told["wrong"] == code && told["message"].as_str().is_some_and(|why| !why.is_empty()), "{address} {key}: {told}");
            assert_eq!(kept(), before, "{address} {key}");
        }
        works();
        assert_eq!(agent.asked("/desk/done"), 0);

        is(connect(&format!(" {} ", agent.address), " the key\n"), &agent.address, true);
        let asked = agent.asked("/desk/context");
        works();
        assert!(agent.asked("/desk/context") > asked, "each order asks it");
        assert_eq!(app.logged("context_carried").len(), 1, "and has what it says");

        // Nothing of it is left.
        is(connect("", ""), "", false);
        assert_eq!(kept(), before);
        let asked = agent.asked("");
        works();
        assert_eq!(agent.asked(""), asked);
    });
}

// MARK: The settings

#[test]
fn the_settings_are_seen_and_changed_through_the_door() {
    alone("ios::tests::the_settings_are_seen_and_changed_through_the_door", || {
        let app = App::open(notes);
        let settings = ask(json!({"what": "settings"}));
        assert_eq!((&settings["lang"], &settings["key"]["is"], &settings["paused"]), (&json!("en"), &json!("test"), &json!(null)), "{settings:#}");
        let change = |name: &str, value: Value| ask(json!({"what": "change", "name": name, "value": value}));
        let changed = change("limit", json!("7,50"));
        assert_eq!(changed["settings"]["spending"]["limit"], 7.5, "{changed:#}");
        let written = std::fs::read_to_string(app.folder.join(crate::config::FILE)).unwrap();
        assert!(written.contains("budget_usd = 7.5"), "{written}");
        assert_eq!(change("limit", json!("a lot"))["wrong"], "value");
        assert_eq!(change("nothing", json!(1))["wrong"], "what");
        assert_eq!(ask(json!({"what": "learned"}))["lessons"], json!([]));

        // While it works, only what makes it stop.
        app.task("wait 5000");
        app.shows("Checking");
        assert_eq!(change("limit", json!(100))["wrong"], "busy");
        assert_eq!(change("paused", json!(true))["settings"]["app"]["paused"], true);
        app.until("the pause", |told| told["what"] == "screen" && told["paused"] == true);
    });
}

/// Whoever has only the phone knows what is written under the icon of their bank, and not what it is called inside.
#[test]
fn an_app_can_be_put_off_limits_by_its_name_and_it_can_be_taken_away() {
    alone("ios::tests::an_app_can_be_put_off_limits_by_its_name_and_it_can_be_taken_away", || {
        let app = App::open(|phone| {
            phone.install("com.example.pueblo", "Banco del Pueblo");
            phone.install("com.example.Two", "Cáudal");
            phone.open("com.example.Two");
            phone.show(vec![Item::button("Done", [300.0, 60.0, 80.0, 44.0])]);
        });
        let ends = |script: &str| {
            app.mark();
            app.task(script);
            app.until("an end", |told| told["what"] == "screen" && told["active"] == false && told["title"] != "Ready");
        };
        // They go to the settings, and back to that app. Just after a task nothing is changed yet.
        let put = |lines: Value| {
            app.phone().open(OWN);
            let until = Instant::now() + LONG;
            let told = loop {
                let told = ask(json!({"what": "change", "name": "blocked_apps", "value": lines}));
                if told["wrong"] != "busy" || Instant::now() > until {
                    break told;
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            app.phone().open("com.example.Two");
            assert!(app.fake.wait_for_pictures());
            told
        };
        assert_eq!(ask(json!({"what": "settings"}))["blocked_apps"], json!([]));
        ends(PRESS_DONE);
        assert_eq!(app.fake.done(), ["app of before", "tap Done"], "it has been seen, and touched");

        for line in ["  caudal ", "COM.example.two"] {
            assert_eq!(put(json!([line]))["settings"]["blocked_apps"], json!([line.trim()]));
            ends(PRESS_DONE);
            assert_eq!(app.logged("command_refused").last().unwrap()["reason"], "blocked_app", "{line}");
            // Neither by its name nor by its icon.
            app.phone().open(HOME);
            assert!(app.fake.wait_for_pictures());
            let [x, y, w, h] = app.phone().item("Cáudal").frame;
            for script in ["open_app Caudal", &format!("click@ {} {}", x + w / 2.0, y + h / 2.0)] {
                ends(script);
                assert_eq!(app.phone().app().id, HOME, "{line}: {script}");
            }
        }
        assert_eq!(app.fake.done().len(), 2, "{:?}", app.fake.done());

        // Nothing else gets into the file with it.
        for odd in [json!(["a, b"]), json!(["a # b"]), json!(["a\nmemory = yes"]), json!(["x".repeat(61)]), json!("caudal")] {
            assert!(put(odd.clone())["wrong"].is_string(), "{odd}");
        }
        assert_eq!(ask(json!({"what": "settings"}))["blocked_apps"], json!(["COM.example.two"]));

        // The ones that it knows by itself are not of this list, and stay when the others go.
        put(json!(["Banco del Pueblo"]));
        ends("open_app Banco del Pueblo");
        assert_eq!(put(json!([]))["settings"]["blocked_apps"], json!([]));
        ends("open_app Banco del Pueblo");
        assert_eq!(app.phone().app().id, "com.example.Two");
        ends(PRESS_DONE);
        assert_eq!(app.fake.done(), ["app of before", "tap Done", "tap Done"], "{:?}", app.logged("command_refused"));
    });
}

/// Nor is it seen, from the first picture on. Those of Apple are told by their identifiers, but not by the person.
#[test]
fn one_that_is_put_off_limits_by_its_name_is_never_seen() {
    alone("ios::tests::one_that_is_put_off_limits_by_its_name_is_never_seen", || {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let its = sent.clone();
        let openai = OpenAi::start(true, move |body| match body["type"].as_str() {
            Some("response.create") => {
                its.lock().unwrap().push(body.to_string());
                reply_events("resp_1", "answer Yes")
            }
            _ => Vec::new(),
        });
        let settings = format!("api_url = {}\nmemory = no\nblocked_apps = diario, Cáudal\n", openai.base);
        let app = App::closed(&settings, |phone| {
            // An iPhone does not tell of all the apps that it has.
            for (id, name) in [("com.apple.journal", "Diario"), ("com.example.two", "Caudal"), ("com.example.pueblo", "Banco del Pueblo")] {
                phone.install_untold(id, name);
            }
        });
        std::fs::write(app.folder.join("key.txt"), "sk-not-a-real-key").unwrap();
        app.fake.link(&app.folder);
        app.phone().open("com.apple.journal");
        app.phone().open(OWN);
        app.start();
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        let picture_of = |id: &str| {
            for id in [id, OWN] {
                app.phone().open(id);
                // It has been seen there, but for the first time: nobody looks before there is something to do.
                assert!(app.fake.asked("/v1/screen") == 0 || app.fake.wait_for_pictures());
            }
            sent.lock().unwrap().clear();
            app.mark();
            ask(json!({"what": "task", "text": format!("What does it say in {id}")}));
            app.shows("Answer");
            let sent = sent.lock().unwrap().join("");
            sent.split("data:image/jpeg;base64,").nth(1).expect("a picture is sent").split('"').next().unwrap().to_string()
        };
        // All of them are the same grey, and this one is known without being told.
        let [diary, two, bank, notes] = ["com.apple.journal", "com.example.two", "com.example.pueblo", NOTES].map(picture_of);
        assert_eq!([diary == bank, two == bank, notes == bank], [true, true, false]);
    });
}

/// iOS gives an app its texts in the first of the languages of the person that it has, and that may not be the one of the phone.
#[test]
fn it_talks_as_the_app_and_hears_as_the_phone() {
    alone("ios::tests::it_talks_as_the_app_and_hears_as_the_phone", || {
        let app = App::closed("model = simulated\nmemory = no\nlanguage = auto\n", notes);
        app.fake.link(&app.folder);
        app.start_in("ca-ES", "es");
        app.until("the hand", |told| told["what"] == "hand" && told["ready"] == true);
        assert_eq!(ask(json!({"what": "screen"}))["title"], "Listo");
        app.task(PRESS_DONE);
        app.shows("Hecho");
    });
}

#[test]
fn the_door_says_what_it_does_not_understand() {
    alone("ios::tests::the_door_says_what_it_does_not_understand", || {
        assert_eq!(ask(json!({"what": "settings"}))["wrong"], "closed");
        for odd in ["", "{", "[]", "{}", r#"{"app": 1}"#] {
            assert_eq!(start(odd).as_deref(), Some("what it was started with cannot be read"));
        }
        // SAFETY: null is one of the things that it takes.
        unsafe { skydive_free(std::ptr::null_mut()) };
        let app = App::open(notes);
        for odd in [json!(null), json!({}), json!({"what": 3}), json!({"what": "task", "text": " "}), json!({"what": "talk", "is": "up"})] {
            assert_eq!(ask(odd)["wrong"], "value");
        }
        let again = json!({"app": OWN, "name": NAME, "folder": app.folder, "link": "/nowhere", "language": "en", "texts": "en"});
        assert_eq!(start(&again.to_string()).as_deref(), Some("it has started already"));
    });
}

// MARK: Its words

/// What can be wrong with the phone or with its hand.
fn troubles() -> Vec<Trouble> {
    let refused = |status, code: &str, message: &str| Trouble::Refused { status, code: code.into(), message: message.into() };
    let gone = ["the hand is not running. Run phone/ios/start", "the hand is of another version. Run phone/ios/start again", "it takes too long"];
    let told = [
        refused(401, "no_token", ""),
        refused(423, "locked", ""),
        refused(500, "failed", "the system refused"),
        refused(504, "timeout", "the phone did not answer in time"),
    ];
    gone.map(|why| Trouble::Gone(why.into())).into_iter().chain(told).collect()
}

#[test]
fn what_is_wrong_with_the_phone_is_said_in_both_languages() {
    for why in troubles() {
        let told = why.for_user();
        assert_ne!(Locale::Es.diagnostic(&told), told);
    }
}

/// Nobody has a mouse, a key to hold or a terminal in a phone.
#[test]
fn nothing_that_it_says_is_of_a_computer() {
    use Rejection::*;
    // All but the ones of who watches the mouse and the keyboard of a computer, which nobody does here, and the one of a setting for tests.
    const REASONS: [Rejection; 34] = [
        StaleTarget, WindowChanged, FocusChanged, StreamStalled, DisplayChanged, OutOfBounds, OwnWindow, SecureField, BlockedApp, BlockedKey,
        Invalid, Superseded, InputFailed, PartialInput, UnknownTarget, Unavailable, ModelFailed, MaxTurns, NoProgress, Timeout, Cancelled, Typing,
        AppPaused, SpeechLost, NoInstruction, CancelledByUser, Stuck, TakeoverClick, BudgetSpent, SessionLocked, HiddenScreen, NoScreen,
        NotThere, TakeoverEscape,
    ];
    const OF_A_COMPUTER: [&str; 18] = [
        "click", "clic", "mouse", "ratón", "ctrl", "esc ", "esc.", "keyboard and", "windows", "phone/ios", "computer", "ordenador", "equipo", "menu",
        "menú", "readme", "capsule", "cápsula",
    ];
    // What is said of a change in the settings.
    const OF_THE_SETTINGS: [&str; 13] = [
        "busy", "failed", "key_kept", "key_none", "key_refused", "key_unchecked", "key_wrong", "limit_wrong", "not_kept", "not_understood", "not_yet",
        "simulated_about", "word_wrong",
    ];
    let troubles = troubles();
    for lang in [Locale::En, Locale::Es] {
        let key = "Right Ctrl";
        let said = |text: &str| words::of_the_phone(text, lang, key);
        let reasons = REASONS.map(|why| said(why.user_text(lang)));
        let hints = [NoVoice::Simulated, NoVoice::NoKey].map(|why| said(why.hint(lang)));
        let talk = said(&lang.talk_hint(key));
        let hands = troubles.iter().map(|why| words::of_the_hand(why, lang));
        // What the capsule of a phone in the place of a computer says of the hand is the same thing.
        let ends = troubles.iter().map(|why| said(&crate::phone::sentence(&lang.diagnostic(&why.for_user()))));
        let settings = OF_THE_SETTINGS.map(|key| said(lang.panel(key)));
        let all = reasons.into_iter().chain(hints).chain([talk]).chain(hands).chain(ends).chain(settings);
        let wrong: Vec<String> = all.filter(|text| OF_A_COMPUTER.iter().any(|word| text.to_lowercase().contains(word))).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
    assert_eq!(words::of_the_phone("You clicked.", Locale::En, ""), "You came back to the app.");
    assert_eq!(words::of_the_phone("Hiciste clic.", Locale::Es, ""), "Volviste a la app.");
}

/// iOS shows this one, and the app shows the one of the engine that it has inside.
#[test]
fn the_app_and_the_hand_are_of_the_version_of_the_engine() {
    for project in ["App", "Hand"] {
        let file = format!("{}/phone/ios/{project}.xcodeproj/project.pbxproj", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(file).unwrap();
        let versions: Vec<&str> = text.lines().filter_map(|line| line.trim().strip_prefix("MARKETING_VERSION = ")).collect();
        assert_eq!(versions, [concat!(env!("CARGO_PKG_VERSION"), ";")], "{project}");
    }
}

/// The texts between quotes of a file of Swift. What is put in one of them is as its catalogues write it.
fn quoted(code: &str) -> Vec<String> {
    let mut all = Vec::new();
    for line in code.lines().filter(|line| !line.trim_start().starts_with("//")) {
        let mut letters = line.chars();
        while letters.any(|c| c == '"') {
            let mut text = String::new();
            while let Some(c) = letters.next().filter(|c| *c != '"') {
                if c != '\\' {
                    text.push(c);
                } else if letters.next() == Some('(') {
                    let what: String = letters.by_ref().take_while(|c| *c != ')').collect();
                    // What is asked for in a shortcut goes by its name, and so does the app.
                    text += &match what.strip_prefix("\\.$").or_else(|| what.strip_prefix('.')) {
                        Some(name) => format!("${{{name}}}"),
                        None => "%@".into(),
                    };
                }
            }
            all.push(text);
        }
    }
    all
}

#[test]
fn what_the_app_says_by_itself_is_in_both_languages() {
    // They look like one, and nobody reads them.
    const OF_THE_SYSTEM: [&str; 3] = ["CFBundleDisplayName", "OPENAI_API_KEY", "USD"];
    let ios = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("phone/ios");
    let texts = |folder: &str| {
        let files = std::fs::read_dir(ios.join(folder)).unwrap().map(|file| file.unwrap().path());
        let code = files.filter(|file| file.extension().is_some_and(|kind| kind == "swift")).map(|file| std::fs::read_to_string(file).unwrap());
        code.flat_map(|code| quoted(&code)).collect::<Vec<_>>()
    };
    let is_read = |text: &String| (text.contains(' ') || text.starts_with(char::is_uppercase)) && !OF_THE_SYSTEM.contains(&text.as_str());
    let kept = |name: &str| {
        let catalog: Value = serde_json::from_str(&std::fs::read_to_string(ios.join(name).with_extension("xcstrings")).unwrap()).unwrap();
        let all = catalog["strings"].as_object().unwrap().clone();
        for (text, one) in &all {
            assert!(one["localizations"]["es"]["stringUnit"]["value"].as_str().is_some_and(|es| !es.is_empty()), "{name}: {text}");
        }
        all.into_iter().map(|(text, _)| text)
    };
    let in_order = |all: Vec<String>| all.into_iter().collect::<std::collections::BTreeSet<_>>();
    for (part, catalogs) in [("App", &["App/Localizable", "App/AppShortcuts"][..]), ("Activity", &["Activity/Localizable"])] {
        let said = [texts(part), texts("Shared")].concat().into_iter().filter(is_read).collect();
        assert_eq!(in_order(said), in_order(catalogs.iter().flat_map(|name| kept(name)).collect()), "{part}");
    }
    // What iOS says when it asks the person to let the app do something. In English it is also in the project, which is where it takes it from.
    let project = std::fs::read_to_string(ios.join("App.xcodeproj/project.pbxproj")).unwrap();
    let asks: Value = serde_json::from_str(&std::fs::read_to_string(ios.join("App/InfoPlist.xcstrings")).unwrap()).unwrap();
    assert_eq!(kept("App/InfoPlist").count(), project.matches("UsageDescription = ").count());
    for (what, why) in asks["strings"].as_object().unwrap() {
        let line = format!("INFOPLIST_KEY_{what} = {};", why["localizations"]["en"]["stringUnit"]["value"]);
        assert!(project.contains(&line), "{line}");
    }
}
