//! The end of a task, checked behind the user: they are told as soon as the screen answers, and only hear of the check
//! if it finds something.

use super::*;
use crate::core::brain::behind::Gone;
use crate::core::geometry::Rect;
use crate::core::safety::{ElementRef, Target};
use crate::core::screen::{Bgra, SIGNATURE_CELLS};
use crate::core::testkit::OneScreen;

/// A screen that is looked at as time goes by.
pub(super) struct Screen(Mutex<Arc<Frame>>);

impl Screen {
    fn new() -> Arc<Screen> {
        Arc::new(Screen(Mutex::new(Self::with(200))))
    }

    pub(super) fn show(&self, frame: Arc<Frame>) {
        *self.0.lock().unwrap() = frame;
    }

    /// Grey, with this shade on its right half.
    pub(super) fn with(shade: u8) -> Arc<Frame> {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        image.fill_rect(Rect::new(200.0, 0.0, 200.0, 200.0), shade, shade, shade);
        Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
    }
}

impl FrameSource for Screen {
    fn latest(&self) -> Option<Arc<Frame>> {
        Some(self.0.lock().unwrap().clone())
    }

    fn checked_at(&self) -> f64 {
        now_ms()
    }
}

/// Everything that is sent shows on the screen a moment later.
fn answering(model: ScriptedModel) -> Session {
    let (s, screen) = quiet(model);
    let recorder = Arc::downgrade(&s.recorder);
    std::thread::spawn(move || {
        let mut shown = 0;
        while let Some(sent) = recorder.upgrade().map(|r| r.0.lock().unwrap().len()) {
            if sent > shown {
                shown = sent;
                sleep_ms(40.0);
                screen.show(Screen::with(if shown % 2 == 1 { 60 } else { 120 }));
            }
            sleep_ms(2.0);
        }
    });
    s
}

/// Nothing that is sent shows.
pub(super) fn quiet(model: ScriptedModel) -> (Session, Arc<Screen>) {
    let screen = Screen::new();
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_over(model, lessons, memory, |_| {}, Some(screen.clone()));
    (s, screen)
}

pub(super) fn is_check(r: &Request) -> bool {
    last_user(r).contains("You wrote done before the result could be seen")
}

/// It presses a button and says that it is done; `found` is what it writes when it checks that, which takes it a while.
fn checking(found: &'static [&'static str]) -> ScriptedModel {
    let is_first = AtomicBool::new(true);
    let mut model = ScriptedModel::new(move |r| {
        if !is_check(r) {
            return vec!["click 100 50".into(), "done".into()];
        }
        sleep_ms(300.0);
        if is_first.swap(false, Ordering::SeqCst) { found.iter().map(|l| l.to_string()).collect() } else { vec!["done".into()] }
    });
    model.line_ms = 5.0;
    model
}

impl Session {
    fn has(&self, kind: EventKind) -> bool {
        self.kinds().contains(&kind)
    }

    /// The outcome of each task, in order.
    fn outcomes(&self) -> Vec<String> {
        self.logged("task_ended").iter().map(|e| e["outcome"].as_str().unwrap_or("").to_string()).collect()
    }
}

#[test]
fn the_user_is_told_when_the_screen_answers_and_the_check_goes_on() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    until("told", || s.has(EventKind::Told));
    assert_eq!(s.model.requests.lock().unwrap().len(), 1, "before the check is even asked for");
    assert!(s.logged("task_ended").is_empty() && s.brain.is_task_open());
    let end = s.ending();
    assert_eq!(end.kind, EventKind::Finished);
    // Of what the check does, the user sees nothing.
    let after: Vec<EventKind> = s.kinds().into_iter().skip_while(|k| *k != EventKind::Told).collect();
    assert_eq!(after, [EventKind::Told, EventKind::Finished]);
    assert_eq!(s.model.requests.lock().unwrap().len(), 2);
    s.brain.shutdown();
}

/// A capture can know by then that nothing else is coming, as that of a phone does, and there is nothing to wait for.
#[test]
fn the_user_is_told_also_when_the_screen_is_at_rest_already() {
    let (screen, mut model) = (OneScreen::new("main", DISPLAY, 1.0), checking(&["done"]));
    // The answer is there when it writes `done`.
    model.line_ms = 150.0;
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_over(model, lessons, memory, |_| {}, Some(screen.clone()));
    s.brain.submit("pulsa el botón");
    until("sent", || !s.sent().is_empty());
    screen.paint(0.9, 1.0, 40);
    assert_eq!(s.ending().kind, EventKind::Finished);
    let after: Vec<EventKind> = s.kinds().into_iter().skip_while(|k| *k != EventKind::Told).collect();
    assert_eq!(after, [EventKind::Told, EventKind::Finished]);
    s.brain.shutdown();
}

#[test]
fn without_an_answer_on_the_screen_the_check_goes_first() {
    let (s, _) = quiet(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert!(!s.has(EventKind::Told), "{:?}", s.kinds());
    s.brain.shutdown();
}

#[test]
fn what_the_check_finds_missing_is_done_and_checked_before_it_is_told() {
    let s = answering(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón y acepta");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(Point::new(100.0, 50.0), 1), key("return")]);
    // The user sees that it works again, and is not told twice.
    let after: Vec<EventKind> = s.kinds().into_iter().skip_while(|k| *k != EventKind::Told).collect();
    assert!(after.contains(&EventKind::Command) && after.iter().filter(|k| **k == EventKind::Told).count() == 1, "{after:?}");
    assert_eq!((s.logged("told_done").len(), s.logged("told_too_soon").len()), (1, 1));
    assert_eq!(s.logged("checking_result").len(), 2);
    s.brain.shutdown();
}

#[test]
fn what_the_check_cannot_tell_is_said() {
    let s = answering(checking(&["finish unverified the list is empty"]));
    s.brain.submit("pulsa el botón");
    let end = s.ending();
    assert_eq!(end.kind, EventKind::FinishedUnverified);
    assert!(end.note.unwrap().contains("the list is empty") && s.has(EventKind::Told));
    s.brain.shutdown();
}

/// The button of a page has gone off, and a small note has come up: little has changed.
fn pressed() -> Arc<Frame> {
    let mut image = Screen::with(200).image.clone();
    image.fill_rect(Rect::new(80.0, 40.0, 40.0, 20.0), 230, 230, 230);
    image.fill_rect(Rect::new(20.0, 150.0, 60.0, 30.0), 20, 20, 20);
    Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
}

/// That is what comes of the first thing that is sent.
fn with_a_button(model: ScriptedModel) -> Session {
    let (s, screen) = quiet(model);
    let recorder = Arc::downgrade(&s.recorder);
    std::thread::spawn(move || {
        while recorder.upgrade().is_some_and(|r| r.0.lock().unwrap().is_empty()) {
            sleep_ms(2.0);
        }
        sleep_ms(40.0);
        screen.show(pressed());
    });
    s
}

const PRESSED: &[&str] = &["click 100 50", "done"];
const OFF: &[&str] = &["finish stuck the button is off"];

/// The help button goes off once it is pressed. The check saw it off, nobody had told it that it was pressed, and the user heard
/// «done» and then that it could not be done.
#[test]
fn the_check_knows_what_was_done() {
    let s = with_a_button(in_turns(&[PRESSED]));
    s.desktop.puts("Button", "Ayuda", Rect::new(80.0, 40.0, 40.0, 20.0));
    s.brain.submit("pulsa el botón de ayuda");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let check = s.model.requests.lock().unwrap()[1].clone();
    let told = texts_of(&check).pop().unwrap();
    assert!(told.starts_with("You wrote done before the result could be seen"), "{told}");
    assert!(told.contains("You had already sent: click 100 50, on “Ayuda”."), "{told}");
    assert!(screen_text(&check).contains("The screen changed after what you sent"), "{}", screen_text(&check));
    // The name says what it was: one image is enough.
    assert_eq!(check.to_string().matches("input_image").count(), 1);
    s.brain.shutdown();
}

const BEFORE: &str = "The last earlier screen shows how it was before.";

/// On some systems nobody knows the name of what is clicked, and on none that of what is dragged. Then the check sees how it was,
/// also when little has changed.
#[test]
fn without_a_name_the_check_sees_the_image_from_before() {
    const CLICKED: &[&[&str]] = &[PRESSED, OFF];
    const DRAGGED: &[&[&str]] = &[&["drag 100 50 300 150", "done"], OFF];
    for replies in [CLICKED, DRAGGED] {
        let s = with_a_button(in_turns(replies));
        s.brain.submit("pulsa el botón de ayuda");
        assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
        let requests = s.model.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 3);
        // The one that it had when it sent that, also if it looks again.
        let first = Screen::with(200).data_url();
        for check in &requests[1..] {
            let text = check.to_string();
            assert!(text.contains(BEFORE), "{:?}", texts_of(check));
            assert!(text.contains("Earlier screen 1 of 1") && text.contains(&first), "{:?}", texts_of(check));
        }
        s.brain.shutdown();
    }
}

/// Each click has its own name, or none.
#[test]
fn the_name_of_a_click_is_not_that_of_the_one_before() {
    let mut model = in_turns(&[&["click 100 50", "click 300 150", "done"]]);
    model.line_ms = 200.0;
    let (s, screen) = quiet(model);
    s.desktop.puts("Button", "Ayuda", Rect::new(80.0, 40.0, 40.0, 20.0));
    s.brain.submit("pulsa los dos botones");
    // Each one has its answer. If the first one had shown nothing by then, nobody would know which one it is of.
    until("the first click", || s.sent().len() == 1);
    screen.show(pressed());
    until("the second click", || s.sent().len() == 2);
    screen.show(Screen::with(60));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert!(s.asked("You had already sent: click 100 50, on “Ayuda”; click 300 150. If it shows"));
    // The log says whether there was a name, and not which one: that is of the user's screen.
    let clicks = s.logged("command_executed");
    assert_eq!(clicks.iter().map(|e| e["named"].as_bool()).collect::<Vec<_>>(), [Some(true), Some(false)]);
    assert!(!s.lines.lock().unwrap().iter().any(|line| line.to_string().contains("Ayuda")));
    // The last one is what the screen has to answer to.
    assert!(s.asked(BEFORE));
    s.brain.shutdown();
}

/// The screen takes its time, so the check waits. That request goes on from the one before, which had no image from before the click.
#[test]
fn a_check_that_waits_is_not_told_of_an_image_that_it_does_not_get() {
    let (s, screen) = quiet(in_turns(&[PRESSED, &["wait 2000"]]));
    s.brain.submit("pulsa el botón de ayuda");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    screen.show(pressed());
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.model.requests.lock().unwrap().clone();
    let last = screen_text(&requests[2]);
    assert!(requests[2].get("previous_response_id").is_some() && requests.len() == 3);
    assert!(last.contains("The screen changed after what you sent") && !last.contains(BEFORE), "{last}");
    s.brain.shutdown();
}

/// It was sent and the screen answered, so that it cannot be done is no answer: it looks again, and what it cannot tell is said.
#[test]
fn what_was_done_is_not_impossible() {
    const AGREES: &[&[&str]] = &[PRESSED, OFF, &["done"]];
    const INSISTS: &[&[&str]] = &[PRESSED, OFF, OFF];
    for (replies, end) in [(AGREES, EventKind::Finished), (INSISTS, EventKind::FinishedUnverified)] {
        let s = with_a_button(in_turns(replies));
        s.brain.submit("pulsa el botón de ayuda");
        let last = s.ending();
        assert_eq!(last.kind, end, "{:?}", s.kinds());
        assert!(s.has(EventKind::Told) && s.asked("finish stuck is not an answer"));
        assert_eq!(s.logged("done_and_stuck").len(), 1);
        assert_eq!((s.sent().len(), s.model.requests.lock().unwrap().len()), (1, 3));
        assert_eq!(last.note.unwrap().contains("the button is off"), end == EventKind::FinishedUnverified);
        s.brain.shutdown();
    }
}

/// It presses two buttons in one reply, and the screen changes after both. Nobody knows which one it is of, so the user is not told
/// yet. But something came of them: the check hears of it, and that it cannot be done is no answer either.
#[test]
fn what_came_of_two_clicks_is_not_impossible() {
    const BOTH: &[&str] = &["click 300 150", "click 100 50", "done"];
    let (s, screen) = quiet(in_turns(&[BOTH, OFF, &["done"]]));
    s.brain.submit("guarda y pide ayuda");
    until("the clicks", || s.sent().len() == 2);
    screen.show(pressed());
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert!(!s.has(EventKind::Told), "{:?}", s.kinds());
    assert!(s.asked("The screen changed after what you sent") && s.asked("finish stuck is not an answer"));
    s.brain.shutdown();
}

/// The button did nothing.
#[test]
fn if_the_screen_did_not_change_it_can_be_impossible() {
    let (s, _) = quiet(in_turns(&[PRESSED, OFF]));
    s.brain.submit("pulsa el botón de ayuda");
    assert_eq!(s.ending().kind, EventKind::Failed, "{:?}", s.kinds());
    assert!(!s.asked("The screen changed after what you sent") && s.model.requests.lock().unwrap().len() == 2);
    s.brain.shutdown();
}

/// Only what was said to be done is looked at again. Half way it can be impossible, or not to be seen, whatever the screen does.
#[test]
fn half_way_nothing_is_taken_for_a_check() {
    const GONE: &[&str] = &["finish stuck there is no such file"];
    // It is asked to try another way, as always.
    const STUCK: &[&[&str]] = &[&["click 100 50"], GONE, GONE, GONE];
    const NOT_SEEN: &[&[&str]] = &[&["click 100 50"], UNSURE];
    for (replies, end) in [(STUCK, EventKind::Failed), (NOT_SEEN, EventKind::FinishedUnverified)] {
        let (s, screen) = quiet(slowly(300.0, replies));
        s.brain.submit("abre el informe");
        until("the click", || !s.sent().is_empty());
        screen.show(Screen::with(60));
        until("the second look", || s.model.requests.lock().unwrap().len() == 2);
        screen.show(with_a_box(60));
        assert_eq!(s.ending().kind, end, "{:?}", s.kinds());
        assert_eq!(s.model.requests.lock().unwrap().len(), replies.len());
        assert!(!s.asked("finish stuck is not an answer") && !s.asked("The screen changed after what you sent"));
        s.brain.shutdown();
    }
}

/// What cannot be done is what they ask for now, and not what was being checked.
#[test]
fn another_order_while_it_is_checked_can_be_impossible() {
    let mut model = ScriptedModel::new(|r| {
        if r.history.iter().any(|m| m.content.contains("borra la foto")) {
            return vec!["finish stuck there is no photo".into()];
        }
        if is_check(r) {
            sleep_ms(300.0);
            return vec!["done".into()];
        }
        PRESSED.iter().map(|line| line.to_string()).collect()
    });
    model.line_ms = 5.0;
    let s = with_a_button(model);
    s.brain.submit("pulsa el botón de ayuda");
    until("they are told", || s.has(EventKind::Told));
    s.brain.submit("borra la foto");
    until("the end of it", || s.has(EventKind::Failed));
    assert!(!s.asked("finish stuck is not an answer"));
    s.brain.shutdown();
}

/// The network fails, or the money for today is spent.
#[test]
fn a_check_that_cannot_be_made_is_said_and_is_not_a_failure() {
    let s = answering(checking(&["!fail budget_spent"]));
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    s.brain.shutdown();
}

#[test]
fn new_words_while_it_is_checked_are_another_task() {
    let s = answering(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.submit("abre el correo");
    until("the next task", || s.logged("task_started").len() == 2);
    // The first one ended as the user was told, and nobody saw it: no recipe gets the credit. What the check wanted to do does
    // not go out.
    assert_eq!(s.outcomes(), ["unverified"]);
    until("its request", || s.asked("Instruction: abre el correo"));
    assert!(!s.sent().contains(&key("return")));
    let kinds = s.kinds();
    let ended = kinds.iter().position(|k| *k == EventKind::Finished).unwrap();
    let begun = kinds.iter().rposition(|k| *k == EventKind::Instruction).unwrap();
    assert!(ended < begun, "{kinds:?}");
    s.brain.shutdown();
}

#[test]
fn a_noise_does_not_end_the_check() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    let held = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(held);
    let released = s.brain.gate.release_holding(held).unwrap();
    s.brain.resume_after_noise(released);
    let end = s.ending();
    let told = s.events.lock().unwrap().iter().find(|e| e.kind == EventKind::Told).cloned().unwrap();
    assert_eq!((end.kind, end.run), (EventKind::Finished, told.run), "for the capsule, it is the same task");
    // What the user does still interrupts nothing.
    assert!(!s.brain.gate.is_working() && !s.has(EventKind::Preparing), "{:?}", s.kinds());
    s.brain.shutdown();
}

/// They were told that it was done: the mouse is theirs.
#[test]
fn once_the_user_has_their_hands_on_it_the_check_only_tells() {
    let s = answering(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    assert!(s.brain.gate.take_over(false).is_none(), "there is nothing to take from it");
    s.brain.user_input(Rejection::TakeoverMove, true);
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(!s.sent().contains(&key("return")));
    s.brain.shutdown();
}

/// Esc finds nothing to stop by then, so it does not even reach the task. It still says that the computer is theirs.
#[test]
fn after_esc_the_check_only_tells() {
    let s = answering(checking(&["key enter", "done"]));
    let bridge = crate::run::bridge::Bridge::new(s.brain.gate.clone(), Arc::downgrade(&s.brain.inner));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    bridge.stop(Rejection::TakeoverEscape);
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(!s.sent().contains(&key("return")));
    s.brain.shutdown();
}

/// The user goes on as soon as they are told. What the check looks at is what there was until then.
#[test]
fn the_check_looks_at_the_screen_from_before_the_user_touched_it() {
    let looked = Arc::new(Mutex::new(None));
    let seen = looked.clone();
    let mut model = ScriptedModel::new(move |r| {
        if !is_check(r) {
            return vec!["click 100 50".into(), "done".into()];
        }
        *seen.lock().unwrap() = Some((r.frame.signature[0], r.frame.signature[SIGNATURE_CELLS - 1]));
        vec!["done".into()]
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    s.brain.user_input(Rejection::TakeoverClick, true);
    // They open something else, which covers it all.
    screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(*looked.lock().unwrap(), Some((200, 60)));
    s.brain.shutdown();
}

/// On Linux nobody can tell when the user moves the mouse, but what they do shows.
#[test]
fn what_changed_since_the_image_of_the_check_is_the_users() {
    let (s, screen) = quiet(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    screen.show(Screen::with(130));
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(s.has(EventKind::Told) && !s.sent().contains(&key("return")));
    s.brain.shutdown();
}

/// Another window comes to the front and covers everything.
fn goes_elsewhere(s: &Session, screen: &Screen) {
    s.desktop.bring(77, 12, "mail", DISPLAY);
    screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
}

/// They go to their mail as soon as they are told, before there is an image for the check. Some systems do not tell that they did
/// anything: all that shows is that another window is in front.
#[test]
fn the_check_does_nothing_where_the_user_went() {
    for (found, is_deaf) in [(&["key enter", "done"], true), (&["click 300 100", "done"], true), (&["click 300 100", "done"], false)] {
        let (s, screen) = quiet(checking(found));
        s.desktop.is_deaf.store(is_deaf, Ordering::SeqCst);
        s.brain.submit("pulsa el botón");
        until("the click", || !s.sent().is_empty());
        screen.show(Screen::with(60));
        until("told", || s.has(EventKind::Told));
        if !is_deaf {
            s.brain.user_input(Rejection::TakeoverMove, true);
        }
        goes_elsewhere(&s, &screen);
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{found:?} {:?}", s.kinds());
        assert_eq!(s.sent().len(), 1, "{found:?}: {:?}", s.sent());
        s.brain.shutdown();
    }
}

/// It presses the button, and notes what the check has to look at: how bright each end of the image is, and what it is told.
fn looking(then: &'static [&'static str]) -> (ScriptedModel, Arc<Mutex<Vec<(u8, u8, String)>>>) {
    let looked = Arc::new(Mutex::new(vec![]));
    let (seen, is_first) = (looked.clone(), AtomicBool::new(true));
    let mut model = ScriptedModel::new(move |r| {
        if is_first.swap(false, Ordering::SeqCst) {
            return vec!["click 100 50".into(), "done".into()];
        }
        let mut seen = seen.lock().unwrap();
        seen.push((r.frame.signature[0], r.frame.signature[SIGNATURE_CELLS - 1], r.focus.clone()));
        if seen.len() == 1 { then.iter().map(|l| l.to_string()).collect() } else { vec!["done".into()] }
    });
    model.line_ms = 5.0;
    (model, looked)
}

/// What the task did is in the window that was in front, and the one that the user goes to says nothing of it.
#[test]
fn the_check_is_of_the_window_of_the_task() {
    let (model, looked) = looking(&["done"]);
    let (s, screen) = quiet(model);
    s.desktop.is_deaf.store(true, Ordering::SeqCst);
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    goes_elsewhere(&s, &screen);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let (first, last, said) = looked.lock().unwrap()[0].clone();
    assert_eq!((first, last), (200, 60));
    assert!(said.contains("In front: notepad") && !said.contains("mail"), "{said}");
    s.brain.shutdown();
}

/// It wants to look again, and by then they are reading their mail.
#[test]
fn the_check_does_not_look_at_what_the_user_does() {
    let (model, looked) = looking(&["wait 300"]);
    let (s, screen) = quiet(model);
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || looked.lock().unwrap().len() == 1);
    s.brain.user_input(Rejection::TakeoverClick, true);
    goes_elsewhere(&s, &screen);
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert_eq!(looked.lock().unwrap().len(), 1);
    s.brain.shutdown();
}

/// How it is known, or not, that the user is at something of theirs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Known {
    /// They click, in the window that was in front.
    Click,
    /// The same, where the system does not say which window that is.
    ClickAnywhere,
    /// Nobody would tell that they do anything.
    Nothing,
}

/// They go on in the same window, with another tab. The check saw the page half loaded, or takes what is done for impossible, and
/// wants to look again: what there is now is theirs, or can be.
#[test]
fn the_check_does_not_look_again_at_what_the_user_does_in_the_same_window() {
    const WAITS: &[&[&str]] = &[PRESSED, &["wait 100"]];
    const GIVES_UP: &[&[&str]] = &[PRESSED, &["finish stuck there is nothing here"]];
    for (replies, known) in [(WAITS, Known::Click), (GIVES_UP, Known::Click), (WAITS, Known::ClickAnywhere), (WAITS, Known::Nothing)] {
        let (s, screen) = quiet(slowly(300.0, replies));
        if known == Known::ClickAnywhere {
            *s.desktop.front.lock().unwrap() = None;
        }
        s.desktop.is_deaf.store(known == Known::Nothing, Ordering::SeqCst);
        s.brain.submit("pulsa el botón");
        until("the click", || !s.sent().is_empty());
        screen.show(Screen::with(60));
        until("the check", || s.model.requests.lock().unwrap().len() == 2);
        assert!(s.has(EventKind::Told));
        if known != Known::Nothing {
            s.brain.user_input(Rejection::TakeoverClick, true);
        }
        screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{replies:?} {known:?}: {:?}", s.kinds());
        assert_eq!(s.model.requests.lock().unwrap().len(), 2, "{replies:?} {known:?}");
        s.brain.shutdown();
    }
}

/// They go to another tab before the check has its image. If nobody can tell, already when they are told or once they use a finger, the
/// check only gets what there was when they were told.
#[test]
fn the_check_does_not_look_at_what_the_user_does_where_nobody_hears_them() {
    for is_deaf_already in [true, false] {
        let looked = Arc::new(Mutex::new(vec![]));
        let seen = looked.clone();
        let mut model = ScriptedModel::new(move |r| {
            if !is_check(r) {
                return vec!["click 100 50".into(), "done".into()];
            }
            seen.lock().unwrap().push(r.frame.signature[0]);
            vec!["done".into()]
        });
        model.line_ms = 5.0;
        let (s, screen) = quiet(model);
        s.desktop.is_deaf.store(is_deaf_already, Ordering::SeqCst);
        s.brain.submit("pulsa el botón");
        until("the click", || !s.sent().is_empty());
        screen.show(Screen::with(60));
        until("told", || s.has(EventKind::Told));
        s.desktop.is_deaf.store(true, Ordering::SeqCst);
        sleep_ms(100.0);
        screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
        assert_eq!(s.ending().kind, EventKind::Finished, "{is_deaf_already}: {:?}", s.kinds());
        assert_eq!(*looked.lock().unwrap(), [200], "{is_deaf_already}");
        s.brain.shutdown();
    }
}

/// On Linux what is drawn shows in the captures, so it is taken away for the image of the check. What there was until the user
/// went to their mail has it, and the model is told so; what there is without it is the mail. Or another tab of the same window.
#[test]
fn with_a_mark_the_check_does_not_look_at_where_the_user_went_either() {
    for goes_to in ["another window", "another tab", "another tab, and nobody hears it", "nowhere"] {
        with_a_mark_the_user_goes_to(goes_to);
    }
}

fn with_a_mark_the_user_goes_to(goes_to: &str) {
    // The clock starts with the tests, and the marks count as hidden for a moment then.
    sleep_ms(200.0 - now_ms());
    let looked = Arc::new(Mutex::new(vec![]));
    let seen = looked.clone();
    let mut model = ScriptedModel::new(move |r| {
        if !is_check(r) {
            return vec!["click 100 50".into(), "circle 60 140 20".into(), "done".into()];
        }
        let can_have_it = r.focus.contains("this image can have them");
        seen.lock().unwrap().push((r.frame.signature[0], r.frame.signature[SIGNATURE_CELLS - 1], can_have_it));
        vec!["done".into()]
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    s.drawn.captured.store(true, Ordering::SeqCst);
    s.desktop.is_deaf.store(!["another tab", "nowhere"].contains(&goes_to), Ordering::SeqCst);
    s.brain.submit("pulsa el botón y rodéame el otro");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    if goes_to == "another window" {
        goes_elsewhere(&s, &screen);
    } else if goes_to != "nowhere" {
        if goes_to == "another tab" {
            s.brain.user_input(Rejection::TakeoverClick, true);
        }
        screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
    }
    assert_eq!(s.ending().kind, EventKind::Finished, "{goes_to}: {:?}", s.kinds());
    assert_eq!(*looked.lock().unwrap(), [(200, 60, goes_to != "nowhere")], "{goes_to}");
    s.brain.shutdown();
}

/// Nobody touched anything: it is what the task opened, which took its time.
#[test]
fn a_window_that_comes_up_on_its_own_is_of_the_task() {
    let (model, looked) = looking(&["click 300 150", "done"]);
    let (s, screen) = quiet(model);
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    goes_elsewhere(&s, &screen);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let (first, last, said) = looked.lock().unwrap()[0].clone();
    assert_eq!((first, last), (5, 5));
    assert!(said.contains("In front: mail"), "{said}");
    assert_eq!(s.sent().len(), 2, "it goes on with what is missing: {:?}", s.kinds());
    s.brain.shutdown();
}

/// Some Linux needs a moment, from when it is asked, before it would tell that the user does something.
#[test]
fn by_the_time_that_the_user_is_told_they_can_be_heard() {
    const STARTS_MS: f64 = 120.0;
    let (model, looked) = looking(&["done"]);
    let (s, screen) = quiet(model);
    s.desktop.is_deaf.store(true, Ordering::SeqCst);
    let watcher = Arc::downgrade(&s.desktop);
    std::thread::spawn(move || {
        while let Some(desktop) = watcher.upgrade() {
            if desktop.expected.load(Ordering::SeqCst) > 0 {
                sleep_ms(STARTS_MS);
                return desktop.is_deaf.store(false, Ordering::SeqCst);
            }
            drop(desktop);
            sleep_ms(2.0);
        }
    });
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    sleep_ms(2.0 * STARTS_MS);
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    goes_elsewhere(&s, &screen);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let (first, last, _) = looked.lock().unwrap()[0].clone();
    assert_eq!((first, last), (5, 5), "nobody touched anything, so it is of the task");
    s.brain.shutdown();
}

/// Esc right when they are told: it was noted a moment before, and by the time that it wants to stop something, there is nothing.
#[test]
fn what_the_user_does_as_they_are_told_counts() {
    let (s, screen) = quiet(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    s.brain.inner.touched(Rejection::TakeoverEscape);
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    assert!(s.brain.gate.take_over(true).is_none());
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(!s.sent().contains(&key("return")));
    s.brain.shutdown();
}

/// They open the box to write the next order, and have not sent anything yet.
#[test]
fn the_box_to_write_does_not_end_the_check() {
    for (found, outcome) in [(&["done"][..], "finished"), (&["key enter", "done"][..], "unverified")] {
        let s = answering(checking(found));
        s.brain.submit("pulsa el botón");
        until("the check", || s.model.requests.lock().unwrap().len() == 2);
        s.brain.stop_task(Rejection::Typing, true, None);
        s.ending();
        assert_eq!(s.outcomes(), [outcome], "{:?}", s.kinds());
        assert!(s.logged("check_dropped").is_empty() && !s.sent().contains(&key("return")));
        s.brain.shutdown();
    }
}

/// Where that is not always heard, it is asked for, and it lasts some seconds.
#[test]
fn the_user_is_listened_to_for_as_long_as_it_is_checked() {
    let (model, looked) = looking(&["wait 100"]);
    let s = answering(model);
    s.brain.submit("pulsa el botón");
    until("told", || s.has(EventKind::Told));
    let by_then = s.desktop.expected.load(Ordering::SeqCst);
    assert!(by_then > 0);
    s.ending();
    assert_eq!(looked.lock().unwrap().len(), 2);
    assert!(s.desktop.expected.load(Ordering::SeqCst) >= by_then + 2);
    s.brain.shutdown();
}

/// «The screen does not show whether it worked» would not be true: it showed that it had not.
#[test]
fn what_the_check_sees_missing_and_cannot_do_is_said() {
    let s = answering(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.user_input(Rejection::TakeoverMove, true);
    let end = s.ending();
    assert_eq!((end.kind, end.note.as_deref()), (EventKind::FinishedUnverified, Some("It may not be finished: something still looked missing.")));
    until("rest", || !s.brain.is_task_open());
    s.brain.continue_task();
    until("it goes on", || s.asked("you saw that something was missing"));
    s.brain.shutdown();
}

/// A model that is never happy with it would press the same key until it runs out of requests.
#[test]
fn what_never_looks_right_is_not_done_for_ever() {
    let mut model = ScriptedModel::new(|r| vec![if is_check(r) { "key tab" } else { "click 100 50" }.into(), "done".into()]);
    model.line_ms = 5.0;
    let s = answering(model);
    s.brain.submit("pulsa el botón");
    let end = s.ending();
    assert_eq!(s.sent(), [click(100.0, 50.0), key("tab"), key("tab")]);
    assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING);
    s.brain.shutdown();
}

const STILL_MISSING: (EventKind, Option<&str>) =
    (EventKind::FinishedUnverified, Some("It may not be finished: something still looked missing."));

fn click(x: f64, y: f64) -> InputAction {
    InputAction::Click(Point::new(x, y), 1)
}

/// It presses the button, the screen answers and the user is told; the check goes on from there.
fn told_of(model: ScriptedModel) -> (Session, Arc<Screen>) {
    let (s, screen) = quiet(model);
    s.brain.submit("pulsa el botón y saluda");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("told", || s.has(EventKind::Told));
    (s, screen)
}

/// The check puts something right with nobody at the computer, and then the user goes on with their things: they were told that it
/// was done. Where only Esc stops a task, or nobody hears the keys (some Linux), nothing else would stop it.
#[test]
fn what_the_check_puts_right_gives_way_when_the_user_comes_back() {
    const MORE: &[&[&str]] = &[PRESSED, &["key tab", "wait 300", "type hola", "done"]];
    // The next request would take an image of what they do.
    const LOOKS: &[&[&str]] = &[PRESSED, &["key tab", "wait 300"]];
    let (key_down, moves) = (Some(Rejection::TakeoverKey), Some(Rejection::TakeoverMove));
    // None: nobody would tell any more.
    for (replies, comes_back) in [(MORE, key_down), (MORE, moves), (MORE, None), (LOOKS, key_down)] {
        let (s, _) = told_of(slowly(100.0, replies));
        until("it puts something right", || s.sent().contains(&key("tab")));
        match comes_back {
            Some(what) => _ = s.brain.user_input(what, false),
            None => s.desktop.is_deaf.store(true, Ordering::SeqCst),
        }
        let end = s.ending();
        let case = format!("{comes_back:?} {:?}", replies[1]);
        assert_eq!(s.sent(), [click(100.0, 50.0), key("tab")], "{case}");
        assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING, "{case}");
        assert_eq!(s.model.requests.lock().unwrap().len(), 2, "{case}");
        s.brain.shutdown();
    }
}

/// What was missing is done by then, and nobody has looked at it yet: that is what they are told.
#[test]
fn what_was_put_right_and_not_seen_is_not_said_to_be_missing() {
    let (s, _) = told_of(slowly(100.0, &[PRESSED, &["key tab", "done"]]));
    until("the check of what it put right", || s.logged("checking_result").len() == 2);
    s.brain.user_input(Rejection::TakeoverKey, false);
    let end = s.ending();
    assert_eq!(s.model.requests.lock().unwrap().len(), 2, "what there is now is of the user");
    let note = "Everything was sent, but the screen does not show whether it worked.";
    assert_eq!((end.kind, end.note.as_deref()), (EventKind::FinishedUnverified, Some(note)));
    s.brain.shutdown();
}

/// In the middle of a text, the rest of it does not go in among what they write.
#[test]
fn what_it_writes_to_put_something_right_is_cut_when_the_user_comes_back() {
    let turn = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) {
        0 => PRESSED.iter().map(|line| line.to_string()).collect(),
        _ => vec![format!("type {}", "hola ".repeat(390)), "done".into()],
    });
    model.line_ms = 5.0;
    let (s, _) = told_of(model);
    until("it writes", || s.sent().len() > 3);
    s.brain.user_input(Rejection::TakeoverKey, false);
    let end = s.ending();
    assert!(s.sent().len() < 150, "{} of 244 pieces", s.sent().len());
    assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING);
    s.brain.shutdown();
}

/// They ask for more while it puts something right: they know that it is at work, wherever their hands are.
#[test]
fn what_is_asked_for_while_something_is_put_right_is_done() {
    let (s, _) = told_of(slowly(100.0, &[PRESSED, &["key tab", "wait 1000"], &["key escape", "done"]]));
    until("it puts something right", || s.sent().contains(&key("tab")));
    s.brain.user_input(Rejection::TakeoverMove, false);
    s.brain.submit("y cierra el aviso");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [click(100.0, 50.0), key("tab"), key("escape")]);
    s.brain.shutdown();
}

/// It presses Send, the screen answers and the user is told; the check takes it for not sent. Whatever it writes, what has got there
/// does not go again: the same place, or almost; what has that name, wherever it is now; and the key that sends.
#[test]
fn what_has_got_there_is_not_sent_again() {
    const IN_PLACE: &[&[&str]] = &[PRESSED, &["click 104 52", "done"]];
    const ELSEWHERE: &[&[&str]] = &[PRESSED, &["click 300 150", "done"]];
    const BY_NAME: &[&[&str]] = &[PRESSED, &["click_when enviar", "done"]];
    const WITH_ENTER: &[&[&str]] = &[&["key enter", "done"], &["key enter", "done"]];
    const IN_A_LINE: &[&[&str]] = &[&["type hola\\n", "done"], &["type hola\\n", "done"]];
    let send = |desktop: &FakeDesktop, bounds| {
        desktop.controls.lock().unwrap().clear();
        desktop.puts("Button", "Enviar", bounds);
    };
    for replies in [IN_PLACE, ELSEWHERE, BY_NAME, WITH_ENTER, IN_A_LINE] {
        let (s, screen) = quiet(slowly(100.0, replies));
        // The system only says what is there in some of them.
        let is_named = replies == ELSEWHERE || replies == BY_NAME;
        if is_named {
            send(&s.desktop, Rect::new(80.0, 40.0, 40.0, 20.0));
        }
        s.brain.submit("envía el mensaje");
        until("it is sent", || !s.sent().is_empty());
        let sent = s.sent();
        if is_named {
            // The page takes it to another place.
            send(&s.desktop, Rect::new(280.0, 140.0, 40.0, 20.0));
        }
        screen.show(Screen::with(60));
        let end = s.ending();
        assert!(s.has(EventKind::Told), "{replies:?}");
        assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING, "{replies:?}");
        assert_eq!(s.sent().len(), if replies == IN_A_LINE { 2 } else { sent.len() }, "{replies:?}: {:?}", s.sent());
        s.brain.shutdown();
    }
}

/// A browser says first that there is a button, and then what is written in it, which is not always its name. It is the same one,
/// and it does not go again.
#[test]
fn a_button_is_the_same_whatever_is_written_in_it() {
    let (s, screen) = quiet(slowly(100.0, &[PRESSED, &["click 104 52", "done"]]));
    s.desktop.puts("Button", "Enviar", Rect::new(80.0, 40.0, 40.0, 20.0));
    s.desktop.puts("Text", "➤", Rect::new(94.0, 44.0, 12.0, 12.0));
    *s.desktop.guesses.lock().unwrap() = vec!["Button-0".into()];
    s.brain.submit("envía el mensaje");
    until("it is sent", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    let end = s.ending();
    assert_eq!(s.sent(), [click(100.0, 50.0)], "{:?}", s.kinds());
    assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING);
    s.brain.shutdown();
}

/// Under a dialog there is a page, and a browser can say first what that one has at the point, when it clicks and when it is about to
/// do it again. The check is told what was clicked by its own name, and it does not go twice.
#[test]
fn what_is_under_a_dialog_is_not_what_was_clicked() {
    for (at_first, later) in [(1, 0), (0, 1), (2, 2)] {
        let (s, screen) = quiet(slowly(100.0, &[PRESSED, &["click 104 52", "done"]]));
        s.desktop.puts("Hyperlink", "Noticias", Rect::new(0.0, 30.0, 300.0, 40.0));
        s.desktop.puts("Button", "Publicar", Rect::new(80.0, 40.0, 40.0, 20.0));
        s.desktop.is_browser.store(true, Ordering::SeqCst);
        let guess = |times| *s.desktop.guesses.lock().unwrap() = vec!["Hyperlink-0".into(); times];
        guess(at_first);
        s.brain.submit("publica el mensaje");
        until("it is sent", || !s.sent().is_empty());
        guess(later);
        screen.show(Screen::with(60));
        let end = s.ending();
        assert_eq!(s.sent(), [click(100.0, 50.0)], "{at_first}, {later}: {:?}", s.kinds());
        assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING);
        assert!(s.asked("click 100 50, on “Publicar”"), "{at_first}, {later}");
        s.brain.shutdown();
    }
}

/// Nor does the second try send again what the first one sent.
#[test]
fn what_one_try_has_sent_is_not_sent_again_by_the_next() {
    const TRY: &[&str] = &["click 300 150", "done"];
    let s = answering(slowly(5.0, &[PRESSED, TRY, TRY]));
    s.brain.submit("envía el mensaje");
    let end = s.ending();
    assert_eq!(s.sent(), [click(100.0, 50.0), click(300.0, 150.0)], "{:?}", s.kinds());
    assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING);
    s.brain.shutdown();
}

/// By any other name it is the same. Return has two of them, and goes also at the end of a text; a text has gone with whatever sent it;
/// and what was dragged can be held and taken there, or the thing that has come to its place would go too. The model has seen since what
/// some of them did.
#[test]
fn what_has_got_there_is_not_sent_again_in_another_way() {
    const RETURN: &[&[&str]] = &[&["key return", "done"], &["key enter", "done"]];
    const LINE_BREAK: &[&[&str]] = &[&["type hola\\n", "done"], &["type hola", "key return", "done"]];
    const TEXT: &[&[&str]] = &[&["type hola"], &["key enter", "done"], &["type hola\\n", "done"]];
    const BUTTON: &[&[&str]] = &[&["type hola"], &["click 100 50", "done"], &["type hola\\n", "done"]];
    const EARLIER: &[&[&str]] = &[&["key enter"], &["key tab", "done"], &["key enter", "done"]];
    const CLICKED_EARLIER: &[&[&str]] = &[&["click 100 50"], &["key tab", "done"], &["click 104 52", "done"]];
    // With something written it may be to send that, and it may be to delete one more.
    const CLICKED_BEFORE_A_TEXT: &[&[&str]] = &[&["click 100 50"], &["click 330 30"], &["type Ana", "done"], &["click 100 50", "done"]];
    const DRAG: &[&[&str]] = &[&["drag 100 50 300 150", "done"], &["drag 104 52 300 150", "done"]];
    const HELD: &[&[&str]] = &[&["drag 100 50 300 150", "done"], &["hold 104 52", "move 300 150", "release 300 150", "done"]];
    for replies in [RETURN, LINE_BREAK, TEXT, BUTTON, EARLIER, CLICKED_EARLIER, CLICKED_BEFORE_A_TEXT, DRAG, HELD] {
        let (end, sent, after) = checked(replies);
        assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING, "{replies:?}: {after:?}");
        assert!(!sent.is_empty() && after.is_empty(), "{replies:?}: {after:?}");
    }
}

/// What has never been sent is still missing: another text, or one that nothing sent and that may have gone nowhere, as in a form in which
/// it wrote also in the next field.
#[test]
fn what_has_never_been_sent_is_put_right() {
    const ANOTHER: &[&[&str]] = &[&["type hola\\n", "done"], &["type adiós\\n", "done"]];
    const NOT_SENT: &[&[&str]] = &[&["click 100 50"], &["type hola", "done"], &["type hola\\n", "done"]];
    const NOT_DRAGGED: &[&[&str]] = &[&["click 100 50", "done"], &["drag 100 50 300 150", "done"]];
    const FORM: &[&[&str]] =
        &[&["click 330 30"], &["type Ana"], &["click 330 60"], &["type Ruiz", "done"], &["click 330 30"], &["type Ana", "done"]];
    // The Return that was for something else before.
    const NEXT: &[&[&str]] = &[&["type hola\\n"], &["type adiós", "done"], &["key enter", "done"]];
    const SEARCH: &[&[&str]] = &[&["type zapatos", "key enter"], &["key ctrl+a"], &["type camisas", "done"], &["key enter", "done"]];
    const BY_THE_CHECK: &[&[&str]] = &[&["type hola\\n", "done"], &["type adiós", "key enter", "done"]];
    for replies in [ANOTHER, NOT_SENT, NOT_DRAGGED, FORM, NEXT, SEARCH, BY_THE_CHECK] {
        let (end, _, after) = checked(replies);
        assert_eq!(end.kind, EventKind::Finished, "{replies:?}");
        assert!(!after.is_empty(), "{replies:?}");
    }
}

/// How a task ends in which each thing that is sent shows, with what was sent until the user was told and what was sent after that.
fn checked(replies: &'static [&'static [&'static str]]) -> (Event, Vec<InputAction>, Vec<InputAction>) {
    let s = answering(slowly(100.0, replies));
    s.desktop.puts("Edit", "Nombre", Rect::new(300.0, 20.0, 60.0, 20.0));
    s.desktop.puts("Edit", "Apellido", Rect::new(300.0, 50.0, 60.0, 20.0));
    s.brain.submit("envía el mensaje");
    until("told", || s.has(EventKind::Told));
    let mut sent = s.sent();
    let end = s.ending();
    s.brain.shutdown();
    let after = s.sent().split_off(sent.len());
    sent.truncate(s.sent().len());
    (end, sent, after)
}

/// Almost the same place is so in the image of the model, which has one pixel for each two or three of a big screen. What is beside
/// it or under it is something else, and a right click sends nothing. With names, they decide.
#[test]
fn only_what_was_sent_is_sent_again() {
    let (s, _) = quiet(in_turns(&[]));
    let are_again = |gone: &[Gone], scale: f64, lines: &[&str]| {
        let display = Rect::new(0.0, 0.0, 400.0 * scale, 200.0 * scale);
        let frame = Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), display, now_ms());
        let is_again = |line: &&str| s.brain.inner.is_sent_again(gone, &[], &Step::parse(line).unwrap(), &frame);
        lines.iter().map(is_again).collect::<Vec<bool>>()
    };
    let sent = |scale: f64, name: Option<&str>| Gone::Click(Point::new(100.0 * scale, 50.0 * scale), name.map(str::to_string));
    for scale in [1.0, 3.0] {
        let told = are_again(&[sent(scale, None)], scale, &["click 100 50", "click 112 60 double", "click 130 50", "click 100 80", "click 100 50 right"]);
        assert_eq!(told, [true, true, false, false, false], "{scale}");
    }
    let by = |line: &str| Step::parse(line).map(|step| Gone::by(&step, step.pressed_at(), None).unwrap()).unwrap();
    for enter in ["key enter", "key ctrl+enter", "type hola\\n"] {
        let lines = ["key return", "key numpadenter", "key cmd+enter", "type \\n", "type adiós\\n", "key delete", "click 100 50"];
        assert_eq!(are_again(&[by(enter)], 1.0, &lines), [true, true, true, true, false, false, false], "{enter}");
    }
    assert_eq!(are_again(&[by("key backspace")], 1.0, &["key delete", "key cmd+backspace", "key enter"]), [true, true, false]);
    // What is held can be let go in the same place, and that is a click.
    let lines = ["click 104 52", "hold 104 52", "drag 104 52 300 150", "drag 300 150 104 52"];
    assert_eq!(are_again(&[by("drag 100 50 300 150")], 1.0, &lines), [false, true, true, false]);
    assert_eq!(are_again(&[by("hold 100 50")], 1.0, &lines), [true, true, true, false]);
    assert_eq!(are_again(&[by("click 100 50")], 1.0, &lines), [true, true, false, false]);
    // Another button where that one was, and that one in another place.
    s.desktop.puts("Button", "Cancelar", Rect::new(80.0, 40.0, 40.0, 20.0));
    s.desktop.puts("Button", "Enviar…", Rect::new(280.0, 140.0, 40.0, 20.0));
    let lines = ["click 100 50", "click 300 150", "click 200 100", "click_when Enviar", "click_when Cancelar"];
    assert_eq!(are_again(&[sent(1.0, Some("enviar"))], 1.0, &lines), [false, true, false, true, false]);
    // Nobody knew what that was called when it was clicked.
    assert_eq!(are_again(&[sent(1.0, None)], 1.0, &["click_when Cancelar", "click_when Enviar"]), [true, false]);
    s.brain.shutdown();
}

/// What was written after the last thing that sends is still there, whether it was before the check or in it, and a Return is for that.
/// Nothing else is, nor is it once that has gone.
#[test]
fn what_is_still_there_can_be_sent_with_the_same_key() {
    let (s, _) = quiet(in_turns(&[]));
    let frame = Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), Rect::new(0.0, 0.0, 400.0, 200.0), now_ms());
    let is_again = |gone: &[&str], went: &[&str], line: &str| {
        let by = |line: &&str| Step::parse(line).map(|step| Gone::by(&step, step.pressed_at(), None).unwrap()).unwrap();
        let [gone, went] = [gone, went].map(|lines| lines.iter().map(by).collect::<Vec<Gone>>());
        s.brain.inner.is_sent_again(&gone, &went, &Step::parse(line).unwrap(), &frame)
    };
    let before: &[&str] = &["click 100 50", "drag 200 50 300 150", "type hola\\n"];
    let and_then = |line: &'static str| [before, &[line]].concat();
    for enter in ["key enter", "type \\n"] {
        for text in ["type adiós", "type uno\\ndos"] {
            assert!(!is_again(&and_then(text), &[], enter), "{enter}, {text}");
            assert!(!is_again(before, &[text], enter), "{enter}, {text}");
            assert!(is_again(before, &[text, enter], enter), "{enter}, {text}");
        }
        assert!(is_again(before, &["type adiós\\n"], enter), "{enter}");
    }
    for line in ["type hola", "type hola\\n", "drag 200 50 300 150", "click 100 50"] {
        assert!(is_again(&and_then("type adiós"), &[], line), "{line}");
    }
    s.brain.shutdown();
}

/// In a field, it is one more letter. In a list, it is another message, also in the list of a page.
#[test]
fn one_more_letter_can_be_deleted() {
    let (s, _) = quiet(in_turns(&[]));
    let frame = Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), Rect::new(0.0, 0.0, 400.0, 200.0), now_ms());
    let of = |role: &&str| ElementRef { pid: 1, key: role.to_string(), role: role.to_string() };
    for (roles, is_again) in [(&["Edit", "Document"][..], false), (&["ListItem", "Document"], true), (&[], true)] {
        let lineage: Vec<ElementRef> = roles.iter().map(of).collect();
        let focus = lineage.first().map(|first| Target::with(first.clone(), lineage.clone(), false, "Asunto".into()));
        *s.desktop.focus.lock().unwrap() = focus.unwrap_or_default();
        for key in ["key backspace", "key delete"] {
            let step = Step::parse(key).unwrap();
            let gone = [Gone::by(&step, None, None).unwrap()];
            assert_eq!(s.brain.inner.is_sent_again(&gone, &[], &step, &frame), is_again, "{key}, {roles:?}");
        }
    }
    s.brain.shutdown();
}

/// Where nothing answered, the click may not have got there: the first one on a window can do no more than bring it to the front. The
/// user is still waiting for it.
#[test]
fn what_nothing_answered_to_can_be_done_again() {
    let (s, _) = quiet(slowly(100.0, &[PRESSED, PRESSED]));
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [click(100.0, 50.0), click(100.0, 50.0)]);
    s.brain.shutdown();
}

/// Once they ask for it again, it is sent again.
#[test]
fn what_is_asked_for_again_is_sent_again() {
    let (s, _) = told_of(slowly(100.0, &[PRESSED, &["key tab", "wait 1000"], PRESSED]));
    until("it puts something right", || s.sent().contains(&key("tab")));
    s.brain.submit("púlsalo otra vez");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [click(100.0, 50.0), key("tab"), click(100.0, 50.0)]);
    s.brain.shutdown();
}

/// What the order before sent says nothing of this one, that can need the same button on its way.
#[test]
fn another_order_can_need_what_the_one_before_sent() {
    let (s, screen) = told_of(slowly(100.0, &[PRESSED, &["key tab", "wait 1000"], &["click 300 150", "done"], PRESSED]));
    until("it puts something right", || s.sent().contains(&key("tab")));
    s.brain.submit("y ahora guárdalo");
    until("the other order", || s.sent().contains(&click(300.0, 150.0)));
    screen.show(Screen::with(120));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [click(100.0, 50.0), key("tab"), click(300.0, 150.0), click(100.0, 50.0)]);
    s.brain.shutdown();
}

/// A guide that said `done` too soon.
const GUIDE: &[&str] = &["circle 100 50 20", "wait_user 80 30 40 40"];

/// The check goes on with it: they are told that it waits for them, and what they do then is that step.
#[test]
fn a_guide_that_was_not_over_goes_on() {
    let (s, _) = told_of(slowly(100.0, &[PRESSED, GUIDE, &["key tab", "done"]]));
    waiting(&s, 1);
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(100.0, 50.0));
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [click(100.0, 50.0), key("tab")]);
    s.brain.shutdown();
}

/// With the user at something else, nothing comes up over it, and nobody waits for them without a word.
#[test]
fn a_guide_that_was_not_over_does_not_get_in_the_way() {
    let (s, _) = told_of(slowly(300.0, &[PRESSED, GUIDE]));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.user_input(Rejection::TakeoverMove, true);
    let end = s.ending();
    assert_eq!((end.kind, end.note.as_deref()), STILL_MISSING, "{:?}", s.kinds());
    assert!(s.logged("mark").is_empty() && s.logged("user_wait").is_empty());
    s.brain.shutdown();
}

/// The check tidies up. That is nothing that was missing, so the user hears nothing of it, wherever their hands are.
#[test]
fn a_mark_that_the_check_takes_away_is_nothing_to_tell() {
    const ROUND_IT: &[&str] = &["click 100 50", "circle 60 140 20", "done"];
    let (s, _) = told_of(slowly(300.0, &[ROUND_IT, &["clear_marks", "done"]]));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.user_input(Rejection::TakeoverMove, true);
    assert_eq!(s.ending().kind, EventKind::Finished);
    let after: Vec<EventKind> = s.kinds().into_iter().skip_while(|k| *k != EventKind::Told).collect();
    assert_eq!(after, [EventKind::Told, EventKind::Finished]);
    s.brain.shutdown();
}

#[test]
fn what_the_user_does_while_a_long_reply_comes_is_heard() {
    hears_the_user(3_400.0, &["wait 100"]);
}

#[test]
fn what_the_user_does_during_a_long_wait_is_heard() {
    hears_the_user(0.0, &["wait 3400"]);
}

/// Some Linux only listens to the user for some seconds each time that it is asked for, and the check can take longer: here, what its
/// first reply takes to come, or what it waits. They write meanwhile, and by the time that something is put right they are reading
/// what they have written.
fn hears_the_user(late: f64, check: &'static [&'static str]) {
    const LISTENS_MS: f64 = 2_000.0;
    let turn = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |_| {
        let (ms, reply): (f64, &[&str]) = match turn.fetch_add(1, Ordering::SeqCst) {
            0 => (0.0, PRESSED),
            1 => (late, check),
            _ => (300.0, &["click 300 150", "done"]),
        };
        sleep_ms(ms);
        reply.iter().map(|line| line.to_string()).collect()
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    let watcher = Arc::downgrade(&s.desktop);
    std::thread::spawn(move || {
        let (mut asked, mut at) = (0, f64::NEG_INFINITY);
        while let Some(desktop) = watcher.upgrade() {
            let times = desktop.expected.load(Ordering::SeqCst);
            if times != asked {
                (asked, at) = (times, now_ms());
            }
            desktop.is_deaf.store(now_ms() - at > LISTENS_MS, Ordering::SeqCst);
            drop(desktop);
            sleep_ms(5.0);
        }
    });
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    sleep_ms(2_800.0);
    let is_heard = s.desktop.hears_user();
    if is_heard {
        s.brain.user_input(Rejection::TakeoverKey, false);
    }
    screen.show(with_a_box(60));
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(is_heard);
    assert_eq!(s.sent(), [click(100.0, 50.0)]);
    s.brain.shutdown();
}

/// They are told, ask for something else and take the mouse, all before the thread of the tasks is back.
#[test]
fn a_finished_order_does_not_come_back_with_the_next_one() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.submit("abre el correo");
    let stopped = s.brain.gate.take_over(false);
    assert!(stopped.is_some());
    s.brain.stop_task(Rejection::TakeoverMove, false, stopped);
    until("rest", || !s.brain.is_task_open());
    let left = s.brain.inner.lock().interrupted.as_ref().map(|(ledger, _)| (ledger.instructions.clone(), ledger.has_sent()));
    assert_eq!(left, Some((vec!["abre el correo".to_string()], false)));
    s.brain.shutdown();
}

/// The words had been let through, and the mouse moved before they got to the task.
#[test]
fn words_that_the_mouse_cuts_off_while_it_is_checked_are_told() {
    let s = answering(checking(&["done"]));
    let bridge = crate::run::bridge::Bridge::new(s.brain.gate.clone(), Arc::downgrade(&s.brain.inner));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    let held = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(held);
    let next = s.brain.gate.advance_from(held, false, false, true).unwrap();
    bridge.stop(Rejection::TakeoverMove);
    s.brain.hear("abre el correo", Some(next), None, None);
    until("rest", || !s.brain.is_task_open());
    assert_eq!(s.logged("task_started").len(), 1);
    assert!(s.has(EventKind::Stopped), "{:?}", s.kinds());
    s.brain.shutdown();
}

/// Whoever watches the mouse and the keyboard is lost while it is checked.
#[test]
fn a_task_that_was_told_leaves_nothing_half_way() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    until("told", || s.has(EventKind::Told));
    s.recorder.2.store(true, Ordering::SeqCst);
    until("rest", || !s.brain.is_task_open());
    assert_eq!(s.brain.inner.lock().interrupted.as_ref().map(|(_, why)| why.clone()), None, "{:?}", s.kinds());
    s.brain.shutdown();
}

/// What they are saying may go on with it.
#[test]
fn nobody_is_told_that_it_is_done_while_they_speak() {
    let (s, screen) = quiet(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    let held = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(held);
    screen.show(Screen::with(60));
    sleep_ms(300.0);
    assert!(!s.has(EventKind::Told), "{:?}", s.kinds());
    let released = s.brain.gate.release_holding(held).unwrap();
    s.brain.resume_after_noise(released);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    s.brain.shutdown();
}

/// Hands-free, with a radio in the room.
#[test]
fn noises_are_not_looks() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    for request in 2..5 {
        until("the check", || s.model.requests.lock().unwrap().len() == request);
        let held = s.brain.gate.advance(true, false);
        s.brain.inner.hold_for_speech(held);
        sleep_ms(30.0);
        let released = s.brain.gate.release_holding(held).unwrap();
        s.brain.resume_after_noise(released);
    }
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    s.brain.shutdown();
}

/// Each one asks for the check again, and every request costs.
#[test]
fn noises_do_not_ask_for_the_check_for_ever() {
    let s = answering(checking(&["done"]));
    s.brain.submit("pulsa el botón");
    for request in 2..20 {
        until("the check", || s.has_ended() || s.model.requests.lock().unwrap().len() == request);
        let held = s.brain.gate.advance(true, false);
        s.brain.inner.hold_for_speech(held);
        if let Some(released) = s.brain.gate.release_holding(held) {
            s.brain.resume_after_noise(released);
        }
    }
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert_eq!(s.model.requests.lock().unwrap().len(), 2 + MAX_CUT_LOOKS);
    s.brain.shutdown();
}

/// The connection of the voice falls with what they were saying. They were told that it was done: if it is not, they have to hear it.
#[test]
fn speech_that_is_lost_does_not_end_the_check() {
    let mut model = ScriptedModel::new(|r| {
        if !is_check(r) {
            return vec!["click 100 50".into(), "done".into()];
        }
        sleep_ms(300.0);
        vec!["finish unverified the list is empty".into()]
    });
    model.line_ms = 5.0;
    let s = answering(model);
    let bridge = crate::run::bridge::Bridge::new(s.brain.gate.clone(), Arc::downgrade(&s.brain.inner));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    let held = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(held);
    bridge.stop_losing(Some(held), true);
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(!s.brain.gate.is_working());
    s.brain.shutdown();
}

/// They go for the mouse as they are told, and there is nothing to stop: it is done.
#[test]
fn the_mouse_as_they_are_told_stops_nothing() {
    let trial = || {
        let s = answering(checking(&["finish unverified the list is empty"]));
        let bridge = crate::run::bridge::Bridge::new(s.brain.gate.clone(), Arc::downgrade(&s.brain.inner));
        s.brain.submit("pulsa el botón");
        while !s.events.lock().unwrap().iter().any(|e| e.kind == EventKind::Told) {}
        bridge.stop(Rejection::TakeoverMove);
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
        assert!(!s.has(EventKind::Stopped));
        s.brain.shutdown();
    };
    let trials: Vec<_> = (0..8).map(|_| std::thread::spawn(trial)).collect();
    for trial in trials {
        trial.join().unwrap();
    }
}

#[test]
fn the_check_can_wait_and_look_again() {
    let looks = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |r| {
        let is_first = !is_check(r) && looks.load(Ordering::SeqCst) == 0;
        match looks.fetch_add(1, Ordering::SeqCst) {
            _ if is_first => vec!["click 100 50".into(), "done".into()],
            1 => vec!["wait 100".into()],
            _ => vec!["done".into()],
        }
    });
    model.line_ms = 5.0;
    let s = answering(model);
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert!(s.has(EventKind::Told) && s.logged("command_refused").is_empty());
    assert_eq!((s.logged("command_executed").len(), s.model.requests.lock().unwrap().len()), (2, 3));
    s.brain.shutdown();
}

/// The next order comes at any moment of the check of the one before, and none is lost.
#[test]
fn no_order_is_lost_while_another_one_is_checked() {
    let trials: Vec<_> = (0..24)
        .map(|n| {
            std::thread::spawn(move || {
                let s = answering(checking(&["key enter", "done"]));
                s.brain.submit("pulsa el botón");
                until("told", || s.has(EventKind::Told));
                sleep_ms(f64::from(n) * 50.0);
                s.brain.submit("abre el correo");
                until("the next order", || s.asked("Instruction: abre el correo"));
                assert_eq!(s.logged("task_started").len(), 2, "after {} ms", n * 50);
                s.brain.shutdown();
            })
        })
        .collect();
    for trial in trials {
        trial.join().unwrap();
    }
}

#[test]
fn a_stop_while_it_is_checked_says_nothing_more() {
    let s = answering(checking(&["key enter", "done"]));
    s.brain.submit("pulsa el botón");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.stop_task(Rejection::Cancelled, true, None);
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    until("rest", || !s.brain.is_task_open());
    assert!(!s.has(EventKind::Stopped) && s.sent().len() == 1);
    // The next order is not taken for one that goes on.
    s.brain.continue_task();
    assert!(!s.brain.is_task_open());
    s.brain.shutdown();
}

/// `click`, `wait`, `done`: the screen changed, which is what it waited for. The `done` was thrown away with «the lines after
/// it did not run», and another request went only to hear it again.
#[test]
fn done_after_a_wait_that_ends_early_counts() {
    let mut model = ScriptedModel::new(|r| {
        if is_check(r) { vec!["done".into()] } else { vec!["click 100 50".into(), "wait 3000".into(), "done".into()] }
    });
    model.line_ms = 5.0;
    let s = answering(model);
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished);
    let requests = s.model.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2, "the order and its check");
    assert!(s.has(EventKind::Told));
    let said = texts_of(&requests[1]).join("\n");
    assert!(said.contains("wait 3000\ndone") && !said.contains("the lines after it did not run"), "{said}");
    s.brain.shutdown();
}

/// A small box comes up on it: an error, that is a small part of the screen.
fn with_a_box(shade: u8) -> Arc<Frame> {
    let mut image = Screen::with(shade).image.clone();
    image.fill_rect(Rect::new(60.0, 60.0, 100.0, 60.0), 20, 20, 20);
    Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
}

/// What it writes in each request, in order.
fn in_turns(replies: &'static [&'static [&'static str]]) -> ScriptedModel {
    slowly(0.0, replies)
}

/// The same, and from the second one on it thinks for this long.
fn slowly(ms: f64, replies: &'static [&'static [&'static str]]) -> ScriptedModel {
    let turn = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |_| {
        let turn = turn.fetch_add(1, Ordering::SeqCst);
        if turn > 0 {
            sleep_ms(ms);
        }
        let reply = replies.get(turn).copied().unwrap_or(&["done"]);
        reply.iter().map(|line| line.to_string()).collect()
    });
    model.line_ms = 5.0;
    model
}

/// It sees «Saving…» and writes `wait 3000`, `done`. What ends the wait is an error, and nothing that it sent is still to be seen:
/// if that `done` counted, nobody would look. The same while it is checked, with the user already told.
#[test]
fn what_ends_a_wait_early_is_looked_at_before_the_task_ends() {
    const SAVING: &[&str] = &["wait 3000", "done"];
    const FAILED: &[&str] = &["finish unverified it could not be saved"];
    const BEFORE: &[&[&str]] = &[&["click 100 50"], SAVING, FAILED];
    const BEHIND: &[&[&str]] = &[&["click 100 50", "done"], SAVING, FAILED];
    for (replies, is_told) in [(BEFORE, false), (BEHIND, true)] {
        let (s, screen) = quiet(in_turns(replies));
        s.brain.submit("guarda el archivo");
        until("the click", || !s.sent().is_empty());
        screen.show(Screen::with(60));
        until("the wait", || s.model.requests.lock().unwrap().len() == 2);
        sleep_ms(400.0);
        screen.show(with_a_box(60));
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
        assert_eq!((s.model.requests.lock().unwrap().len(), s.has(EventKind::Told)), (3, is_told));
        s.brain.shutdown();
    }
}

/// A form can take a while to fail. Nobody has touched the computer, so the page that comes is what came of the task.
#[test]
fn a_page_that_comes_while_it_is_checked_is_looked_at() {
    let turn = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["click 100 50".into(), "done".into()],
        1 => {
            sleep_ms(500.0);
            vec!["done".into()]
        }
        _ => vec!["finish unverified the page says that it failed".into()],
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    s.brain.submit("envía el formulario");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    screen.show(Arc::new(Frame::from_image(Bgra::filled(400, 200, 5, 5, 5), DISPLAY, now_ms())));
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(s.has(EventKind::Told));
    s.brain.shutdown();
}

const UNSURE: &[&str] = &["finish unverified the download is not to be seen"];

/// The menu goes at once, and a slow server has the file ready a moment later, when the check has already said that it does not see it.
#[test]
fn what_comes_up_late_is_looked_at_before_nobody_knows() {
    let (s, screen) = quiet(in_turns(&[PRESSED, UNSURE, &["done"]]));
    s.brain.submit("descarga el documento");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    sleep_ms(400.0);
    screen.show(with_a_box(60));
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.model.requests.lock().unwrap().clone();
    assert!(requests.len() == 3 && s.has(EventKind::Told));
    let last = &requests[2];
    assert!(texts_of(last).pop().unwrap().starts_with("Something came up on the screen after that image"), "{:?}", texts_of(last));
    assert!(last.to_string().contains(&with_a_box(60).data_url()));
    assert_eq!(s.logged("came_up_late").len(), 1);
    s.brain.shutdown();
}

/// Once is enough: a page can change for ever.
#[test]
fn what_comes_up_late_is_looked_at_once() {
    let (s, screen) = quiet(in_turns(&[PRESSED, UNSURE, UNSURE]));
    s.brain.submit("descarga el documento");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    for (request, shown) in [(2, with_a_box(60)), (3, with_a_box(120))] {
        until("the check", || s.model.requests.lock().unwrap().len() == request);
        sleep_ms(200.0);
        screen.show(shown);
    }
    let end = s.ending();
    assert_eq!(end.kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(end.note.unwrap().contains("the download is not to be seen"));
    assert_eq!(s.model.requests.lock().unwrap().len(), 3);
    s.brain.shutdown();
}

/// Told that it is done, the user goes on with something: what comes up is of theirs, and it ends at once.
#[test]
fn what_the_user_brings_up_is_not_looked_at() {
    let (s, screen) = quiet(slowly(300.0, &[PRESSED, UNSURE, &["done"]]));
    s.brain.submit("descarga el documento");
    until("the click", || !s.sent().is_empty());
    screen.show(Screen::with(60));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.brain.user_input(Rejection::TakeoverMove, true);
    screen.show(with_a_box(60));
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert!(s.has(EventKind::Told));
    assert_eq!(s.model.requests.lock().unwrap().len(), 2);
    s.brain.shutdown();
}

/// It is giving something a moment to come up, and what the user asks for goes first.
#[test]
fn another_order_does_not_wait_for_what_comes_up_late() {
    let s = with_a_button(in_turns(&[PRESSED, UNSURE]));
    s.brain.submit("descarga el documento");
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    sleep_ms(300.0);
    assert!(s.logged("task_ended").is_empty(), "{:?}", s.kinds());
    let asked = now_ms();
    s.brain.submit("abre el correo");
    until("its request", || s.asked("Instruction: abre el correo"));
    // When it starts, and not when its request goes out: a busy machine takes its time to prepare one.
    let started = s.logged("task_started")[1]["t_ms"].as_f64().unwrap();
    assert!(started - asked < 1_000.0, "{} ms", started - asked);
    assert!(s.outcomes()[0] == "unverified" && !s.has(EventKind::FinishedUnverified), "{:?}", s.kinds());
    s.brain.shutdown();
}

/// The user, who has not been told, is waiting. What has come up by then is looked at, and nothing else is waited for.
#[test]
fn in_front_of_the_user_nothing_else_is_waited_for() {
    for has_come_up in [true, false] {
        let (s, screen) = quiet(slowly(300.0, &[PRESSED, UNSURE, &["done"]]));
        s.brain.submit("descarga el documento");
        until("the check", || s.model.requests.lock().unwrap().len() == 2);
        let asked = now_ms();
        if has_come_up {
            screen.show(with_a_box(200));
        }
        let end = if has_come_up { EventKind::Finished } else { EventKind::FinishedUnverified };
        assert_eq!(s.ending().kind, end, "{:?}", s.kinds());
        assert!(has_come_up || now_ms() - asked < 1_800.0, "{} ms", now_ms() - asked);
        assert!(!s.has(EventKind::Told), "{:?}", s.kinds());
        assert_eq!(s.model.requests.lock().unwrap().len(), if has_come_up { 3 } else { 2 });
        s.brain.shutdown();
    }
}

/// All the commands that fit in a reply, and `done`: that was one line too many, so it was thrown away, and another request went to
/// hear it again.
#[test]
fn done_does_not_count_for_the_limit_of_commands() {
    const MOST: usize = prompt::MOST_COMMANDS;
    let mut model = ScriptedModel::new(|r| {
        if is_check(r) { vec!["done".into()] } else { [vec!["key tab".to_string(); MOST], vec!["done".into()]].concat() }
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    s.brain.submit("pasa los campos");
    // A screen that changes halfway makes the rest of them stale.
    until("all of them", || s.sent().len() == MOST);
    screen.show(Screen::with(60));
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!((s.sent().len(), s.model.requests.lock().unwrap().len()), (MOST, 2));
    s.brain.shutdown();
}

/// A form with five fields is eleven commands: they were two requests, and the second one had nothing new to see.
#[test]
fn a_long_form_is_filled_in_with_one_reply() {
    let mut model = ScriptedModel::new(|r| {
        if is_check(r) { vec!["done".into()] } else { vec!["key tab".to_string(); 14] }
    });
    model.line_ms = 5.0;
    let (s, _) = quiet(model);
    s.brain.submit("rellena el formulario");
    until("the rest is told", || s.asked("only 12 commands run per turn"));
    assert_eq!(s.logged("command_executed").iter().filter(|e| e["request"] == 1).count(), 12);
    s.brain.shutdown();
}

/// What comes after the wait would act on a screen that the model has not seen.
#[test]
fn nothing_else_after_a_wait_that_ends_early_runs() {
    let mut model = ScriptedModel::new(|r| match last_user(r) {
        said if said.contains("the lines after it did not run") => vec!["done".into()],
        _ => vec!["click 100 50".into(), "wait 3000".into(), "key enter".into(), "done".into()],
    });
    model.line_ms = 5.0;
    let s = answering(model);
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!(s.sent().len(), 1);
    s.brain.shutdown();
}

/// The app is painted bit by bit while they finish what they are saying. In the first order after a while the capture has just
/// started, so whatever goes on changing could be a video. Nobody has seen that app, and there was more to do in it.
#[test]
fn an_app_that_comes_up_bit_by_bit_is_looked_at_before_it_is_given_for_done() {
    let screen = OneScreen::new("main", DISPLAY, 1.0);
    let paint = |shade| {
        screen.paint(0.0, 1.0, shade);
        screen.motion.observe(&screen.frame());
    };
    paint(200);
    screen.motion.awake(now_ms());
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let model = ScriptedModel::new(move |_| match asked.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["open_app Calculator".into(), "done".into()],
        1 => vec!["click 100 50".into(), "done".into()],
        _ => vec!["done".into()],
    });
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_over(model, lessons, memory, |_| {}, Some(screen.clone()));
    let held = s.speak("open the calculator and press five");
    until("the app is open", || !s.logged("command_executed").is_empty());
    // What changes in the first second is known to be of what was sent.
    sleep_ms(1_000.0);
    for shade in [40, 90, 40, 90, 40, 90, 40, 90, 40, 90] {
        paint(shade);
        sleep_ms(100.0);
    }
    s.brain.end_live(held, None, None);
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!(s.sent(), [InputAction::Click(Point::new(100.0, 50.0), 1)]);
    s.brain.shutdown();
}

/// A capture that notes when somebody looks at it.
struct Watched {
    screen: Arc<Frame>,
    looks: Mutex<Vec<f64>>,
}

impl FrameSource for Watched {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.looks.lock().unwrap().push(now_ms());
        Some(self.screen.clone())
    }

    fn checked_at(&self) -> f64 {
        self.looks.lock().unwrap().push(now_ms());
        now_ms()
    }
}

/// A capture closes when nobody looks at it for a while, and a model can take longer than that. What it answers would have to wait
/// for it to open again.
#[test]
fn somebody_looks_at_the_screen_while_the_model_thinks() {
    let capture = Arc::new(Watched { screen: Screen::with(200), looks: Mutex::default() });
    let mut model = ScriptedModel::new(|_| vec!["click 100 50".into(), "done".into()]);
    model.first_ms = 2_500.0;
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    let s = session_over(model, lessons, memory, |_| {}, Some(capture.clone()));
    s.brain.submit("save it");
    until("sent", || !s.sent().is_empty());
    let looks = capture.looks.lock().unwrap().clone();
    let longest = looks.windows(2).map(|two| two[1] - two[0]).fold(0.0, f64::max);
    assert!(longest < 1_500.0, "nobody looked for {longest} ms");
    // Once in a while is enough.
    let pauses = looks.windows(2).filter(|two| two[1] - two[0] > 800.0).count();
    assert!(pauses >= 2, "it was looked at {} times, with {pauses} pauses", looks.len());
    s.brain.shutdown();
}

/// If the capture closes all the same while the model thinks, there is no image then, or the one of before, and that is not a screen
/// where nothing has changed.
#[test]
fn done_after_a_long_answer_goes_by_the_screen_as_it_is_then() {
    for (keeps_its_image, changes) in [(true, false), (false, false), (true, true), (false, true)] {
        let screen = OneScreen::new("main", DISPLAY, 1.0);
        let (seen, asked) = (screen.clone(), std::sync::atomic::AtomicUsize::new(0));
        let model = ScriptedModel::new(move |_| match asked.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["click 100 50".into()],
            1 => {
                if keeps_its_image { seen.sleep() } else { seen.sleep_without_image() }
                if changes {
                    seen.paint(0.0, 1.0, 40);
                }
                vec!["done".into()]
            }
            _ => vec!["done".into()],
        });
        let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
        let s = session_over(model, lessons, memory, |_| {}, Some(screen.clone()));
        s.brain.submit("save it");
        let which = format!("keeps its image: {keeps_its_image}, changes: {changes}");
        assert_eq!(s.ending().kind, EventKind::Finished, "{which}");
        assert_eq!(s.model.requests.lock().unwrap().len(), if changes { 3 } else { 2 }, "{which}");
        s.brain.shutdown();
    }
}

/// The layer of the capsule on a monitor of 1920×1080, at the scale of this screen.
fn layer(w: f64, h: f64) -> Rect {
    let (across, down) = (400.0 / 1920.0, 200.0 / 1080.0);
    Rect::new((1920.0 - w) / 2.0 * across, 5.0 * down, w * across, h * down)
}

/// The screen with this shade on its right half and the capsule over it, as the captures of Linux have it.
fn with_capsule(shade: u8, capsule: Rect) -> Arc<Frame> {
    let mut image = Screen::with(shade).image.clone();
    image.fill_rect(capsule, 30, 30, 30);
    Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
}

/// It says that it is done with what it has done, and some seconds later it closes by itself, with the check still on its way. Nobody has
/// touched anything: what is missing is put right.
#[test]
fn the_capsule_that_closes_by_itself_is_not_the_user() {
    let (working, done, closed) = (layer(354.0, 70.0), layer(454.0, 151.0), layer(64.0, 64.0));
    let mut model = ScriptedModel::new({
        let turn = AtomicUsize::new(0);
        move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 => vec!["click 100 150".into(), "done".into()],
            1 => {
                sleep_ms(300.0);
                vec!["key enter".into(), "done".into()]
            }
            _ => vec!["done".into()],
        }
    });
    model.line_ms = 5.0;
    let (s, screen) = quiet(model);
    s.drawn.captured.store(true, Ordering::SeqCst);
    s.desktop.capsule(working);
    screen.show(with_capsule(200, working));
    s.brain.submit("pulsa el botón y acepta");
    until("the click", || !s.sent().is_empty());
    screen.show(with_capsule(60, working));
    until("told", || s.has(EventKind::Told));
    s.desktop.capsule(done);
    screen.show(with_capsule(60, done));
    until("the check", || s.model.requests.lock().unwrap().len() == 2);
    s.desktop.capsule(closed);
    screen.show(with_capsule(60, closed));
    let end = s.ending();
    assert!(s.sent().contains(&key("return")), "{:?} {:?}", end.kind, end.note);
    s.brain.shutdown();
}
