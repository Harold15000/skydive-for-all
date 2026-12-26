//! A task with several monitors: what each request shows and says, where each command lands, and what happens when the
//! work moves to another one.

use super::*;
use crate::core::commands::KeyChord;
use crate::core::screens::{OpenOn, Rules, Seen};
use crate::core::testkit::{CALCULATOR, CALCULATOR_WINDOW, OneScreen, Several};

/// The nth request gets the nth reply; after the last one, «done».
pub(super) fn turns(replies: &[&[&str]]) -> ScriptedModel {
    let replies: Vec<Vec<String>> = replies.iter().map(|r| r.iter().map(|l| l.to_string()).collect()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    ScriptedModel::new(move |_| replies.get(next.fetch_add(1, Ordering::SeqCst)).cloned().unwrap_or_else(|| vec!["done".into()]))
}

/// A task on these monitors.
pub(super) fn over(several: &Arc<Several>, model: ScriptedModel) -> Session {
    over_tuned(several, model, |_| {})
}

fn over_tuned(several: &Arc<Several>, model: ScriptedModel, tune: impl FnOnce(&mut BrainOptions)) -> Session {
    let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
    session_over(model, lessons, memory, tune, Some(several.clone()))
}

impl Session {
    fn requests(&self) -> Vec<Value> {
        self.model.requests.lock().unwrap().clone()
    }
}

/// The texts of what a request shows, without the images.
fn shown(request: &Value) -> Vec<String> {
    let parts = request["input"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap();
    parts.iter().filter_map(|p| p["text"].as_str().map(str::to_string)).collect()
}

/// The images it carries.
fn images(request: &Value) -> Vec<String> {
    let parts = request["input"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap();
    parts.iter().filter_map(|p| p["image_url"].as_str().map(str::to_string)).collect()
}

fn image_of(several: &Several, id: &str) -> String {
    several.one(id).frame().data_url()
}

const INTRO: &str = "The user has 3 screens. From left to right: 1, 2 and 3. The pointer is on screen 2. Commands act on \
screen 2. To act on another one, write first the line: screen <n>. Coordinates are pixels of the image of that screen. If the \
user names a screen to open an app or a web page on, write screen <n> right before open_app: the app or the browser opens \
there, even if it is already open on another screen.";

#[test]
fn the_first_request_shows_every_screen_and_the_next_ones_only_the_one_it_works_on() {
    let several = Several::three();
    let s = over(&several, turns(&[&["click 100 50"]]));
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(requests[0]["input"][1]["content"], "Instruction: pulsa el botón");
    assert_eq!(
        shown(&requests[0]),
        [
            format!("{INTRO} In front: notepad, on screen 2.").as_str(),
            "Screen 1 (left), 800 x 480 pixels:",
            "Screen 2 (middle), 400 x 200 pixels:",
            "Screen 3 (right), 300 x 450 pixels:",
        ]
    );
    assert_eq!(images(&requests[0]), ["left", "main", "right"].map(|id| image_of(&several, id)));
    assert_eq!(requests[1]["previous_response_id"], "resp_1");
    assert_eq!(shown(&requests[1]), ["Current screen 2, 400 x 200 pixels: In front: notepad."]);
    assert_eq!(images(&requests[1]), [image_of(&several, "main")]);
    s.brain.shutdown();
}

#[test]
fn a_command_after_a_screen_line_lands_on_that_screen_and_the_chain_goes_on() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1", "click 400 240"], &["screen 3", "click 30 60"]]));
    s.brain.submit("abre el correo de Marta");
    s.ending();
    let at = |x, y| InputAction::Click(Point::new(x, y), 1);
    assert_eq!(s.sent(), [at(-200.0, 80.0), at(420.0, 40.0)]);
    let requests = s.requests();
    // `screen 1` is part of the reply: the next request can go on from it.
    assert_eq!(requests[1]["previous_response_id"], "resp_1");
    assert_eq!(shown(&requests[1]), ["Current screen 1, 800 x 480 pixels: In front: notepad, on screen 2."]);
    assert_eq!(images(&requests[1]), [image_of(&several, "left")]);
    assert_eq!(shown(&requests[2]), ["Current screen 3, 300 x 450 pixels: In front: notepad, on screen 2."]);
    s.brain.shutdown();
}

#[test]
fn it_follows_an_app_to_the_screen_where_it_opens() {
    let several = Several::three();
    let s = over(&several, turns(&[&["open_app Calculator"], &["click 150 225", "type 2+2"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 300.0));
    s.brain.submit("abre la calculadora y suma dos y dos");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(
        shown(&requests[1]),
        ["calculatorapp is on screen 3 (right). Current screen 3, 300 x 450 pixels: In front: calculatorapp."]
    );
    assert_eq!(images(&requests[1]), [image_of(&several, "right")]);
    assert_eq!(s.sent(), [InputAction::Click(Point::new(500.0, 150.0), 1), InputAction::Text("2+2".into())]);
    assert!(s.logged("command_refused").is_empty(), "{:?}", s.logged("command_refused"));
    s.brain.shutdown();
}

#[test]
fn it_follows_a_window_that_comes_up_late_and_does_not_wait_the_whole_time() {
    let several = Several::three();
    let s = over(&several, turns(&[&["click 10 190"], &["wait 4000"]]));
    let desktop = s.desktop.clone();
    let late = std::thread::spawn(move || {
        sleep_ms(700.0);
        desktop.bring(30, 12, "whatsapp", Rect::new(-300.0, 0.0, 200.0, 150.0));
    });
    let started = now_ms();
    s.brain.submit("abre WhatsApp");
    s.ending();
    late.join().unwrap();
    let requests = s.requests();
    assert_eq!(shown(&requests[1]), ["Current screen 2, 400 x 200 pixels: In front: notepad."]);
    assert_eq!(
        shown(&requests[2]),
        ["whatsapp is on screen 1 (left). Current screen 1, 800 x 480 pixels: In front: whatsapp."]
    );
    assert!(now_ms() - started < 3_500.0, "it waited {} ms", now_ms() - started);
    s.brain.shutdown();
}

/// It goes back to a screen with the image of the first request, and another window came up there after it.
#[test]
fn going_back_to_a_screen_it_does_not_click_on_a_window_it_never_saw() {
    let several = Several::three();
    let desktop: Arc<std::sync::OnceLock<Arc<FakeDesktop>>> = Arc::default();
    let (late, next) = (desktop.clone(), std::sync::atomic::AtomicUsize::new(0));
    let model = ScriptedModel::new(move |_| {
        let lines: &[&str] = match next.fetch_add(1, Ordering::SeqCst) {
            0 => {
                late.get().unwrap().show(77, 12, Rect::new(-400.0, -40.0, 400.0, 240.0));
                &["click 100 50"]
            }
            1 => &["screen 1", "click 400 240"],
            2 => &["click 400 240"],
            _ => &["done"],
        };
        lines.iter().map(|l| l.to_string()).collect()
    });
    let s = over(&several, model);
    let _ = desktop.set(s.desktop.clone());
    s.brain.submit("dale a publicar en la izquierda");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let refused: Vec<Value> = s.logged("command_refused").iter().map(|e| e["reason"].clone()).collect();
    assert_eq!(refused, [json!("window_changed")]);
    assert!(shown(&s.requests()[2])[0].contains("Current screen 1,"), "{:?}", shown(&s.requests()[2]));
    assert_eq!(s.sent(), [InputAction::Click(Point::new(100.0, 50.0), 1), InputAction::Click(Point::new(-200.0, 80.0), 1)]);
    s.brain.shutdown();
}

/// Nor does what it writes go to a dialog that opened there while it went to look at another one, without doing anything.
#[test]
fn going_back_to_a_screen_it_does_not_answer_a_dialog_it_never_saw() {
    let several = Several::three();
    let desktop: Arc<std::sync::OnceLock<Arc<FakeDesktop>>> = Arc::default();
    let (late, next) = (desktop.clone(), std::sync::atomic::AtomicUsize::new(0));
    let model = ScriptedModel::new(move |_| {
        let lines: &[&str] = match next.fetch_add(1, Ordering::SeqCst) {
            0 => {
                late.get().unwrap().bring(77, 7, "notepad", Rect::new(-400.0, -40.0, 150.0, 100.0));
                &["screen 3"]
            }
            1 => &["screen 1", "key return"],
            2 => &["key escape"],
            _ => &["done"],
        };
        lines.iter().map(|l| l.to_string()).collect()
    });
    let s = over(&several, model);
    let _ = desktop.set(s.desktop.clone());
    s.desktop.bring(1, 7, "notepad", several.one("left").monitor.rect);
    s.brain.submit("acepta lo de la izquierda");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Key(KeyChord::parse("escape").unwrap())]);
    assert!(shown(&s.requests()[2])[0].contains("Current screen 1,"), "{:?}", shown(&s.requests()[2]));
    s.brain.shutdown();
}

#[test]
fn a_reply_that_only_chooses_a_screen_gets_its_image() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3"], &["click 30 60"]]));
    s.brain.submit("mira qué hay a la derecha y púlsalo");
    assert_ne!(s.ending().kind, EventKind::Failed, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(requests[1]["previous_response_id"], "resp_1");
    assert_eq!(shown(&requests[1]), ["Current screen 3, 300 x 450 pixels: In front: notepad, on screen 2."]);
    assert_eq!(s.sent(), [InputAction::Click(Point::new(420.0, 40.0), 1)]);
    assert!(s.logged("no_command").is_empty());
    s.brain.shutdown();
}

#[test]
fn without_the_chain_it_looks_at_a_screen_before_acting_there() {
    let several = Several::three();
    // The prose breaks the chain: the model that answers next has only the image of the screen it was on.
    let s = over(&several, turns(&[&["click 100 50", "Now the other one."], &["screen 1", "click 400 240"], &["click 400 240"]]));
    s.brain.submit("pulsa los dos");
    s.ending();
    let requests = s.requests();
    assert!(requests[1].get("previous_response_id").is_none());
    let text = &shown(&requests[1])[0];
    assert!(text.starts_with(INTRO) && text.ends_with(" Current screen 2, 400 x 200 pixels: In front: notepad."), "{text}");
    assert_eq!(images(&requests[1]).len(), 1);
    // That click did not go out, and the next image is of there.
    assert_eq!(shown(&requests[2]), ["Current screen 1, 800 x 480 pixels: In front: notepad, on screen 2."]);
    assert!(requests[2].to_string().contains("screen: you had no image of screen 1; this is the new one"), "{}", requests[2]);
    let clicks: Vec<InputAction> = [(100.0, 50.0), (-200.0, 80.0)].map(|(x, y)| InputAction::Click(Point::new(x, y), 1)).into();
    assert_eq!(s.sent(), clicks);
    s.brain.shutdown();
}

#[test]
fn if_the_chain_is_lost_on_the_way_it_does_not_act_on_another_screen_from_memory() {
    let several = Several::three();
    let s = over(&several, turns(&[&["click 100 50"], &["!lost", "screen 1", "click 400 240"], &["click 400 240"]]));
    s.brain.submit("pulsa los dos");
    s.ending();
    let requests = s.requests();
    assert!(requests[1].get("previous_response_id").is_none());
    assert_eq!(images(&requests[1]), [image_of(&several, "main")]);
    assert!(requests[2].to_string().contains("screen: you had no image of screen 1; this is the new one"), "{}", requests[2]);
    let clicks: Vec<InputAction> = [(100.0, 50.0), (-200.0, 80.0)].map(|(x, y)| InputAction::Click(Point::new(x, y), 1)).into();
    assert_eq!(s.sent(), clicks);
    s.brain.shutdown();
}

/// The end of a response arrives a little after the line that ends it.
#[test]
fn after_looking_closer_it_still_has_the_other_screens() {
    for tries_left in (0..3).rev() {
        let several = Several::three();
        let mut model = turns(&[&["inspect 100 50 200 100"], &["screen 1", "click 400 240"]]);
        model.tail_ms = 40.0;
        let s = over(&several, model);
        s.brain.submit("dale a me gusta al vídeo");
        // On a busy computer it can arrive after what is waited for: then the task goes on without it, and asks for the screen.
        if s.ending().kind != EventKind::Finished && tries_left > 0 {
            s.brain.shutdown();
            continue;
        }
        assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
        assert_eq!(s.requests()[1]["previous_response_id"], "resp_1");
        assert_eq!(s.sent(), [InputAction::Click(Point::new(-200.0, 80.0), 1)]);
        s.brain.shutdown();
        break;
    }
}

#[test]
fn the_lines_after_looking_closer_do_not_take_the_other_screens_away() {
    let several = Several::three();
    let s = over(&several, turns(&[&["inspect 100 50 200 100", "click 150 75"], &["screen 1", "click 400 240"]]));
    s.brain.submit("dale a me gusta al vídeo");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(requests[1]["previous_response_id"], "resp_1");
    assert_eq!(requests[1]["input"][0]["content"], "Results:\ninspect: see the new image\nThe lines after that one did not run.");
    assert_eq!(s.sent(), [InputAction::Click(Point::new(-200.0, 80.0), 1)]);
    s.brain.shutdown();
}

/// A cough while the first request is on its way: its reply is dropped before the model says anything.
#[test]
fn a_noise_before_it_answers_leaves_no_screen_out() {
    let several = Several::three();
    let mut model = turns(&[&["screen 1", "click 400 240"], &["screen 1", "click 400 240"]]);
    model.first_ms = 300.0;
    let s = over(&several, model);
    s.brain.submit("dale a me gusta al vídeo");
    until("the first request", || s.requests().len() == 1);
    let held = s.brain.gate.advance(true, false);
    s.brain.inner.hold_for_speech(held);
    s.brain.inner.resume_after_noise(s.brain.gate.release_holding(held).unwrap());
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(images(&s.requests()[1]).len(), 3);
    assert_eq!(s.sent(), [InputAction::Click(Point::new(-200.0, 80.0), 1)]);
    s.brain.shutdown();
}

/// Without the chain, the model forgets what it saw. If it did nothing with it, it is asked the same again.
#[test]
fn after_a_reply_that_does_nothing_it_sees_every_screen_again() {
    for reply in [["Voy a buscar el vídeo."], ["finish stuck No veo ningún vídeo."]] {
        let several = Several::three();
        let s = over(&several, turns(&[&reply, &["screen 1", "click 400 240"]]));
        s.brain.submit("dale a me gusta al vídeo");
        assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
        assert_eq!(images(&s.requests()[1]).len(), 3, "{reply:?}");
        assert_eq!(s.sent(), [InputAction::Click(Point::new(-200.0, 80.0), 1)], "{reply:?}");
        s.brain.shutdown();
    }
}

/// What it does not find on the screen it works on may be on another one.
#[test]
fn asked_to_try_another_way_it_sees_every_screen_again() {
    let several = Several::three();
    let s = over(&several, turns(&[&["click 100 50"], &["finish stuck No hay ningún vídeo."], &["screen 1", "click 400 240"]]));
    s.brain.submit("dale a me gusta al vídeo");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let counts: Vec<usize> = s.requests().iter().map(|r| images(r).len()).collect();
    assert_eq!(counts[..3], [3, 1, 3]);
    s.brain.shutdown();
}

#[test]
fn a_screen_that_does_not_exist_is_said() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 4", "click 30 60"]]));
    s.brain.submit("pulsa a la derecha del todo");
    s.ending();
    assert!(s.sent().is_empty(), "{:?}", s.sent());
    let request = s.requests()[1].to_string();
    assert!(request.contains("screen: not done: there is no screen 4, only 1, 2 and 3"), "{request}");
    s.brain.shutdown();
}

/// Like a reply without commands: nobody waits for ever.
#[test]
fn insisting_on_a_screen_that_does_not_exist_ends_the_task() {
    let several = Several::three();
    let s = over(&several, ScriptedModel::new(|_| vec!["screen 4".into()]));
    s.brain.submit("pulsa a la derecha del todo");
    assert_eq!(s.ending().kind, EventKind::Failed, "{:?}", s.kinds());
    assert_eq!(s.requests().len(), MAX_EMPTY_REPLIES);
    s.brain.shutdown();
}

/// Taken for prose, the click after it would go to the screen of before with the point of another image.
#[test]
fn a_line_about_a_screen_chooses_it_or_nothing_after_it_runs() {
    let clicks = |line: &str| {
        let several = Several::three();
        let s = over(&several, turns(&[&[line, "click 30 60"]]));
        s.brain.submit("pulsa a la derecha");
        s.ending();
        s.brain.shutdown();
        (s.sent(), s.requests()[1].to_string())
    };
    let right = [InputAction::Click(Point::new(420.0, 40.0), 1)];
    for line in ["screen 3 (right)", "screen 3 right", "screen right", "Screen 3 (right):"] {
        assert_eq!(clicks(line).0, right, "{line}");
    }
    // It says two different ones, or none.
    for line in ["screen 3 (left)", "screen 3 is loading", "screen of the video"] {
        let (sent, next) = clicks(line);
        assert!(sent.is_empty(), "{line}: {sent:?}");
        assert!(next.contains("screen: not done: write only its number. There are 1, 2 and 3"), "{next}");
    }
}

#[test]
fn after_a_note_only_the_name_of_a_screen_chooses_it() {
    let several = Several::three();
    let s = over(&several, turns(&[&["note 40", "screen 3", "click 30 60"], &["note Total: 40", "screen of the shop", "click 40 60"]]));
    s.brain.submit("apunta el total y pulsa a la derecha");
    s.ending();
    assert_eq!(s.sent(), [InputAction::Click(Point::new(420.0, 40.0), 1)]);
    let last = s.requests()[2].to_string();
    assert!(last.contains("note: a line after it read like more of the note"), "{last}");
    s.brain.shutdown();
}

#[test]
fn keys_go_to_the_screen_it_chose_or_they_do_not_go() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3", "type hola"], &["screen 2", "type hola"]]));
    s.brain.submit("escribe hola a la derecha");
    s.ending();
    let refused = &s.logged("command_refused")[0];
    assert_eq!(refused["reason"], "keyboard_elsewhere");
    let requests = s.requests();
    assert!(requests[1].to_string().contains("the keyboard is not on that screen but on screen 2"), "{}", requests[1]);
    // On the one with the window in front, they do.
    assert_eq!(s.sent(), [InputAction::Text("hola".into())]);
    s.brain.shutdown();
}

#[test]
fn keys_after_an_app_are_for_it_unless_another_screen_is_chosen_after_it() {
    let typed = |reply: &[&str]| {
        let several = Several::three();
        let s = over(&several, turns(&[reply]));
        *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 150.0));
        s.brain.submit("abre la calculadora y escribe el total");
        s.ending();
        s.brain.shutdown();
        let refused: Vec<Value> = s.logged("command_refused").iter().map(|e| e["reason"].clone()).collect();
        (s.sent().contains(&InputAction::Text("total".into())), refused)
    };
    assert_eq!(typed(&["screen 1", "move 400 240", "open_app Calculator", "type total", "key enter"]), (true, vec![]));
    assert_eq!(typed(&["open_app Calculator", "screen 1", "type total"]), (false, vec![json!("keyboard_elsewhere")]));
    assert_eq!(typed(&["open_app Calculator", "screen 3", "type total", "key enter"]), (true, vec![]));
}

#[test]
fn what_is_typed_in_the_window_in_front_is_checked_and_shown_where_it_is() {
    let several = Several::three();
    let s = over(&several, turns(&[&["key ctrl+a"]]));
    s.desktop.bring(1, 7, "notepad", Rect::new(420.0, 20.0, 150.0, 200.0));
    s.brain.submit("selecciona todo");
    s.ending();
    assert_eq!(s.sent(), [InputAction::Key(KeyChord::parse("ctrl+a").unwrap())]);
    let requests = s.requests();
    assert!(shown(&requests[0])[0].ends_with(" In front: notepad, on screen 3."), "{:?}", shown(&requests[0]));
    assert_eq!(
        shown(&requests[1]),
        ["notepad is on screen 3 (right). Current screen 3, 300 x 450 pixels: In front: notepad."]
    );
    s.brain.shutdown();
}

/// «Guarda esto», with the pointer on one screen and the document on another, which changes while the model thinks: the image that
/// it has to see before trying again is of that one.
#[test]
fn if_the_screen_where_the_keys_go_changed_that_is_the_one_it_sees_next() {
    let several = Several::three();
    let (late, next) = (several.clone(), std::sync::atomic::AtomicUsize::new(0));
    let model = ScriptedModel::new(move |_| match next.fetch_add(1, Ordering::SeqCst) {
        0 => {
            late.one("right").paint(0.0, 1.0, 90);
            vec!["key ctrl+s".into()]
        }
        1 => vec!["key ctrl+s".into()],
        _ => vec!["done".into()],
    });
    let s = over(&several, model);
    s.desktop.bring(1, 7, "notepad", Rect::new(420.0, 20.0, 150.0, 200.0));
    s.brain.submit("guarda esto");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(
        shown(&requests[1]),
        ["notepad is on screen 3 (right). Current screen 3, 300 x 450 pixels: In front: notepad."]
    );
    assert_eq!(images(&requests[1]), [image_of(&several, "right")]);
    assert_eq!(s.sent(), [InputAction::Key(KeyChord::parse("ctrl+s").unwrap())]);
    s.brain.shutdown();
}

#[test]
fn the_final_check_looks_at_the_screen_where_it_acted() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1", "click 400 240", "done"]]));
    s.brain.submit("dale a me gusta al vídeo");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].to_string().contains("You wrote done before the result could be seen"));
    assert!(shown(&requests[1])[0].contains(" Current screen 1, 800 x 480 pixels:"), "{:?}", shown(&requests[1]));
    assert_eq!(images(&requests[1]), [image_of(&several, "left")]);
    s.brain.shutdown();
}

/// «Guarda esto», with the pointer on one screen and the editor on another: the dialog takes a moment to come up.
#[test]
fn the_final_check_waits_for_what_the_keys_did_on_another_screen() {
    let several = Several::three();
    let right = several.one("right");
    right.is_timed.store(true, Ordering::SeqCst);
    let is_first = std::sync::atomic::AtomicBool::new(true);
    let model = ScriptedModel::new(move |_| {
        if !is_first.swap(false, Ordering::SeqCst) {
            return vec!["done".into()];
        }
        let right = right.clone();
        std::thread::spawn(move || {
            sleep_ms(500.0);
            right.paint(0.2, 0.8, 40);
        });
        vec!["key ctrl+s".into(), "done".into()]
    });
    let s = over(&several, model);
    s.desktop.bring(1, 7, "notepad", Rect::new(420.0, 20.0, 150.0, 200.0));
    let without_dialog = image_of(&several, "right");
    s.brain.submit("guarda esto");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let requests = s.requests();
    assert!(requests[1].to_string().contains("You wrote done before the result could be seen"));
    assert_eq!(images(&requests[1]).len(), 1);
    assert!(images(&requests[1])[0] != without_dialog, "it was taken before the dialog came up");
    s.brain.shutdown();
}

/// «Dale a me gusta y guarda la factura», each on its own screen: with an image of the last one only, nobody would have seen
/// what the first click did.
#[test]
fn what_it_did_on_another_screen_is_seen_before_it_ends() {
    let several = Several::three();
    let all = ["left", "main", "right"].map(|id| image_of(&several, id));
    let of = |id| vec![image_of(&several, id)];
    // What the second request shows, and how many there were.
    let after = |reply: &[&str]| {
        let s = over(&several, turns(&[reply]));
        s.brain.submit("dale a me gusta y guarda la factura");
        assert_eq!(s.ending().kind, EventKind::Finished, "{reply:?}: {:?}", s.kinds());
        s.brain.shutdown();
        let requests = s.requests();
        (images(&requests[1]), requests.len())
    };
    let like = ["screen 1", "click 400 240"];
    assert_eq!(after(&[&like[..], &["screen 3", "click 30 60"]].concat()), (all.to_vec(), 2));
    assert_eq!(after(&[&like[..], &["screen 3", "click 30 60", "done"]].concat()), (all.to_vec(), 2));
    // It went to look at another one.
    assert_eq!(after(&[&like[..], &["screen 3"]].concat()), (all.to_vec(), 2));
    assert_eq!(after(&[&like[..], &["screen 3", "done"]].concat()), (all.to_vec(), 2));
    // It only acted on one: that one is enough.
    assert_eq!(after(&like), (of("left"), 2));
    assert_eq!(after(&["screen 3", "screen 1", "click 400 240", "click 410 240"]), (of("left"), 2));
    // The keys went to the window in front.
    assert_eq!(after(&["type hola", "screen 3"]), (all.to_vec(), 2));
    assert_eq!(after(&["screen 1", "screen 2", "type hola"]), (of("main"), 2));
    // That an app came to the front is already known.
    assert_eq!(after(&["open_app Calculator", "screen 3"]), (of("right"), 2));
}

/// The click did not take the keyboard there: the next image has to be of the screen that has it, but nobody has seen yet what the
/// click did.
#[test]
fn what_a_click_did_is_seen_although_the_keys_after_it_are_held_back() {
    let several = Several::three();
    let s = over(&several, turns(&[&["click 100 50", "type hola"]]));
    s.desktop.bring(1, 7, "notepad", several.one("right").monitor.rect);
    s.brain.submit("escribe hola ahí");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    assert_eq!(s.sent(), [InputAction::Click(Point::new(100.0, 50.0), 1)]);
    let next = &s.requests()[1];
    assert_eq!(images(next), ["left", "main", "right"].map(|id| image_of(&several, id)));
    assert!(shown(next)[0].starts_with("notepad is on screen 3 (right)."), "{:?}", shown(next));
    s.brain.shutdown();
}

#[test]
fn a_monitor_unplugged_halfway_is_told_and_the_rest_are_shown_again() {
    let several = Several::three();
    let unplug = several.clone();
    let step = std::sync::atomic::AtomicUsize::new(0);
    let model = ScriptedModel::new(move |_| match step.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["screen 3".into(), "click 30 60".into()],
        1 => {
            unplug.unplug("left");
            vec!["click 40 60".into()]
        }
        2 => vec!["screen 1".into(), "click 100 50".into()],
        3 => {
            unplug.unplug("right");
            vec!["click 110 50".into()]
        }
        4 => vec!["click 120 50".into()],
        _ => vec!["done".into()],
    });
    let s = over(&several, model);
    s.brain.submit("pulsa los tres");
    s.ending();
    let requests = s.requests();
    // The one it works on is still there, with another number.
    assert_eq!(
        shown(&requests[2]),
        [
            "The screens changed. The user has 2 screens. From left to right: 1 and 2. The pointer is on screen 1. Commands act on \
screen 2. To act on another one, write first the line: screen <n>. Coordinates are pixels of the image of that screen. If the \
user names a screen to open an app or a web page on, write screen <n> right before open_app: the app or the browser opens \
there, even if it is already open on another screen. In front: notepad, on screen 1.",
            "Screen 1 (left), 400 x 200 pixels:",
            "Screen 2 (right), 300 x 450 pixels:",
        ]
    );
    // With one left, everything is as with a single monitor.
    assert_eq!(shown(&requests[4]), ["Current screen, 400 x 200 pixels: In front: notepad."]);
    assert!(requests[4].to_string().contains("Only one screen is left, the one in the new image"), "{}", requests[4]);
    let at = |x, y| InputAction::Click(Point::new(x, y), 1);
    assert_eq!(s.sent(), [at(420.0, 40.0), at(400.0 + 40.0 / 1.5, 40.0), at(100.0, 50.0), at(110.0, 50.0), at(120.0, 50.0)]);
    s.brain.shutdown();
}

/// Without the chain, a request carries images from before. The numbers they had are now those of other screens.
#[test]
fn the_images_from_before_the_monitors_changed_are_left_out() {
    let several = Several::three();
    let unplug = several.clone();
    let step = std::sync::atomic::AtomicUsize::new(0);
    let model = ScriptedModel::new(move |_| match step.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["screen 3".into(), "click 30 60".into()],
        1 => vec!["click 40 60".into(), "Now the other one.".into()],
        2 => {
            unplug.unplug("left");
            vec!["click 50 60".into(), "And the last one.".into()]
        }
        _ => vec!["done".into()],
    });
    let s = over(&several, model);
    s.brain.submit("pulsa los tres");
    s.ending();
    let requests = s.requests();
    assert!(requests[2].to_string().contains("Earlier image 1 of 1, oldest first, of screen 2"), "{}", requests[2]);
    assert!(requests[3].get("previous_response_id").is_none() && !requests[3].to_string().contains("Earlier"), "{}", requests[3]);
    s.brain.shutdown();
}

#[test]
fn a_click_on_a_monitor_that_was_just_unplugged_does_not_go_out() {
    let several = Several::three();
    let unplug = several.clone();
    let step = std::sync::atomic::AtomicUsize::new(0);
    let model = ScriptedModel::new(move |_| match step.fetch_add(1, Ordering::SeqCst) {
        0 => {
            unplug.unplug("right");
            vec!["screen 3".into(), "click 30 60".into()]
        }
        _ => vec!["done".into()],
    });
    let s = over(&several, model);
    s.brain.submit("pulsa a la derecha");
    s.ending();
    assert!(s.sent().is_empty(), "{:?}", s.sent());
    assert_eq!(s.logged("command_refused")[0]["reason"], "display_changed");
    s.brain.shutdown();
}

#[test]
fn a_screen_that_is_off_limits_is_never_sent_nor_typed_on() {
    let several = Several::three();
    several.hide("right");
    let s = over(&several, turns(&[&["open_app Calculator", "type 2+2"], &["finish stuck it is off limits"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 300.0));
    s.brain.submit("abre la calculadora y suma dos y dos");
    s.ending();
    assert!(s.sent().is_empty(), "{:?}", s.sent());
    let refused: Vec<_> = s.logged("command_refused").iter().map(|r| (r["name"].clone(), r["reason"].clone())).collect();
    assert_eq!(refused[0], ("open_app".into(), "hidden_screen".into()), "{refused:?}");
    let requests = s.requests();
    assert!(requests[1].to_string().contains("Calculator is on a screen you may not see, so you cannot work in it; tell the user"));
    let hidden = image_of(&several, "right");
    assert!(requests.iter().all(|r| !r.to_string().contains(&hidden)), "it was not sent");
    assert!(shown(&requests[0])[0].contains("The right one is off limits"), "{:?}", shown(&requests[0]));
    assert_eq!(
        shown(&requests[1]),
        ["calculatorapp is on the right screen, which is off limits. Current screen 2, 400 x 200 pixels: In front: calculatorapp, on \
a screen that is off limits."]
    );
    s.brain.shutdown();
}

#[test]
fn with_none_of_the_screens_it_may_see_it_says_so_and_looks_at_nothing() {
    let several = Several::three();
    for id in ["left", "main", "right"] {
        several.hide(id);
    }
    let s = over(&several, turns(&[&["click 10 10"]]));
    s.brain.submit("pulsa el botón");
    let end = s.ending();
    assert_eq!((end.kind, end.reason), (EventKind::Failed, Some(Rejection::NoScreen)));
    sleep_ms(200.0);
    assert!(s.requests().is_empty());
    assert_eq!(s.logged("task_started").len(), 1, "the same words do not start it again");
    s.brain.shutdown();
}

#[test]
fn spoken_words_say_on_which_screen_the_pointer_was() {
    let several = Several::three();
    *several.here.lock().unwrap() = "right".into();
    let s = over(&several, turns(&[&["answer vale"]]));
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(420.0, 40.0));
    let held = s.speak("pon un círculo aquí");
    until("the first request", || s.asked("pon un círculo aquí"));
    s.brain.end_live(held, None, None);
    s.ending();
    let texts = texts_of(&s.requests()[0]);
    let said = "pon un círculo aquí\n(The user's pointer while saying it: 30 60 on screen 3.)";
    assert!(texts.iter().any(|t| t.ends_with(said)), "{texts:?}");
    s.brain.shutdown();
}

#[test]
fn a_new_order_halfway_sees_every_screen_again() {
    let several = Several::three();
    let mut model = turns(&[&["screen 3", "click 30 60"], &["wait 3000", "click 40 60"], &["click 50 60"]]);
    model.line_ms = 5.0;
    let s = over(&several, model);
    s.brain.submit("dale a me gusta al vídeo");
    until("the second request", || s.requests().len() == 2);
    s.brain.submit("no, abre el correo de la izquierda");
    s.ending();
    let requests = s.requests();
    let texts = shown(&requests[2]);
    assert!(texts[0].starts_with("The user has 3 screens.") && texts[0].contains(" Commands act on screen 3. "), "{texts:?}");
    assert_eq!(images(&requests[2]).len(), 3);
    s.brain.shutdown();
}

#[test]
fn a_mark_is_drawn_on_the_screen_it_was_asked_for() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1", "circle 400 240 20", "done"]]));
    s.brain.submit("señala el botón");
    s.ending();
    let circle = crate::core::marks::Shape::Circle { center: Point::new(-200.0, 80.0), r: 10.0 };
    assert_eq!(s.drawn.last(), [circle]);
    s.brain.shutdown();
}

#[test]
fn an_answer_points_at_the_screen_it_talks_about() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3", "answer 30 60 El total son 40 euros"]]));
    s.brain.submit("¿cuánto es la factura?");
    let end = s.ending();
    assert_eq!((end.kind, end.point), (EventKind::Answered, Some(Point::new(420.0, 40.0))));
    s.brain.shutdown();
}

#[test]
fn a_step_of_the_user_that_opens_something_on_another_screen_goes_on_there() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1", "step 400 240 1 Abre", "wait_user 380 220 40 40"], &["step 30 60 2 Guarda"]]));
    *s.desktop.pointer.lock().unwrap() = Some(Point::new(-200.0, 80.0));
    s.brain.submit("enséñame a guardarlo");
    waiting(&s, 1);
    sleep_ms(60.0);
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    s.desktop.bring(40, 13, "editor", Rect::new(410.0, 10.0, 180.0, 200.0));
    // What the click did where it was, a moment later.
    sleep_ms(150.0);
    several.one("left").paint(0.2, 0.8, 90);
    s.ending();
    let requests = s.requests();
    assert_eq!(s.logged("step_shown")[0]["changed"], true);
    // Before it, what the screens are, if the end of the reply had not arrived yet when the wait began.
    let text = &shown(&requests[1])[0];
    assert!(text.ends_with("editor is on screen 3 (right). Current screen 3, 300 x 450 pixels: In front: editor."), "{text}");
    let step = crate::core::marks::Shape::Step { at: Point::new(420.0, 40.0), n: 2, text: Some("Guarda".into()) };
    assert_eq!(s.drawn.last(), [step]);
    s.brain.shutdown();
}

/// Where the system does not say where a click was (sway), what changes on the screen of the step tells that they took it.
#[test]
fn a_step_with_no_place_is_looked_for_on_the_screen_it_was_asked_from() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1", "pill 400 100 Elige una foto", "wait_user"]]));
    s.brain.submit("enséñame a elegir una foto");
    waiting(&s, 1);
    sleep_ms(100.0);
    assert!(s.brain.inner.user_input(Rejection::TakeoverClick, true));
    sleep_ms(50.0);
    several.one("left").paint(0.2, 0.8, 90);
    s.ending();
    assert_eq!(s.logged("user_waited")[0]["outcome"], "done");
    s.brain.shutdown();
}

/// Nobody can do it there any more: without looking, the order would wait for five minutes.
#[test]
fn a_step_on_a_monitor_that_is_unplugged_is_not_waited_for() {
    let steps: [&[&str]; 2] = [&["screen 1", "step 400 240 1 Abre", "wait_user 380 220 40 40"], &["step 30 60 1 Abre"]];
    for left in [2, 1] {
        let several = Several::three();
        if left == 1 {
            several.unplug("right");
        }
        let s = over(&several, turns(&steps));
        s.brain.submit("enséñame a guardarlo");
        waiting(&s, 1);
        several.unplug("left");
        s.ending();
        let next = &s.requests()[1];
        assert!(next.to_string().contains("wait_user: the screen of this step was unplugged"), "{next}");
        assert_eq!(images(next).len(), left);
        assert_eq!(s.logged("user_waited")[0]["outcome"], "unplugged");
        s.brain.shutdown();
    }
    // Another one that goes takes nothing away, also if only the one of the step is left.
    let several = Several::three();
    let s = over(&several, turns(&steps));
    s.brain.submit("enséñame a guardarlo");
    waiting(&s, 1);
    several.unplug("right");
    sleep_ms(700.0);
    several.unplug("main");
    sleep_ms(700.0);
    assert!(s.logged("user_waited").is_empty(), "{:?}", s.logged("user_waited"));
    s.brain.shutdown();
}

/// The same if it goes while the model is still telling the step, also if only one is left.
#[test]
fn a_step_on_a_monitor_that_has_just_gone_is_not_waited_for_either() {
    for left in [2, 1] {
        let several = Several::three();
        if left == 1 {
            several.unplug("right");
        }
        let mut model = turns(&[&["screen 1", "step 400 240 1 Abre", "wait_user 380 220 40 40"], &["step 30 60 1 Abre"]]);
        model.line_ms = 150.0;
        let s = over(&several, model);
        s.brain.submit("enséñame a guardarlo");
        until("dibujar el paso", || !s.drawn.last().is_empty());
        several.unplug("left");
        s.ending();
        assert_eq!(s.logged("user_waited")[0]["outcome"], "unplugged", "{left}");
        s.brain.shutdown();
    }
}

#[test]
fn a_part_asked_of_one_screen_is_not_cut_from_another() {
    // Only a big one can be shown closer than in its image.
    let big = |id: &str, x: f64| {
        let screen = OneScreen::new(id, Rect::new(x, 0.0, 1_200.0, 900.0), 2.0);
        let whole = Frame::from_capture(Bgra::filled(2_400, 1_800, 200, 200, 200), screen.monitor.rect, now_ms());
        *screen.image.lock().unwrap() = Some(Arc::new(whole));
        screen
    };
    let several = Several::with(vec![big("main", 0.0), big("right", 1_200.0)], "main");
    let mut model = turns(&[&["inspect 10 10 60 40"], &["inspect 10 10 60 40"]]);
    model.first_ms = 150.0;
    let s = over(&several, model);
    s.brain.submit("lee lo de arriba");
    until("the first request", || s.requests().len() == 1);
    s.desktop.bring(30, 12, "whatsapp", Rect::new(1_300.0, 0.0, 150.0, 150.0));
    s.ending();
    let requests = s.requests();
    let texts = shown(&requests[1]);
    assert_eq!((texts.len(), images(&requests[1]).len()), (1, 1), "{texts:?}");
    assert!(texts[0].ends_with(" In front: whatsapp. The part you asked for could not be shown."), "{texts:?}");
    // On its own screen, it is.
    assert_eq!(images(&requests[2]).len(), 2, "{:?}", shown(&requests[2]));
    s.brain.shutdown();
}

#[test]
fn a_scroll_is_only_compared_with_an_image_of_its_own_screen() {
    let several = Several::three();
    let s = over(&several, turns(&[&["scroll 100 50 down 5", "wait 3000"], &["scroll 30 60 down 5"]]));
    let desktop = s.desktop.clone();
    s.brain.submit("baja");
    until("the first scroll", || !s.logged("command_executed").is_empty());
    desktop.bring(30, 12, "whatsapp", Rect::new(420.0, 0.0, 150.0, 150.0));
    s.ending();
    let requests = s.requests();
    let end = " The screen did not change after your last scroll: you may be at the end of it.";
    // Both are grey: the same image, but of two screens.
    let texts = shown(&requests[1]);
    assert!(texts[0].starts_with("whatsapp is on screen 3 (right). ") && !texts[0].contains(end), "{texts:?}");
    assert!(shown(&requests[2])[0].ends_with(end), "{:?}", shown(&requests[2]));
    s.brain.shutdown();
}

/// Where the capsule comes out in the captures, it is one thing while the scroll is done and another one after it. Where it does not,
/// what changes there is the page.
#[test]
fn the_end_of_a_page_is_told_whatever_the_app_says_of_itself() {
    for is_captured in [true, false] {
        let several = Several::three();
        let mut model = turns(&[&["scroll 30 60 down 5"], &["wait 100"]]);
        model.first_ms = 200.0;
        let s = over(&several, model);
        s.drawn.captured.store(is_captured, Ordering::SeqCst);
        let (desktop, main) = (s.desktop.clone(), several.one("main"));
        let (closed, open) = (Rect::new(80.0, 0.0, 40.0, 25.0), Rect::new(20.0, 0.0, 160.0, 35.0));
        let say = |bounds: Rect| {
            desktop.capsule(bounds);
            main.shows(&[bounds]);
        };
        say(open);
        s.brain.submit("baja");
        until("the first request", || s.requests().len() == 1);
        say(closed);
        s.ending();
        let end = " The screen did not change after your last scroll: you may be at the end of it.";
        let requests = s.requests();
        assert_eq!(shown(&requests[1])[0].ends_with(end), is_captured, "{:?}", shown(&requests[1]));
        s.brain.shutdown();
    }
}

#[test]
fn going_from_screen_to_screen_without_doing_anything_is_told() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 1"], &["screen 3"], &["screen 1"], &["screen 3"], &["click 30 60"]]));
    s.brain.submit("busca el correo de Marta");
    assert_ne!(s.ending().kind, EventKind::Failed, "{:?}", s.kinds());
    let requests = s.requests();
    let told = "You have switched between apps or screens several times without doing anything in them.";
    assert!(!requests[3].to_string().contains(told) && requests[4].to_string().contains(told), "{}", requests[4]);
    s.brain.shutdown();
}

/// «Ábreme la calculadora en la pantalla de la derecha.»
#[test]
fn an_app_opens_on_the_screen_that_was_asked_for() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3", "open_app Calculator"], &["type 2+2"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
    s.brain.submit("ábreme la calculadora en la pantalla de la derecha");
    assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
    let right = several.one("right").monitor.rect;
    assert_eq!(*s.desktop.moved.lock().unwrap(), [(CALCULATOR_WINDOW, right)]);
    // It is where it had to be, so there is nothing to tell.
    assert_eq!(shown(&s.requests()[1]), ["Current screen 3, 300 x 450 pixels: In front: calculatorapp."]);
    assert_eq!(s.sent(), [InputAction::Text("2+2".into())]);
    assert_eq!(s.logged("command_executed")[0]["placed"], "moved");
    s.brain.shutdown();
}

#[test]
fn a_screen_it_had_to_see_first_is_still_the_one_for_the_app() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3"], &["open_app Calculator"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
    s.brain.submit("ábreme la calculadora en la pantalla de la derecha");
    s.ending();
    assert_eq!(s.desktop.moved.lock().unwrap().len(), 1);
    s.brain.shutdown();
}

#[test]
fn a_screen_it_chose_to_do_something_is_not_where_apps_open() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3", "click 30 60", "open_app Calculator"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
    s.brain.submit("dale a me gusta al vídeo y abre la calculadora");
    s.ending();
    assert!(s.desktop.moved.lock().unwrap().is_empty());
    // It goes on where the app opened, and the click on the other screen has to be seen too.
    let next = shown(&s.requests()[1]).remove(0);
    assert!(next.starts_with("calculatorapp is on screen 2 (middle). The user has 3 screens."), "{next}");
    assert!(next.contains(" Commands act on screen 2."), "{next}");
    s.brain.shutdown();
}

/// «Mira el total de la derecha y súmalo en la calculadora.» Only `open_app` right after `screen <n>` says where the app goes.
#[test]
fn a_screen_it_chose_to_look_at_is_not_where_apps_open() {
    let is_taken_there = |replies: &[&[&str]]| {
        let several = Several::three();
        let s = over(&several, turns(replies));
        *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
        // Nothing may be pressed there: it is a password manager.
        s.desktop.show(5, 9, Rect::new(400.0, 0.0, 200.0, 300.0));
        s.brain.submit("mira el total de la derecha y súmalo en la calculadora");
        s.ending();
        assert!(s.desktop.windows.lock().unwrap().iter().any(|w| w.id == CALCULATOR_WINDOW), "{replies:?}");
        s.brain.shutdown();
        let moved = s.desktop.moved.lock().unwrap().clone();
        !moved.is_empty()
    };
    let open: &[&str] = &["open_app Calculator"];
    assert!(!is_taken_there(&[&["screen 3", "inspect 0 0 100 100"], open]));
    assert!(!is_taken_there(&[&["screen 3", "note 40", "open_app Calculator"]]));
    assert!(!is_taken_there(&[&["screen 3", "box 10 10 50 50", "open_app Calculator"]]));
    assert!(!is_taken_there(&[&["screen 3", "click 30 60"], open]), "a click that was refused is not an app that opens");
    // What is part of opening it.
    assert!(is_taken_there(&[&["screen 3", "wait 20", "open_app Calculator"]]));
    assert!(is_taken_there(&[&["screen 3", "list_apps"], open]));
    assert!(is_taken_there(&[&["screen 3", "open_app Something Else"], open]));
}

#[test]
fn where_apps_open_is_read_at_the_start_of_each_order() {
    let several = Several::three();
    let open_on = Arc::new(Mutex::new(OpenOn::Usual));
    let read = open_on.clone();
    let model = ScriptedModel::new(|r| {
        let is_first = last_user(r).starts_with("Instruction");
        vec![if is_first { "open_app Calculator".into() } else { "done".into() }]
    });
    let s = over_tuned(&several, model, |o| {
        o.rules = Arc::new(move || Rules { seen: Seen::All, open_on: read.lock().unwrap().clone() });
    });
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
    s.next_task("abre la calculadora");
    assert!(s.desktop.moved.lock().unwrap().is_empty());
    // The user closes it, and changes the setting.
    s.desktop.windows.lock().unwrap().retain(|w| w.pid != CALCULATOR);
    *open_on.lock().unwrap() = OpenOn::Screen("left".into());
    s.next_task("abre la calculadora");
    let left = several.one("left").monitor.rect;
    assert_eq!(*s.desktop.moved.lock().unwrap(), [(CALCULATOR_WINDOW, left)]);
    let last = s.requests().pop().unwrap();
    assert_eq!(
        shown(&last),
        ["calculatorapp is on screen 1 (left). Current screen 1, 800 x 480 pixels: In front: calculatorapp."]
    );
    s.brain.shutdown();
}

/// The window that asks which profile to use, a click there, and the browser opens where it always does.
#[test]
fn a_window_that_comes_up_between_two_requests_goes_there_too() {
    let several = Several::three();
    let desktop: Arc<std::sync::OnceLock<Arc<FakeDesktop>>> = Arc::default();
    let (opens, next) = (desktop.clone(), std::sync::atomic::AtomicUsize::new(0));
    let model = ScriptedModel::new(move |_| match next.fetch_add(1, Ordering::SeqCst) {
        0 => vec!["screen 3".into(), "open_app Calculator".into()],
        1 => {
            let main = Rect::new(0.0, 0.0, 200.0, 150.0);
            opens.get().unwrap().bring(31, CALCULATOR, "calculatorapp", main);
            vec!["click 30 60".into()]
        }
        _ => vec!["done".into()],
    });
    let s = over(&several, model);
    let _ = desktop.set(s.desktop.clone());
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 150.0));
    s.brain.submit("ábreme la calculadora en la pantalla de la derecha");
    s.ending();
    let right = several.one("right").monitor.rect;
    assert_eq!(*s.desktop.moved.lock().unwrap(), [(31, right)]);
    assert_eq!(shown(&s.requests()[2]), ["Current screen 3, 300 x 450 pixels: In front: calculatorapp."]);
    assert_eq!(s.logged("window_placed")[0]["how"], "moved");
    s.brain.shutdown();
}

/// The app takes a moment to listen, and the user goes on talking: «…y suma dos y dos».
#[test]
fn an_app_gets_to_its_screen_even_if_there_are_new_words_on_the_way() {
    let several = Several::three();
    let s = over(&several, turns(&[&["screen 3", "open_app Calculator"], &["wait 100"]]));
    *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(0.0, 0.0, 200.0, 150.0));
    s.desktop.deaf_for.store(6, Ordering::SeqCst);
    s.brain.submit("ábreme la calculadora en la pantalla de la derecha");
    until("it is asked to move", || !s.desktop.moved.lock().unwrap().is_empty());
    s.brain.submit("y suma dos y dos");
    s.ending();
    let (window, right) = (s.desktop.bounds_of(CALCULATOR_WINDOW), several.one("right").monitor.rect);
    assert!(right.contains(Point::new(window.x, window.y)), "{window:?}");
    assert!(shown(&s.requests()[1])[0].ends_with(" In front: calculatorapp, on screen 3."), "{:?}", shown(&s.requests()[1]));
    s.brain.shutdown();
}

#[test]
fn every_screen_that_goes_out_is_checked_first() {
    let several = Several::three();
    let s = over_tuned(&several, turns(&[&["screen 3", "click 30 60"]]), battery_gate);
    s.brain.submit("pulsa a la derecha");
    s.ending();
    let checked = s.desktop.screen_checks.lock().unwrap().clone();
    let place = |id: &str| several.one(id).monitor.rect;
    // All of them before the first request, and then the one it works on.
    assert_eq!(checked[..4], [place("left"), place("main"), place("right"), place("right")]);
    s.brain.shutdown();
}

#[test]
fn with_one_screen_a_line_that_chooses_one_is_only_prose() {
    let s = session(
        |r| if last_user(r).starts_with("Instruction") { vec!["screen 1".into(), "click 100 50".into()] } else { vec!["done".into()] },
        Arc::new(Lessons::in_memory()),
    );
    s.brain.submit("pulsa el botón");
    assert_eq!(s.ending().kind, EventKind::Finished);
    assert_eq!(s.sent(), [InputAction::Click(Point::new(100.0, 50.0), 1)]);
    assert_eq!(s.logged("line_rejected")[0]["reason"], NOT_A_COMMAND);
    let requests = s.requests();
    assert!(requests[1].get("previous_response_id").is_none(), "prose ends the chain, as always");
    assert_eq!(shown(&requests[0]), ["Current screen, 400 x 200 pixels: In front: notepad."]);
    s.brain.shutdown();
}

/// It can be one that is not plugged in, or a mistake that lets the app see it.
#[test]
fn a_screen_left_out_by_a_name_that_none_has_is_told() {
    for (written, told) in [("all, -left, -BANK", Some(json!(["BANK"]))), ("all, -left", None), ("left", None), ("all", None)] {
        let several = Several::three();
        let s = over_tuned(&several, turns(&[]), |o| {
            o.rules = Arc::new(move || Rules { seen: Seen::parse(written), ..Rules::default() });
        });
        s.brain.submit("mira la pantalla");
        s.ending();
        assert_eq!(s.logged("screens_unknown").first().map(|l| l["names"].clone()), told, "{written}");
        s.brain.shutdown();
    }
}

/// A copy of all the screens has the one that is off limits too, and once pasted the model sees it.
#[test]
fn the_keys_that_copy_a_screen_are_not_pressed_with_one_off_limits() {
    for (hidden, key, is_sent) in [
        (true, "printscreen", false),
        (true, "win+printscreen", false),
        // Only the window in front, but the desktop of Windows is one too, and it goes over all the screens.
        (true, "alt+printscreen", false),
        // The user chooses what, on any screen.
        (true, "win+shift+s", false),
        (true, "ctrl+3", true),
        (false, "printscreen", true),
        (false, "win+shift+s", true),
    ] {
        let several = Several::three();
        if hidden {
            several.hide("right");
        }
        let s = over(&several, turns(&[&[&format!("key {key}")]]));
        s.brain.submit("haz una captura de pantalla");
        s.ending();
        let sent = s.sent();
        assert_eq!(sent.contains(&InputAction::Key(KeyChord::parse(key).unwrap())), is_sent, "{key}, one off limits: {hidden}: {sent:?}");
        if !is_sent {
            assert!(s.asked("it can copy a screen that you may not see"), "{key}");
        }
        s.brain.shutdown();
    }
}

/// The user puts a screen off limits, at once or halfway with the app on hold, while what was done on it waits to be learned.
#[test]
fn what_was_clicked_on_a_screen_now_off_limits_does_not_go_out_to_be_learned() {
    // Also by the name that people know it by.
    for (is_cut, left_out, written, goes) in
        [(false, "left", "-left", 0), (true, "left", "-left", 0), (false, "left", "-monitor-left", 0), (false, "right", "-monitor-right", 3)]
    {
        let several = Several::three();
        let mut turns_of = vec![&["screen 1", "click 400 240"][..], &["screen 1", "click 300 200"], &["screen 1", "click 200 100"]];
        if is_cut {
            turns_of.push(&["wait 5000"]);
        }
        let mut model = turns(&turns_of);
        model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
        let seen = Arc::new(Mutex::new(Seen::All));
        let now = seen.clone();
        let s = over_tuned(&several, model, |o| {
            o.reflect_quiet_ms = 600.0;
            o.rules = Arc::new(move || Rules { seen: now.lock().unwrap().clone(), ..Rules::default() });
        });
        s.brain.submit("mira mi banco en la izquierda");
        if is_cut {
            until("it is at work", || s.model.requests.lock().unwrap().len() == 4);
            sleep_ms(100.0);
            s.brain.stop_task(Rejection::AppPaused, true, None);
        }
        s.ending();
        assert!(s.model.reflections.lock().unwrap().is_empty(), "nothing has gone out yet");
        *seen.lock().unwrap() = Seen::parse(&format!("all, {written}"));
        several.hide(left_out);
        until("the reflection", || !s.model.reflections.lock().unwrap().is_empty());
        let sent = s.model.reflections.lock().unwrap()[0].clone();
        let captions: Vec<&str> = sent.images.iter().map(|(caption, _)| caption.as_str()).collect();
        assert_eq!(captions.len(), goes, "{written}: {captions:?}");
        assert_eq!(sent.input.contains("What its clicks hit"), goes > 0, "{}", sent.input);
        s.brain.shutdown();
    }
}

/// The request to learn is made on hold and waits there; the user leaves the screen out meanwhile, and goes on.
#[test]
fn a_request_that_waits_on_hold_does_not_take_the_screen_left_out() {
    let several = Several::three();
    let mut model = turns(&[&["screen 1", "click 400 240"], &["screen 1", "click 300 200"], &["screen 1", "click 200 100"]]);
    model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
    let model = Arc::new(model);
    let switch = crate::live::switch::Switch::new(model.clone());
    let seen = Arc::new(Mutex::new(Seen::All));
    let now = seen.clone();
    let mut options = BrainOptions::new(Os::Windows);
    options.reflect_quiet_ms = 300.0;
    options.rules = Arc::new(move || Rules { seen: now.lock().unwrap().clone(), ..Rules::default() });
    let events = Arc::new(Mutex::new(Vec::<Event>::new()));
    let (sink, holder) = (events.clone(), switch.clone());
    let brain = Brain::new(
        options,
        switch.clone(),
        several.clone(),
        Arc::new(FakeDesktop::notepad(7)),
        Arc::new(Recorder::default()),
        Arc::new(Gate::new()),
        Arc::new(Lessons::in_memory()),
        Arc::new(Memory::in_memory(Os::Windows)),
        crate::core::marks::Board::new(),
        Log::none(),
        move |e| {
            // From here: with a busy computer, this thread could look at the end when it has already been learned from.
            if e.kind.is_terminal() {
                holder.hold(true);
            }
            sink.lock().unwrap().push(e);
        },
    );
    brain.start();
    brain.submit("mira mi banco en la izquierda");
    until("the end", || events.lock().unwrap().iter().any(|e| e.kind.is_terminal()));
    until("it is being learned from, on hold", || brain.reflection_state().1);
    sleep_ms(200.0);
    assert!(model.reflections.lock().unwrap().is_empty());
    *seen.lock().unwrap() = Seen::All.with("left", false);
    several.hide("left");
    switch.hold(false);
    until("the reflection", || !model.reflections.lock().unwrap().is_empty());
    let captions: Vec<String> = model.reflections.lock().unwrap()[0].images.iter().map(|(c, _)| c.clone()).collect();
    brain.shutdown();
    assert!(captions.is_empty(), "images of the screen left out went out: {captions:?}");
}

/// The pause comes, and goes, at each of the moments in which the task looks at the screen.
#[test]
fn a_task_stopped_while_it_prepares_a_request_does_nothing_else() {
    use crate::core::screen::{Frame, FrameSource};
    type Hook = Box<dyn Fn() + Send + Sync>;
    struct Cut { inner: Frames, calls: std::sync::atomic::AtomicUsize, at: usize, hook: Mutex<Option<Hook>> }
    impl Cut {
        fn look(&self) {
            if self.hook.try_lock().is_ok_and(|h| h.is_some()) && self.calls.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
                let hook = self.hook.lock().unwrap().take().unwrap();
                hook();
            }
        }
    }
    impl FrameSource for Cut {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.look();
            self.inner.latest()
        }
        fn checked_at(&self) -> f64 {
            self.inner.checked_at()
        }
    }
    let mut late = vec![];
    for at in 1..=10 {
        let cut = Arc::new(Cut { inner: Frames::grey(), calls: Default::default(), at, hook: Mutex::new(None) });
        let (lessons, memory) = (Arc::new(Lessons::in_memory()), Arc::new(Memory::in_memory(Os::Windows)));
        let s = Arc::new(session_over(turns(&[&["click 100 50"], &["click 120 60"], &["click 130 70"]]), lessons, memory, |_| {}, Some(cut.clone())));
        let before = Arc::new(Mutex::new(None));
        let (weak, noted) = (Arc::downgrade(&s), before.clone());
        *cut.hook.lock().unwrap() = Some(Box::new(move || {
            let Some(s) = weak.upgrade() else { return };
            // From another thread: whoever looks can have the lock.
            let (done, wait) = std::sync::mpsc::channel();
            let noted = noted.clone();
            std::thread::spawn(move || {
                s.brain.stop_task(Rejection::AppPaused, true, None);
                *noted.lock().unwrap() = Some((s.model.requests.lock().unwrap().len(), s.recorder.0.lock().unwrap().len()));
                let _ = done.send(());
            });
            let _ = wait.recv_timeout(std::time::Duration::from_millis(150));
        }));
        s.brain.submit("pulsa");
        s.ending();
        sleep_ms(300.0);
        let after = (s.model.requests.lock().unwrap().len(), s.recorder.0.lock().unwrap().len());
        late.push((at, *before.lock().unwrap(), after));
        s.brain.shutdown();
    }
    assert!(late.iter().all(|(_, b, a)| b.is_none_or(|b| b.1 == a.1)), "input after the stop: {late:?}");
    assert!(late.iter().all(|(_, b, a)| b.is_none_or(|b| b.0 == a.0)), "requests after the stop: {late:?}");
}

/// The stop can come when the request is ready and is on its way out: connecting takes its time.
#[test]
fn a_request_that_has_not_gone_out_when_the_task_is_stopped_stays_here() {
    let mut model = turns(&[&["click 100 50"], &["done"]]);
    model.send_ms = 200.0;
    let s = session_on(model, Arc::new(Lessons::in_memory()));
    s.brain.submit("pulsa");
    until("the request", || s.kinds().contains(&EventKind::Request));
    s.brain.stop_task(Rejection::AppPaused, true, None);
    assert_eq!(s.ending().kind, EventKind::Stopped);
    sleep_ms(400.0);
    assert!(s.model.requests.lock().unwrap().is_empty());
    assert!(s.recorder.0.lock().unwrap().is_empty());
    s.brain.shutdown();
}

/// They go round something on a monitor that the app may not see: the model cannot be told of it, so there is nothing new to ask.
#[test]
fn what_is_gone_round_where_the_app_may_not_look_is_nothing_new() {
    for is_hidden in [true, false] {
        let several = Several::three();
        if is_hidden {
            several.hide("right");
        }
        let s = over(&several, turns(&[&["wait 3000", "answer that"], &["answer that"]]));
        *s.desktop.pointer.lock().unwrap() = Some(Point::new(500.0, 100.0));
        let held = s.speak("what is this");
        until("the first request", || s.asked("what is this"));
        for i in 0..=50 {
            let a = f64::from(i) / 50.0 * std::f64::consts::TAU;
            *s.desktop.pointer.lock().unwrap() = Some(Point::new(500.0 + 60.0 * a.cos(), 100.0 + 30.0 * a.sin()));
            sleep_ms(14.0);
        }
        s.brain.end_live(held, None, None);
        if is_hidden {
            sleep_ms(400.0);
        } else {
            until("another request", || s.requests().len() == 2);
        }
        let (asked, is_told) = (s.requests().len(), s.told().iter().any(|t| t.contains("went round")));
        s.brain.shutdown();
        assert_eq!((asked, is_told), if is_hidden { (1, false) } else { (2, true) });
    }
}

/// Told that it is done, the user goes to a window of theirs on another monitor. What the check says there, and the monitors that
/// it looks at.
fn checked_from_another_monitor(is_deaf: bool, found: &'static [&'static str]) -> (Session, Arc<Mutex<Vec<Rect>>>) {
    let several = Several::three();
    for screen in several.all.lock().unwrap().iter() {
        screen.is_timed.store(true, Ordering::SeqCst);
    }
    let looked: Arc<Mutex<Vec<Rect>>> = Arc::default();
    let (seen, is_first) = (looked.clone(), AtomicBool::new(true));
    let mut model = ScriptedModel::new(move |r| {
        if is_first.swap(false, Ordering::SeqCst) {
            return vec!["click 100 50".into(), "done".into()];
        }
        let mut seen = seen.lock().unwrap();
        seen.push(r.frame.geometry.display);
        if seen.len() == 1 { found.iter().map(|l| l.to_string()).collect() } else { vec!["done".into()] }
    });
    model.line_ms = 5.0;
    let s = over(&several, model);
    s.desktop.is_deaf.store(is_deaf, Ordering::SeqCst);
    s.brain.submit("pulsa el botón");
    until("the click", || !s.sent().is_empty());
    several.one("main").paint(0.5, 1.0, 60);
    until("told", || s.kinds().contains(&EventKind::Told));
    if !is_deaf {
        s.brain.user_input(Rejection::TakeoverClick, true);
    }
    s.desktop.bring(77, 12, "chat", Rect::new(-400.0, -40.0, 400.0, 240.0));
    *several.here.lock().unwrap() = "left".into();
    (s, looked)
}

#[test]
fn the_check_stays_on_the_monitor_of_the_task() {
    for (is_deaf, found) in [(true, &["done"]), (false, &["done"]), (true, &["wait 100"]), (false, &["wait 100"])] {
        let (s, looked) = checked_from_another_monitor(is_deaf, found);
        assert_eq!(s.ending().kind, EventKind::Finished, "{is_deaf} {found:?}: {:?}", s.kinds());
        let looks = if found[0] == "done" { 1 } else { 2 };
        assert_eq!(*looked.lock().unwrap(), vec![DISPLAY; looks], "{is_deaf} {found:?}");
        s.brain.shutdown();
    }
}

/// Where nobody knows the name of what is clicked, the check gets the image from before, with the number of its monitor. The last one
/// of the task can be of another monitor, and then it shows nothing of that.
#[test]
fn the_image_from_before_is_of_the_monitor_that_was_clicked() {
    // On the left it is the image of its own request that is needed; in front, the task starts and ends there.
    let on_the_left: &[&str] = &["screen 1", "click 400 240", "done"];
    let in_front: &[&str] = &["screen 2", "click 100 50", "done"];
    let ends_elsewhere: &[&str] = &["screen 1", "click 400 240", "screen 2", "done"];
    for (lines, clicked, number) in [(on_the_left, "left", Some(1)), (in_front, "main", Some(2)), (ends_elsewhere, "left", None)] {
        let several = Several::three();
        for screen in several.all.lock().unwrap().iter() {
            screen.is_timed.store(true, Ordering::SeqCst);
        }
        let before = image_of(&several, clicked);
        let mut model = turns(&[lines]);
        model.line_ms = 5.0;
        let s = over(&several, model);
        s.brain.submit("pulsa el botón");
        until("the click", || !s.sent().is_empty());
        several.one(clicked).paint(0.5, 1.0, 60);
        s.ending();
        let check = s.requests()[1].to_string();
        assert_eq!(check.contains("The last earlier screen shows how it was before."), number.is_some(), "{lines:?}");
        assert_eq!(check.contains(&before), number.is_some(), "{lines:?}");
        if let Some(number) = number {
            let (_, last) = check.rsplit_once("oldest first, of screen ").unwrap();
            assert!(last.starts_with(&number.to_string()), "{lines:?}");
        }
        s.brain.shutdown();
    }
}

/// It did something on two monitors, so its check sees all of them: but not once the user has gone to one.
#[test]
fn the_check_of_several_monitors_does_not_show_where_the_user_went() {
    for has_gone in [false, true] {
        let several = Several::three();
        for screen in several.all.lock().unwrap().iter() {
            screen.is_timed.store(true, Ordering::SeqCst);
        }
        let mut model = turns(&[&["screen 1", "click 400 240", "screen 2", "click 100 50", "done"]]);
        model.line_ms = 5.0;
        let s = over(&several, model);
        // Nobody would tell that they do anything: all that shows is that another window is in front.
        s.desktop.is_deaf.store(has_gone, Ordering::SeqCst);
        s.brain.submit("pulsa los dos botones");
        until("the clicks", || s.sent().len() == 2);
        several.one("main").paint(0.5, 1.0, 60);
        until("told", || s.kinds().contains(&EventKind::Told));
        if has_gone {
            s.desktop.bring(77, 12, "mail", several.one("right").monitor.rect);
        }
        several.one("right").paint(0.0, 1.0, 5);
        assert_eq!(s.ending().kind, EventKind::Finished, "{:?}", s.kinds());
        let requests = s.requests();
        assert_eq!(requests.len(), 2, "the order and its check");
        let of = |id: &str| images(&requests[1]).contains(&image_of(&several, id));
        assert_eq!((of("main"), of("right")), (true, !has_gone), "{has_gone}: {:?}", shown(&requests[1]));
        s.brain.shutdown();
    }
}

#[test]
fn the_check_does_nothing_on_the_monitor_of_the_user() {
    for is_deaf in [true, false] {
        let (s, _) = checked_from_another_monitor(is_deaf, &["click 300 200", "key enter", "done"]);
        assert_eq!(s.ending().kind, EventKind::FinishedUnverified, "{is_deaf}: {:?}", s.kinds());
        assert_eq!(s.sent().len(), 1, "{is_deaf}: {:?}", s.sent());
        s.brain.shutdown();
    }
}

/// A window that comes up late goes to the monitor that the user asked for, and it gets the keyboard. Not if they have been told
/// that it is done and are at something else.
#[test]
fn a_late_window_is_not_put_in_front_of_the_user() {
    for is_there in [true, false] {
        let several = Several::three();
        for screen in several.all.lock().unwrap().iter() {
            screen.is_timed.store(true, Ordering::SeqCst);
        }
        let mut model = turns(&[&["screen 3", "open_app Calculator"], &["click 30 60", "done"], &["wait 300"]]);
        model.line_ms = 5.0;
        let s = over(&several, model);
        *s.desktop.opens_at.lock().unwrap() = Some(Rect::new(400.0, 0.0, 200.0, 150.0));
        s.brain.submit("ábreme la calculadora en la pantalla de la derecha y púlsale el botón");
        until("the click", || !s.sent().is_empty());
        several.one("right").paint(0.5, 1.0, 60);
        until("told", || s.kinds().contains(&EventKind::Told));
        if is_there {
            s.brain.user_input(Rejection::TakeoverMove, true);
        }
        s.desktop.bring(31, CALCULATOR, "calculatorapp", Rect::new(0.0, 0.0, 200.0, 150.0));
        s.ending();
        let right = several.one("right").monitor.rect;
        let moved: &[(u64, Rect)] = if is_there { &[] } else { &[(31, right)] };
        assert_eq!(*s.desktop.moved.lock().unwrap(), moved, "{is_there}");
        s.brain.shutdown();
    }
}
