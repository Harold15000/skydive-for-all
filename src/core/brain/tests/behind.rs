//! The end of a task, checked behind the user: they are told as soon as the screen answers, and only hear of the check
//! if it finds something.

use super::*;
use crate::core::geometry::Rect;
use crate::core::screen::{Bgra, SIGNATURE_CELLS};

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
    fn with(shade: u8) -> Arc<Frame> {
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

/// Six commands and `done`: it was the seventh line, so it was thrown away, and another request went to hear it again.
#[test]
fn done_does_not_count_for_the_limit_of_commands() {
    let mut model = ScriptedModel::new(|r| {
        if is_check(r) { vec!["done".into()] } else { [vec!["key tab".to_string(); 6], vec!["done".into()]].concat() }
    });
    model.line_ms = 5.0;
    let s = answering(model);
    s.brain.submit("pasa seis campos");
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!((s.sent().len(), s.model.requests.lock().unwrap().len()), (6, 2));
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
