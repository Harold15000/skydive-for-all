//! The made-up phone, asked without the app: that it answers what `phone/PROTOCOL.md` says, so that what is tested with it is worth
//! something with a real one.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fake::{Fake, HOME, Item, NOTES, Phone, SAFARI, SECRET, colour};
use crate::picture::{Picture, is_alike};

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

    /// What a touch there would reach, and what that is in.
    fn lineage(&mut self, x: f64, y: f64) -> Vec<Value> {
        self.ask(&format!("/v1/at?x={x}&y={y}")).json()["lineage"].as_array().cloned().unwrap_or_default()
    }

    fn under(&mut self, x: f64, y: f64) -> Value {
        self.lineage(x, y).first().cloned().unwrap_or_default()
    }

    /// What can be touched and has this in its name. With more in the address, what that says.
    fn names(&mut self, part: &str) -> Vec<String> {
        let found = self.ask(&format!("/v1/controls?name={part}")).json();
        found["controls"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap().to_string()).collect()
    }

    fn order(&mut self, path: &str, body: Value) -> Answer {
        self.say("POST", path, &self.known(), &body.to_string())
    }

    /// `on`: what there has to be, or null for nothing. None: it is not said.
    fn tap(&mut self, x: f64, y: f64, on: Option<&Value>) -> Answer {
        let mut body = json!({"fingers": [[[x, y, 0], [x, y, 20]]]});
        if let Some(on) = on {
            body["on"] = on.clone();
        }
        self.order("/v1/touch", body)
    }
}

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
    assert_eq!(status(&known.repeat(2)), 401, "one, and only one");
    assert_eq!(status(&format!("{known}Origin: http://example.com\r\n")), 403);
    assert_eq!(fake.asked("/v1/state"), 1, "whoever is not let in asks nothing");
}

#[test]
fn who_does_not_show_the_token_is_cut_off_whatever_it_sends() {
    let fake = Fake::start();
    fake.phone().strangers_ms = 300.0;
    let mut known = Line::with(&fake);
    assert_eq!(known.ask("/v1/hello").status, 200);
    let (mut stranger, came) = (TcpStream::connect(("127.0.0.1", fake.port())).unwrap(), Instant::now());
    stranger.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
    // A letter now and then does not make it longer.
    while stranger.read(&mut [0]).is_err_and(|e| matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)) {
        assert!(came.elapsed() < Duration::from_secs(3), "it is still there");
        let _ = stranger.write_all(b"G");
    }
    assert!(came.elapsed() >= Duration::from_millis(290), "{:?}", came.elapsed());
    assert_eq!(known.ask("/v1/hello").status, 200, "who has shown it can stay");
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
    let field = fake.phone().item("Name").json();
    for (part, odd) in [("id", json!(1)), ("frame", json!([1, 1, 1])), ("enabled", json!(1)), ("search", json!(null)), ("lines", json!("a"))]
    {
        let mut into = field.clone();
        into[part] = odd;
        let body = json!({"text": "a", "into": into});
        assert_eq!(refused("/v1/type", body.clone()), (400, body));
    }
    for (path, body, status) in [
        ("/v1/type", json!({"text": ""}), 400),
        ("/v1/type", json!({"text": "a".repeat(201)}), 400),
        ("/v1/type", json!({"text": "a\u{f700}"}), 400),
        ("/v1/key", json!({"key": "hyper"}), 422),
        ("/v1/key", json!({"key": "a", "modifiers": ["fn"]}), 422),
        ("/v1/key", json!({"key": "\u{f700}"}), 422),
        ("/v1/key", json!({"key": "backspace", "modifiers": ["option"]}), 422),
        ("/v1/button", json!({"button": "power"}), 400),
        ("/v1/open", json!({"id": "com.example.nothing"}), 404),
        ("/v1/open", json!({"id": "com.example.nothing", "link": "https://example.com/a"}), 404),
        ("/v1/open", json!({"id": NOTES, "link": 1}), 400),
        ("/v1/open", json!({"id": NOTES, "link": "sms:7700900123"}), 400),
        ("/v1/open", json!({"id": NOTES, "link": "https://example.com/a b"}), 400),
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
    assert_eq!(line.tap(100.0, 140.0, Some(&there)).status, 200);
    assert_eq!(line.ask("/v1/state").json()["focus"]["label"], "Name");
    assert_eq!(line.order("/v1/type", json!({"text": "Buy milk", "into": there})).status, 200);
    assert_eq!(line.ask(&format!("/v1/value?id={}", there["id"].as_str().unwrap())).json()["value"], "Buy milk");
    assert_eq!(line.tap(340.0, 80.0, Some(&there)).json()["error"], "moved", "it is not what is there");
    assert_eq!(line.tap(340.0, 80.0, None).status, 200);
    assert_eq!(line.ask("/v1/state").json()["app"]["id"], HOME, "a notice is of the system");
    assert_eq!(line.names("o"), ["OK"], "what is under a notice cannot be touched");
    assert_eq!(fake.phone().item("Name").value, "Buy milk");
    assert_eq!(fake.done(), ["tap Name", "type Buy milk", "tap Done"]);
}

#[test]
fn what_is_drawn_again_in_its_place_or_moves_as_it_was_is_still_the_same() {
    let fake = form();
    let mut line = Line::with(&fake);
    let there = line.under(340.0, 80.0);
    fake.phone().redraw("Done");
    assert_ne!(line.under(340.0, 80.0)["id"], there["id"]);
    assert_eq!(line.tap(340.0, 80.0, Some(&there)).status, 200);
    // It moves, and it is the same one for as long as it is not drawn again.
    let there = line.under(340.0, 80.0);
    fake.phone().item_mut("Done").frame[0] -= 10.0;
    assert_eq!(line.tap(340.0, 80.0, Some(&there)).status, 200);
    fake.phone().before_the_next_order(|phone| phone.redraw("Done"));
    assert_eq!(line.tap(340.0, 80.0, Some(&there)).status, 409);
}

#[test]
fn a_touch_where_there_was_nothing_does_not_reach_what_has_come_since() {
    let fake = form();
    let mut line = Line::with(&fake);
    fake.phone().put(Item::text("A form", [16.0, 60.0, 200.0, 44.0]));
    assert_eq!(line.tap(100.0, 80.0, Some(&Value::Null)).status, 200, "there is a text, and it does nothing");
    fake.phone().before_the_next_order(|phone| _ = phone.put(Item::button("Pay", [16.0, 60.0, 200.0, 44.0])));
    let late = line.tap(100.0, 80.0, Some(&Value::Null));
    assert_eq!((late.status, &late.json()["error"]), (409, &json!("moved")));
    fake.phone().keyboard_to("Name");
    assert_eq!(line.tap(200.0, 700.0, Some(&Value::Null)).status, 409, "nor a key");
    assert_eq!(fake.done(), ["tap A form"]);
    assert_eq!(line.tap(100.0, 80.0, None).status, 200, "without saying it, it is touched whatever there is");
}

/// The list is still there when a row comes to it, and it is the row that a finger would press.
#[test]
fn a_touch_does_not_reach_what_has_come_between_it_and_what_was_there() {
    let fake = form();
    let mut line = Line::with(&fake);
    let list = fake.phone().put(Item::list("", [0.0, 240.0, 402.0, 300.0], 300.0));
    let mut there = vec![line.under(200.0, 300.0)];
    assert_eq!(there[0]["role"], "List");
    fake.phone().before_the_next_order(move |phone| {
        let row = phone.put(Item::new("ListItem", "", [0.0, 280.0, 402.0, 50.0]).within(&list));
        phone.put(Item::text("Erase all", [16.0, 280.0, 370.0, 50.0]).within(&row));
    });
    let late = line.tap(200.0, 300.0, Some(&there[0]));
    assert_eq!((late.status, &late.json()["error"]), (409, &json!("moved")));
    fake.phone().keyboard_to("Name");
    there = line.lineage(200.0, 700.0);
    assert_eq!((&there[0]["role"], &there[1]["role"]), (&json!("Key"), &json!("Keyboard")));
    assert_eq!(line.tap(200.0, 700.0, Some(&there[1])).status, 409, "nor a key, if it was not the key that was asked for");
    assert!(fake.done().is_empty());
    // What is written in a row does nothing by itself: a finger that comes down on it touches the row.
    there = line.lineage(200.0, 300.0);
    assert_eq!((&there[0]["role"], &there[1]["role"]), (&json!("Text"), &json!("ListItem")));
    assert_eq!(line.tap(200.0, 300.0, Some(&there[1])).status, 200);
    assert_eq!(fake.done(), ["tap Erase all"]);
}

/// Two apps can have a field with the same name in the same place, and what was meant for one is not for the other.
#[test]
fn what_is_of_one_app_is_not_what_another_has_in_its_place() {
    let fake = Fake::start();
    for app in [SAFARI, NOTES] {
        fake.phone().open(app);
        fake.phone().show(vec![Item::field("Search", [16.0, 120.0, 370.0, 44.0])]);
    }
    let mut line = Line::with(&fake);
    let field = line.under(100.0, 140.0);
    let text = json!({"text": "milk", "into": field});
    // Drawn again, it is another one for the phone, and still the one of this app.
    fake.phone().redraw("Search");
    assert_ne!(line.under(100.0, 140.0)["id"], field["id"]);
    assert_eq!((line.tap(100.0, 140.0, Some(&field)).status, line.order("/v1/type", text.clone()).status), (200, 200));
    fake.phone().before_the_next_order(|phone| phone.open(SAFARI));
    let late = line.tap(100.0, 140.0, Some(&field));
    assert_eq!((late.status, &late.json()["error"]), (409, &json!("moved")));
    fake.phone().keyboard_to("Search");
    let late = line.order("/v1/type", text);
    assert_eq!((late.status, &late.json()["error"]), (409, &json!("moved")));
    assert_eq!(fake.done(), ["tap Search", "type milk"]);
}

/// The lists of iOS have as many rows as are seen: the one that goes comes back as another, with its id.
#[test]
fn a_row_that_comes_as_another_is_not_touched_in_its_place() {
    const COUNTRIES: [&str; 15] = [
        "Spain", "Sri Lanka", "Sudan", "Sweden", "Thailand", "Togo", "Tonga", "Uganda", "Uruguay", "Vanuatu", "Venezuela", "Vietnam",
        "Yemen", "Zambia", "Zimbabwe",
    ];
    let fake = Fake::start();
    let mut phone = fake.phone();
    phone.open(NOTES);
    phone.put(Item::list("Countries", [0.0, 100.0, 402.0, 400.0], 800.0));
    for (n, name) in COUNTRIES.iter().enumerate() {
        let place = [0.0, 100.0 + 50.0 * n as f64, 402.0, 50.0];
        let row = phone.put(Item::new("ListItem", "", place).within("Countries"));
        phone.put(Item::text(name, place).within(&row));
    }
    drop(phone);
    let mut line = Line::with(&fake);
    let row = |line: &mut Line| line.lineage(200.0, 175.0)[1].clone();
    let there = row(&mut line);
    assert_eq!((&there["role"], &there["label"]), (&json!("ListItem"), &json!("Sri Lanka")));
    fake.phone().before_the_next_order(|phone| phone.scroll("Countries", 400.0));
    assert_eq!(line.tap(200.0, 175.0, Some(&there)).status, 409);
    assert!(fake.done().is_empty());
    let now = row(&mut line);
    assert_eq!((&now["label"], &now["id"], &now["frame"]), (&json!("Vanuatu"), &there["id"], &there["frame"]));
}

#[test]
fn a_row_without_a_name_is_called_as_what_is_written_in_it() {
    let fake = Fake::start();
    let mut phone = fake.phone();
    phone.open(NOTES);
    phone.show(vec![]);
    let row = phone.put(Item::new("ListItem", "", [0.0, 100.0, 402.0, 60.0]));
    phone.put(Item::text("Milk", [16.0, 100.0, 200.0, 30.0]).within(&row));
    phone.put(Item::text("Two litres", [16.0, 130.0, 200.0, 30.0]).within(&row));
    phone.put(Item::button("Remove", [340.0, 100.0, 62.0, 60.0]).within(&row));
    let heart = phone.put(Item::button("", [16.0, 200.0, 60.0, 60.0]));
    phone.put(Item::new("Image", "Favourite", [26.0, 210.0, 40.0, 40.0]).within(&heart));
    // A group without a name tells nothing.
    let group = phone.put(Item::new("Group", "", [0.0, 300.0, 402.0, 100.0]));
    phone.put(Item::button("Send", [16.0, 310.0, 100.0, 44.0]).within(&group));
    drop(phone);
    let mut line = Line::with(&fake);
    let mut under = |x: f64, y: f64| {
        let named = |e: &Value| format!("{} {}", e["role"].as_str().unwrap(), e["label"].as_str().unwrap());
        line.lineage(x, y).iter().map(named).collect::<Vec<_>>()
    };
    assert_eq!(under(100.0, 110.0), ["Text Milk", "ListItem Milk, Two litres"]);
    assert_eq!(under(350.0, 110.0), ["Button Remove", "ListItem Milk, Two litres"]);
    assert_eq!(under(46.0, 230.0), ["Image Favourite", "Button Favourite"]);
    assert_eq!((under(50.0, 330.0), under(300.0, 330.0)), (vec!["Button Send".to_string()], vec!["Group ".to_string()]));
    assert_eq!(line.names("litres"), ["Milk, Two litres"]);
    assert_eq!(line.names("favourite"), ["Favourite"]);
}

#[test]
fn what_is_covered_in_its_middle_or_is_not_on_the_screen_is_not_told() {
    let fake = form();
    {
        let mut phone = fake.phone();
        phone.put(Item::button("Save", [100.0, 400.0, 200.0, 50.0]));
        phone.put(Item::new("Group", "An offer", [150.0, 380.0, 100.0, 90.0]));
        phone.put(Item::button("Next page", [380.0, 500.0, 100.0, 50.0]));
        phone.put(Item::button("Down there", [100.0, 900.0, 100.0, 50.0]));
        // Whoever touches this row in its middle removes it.
        let row = phone.put(Item::new("ListItem", "Milk", [0.0, 300.0, 402.0, 50.0]));
        phone.put(Item::button("Remove", [180.0, 305.0, 42.0, 40.0]).within(&row));
    }
    let mut line = Line::with(&fake);
    assert_eq!(line.names(""), ["Name", "Password", "Done", "Remove"]);
    // It is there all the same, for whoever knows where.
    assert_eq!(line.under(110.0, 425.0)["label"], "Save");
}

#[test]
fn what_no_finger_reaches_is_told_to_who_asks_for_it() {
    let fake = form();
    {
        let mut phone = fake.phone();
        phone.put(Item::button("Pay now", [16.0, 600.0, 370.0, 50.0]));
        phone.put(Item::button("Pay later", [16.0, 900.0, 370.0, 50.0]));
        phone.put(Item::new("Document", "A page", [0.0, 230.0, 402.0, 100.0]));
        phone.put(Item::button("Pay in parts", [16.0, 1_400.0, 370.0, 50.0]).within("A page"));
        phone.keyboard_to("Name");
    }
    let mut line = Line::with(&fake);
    assert_eq!((line.names("pay"), line.names("pay&hidden=0")), (vec![], vec![]), "one is under the keyboard");
    assert_eq!(line.names("pay&hidden=1"), ["Pay now", "Pay later", "Pay in parts"]);
    assert_eq!(line.names("&hidden=1").len(), 6, "neither the keyboard nor its keys are of the app");
    let there = line.ask("/v1/controls?hidden=1&name=Pay%20now").json()["controls"][0].clone();
    assert_eq!((&there["role"], &there["frame"]), (&json!("Button"), &json!([16.0, 600.0, 370.0, 50.0])));
    assert_eq!(line.ask("/v1/controls?hidden=yes").status, 400);
    // A list makes only the rows that are seen.
    {
        let mut phone = fake.phone();
        phone.show(vec![Item::list("Ways", [0.0, 100.0, 402.0, 600.0], 1_200.0)]);
        for (n, way) in ["Card", "Transfer", "Cash"].iter().enumerate() {
            phone.put(Item::new("ListItem", way, [0.0, 100.0 + 500.0 * n as f64, 402.0, 60.0]).within("Ways"));
        }
    }
    assert_eq!(line.names("&hidden=1"), ["Card", "Transfer"]);
}

#[test]
fn an_element_says_what_return_does_in_it() {
    let fake = Fake::start();
    {
        let mut phone = fake.phone();
        phone.open(NOTES);
        phone.show(vec![
            Item::field("Name", [16.0, 120.0, 370.0, 44.0]),
            Item::search("Search", [16.0, 180.0, 370.0, 44.0]),
            Item::field("Note", [16.0, 240.0, 370.0, 200.0]).with_lines(),
        ]);
    }
    let mut line = Line::with(&fake);
    let mut does = |y: f64| {
        let there = line.under(100.0, y);
        // Whoever gives it back gives it whole.
        assert_eq!(line.tap(100.0, y, Some(&there)).status, 200);
        assert_eq!(line.order("/v1/key", json!({"key": "a", "into": there})).status, 200);
        (there["lines"].clone(), there["search"].clone())
    };
    assert_eq!(does(140.0), (json!(false), json!(false)));
    assert_eq!(does(200.0), (json!(false), json!(true)));
    assert_eq!(does(300.0), (json!(true), json!(false)));
}

#[test]
fn a_key_of_metal_takes_the_keyboard_of_the_screen_away_for_a_while() {
    let fake = form();
    {
        let mut phone = fake.phone();
        (phone.wakes_ms, phone.hides_ms) = (300.0, 400.0);
        phone.keyboard_to("Name");
    }
    let mut line = Line::with(&fake);
    let mut press = |key: Value| {
        let asked = Instant::now();
        assert_eq!(line.order("/v1/key", key).status, 200);
        (asked.elapsed() >= Duration::from_millis(300), line.ask("/v1/screen").header("X-Keyboard").is_some())
    };
    assert_eq!(press(json!({"key": "a"})), (false, true));
    assert_eq!(press(json!({"key": "a", "modifiers": ["cmd"]})), (true, false), "the first one that the app gets");
    assert_eq!(press(json!({"key": "delete"})), (false, false));
    assert_eq!(line.ask("/v1/state").json()["focus"]["label"], "Name", "it is still for that field");
    assert!(fake.wait_for(|phone| !phone.at(200.0, 700.0).is_empty()), "and it comes back");
}

#[test]
fn a_key_is_only_pressed_where_it_is_meant() {
    let fake = form();
    let mut line = Line::with(&fake);
    fake.phone().when_returned("Name", |phone| phone.notice("Sent", &["OK"]));
    let field = line.under(100.0, 140.0);
    let mut press = |into: &Value| {
        let said = line.order("/v1/key", json!({"key": "return", "into": into}));
        (said.status, said.json()["error"].as_str().map(str::to_string))
    };
    let moved = (409, Some("moved".to_string()));
    assert_eq!(press(&field), moved, "nothing has the keyboard");
    fake.phone().put(Item::field("Place", [16.0, 300.0, 370.0, 44.0]));
    fake.phone().keyboard_to("Place");
    assert_eq!(press(&field), moved);
    assert_eq!(press(&json!({"id": "1.1"})).0, 400);
    fake.phone().keyboard_to("Password");
    assert_eq!(press(&field), (403, Some("secure_field".into())));
    assert!(fake.done().is_empty() && fake.phone().over.is_empty());
    // Drawn again, it is the same one.
    fake.phone().redraw("Name");
    fake.phone().keyboard_to("Name");
    assert_eq!(press(&field), (200, None));
    assert_eq!(fake.phone().over[0].label, "Sent");
    // Without saying it, it goes to whatever there is.
    fake.phone().dismiss();
    fake.phone().hide_keyboard();
    assert_eq!(press(&Value::Null), (200, None));
    assert_eq!(fake.done(), ["key return", "key return"]);
}

/// As in a page: what its button does, Return does too, and nobody has touched the button.
#[test]
fn a_form_is_sent_with_return_however_it_comes() {
    let fake = form();
    let sends = |phone: &mut Phone| phone.notice("Sent", &["OK"]);
    fake.phone().when_touched("Done", sends);
    fake.phone().when_returned("Name", sends);
    let mut line = Line::with(&fake);
    for (path, body) in [
        ("/v1/key", json!({"key": "return"})),
        ("/v1/type", json!({"text": "Ana\n"})),
        // The one of the keyboard on the screen.
        ("/v1/touch", json!({"fingers": [[[335, 843, 0], [335, 843, 20]]]})),
    ] {
        fake.phone().dismiss();
        fake.phone().keyboard_to("Name");
        assert_eq!(line.order(path, body.clone()).status, 200);
        assert_eq!(fake.phone().over.first().map(|notice| notice.label.clone()), Some("Sent".into()), "{body}");
    }
    assert_eq!(fake.done(), ["key return", "type Ana\n", "tap return"]);
}

#[test]
fn a_finger_can_go_down_several_times_in_a_gesture() {
    let fake = Fake::start();
    let mut phone = fake.phone();
    phone.open(NOTES);
    phone.show(vec![Item::list("Lines", [0.0, 100.0, 402.0, 600.0], 3000.0)]);
    drop(phone);
    let mut line = Line::with(&fake);
    // Each one trembles before it goes up: nothing goes on by itself. And each loses what it goes at the beginning.
    let up = |from: f64, way: f64| {
        let end = 600.0 - 12.0 - way;
        json!([[200.0, 600.0, from], [200.0, end, from + 20.0], [200.0, end + 1.0, from + 40.0], [200.0, end, from + 60.0]])
    };
    let mut moved = |fingers: Value| {
        let before = fake.phone().item("Lines").offset;
        assert_eq!(line.order("/v1/touch", json!({"fingers": fingers})).status, 200);
        fake.phone().item("Lines").offset - before
    };
    assert_eq!(moved(json!([up(0.0, 300.0)])), 300.0);
    assert_eq!(moved(json!([up(0.0, 300.0), up(90.0, 200.0), up(180.0, 100.0)])), 600.0);
    assert_eq!(moved(json!([up(0.0, 300.0), up(40.0, 300.0)])), 0.0, "at the same time it is another thing");
    assert_eq!(fake.done(), ["swipe Lines", "swipe Lines", "gesture Lines"]);
}

#[test]
fn a_finger_does_not_leave_the_screen() {
    let fake = form();
    let mut line = Line::with(&fake);
    assert_eq!(line.tap(410.0, 80.0, None).status, 409);
    assert_eq!((line.tap(402.0, 80.0, None).status, line.tap(80.0, 874.0, None).status), (409, 409), "that is already the next one");
    assert_eq!(line.order("/v1/touch", json!({"fingers": [[[200, 80, 0], [200, -1, 200]]]})).status, 409);
    assert!(fake.done().is_empty());
    // The one of now, which is turned.
    fake.phone().turn_to(3);
    assert_eq!(line.tap(860.0, 300.0, None).status, 200);
    assert_eq!(line.tap(300.0, 860.0, None).status, 409);
}

#[test]
fn after_a_return_or_a_tab_it_looks_again_at_what_has_the_keyboard() {
    let fake = form();
    let mut line = Line::with(&fake);
    let mut write = |text: &str| {
        fake.phone().keyboard_to("Name");
        let said = line.order("/v1/type", json!({"text": text}));
        let phone = fake.phone();
        (said.status, phone.item("Name").value.clone(), phone.item("Password").value.clone())
    };
    let is = |status: u16, name: &str| (status, name.to_string(), String::new());
    assert_eq!(write("ana\t1234"), is(403, "ana"), "the next field is the password");
    fake.phone().when_returned("Name", Phone::hide_keyboard);
    assert_eq!(write("\n1234"), is(409, "ana"));
    fake.phone().when_returned("Name", |phone| phone.keyboard_to("Password"));
    assert_eq!(write(" b\n1234"), is(403, "ana b"));
    // In a field of many lines, a Return is one more letter.
    fake.phone().item_mut("Name").takes_lines = true;
    assert_eq!(write("\nc"), is(200, "ana b\nc"));
    assert_eq!(fake.done(), ["type \nc"], "what is not written whole is not done");
}

#[test]
fn while_an_app_gives_its_place_to_another_the_two_are_told() {
    let fake = form();
    (fake.phone().opens_ms, fake.phone().swaps_ms) = (200.0, 200.0);
    let mut line = Line::with(&fake);
    let mut told = || {
        let (state, shot) = (line.ask("/v1/state").json(), line.ask("/v1/screen"));
        let id = |which: &str| state[which]["id"].as_str().map(str::to_string);
        assert_eq!(state["under"]["pid"].is_number(), id("under").is_some(), "{state}");
        let named = |which: &str| shot.header(which).map(str::to_string);
        ((id("app").unwrap(), id("under")), (named("X-App").unwrap(), named("X-Under")))
    };
    let is = |app: &str, under: Option<&str>| (app.to_string(), under.map(str::to_string));
    assert_eq!(told().0, is(NOTES, None));
    assert_eq!(Line::with(&fake).order("/v1/open", json!({"id": SAFARI})).status, 200);
    let (mut all, until) = (Vec::new(), Instant::now() + Duration::from_millis(700));
    while Instant::now() < until {
        let (state, shot) = told();
        all.extend([state, shot]);
    }
    all.dedup();
    assert_eq!(all, [is(NOTES, Some(SAFARI)), is(SAFARI, Some(NOTES)), is(SAFARI, None)]);
    // The home screen is not an app that is seen, nor is one seen with it.
    Line::with(&fake).order("/v1/button", json!({"button": "home"}));
    assert!(fake.wait_for(|phone| phone.app().id == HOME));
    assert_eq!(told().0, is(HOME, None));
}

#[test]
fn a_simulator_is_turned_and_locked_as_a_person_would() {
    let fake = form();
    let mut line = Line::with(&fake);
    let mut does = |body: Value| line.order("/v1/simulator", body).status;
    assert_eq!((does(json!({"turn": 3})), does(json!({"turn": 5})), does(json!({"press": "home"}))), (200, 400, 400));
    assert_eq!(fake.phone().turn, 3);
    assert_eq!(does(json!({"press": "lock"})), 200);
    assert!(fake.wait_for(|phone| phone.is_locked));
    assert!(fake.orders().is_empty(), "it is not the hand that does it");
}

#[test]
fn a_finger_along_the_line_at_the_bottom_brings_the_app_of_before() {
    let fake = form();
    fake.phone().open(SAFARI);
    let mut line = Line::with(&fake);
    let mut along = |y: f64| {
        assert_eq!(line.order("/v1/touch", json!({"fingers": [[[60, y, 0], [330, y, 120], [330, y, 140]]]})).status, 200);
        std::thread::sleep(Duration::from_millis(60));
        fake.phone().app().id.clone()
    };
    assert_eq!(along(860.0), SAFARI, "over it there is nothing for the system");
    assert_eq!(along(868.0), NOTES);
    assert_eq!(along(868.0), SAFARI, "and that one is now the one of before");
    fake.phone().open(HOME);
    assert_eq!(along(868.0), SAFARI, "the home screen is not one");
    fake.phone().has_line = false;
    assert_eq!(along(868.0), SAFARI, "it has a button there");
}

#[test]
fn an_app_that_is_not_in_front_is_kept_awake() {
    let fake = form();
    let mut line = Line::with(&fake);
    let mut awake = |process: Value| line.order("/v1/awake", json!({"process": process})).status;
    assert_eq!((awake(json!(4321)), awake(json!(0)), awake(json!(1.5)), awake(json!("4321"))), (200, 400, 400, 400));
    fake.phone().keeps_none = true;
    assert_eq!(awake(json!(4322)), 500);
    assert_eq!(fake.phone().kept_awake, [4321]);
    assert!(fake.orders().is_empty(), "it is no gesture");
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
    let key = line.tap(200.0, 700.0, None);
    assert_eq!((key.status, &key.json()["error"]), (403, &json!("secure_field")), "nor with the keys on the screen");
    // The letters are in its picture: covering them is for the app.
    let shot = line.ask("/v1/screen");
    assert_eq!(shot.header("X-Cover"), Some("12,176,378,52;0,488,402,386"));
    let picture = Picture::read(&shot.body);
    let letters = |colours: &[[u8; 3]]| colours.iter().filter(|c| is_alike(**c, SECRET)).count();
    assert!(letters(&picture.part([16.0, 180.0, 370.0, 44.0])) > 0);
    assert_eq!(letters(&picture.part([16.0, 180.0, 370.0, 44.0])), letters(picture.all()));
    assert_eq!(line.tap(340.0, 80.0, None).status, 200, "the rest can be touched");
    fake.phone().hide_keyboard();
    assert_eq!(line.ask("/v1/screen").header("X-Cover"), None);
}

#[test]
fn one_key_erases_what_is_before_the_cursor_and_another_what_is_after() {
    let fake = form();
    fake.phone().keyboard_to("Name");
    let mut line = Line::with(&fake);
    let mut after = |path: &str, body: Value| {
        assert_eq!(line.order(path, body).status, 200);
        fake.phone().item("Name").value.clone()
    };
    assert_eq!(after("/v1/type", json!({"text": "Milk"})), "Milk");
    assert_eq!(after("/v1/key", json!({"key": "backspace"})), "Mil");
    assert_eq!(after("/v1/key", json!({"key": "delete"})), "Mil");
    // The one of the keyboard on the screen has the name of the second, and does what the first does.
    let [x, y, w, h] = fake.phone().at(10.0, 860.0)[0].frame;
    let finger = [[x + w / 2.0, y + h / 2.0, 0.0], [x + w / 2.0, y + h / 2.0, 20.0]];
    assert_eq!(after("/v1/touch", json!({"fingers": [finger]})), "Mi");
    assert_eq!(after("/v1/key", json!({"key": "a", "modifiers": ["cmd"]})), "Mi");
    assert_eq!(after("/v1/key", json!({"key": "delete"})), "");
    assert_eq!(fake.done()[3], "tap delete");
}

#[test]
fn with_the_picture_it_says_where_the_keyboard_is() {
    let fake = form();
    let mut line = Line::with(&fake);
    let without = line.ask("/v1/screen");
    assert_eq!(without.header("X-Keyboard"), None);
    fake.phone().keyboard_to("Name");
    let shot = line.ask("/v1/screen");
    assert_eq!((shot.header("X-Keyboard"), shot.header("X-Cover")), (Some("0,568,402,306"), None), "it is no secret");
    let again = line.ask(&format!("/v1/screen?seen={}", shot.header("X-Hash").unwrap()));
    assert_eq!((again.status, again.header("X-Keyboard")), (304, None), "who has the picture has been told already");
    // It is what has come over the page: what is above it is as it was. Right at its edge, a JPEG mixes a bit of both.
    let [before, now] = [&without, &shot].map(|shot| Picture::read(&shot.body));
    let differs = |part: [f64; 4]| before.part(part).iter().zip(now.part(part)).filter(|(a, b)| !is_alike(**a, *b)).count();
    assert!(differs([0.0, 568.0, 402.0, 306.0]) > 100_000);
    assert_eq!(differs([0.0, 230.0, 402.0, 322.0]), 0);

    {
        let mut phone = fake.phone();
        phone.keyboard_to("Password");
        phone.turn_to(3);
    }
    assert_eq!(line.ask("/v1/screen").header("X-Keyboard"), Some("0,261,874,141"), "in the points of the screen as it is turned");
    fake.phone().hide_keyboard();
    assert_eq!(line.ask("/v1/screen").header("X-Keyboard"), None);
}

#[test]
fn what_the_system_does_not_say_is_told_in_time() {
    let fake = form();
    let mut line = Line::with(&fake);
    fake.phone().failing = vec!["/v1/state"];
    fake.phone().unanswered = vec!["/v1/at"];
    let asked = Instant::now();
    assert_eq!((line.tap(340.0, 80.0, None).status, line.tap(340.0, 80.0, Some(&Value::Null)).status), (500, 504));
    assert!(fake.done().is_empty(), "without knowing what has the keyboard, nothing is touched");
    let mut said = |path: &str| {
        let answer = line.ask(path);
        (answer.status, answer.json()["error"].as_str().map(str::to_string))
    };
    assert_eq!(said("/v1/state"), (500, Some("failed".into())));
    assert_eq!(said("/v1/at?x=1&y=1"), (504, Some("timeout".into())));
    // It is asked again for a second, and that is enough for most of them.
    assert!(asked.elapsed() >= Duration::from_secs(2), "{:?}", asked.elapsed());
    fake.phone().later(300.0, |phone| phone.failing.clear());
    assert_eq!(said("/v1/state"), (200, None));
    fake.phone().pictures_ms = 60_000.0;
    let asked = Instant::now();
    assert_eq!(said("/v1/screen"), (504, Some("timeout".into())));
    assert!(asked.elapsed() < Duration::from_millis(2_500), "{:?}", asked.elapsed());
    assert_eq!(said("/v1/controls"), (200, None));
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
    assert_eq!(line.tap(340.0, 80.0, None).status, 423);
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
    does(json!([tap(0.0), tap(90.0), tap(180.0)]));
    does(json!([tap(0.0), tap(70.0)]));
    does(json!([[[200, 130, 0], [200, 130, 700]]]));
    does(json!([[[200, 400, 0], [200, 238, 200], [200, 239, 220], [200, 238, 240]]]));
    assert_eq!(fake.phone().item("Rows").offset, 150.0, "the first 12 points move nothing");
    assert_eq!(fake.phone().item("Row 3").frame[1], 130.0);
    // It goes on by itself if the finger was fast the last time that it moved, though it waits before it goes up. And it ends where there
    // is no more.
    does(json!([[[200, 400, 0], [200, 188, 200], [200, 188, 300]]]));
    assert!(fake.wait_for(|phone| phone.item("Rows").offset == 450.0));
    does(json!([[[200, 490, 0], [200, 0, 200]]]));
    assert_eq!(fake.phone().item("Rows").offset, 800.0);
    fake.phone().scroll("Rows", -800.0);
    does(json!([[[200, 190, 0], [200, 190, 650], [200, 390, 1000], [200, 390, 1100]]]));
    assert_eq!(fake.phone().over[0].label, "[200.0, 390.0]");
    let names = ["tap", "double", "triple", "gesture", "hold"].map(|name| format!("{name} Row 0"));
    assert_eq!(fake.done()[..5], names);
    assert_eq!(fake.done()[5..], ["swipe Row 5", "swipe Row 7", "swipe Row 14", "drag Row 1"]);
}

#[test]
fn a_finger_that_goes_up_near_the_button_where_it_went_down_presses_it() {
    let fake = form();
    {
        let mut phone = fake.phone();
        phone.put(Item::list("Rows", [0.0, 300.0, 402.0, 400.0], 1200.0));
        phone.put(Item::button("Remove", [300.0, 400.0, 80.0, 44.0]).within("Rows"));
        for name in ["Done", "Remove"] {
            phone.when_touched(name, move |phone| phone.notice(name, &["OK"]));
        }
    }
    let mut line = Line::with(&fake);
    let mut presses = |from: [i32; 2], to: [i32; 2]| {
        let finger = json!([[from[0], from[1], 0], [to[0], to[1], 200], [to[0], to[1] + 1, 220], [to[0], to[1], 240]]);
        assert_eq!(line.order("/v1/touch", json!({"fingers": [finger]})).status, 200);
        let is_pressed = !fake.phone().over.is_empty();
        fake.phone().dismiss();
        is_pressed
    };
    assert!(presses([340, 82], [340, 170]) && presses([340, 82], [240, 82]));
    assert!(!presses([340, 82], [340, 180]) && !presses([340, 82], [220, 82]));
    assert!(!presses([340, 420], [340, 380]), "a list takes the finger with it");
    assert_eq!(fake.phone().item("Rows").offset, 28.0);
}

#[test]
fn on_its_side_the_points_are_those_of_what_is_seen() {
    let fake = form();
    let mut line = Line::with(&fake);
    fake.phone().turn_to(3);
    let state = line.ask("/v1/state").json();
    assert_eq!((&state["size"], &state["turn"]), (&json!([874.0, 402.0]), &json!(3)));
    let [x, y, w, h] = fake.phone().item("Done").frame;
    assert_eq!(line.tap(x + w / 2.0, y + h / 2.0, None).status, 200);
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
    // A program that another test starts right then has a copy of the door for a moment.
    let until = Instant::now() + Duration::from_secs(2);
    while TcpStream::connect(("127.0.0.1", fake.port())).is_ok() {
        assert!(Instant::now() < until, "somebody comes in");
    }
    fake.plug();
    assert_eq!(Line::with(&fake).ask("/v1/hello").status, 200);
}
