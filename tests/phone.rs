//! The whole app driving a made-up phone, without a Mac, a simulator or the real model.
#![cfg(unix)]

#[path = "phone/fake.rs"]
mod fake;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use fake::{Fake, Item, NOTES};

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

    fn say(&mut self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
        let length = body.len();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: phone\r\n{headers}Content-Length: {length}\r\n\r\n{body}");
        self.stream.write_all(request.as_bytes()).unwrap();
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
        let known = format!("Authorization: Bearer {}\r\n", self.token);
        self.say("GET", path, &known, "")
    }

    fn order(&mut self, path: &str, body: Value) -> Answer {
        let known = format!("Authorization: Bearer {}\r\n", self.token);
        self.say("POST", path, &known, &body.to_string())
    }

    fn tap(&mut self, x: f64, y: f64, on: Value) -> Answer {
        self.order("/v1/touch", json!({"fingers": [[[x, y, 0], [x, y, 20]]], "on": on}))
    }
}

mod the_made_up_phone {
    use super::*;

    #[test]
    fn it_only_answers_to_its_token_and_never_to_a_page() {
        let fake = Fake::start();
        let status = |headers: &str| Line::with(&fake).say("GET", "/v1/state", headers, "").status;
        let known = format!("Authorization: Bearer {}\r\n", fake.token());
        assert_eq!(status(&known), 200);
        assert_eq!(status(""), 401);
        assert_eq!(status("Authorization: Bearer something else\r\n"), 401);
        assert_eq!(status(&format!("{known}Origin: http://example.com\r\n")), 403);
        assert_eq!(Line::with(&fake).ask("/v1/what").status, 404);
        assert_eq!(Line::with(&fake).order("/v1/touch", json!({"fingers": []})).status, 400);
        assert_eq!(fake.asked("/v1/state"), 1, "whoever is not let in asks nothing");
    }

    #[test]
    fn a_touch_and_some_text_change_its_world() {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::field("Title", [16.0, 120.0, 370.0, 44.0]), Item::button("Done", [300.0, 60.0, 80.0, 44.0])]);
            phone.when_touched("Done", |phone| phone.notice("Saved", &["OK"]));
        }
        let mut line = Line::with(&fake);
        let there = line.ask("/v1/at?x=100&y=140").json()["lineage"][0].clone();
        assert_eq!((there["role"].as_str(), there["label"].as_str()), (Some("Edit"), Some("Title")));
        assert_eq!(line.order("/v1/type", json!({"text": "Buy"})).status, 409, "nothing has the keyboard yet");
        assert_eq!(line.tap(100.0, 140.0, there.clone()).status, 200);
        assert_eq!(line.ask("/v1/state").json()["focus"]["label"], "Title");
        assert_eq!(line.order("/v1/type", json!({"text": "Buy milk", "into": there})).status, 200);
        assert_eq!(line.tap(340.0, 80.0, there.clone()).json()["error"], "moved", "it is not what is there");
        assert_eq!(line.tap(340.0, 80.0, Value::Null).status, 200);
        assert_eq!(line.ask("/v1/state").json()["app"]["id"], fake::HOME, "a notice is of the system");
        assert_eq!(line.ask("/v1/controls?name=o").json()["controls"].as_array().unwrap().len(), 1);
        assert_eq!(fake.phone().item("Title").value, "Buy milk");
        assert_eq!(fake.done(), ["tap Title", "type Buy milk", "tap Done"]);
    }

    #[test]
    fn the_same_screen_gives_the_same_picture() {
        let fake = Fake::start();
        let mut line = Line::with(&fake);
        let started = Instant::now();
        let first = line.ask("/v1/screen?quality=60");
        println!("a picture of {} bytes in {:?}", first.body.len(), started.elapsed());
        assert_eq!((first.header("X-Size"), first.header("X-Turn"), first.header("X-App")), (Some("402x874"), Some("1"), Some(fake::HOME)));
        let hash = first.header("X-Hash").unwrap().to_string();
        assert_eq!(line.ask(&format!("/v1/screen?quality=60&seen={hash}")).status, 304);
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
        fake.unplug();
        assert_eq!(line.stream.read(&mut [0]).unwrap_or(0), 0, "it is cut");
        assert!(TcpStream::connect(("127.0.0.1", fake.port())).is_err());
        fake.plug();
        assert_eq!(Line::with(&fake).ask("/v1/hello").status, 200);
    }
}
