//! The whole app driving a made-up phone, without a Mac, a simulator or the real model.
#![cfg(unix)]

#[path = "phone/fake.rs"]
mod fake;
#[path = "phone/picture.rs"]
mod picture;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use fake::{Fake, HOME, Item, NOTES, SECRET, colour};
use picture::{Picture, is_alike};

/// What the made-up phone answers, asked without the app.
struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| line.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, value)| value))
    }
}

/// One connection with it, for several questions.
struct Line {
    stream: TcpStream,
    token: String,
}

impl Line {
    fn with(fake: &Fake) -> Line {
        let stream = TcpStream::connect(("127.0.0.1", fake.port())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Line { stream, token: fake.token().into() }
    }

    fn known(&self) -> String {
        format!("Authorization: Bearer {}\r\n", self.token)
    }

    fn send(&mut self, method: &str, path: &str, headers: &str, body: &str) {
        let length = body.len();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: phone\r\n{headers}Content-Length: {length}\r\n\r\n{body}");
        self.stream.write_all(request.as_bytes()).unwrap();
    }

    fn say(&mut self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
        self.send(method, path, headers, body);
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut one = [0];
            self.stream.read_exact(&mut one).unwrap();
            head.push(one[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let mut answer = Answer { status: head[9..12].parse().unwrap(), head, body: Vec::new() };
        let length = answer.header("Content-Length").map_or(0, |n| n.parse().unwrap());
        answer.body = vec![0; length];
        self.stream.read_exact(&mut answer.body).unwrap();
        answer
    }

    fn ask(&mut self, path: &str) -> Answer {
        self.say("GET", path, &self.known(), "")
    }

    /// What a touch there would reach.
    fn under(&mut self, x: f64, y: f64) -> Value {
        self.ask(&format!("/v1/at?x={x}&y={y}")).json()["lineage"][0].clone()
    }

    /// What can be touched and has this in its name.
    fn names(&mut self, part: &str) -> Vec<String> {
        let found = self.ask(&format!("/v1/controls?name={part}")).json();
        found["controls"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap().to_string()).collect()
    }

    fn order(&mut self, path: &str, body: Value) -> Answer {
        self.say("POST", path, &self.known(), &body.to_string())
    }

    fn tap(&mut self, x: f64, y: f64, on: &Value) -> Answer {
        self.order("/v1/touch", json!({"fingers": [[[x, y, 0], [x, y, 20]]], "on": on}))
    }
}

mod the_made_up_phone {
    use super::*;

    /// Notes, with a field for a name, one for a password and a button.
    fn form() -> Arc<Fake> {
        let fake = Fake::start();
        let mut phone = fake.phone();
        phone.open(NOTES);
        phone.show(vec![
            Item::field("Name", [16.0, 120.0, 370.0, 44.0]),
            Item::password("Password", [16.0, 180.0, 370.0, 44.0]),
            Item::button("Done", [300.0, 60.0, 80.0, 44.0]),
        ]);
        drop(phone);
        fake
    }

    #[test]
    fn it_only_answers_to_its_token_and_never_to_a_page() {
        let fake = Fake::start();
        let status = |headers: &str| Line::with(&fake).say("GET", "/v1/state", headers, "").status;
        let known = format!("Authorization: Bearer {}\r\n", fake.token());
        assert_eq!(status(&known), 200);
        assert_eq!(status(""), 401);
        assert_eq!(status("Authorization: Bearer something else\r\n"), 401);
        assert_eq!(status(&format!("{known}Origin: http://example.com\r\n")), 403);
        assert_eq!(fake.asked("/v1/state"), 1, "whoever is not let in asks nothing");
    }

    #[test]
    fn what_it_cannot_read_changes_nothing() {
        let fake = form();
        let mut line = Line::with(&fake);
        let mut refused = |path: &str, body: Value| (line.order(path, body.clone()).status, body);
        for body in [
            json!({"fingers": []}),
            json!({"fingers": [[]]}),
            json!({"fingers": [[[1, 1, 0]]]}),
            json!({"fingers": [[[1, 1, 20], [1, 1, 0]]]}),
            json!({"fingers": [[[1, 1, 0], [1, 1, 10_001]]]}),
            json!({"fingers": [[[1, 1, 0], [1, 1, 20]]], "onn": null}),
            json!({"fingers": [[[1, 1, 0], [1, 1, 20]]], "on": {"id": "1.1"}}),
            json!([]),
        ] {
            assert_eq!(refused("/v1/touch", body.clone()), (400, body));
        }
        for (path, body, status) in [
            ("/v1/type", json!({"text": ""}), 400),
            ("/v1/type", json!({"text": "a".repeat(201)}), 400),
            ("/v1/key", json!({"key": "hyper"}), 422),
            ("/v1/key", json!({"key": "a", "modifiers": ["fn"]}), 422),
            ("/v1/button", json!({"button": "power"}), 400),
            ("/v1/open", json!({"id": "com.example.nothing"}), 404),
            ("/v1/what", json!({}), 404),
        ] {
            assert_eq!(refused(path, body.clone()), (status, body));
        }
        assert!(fake.done().is_empty());
        assert_eq!(Line::with(&fake).ask("/v1/at?x=1").status, 400);
        assert_eq!(Line::with(&fake).ask("/v1/what").status, 404);
    }

    #[test]
    fn a_touch_and_some_text_change_its_world() {
        let fake = form();
        fake.phone().when_touched("Done", |phone| phone.notice("Saved", &["OK"]));
        let mut line = Line::with(&fake);
        let there = line.under(100.0, 140.0);
        assert_eq!((&there["role"], &there["label"]), (&json!("Edit"), &json!("Name")));
        assert_eq!(line.order("/v1/type", json!({"text": "Buy"})).status, 409, "nothing has the keyboard yet");
        assert_eq!(line.tap(100.0, 140.0, &there).status, 200);
        assert_eq!(line.ask("/v1/state").json()["focus"]["label"], "Name");
        assert_eq!(line.order("/v1/type", json!({"text": "Buy milk", "into": there})).status, 200);
        assert_eq!(line.ask(&format!("/v1/value?id={}", there["id"].as_str().unwrap())).json()["value"], "Buy milk");
        assert_eq!(line.tap(340.0, 80.0, &there).json()["error"], "moved", "it is not what is there");
        assert_eq!(line.tap(340.0, 80.0, &Value::Null).status, 200);
        assert_eq!(line.ask("/v1/state").json()["app"]["id"], HOME, "a notice is of the system");
        assert_eq!(line.names("o"), ["OK"], "what is under a notice cannot be touched");
        assert_eq!(fake.phone().item("Name").value, "Buy milk");
        assert_eq!(fake.done(), ["tap Name", "type Buy milk", "tap Done"]);
    }

    #[test]
    fn what_is_drawn_again_is_still_the_same_and_what_moves_is_not() {
        let fake = form();
        let mut line = Line::with(&fake);
        let there = line.under(340.0, 80.0);
        fake.phone().redraw("Done");
        assert_ne!(line.under(340.0, 80.0)["id"], there["id"]);
        assert_eq!(line.tap(340.0, 80.0, &there).status, 200);
        fake.phone().before_the_next_order(|phone| {
            phone.redraw("Done");
            phone.item_mut("Done").frame[0] -= 10.0;
        });
        assert_eq!(line.tap(340.0, 80.0, &there).status, 409);
    }

    #[test]
    fn a_password_is_neither_written_nor_read_nor_shown() {
        let fake = form();
        {
            let mut phone = fake.phone();
            phone.item_mut("Password").value = "1234".into();
            phone.keyboard_to("Password");
        }
        let mut line = Line::with(&fake);
        let field = line.ask("/v1/state").json()["focus"].clone();
        assert_eq!(field["secure"], true);
        assert_eq!(line.order("/v1/type", json!({"text": "a", "into": field})).json()["error"], "secure_field");
        assert_eq!(line.order("/v1/key", json!({"key": "a"})).json()["error"], "secure_field");
        assert_eq!(line.ask(&format!("/v1/value?id={}", field["id"].as_str().unwrap())).json()["error"], "secure_field");
        let key = line.tap(200.0, 700.0, &Value::Null);
        assert_eq!((key.status, &key.json()["error"]), (403, &json!("secure_field")), "nor with the keys on the screen");
        // The letters are in its picture: covering them is for the app.
        let shot = line.ask("/v1/screen");
        assert_eq!(shot.header("X-Cover"), Some("16,180,370,44;0,568,402,306"));
        let picture = Picture::read(&shot.body);
        let letters = |colours: &[[u8; 3]]| colours.iter().filter(|c| is_alike(**c, SECRET)).count();
        assert!(letters(&picture.part([16.0, 180.0, 370.0, 44.0])) > 0);
        assert_eq!(letters(&picture.part([16.0, 180.0, 370.0, 44.0])), letters(picture.all()));
        assert_eq!(line.tap(340.0, 80.0, &Value::Null).status, 200, "the rest can be touched");
        fake.phone().hide_keyboard();
        assert_eq!(line.ask("/v1/screen").header("X-Cover"), None);
    }

    #[test]
    fn locked_it_only_says_so() {
        let fake = form();
        fake.phone().is_locked = true;
        let mut line = Line::with(&fake);
        let state = line.ask("/v1/state").json();
        assert_eq!((&state["locked"], &state["app"]["id"], &state["focus"]), (&json!(true), &json!(HOME), &Value::Null));
        for path in ["/v1/screen", "/v1/at?x=1&y=1", "/v1/controls"] {
            assert_eq!(line.ask(path).status, 423, "{path}");
        }
        assert_eq!(line.tap(340.0, 80.0, &Value::Null).status, 423);
        assert_eq!(line.order("/v1/button", json!({"button": "home"})).status, 423);
        assert_eq!(line.order("/v1/open", json!({"id": NOTES})).status, 423);
    }

    #[test]
    fn one_gesture_at_a_time_and_none_for_who_has_gone() {
        let fake = form();
        let slow = json!({"fingers": [[[340, 80, 0], [340, 80, 300]]]});
        std::thread::scope(|scope| {
            scope.spawn(|| assert_eq!(Line::with(&fake).order("/v1/touch", slow.clone()).status, 200));
            assert!(fake.wait_for_orders(1));
            // This one leaves before its turn.
            let mut gone = Line::with(&fake);
            gone.send("POST", "/v1/touch", &gone.known(), &slow.to_string());
            assert!(fake.wait_for_orders(2));
            drop(gone);
            assert_eq!(Line::with(&fake).order("/v1/button", json!({"button": "home"})).status, 200);
        });
        let orders = fake.orders();
        assert_eq!(orders.iter().map(|o| o.status).collect::<Vec<_>>(), [Some(200), Some(504), Some(200)]);
        assert!(orders[1].began.is_none());
        assert!(orders[2].began >= orders[0].ended);
        assert_eq!(fake.done(), ["tap Done", "home"]);
    }

    #[test]
    fn an_app_that_is_in_no_list_opens_all_the_same() {
        let fake = Fake::start();
        fake.phone().install_untold("com.example.diary", "Diary");
        let mut line = Line::with(&fake);
        let apps = line.ask("/v1/apps").json()["apps"].as_array().unwrap().clone();
        assert!(apps.contains(&json!({"id": NOTES, "name": "Notes"})));
        assert!(apps.iter().all(|a| a["name"] != "Diary"));
        assert_eq!(line.order("/v1/open", json!({"id": "com.example.diary"})).status, 200);
        assert!(fake.wait_for(|phone| phone.app().name == "Diary"));
    }

    #[test]
    fn it_tells_one_gesture_from_another() {
        let fake = Fake::start();
        let mut phone = fake.phone();
        phone.open(NOTES);
        let row = |n: usize| Item::new("ListItem", &format!("Row {n}"), [0.0, 100.0 + 60.0 * n as f64, 402.0, 60.0]).within("Rows");
        phone.show([Item::list("Rows", [0.0, 100.0, 402.0, 400.0], 1200.0)].into_iter().chain((0..20).map(row)).collect());
        phone.when_dropped("Row 1", |phone, at| phone.notice(&format!("{at:?}"), &["OK"]));
        drop(phone);
        let mut line = Line::with(&fake);
        let mut does = |fingers: Value| assert_eq!(line.order("/v1/touch", json!({"fingers": fingers})).status, 200);
        let tap = |at: f64| json!([[200, 130, at], [200, 130, at + 40.0]]);
        does(json!([tap(0.0)]));
        does(json!([tap(0.0), tap(120.0)]));
        does(json!([[[200, 130, 0], [200, 130, 700]]]));
        does(json!([[[200, 400, 0], [200, 250, 200], [200, 250, 300]]]));
        assert_eq!(fake.phone().item("Rows").offset, 150.0);
        assert_eq!(fake.phone().item("Row 3").frame[1], 130.0);
        // It goes on by itself if the finger does not stop, and it ends where there is no more.
        does(json!([[[200, 400, 0], [200, 200, 200]]]));
        assert!(fake.wait_for(|phone| phone.item("Rows").offset == 450.0));
        does(json!([[[200, 400, 0], [200, -400, 200]]]));
        assert_eq!(fake.phone().item("Rows").offset, 800.0);
        fake.phone().scroll("Rows", -800.0);
        does(json!([[[200, 190, 0], [200, 190, 650], [200, 390, 1000], [200, 390, 1100]]]));
        assert_eq!(fake.phone().over[0].label, "[200.0, 390.0]");
        let names = ["tap Row 0", "double Row 0", "hold Row 0", "swipe Row 5", "swipe Row 7", "swipe Row 12", "drag Row 1"];
        assert_eq!(fake.done(), names);
    }

    #[test]
    fn on_its_side_the_points_are_those_of_what_is_seen() {
        let fake = form();
        let mut line = Line::with(&fake);
        fake.phone().turn_to(3);
        let state = line.ask("/v1/state").json();
        assert_eq!((&state["size"], &state["turn"]), (&json!([874.0, 402.0]), &json!(3)));
        let [x, y, w, h] = fake.phone().item("Done").frame;
        assert_eq!(line.tap(x + w / 2.0, y + h / 2.0, &Value::Null).status, 200);
        assert_eq!(fake.done(), ["tap Done"]);
        // The picture is that of the device upright.
        let shot = line.ask("/v1/screen");
        assert_eq!((shot.header("X-Size"), shot.header("X-Turn")), (Some("874x402"), Some("3")));
        let picture = Picture::read(&shot.body);
        assert_eq!((picture.width, picture.height), (402, 874));
        assert!(is_alike(picture.at(402.0 - (y + 3.0), x + 3.0), colour("Done")));
        line.order("/v1/button", json!({"button": "home"}));
        assert!(fake.wait_for(|phone| phone.turn == 1), "the home screen is always upright");
    }

    #[test]
    fn the_same_screen_gives_the_same_picture() {
        let fake = Fake::start();
        let mut line = Line::with(&fake);
        let first = line.ask("/v1/screen?quality=60");
        assert_eq!((first.header("X-Size"), first.header("X-Turn"), first.header("X-App")), (Some("402x874"), Some("1"), Some(HOME)));
        let hash = first.header("X-Hash").unwrap().to_string();
        let again = line.ask(&format!("/v1/screen?quality=60&seen={hash}"));
        assert_eq!((again.status, again.header("X-Hash"), again.body.len()), (304, Some(hash.as_str()), 0));
        fake.phone().open(NOTES);
        let other = line.ask(&format!("/v1/screen?quality=60&seen={hash}"));
        assert_eq!(other.status, 200);
        assert_ne!(other.header("X-Hash"), Some(hash.as_str()));
    }

    #[test]
    fn unplugged_nobody_comes_in_until_it_is_plugged_again() {
        let fake = Fake::start();
        let mut line = Line::with(&fake);
        assert_eq!(line.ask("/v1/hello").status, 200);
        assert_eq!(fake.connections(), 1);
        fake.unplug();
        assert_eq!(line.stream.read(&mut [0]).unwrap_or(0), 0, "it is cut");
        assert!(TcpStream::connect(("127.0.0.1", fake.port())).is_err());
        fake.plug();
        assert_eq!(Line::with(&fake).ask("/v1/hello").status, 200);
    }
}
