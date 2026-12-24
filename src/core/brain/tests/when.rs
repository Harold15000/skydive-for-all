//! A reply that clicks something that its own commands bring up, without an image between them.

use super::behind::{Screen, is_check, quiet};
use super::*;
use crate::core::geometry::Rect;
use crate::core::safety::WindowStamp;
use crate::core::screen::Bgra;
use crate::core::testkit::paint_control;

/// The button that opens the menu, and the first entry of it.
const BUTTON: Point = Point::new(40.0, 10.0);
const FIRST: Point = Point::new(80.0, 70.0);

/// An app with a button that opens a menu with these entries. Any other click closes it and changes something else.
fn with_menu(model: ScriptedModel, entries: &'static [&'static str]) -> Session {
    let (s, screen) = quiet(model);
    let (recorder, desktop) = (Arc::downgrade(&s.recorder), s.desktop.clone());
    std::thread::spawn(move || {
        let mut answered = 0;
        while let Some(sent) = recorder.upgrade().map(|r| r.0.lock().unwrap().clone()) {
            if sent.len() > answered {
                answered = sent.len();
                sleep_ms(40.0);
                let is_open = sent.last() == Some(&InputAction::Click(BUTTON, 1));
                desktop.controls.lock().unwrap().clear();
                let mut image = Bgra::filled(400, 200, 200, 200, 200);
                for (index, name) in entries.iter().enumerate().filter(|_| is_open) {
                    let place = Rect::new(20.0, 60.0 + 24.0 * index as f64, 120.0, 20.0);
                    desktop.puts("MenuItem", name, place);
                    paint_control(&mut image, name, place);
                }
                if !is_open {
                    image.fill_rect(Rect::new(200.0, 20.0, 150.0, 60.0), 90, 90, 90);
                }
                show(&screen, image);
            }
            sleep_ms(2.0);
        }
    });
    s
}

fn show(screen: &Screen, image: Bgra) {
    screen.show(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
}

#[test]
fn a_menu_and_its_entry_take_one_request() {
    let s = with_menu(
        ScriptedModel::new(|r| {
            let lines: &[&str] = if is_check(r) { &["done"] } else { &["click 40 10", "click_when Save as", "done"] };
            lines.iter().map(|l| l.to_string()).collect()
        }),
        &["Save as…", "Print"],
    );
    s.brain.submit("guárdalo con otro nombre");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(BUTTON, 1), InputAction::Click(FIRST, 1)]);
    assert_eq!(s.model.requests.lock().unwrap().len(), 2, "the reply and the check of the end");
    // The own cursor goes to each click, also to the one whose place nobody knew until it happened.
    let points: Vec<Point> = s.events.lock().unwrap().iter().filter_map(|e| e.point).collect();
    assert_eq!(points, [BUTTON, FIRST]);
    let at: Vec<Value> = s.logged("command_executed").iter().map(|e| e["at"].clone()).collect();
    assert_eq!(at, [json!([40.0, 10.0]), json!([80.0, 70.0])]);
    // For the tasks that come later, «click_when» alone would not say what was clicked.
    s.next_task("y ahora imprímelo");
    assert!(s.asked("click, click_when Save as"));
    s.brain.shutdown();
}

/// It chooses Send in a menu, the screen answers and the user is told. The check takes it for not sent, and clicks where it was.
#[test]
fn what_click_when_has_sent_is_not_sent_again() {
    let s = with_menu(
        ScriptedModel::new(|r| {
            let lines: &[&str] = if is_check(r) { &["click 80 70", "done"] } else { &["click 40 10", "click_when Send", "done"] };
            lines.iter().map(|l| l.to_string()).collect()
        }),
        &["Send", "Save"],
    );
    s.brain.submit("envíalo");
    assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(BUTTON, 1), InputAction::Click(FIRST, 1)]);
    s.brain.shutdown();
}

#[test]
fn what_does_not_come_up_ends_the_reply() {
    let s = with_menu(
        ScriptedModel::new(|r| {
            let lines: &[&str] = if is_check(r) {
                &["done"]
            } else if last_user(r).contains("click_when: not done: nothing with exactly that name came up; look at the new image") {
                &["click 80 70", "done"]
            } else {
                &["click 40 10", "click_when Save as", "click 300 150", "done"]
            };
            lines.iter().map(|l| l.to_string()).collect()
        }),
        &["Save a copy", "Print"],
    );
    s.brain.submit("guárdalo con otro nombre");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(BUTTON, 1), InputAction::Click(FIRST, 1)]);
    assert_eq!(s.model.requests.lock().unwrap().len(), 3);
    s.brain.shutdown();
}

/// The folders of Windows are of the same program as the taskbar, which is always over them.
#[test]
fn another_window_of_the_app_over_the_one_with_the_keyboard_is_not_the_one_in_front() {
    let s = with_menu(
        ScriptedModel::new(|r| {
            let lines: &[&str] = if is_check(r) { &["done"] } else { &["click 40 10", "click_when Rename", "done"] };
            lines.iter().map(|l| l.to_string()).collect()
        }),
        &["Rename", "Properties"],
    );
    let taskbar = WindowStamp { id: 5, pid: 7, bounds: Rect::new(0.0, 180.0, 400.0, 20.0), is_own: false, layer: 0 };
    s.desktop.windows.lock().unwrap().insert(0, taskbar);
    *s.desktop.keyboard_on.lock().unwrap() = Some(1);
    s.brain.submit("cámbiale el nombre");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.logged("command_refused"), [] as [Value; 0]);
    assert_eq!(s.sent(), [InputAction::Click(BUTTON, 1), InputAction::Click(FIRST, 1)]);
    s.brain.shutdown();
}

/// The model waits for the menu, as it does before any other thing.
#[test]
fn it_can_come_after_a_wait() {
    let s = with_menu(
        ScriptedModel::new(|r| {
            let lines: &[&str] = if is_check(r) { &["done"] } else { &["click 40 10", "wait 1000", "click_when Save as", "done"] };
            lines.iter().map(|l| l.to_string()).collect()
        }),
        &["Save as…", "Print"],
    );
    s.brain.submit("guárdalo con otro nombre");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(BUTTON, 1), InputAction::Click(FIRST, 1)]);
    assert_eq!(s.model.requests.lock().unwrap().len(), 2, "the reply and the check of the end");
    s.brain.shutdown();
}
