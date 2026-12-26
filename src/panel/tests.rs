//! The window of the settings through its real port, with the whole session running over fake parts: who must get nothing
//! gets nothing, and each thing that is changed counts at once, in the app and in the file.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;

use super::*;
use crate::companion::Companion;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::event::{Event, EventKind};
use crate::core::lessons::Lessons;
use crate::core::memory::Change;
use crate::core::rejection::Rejection;
use crate::entry::Entry;
use crate::live::tests::{App, app};
use crate::openai::fake::Fake;
use crate::panel::window::{Way, Window};
use crate::run::tests::until;

/// Opening with the computer, in memory.
pub mod autostart {
    use std::sync::atomic::{AtomicBool, Ordering};

    static ON: AtomicBool = AtomicBool::new(false);

    pub fn is_on() -> bool {
        ON.load(Ordering::SeqCst)
    }

    pub fn set(on: bool) -> Result<(), String> {
        ON.store(on, Ordering::SeqCst);
        Ok(())
    }

    pub fn by_hand() -> Option<String> {
        None
    }
}

const TOKEN: &str = "the-token-of-local-control-which-is-not-a-key";
const JSON_BODY: (&str, &str) = ("Content-Type", "application/json");
/// The same key with another name on the Mac.
const OTHER_KEY: (&str, &str) = if cfg!(target_os = "macos") { ("right_option", "Right Option") } else { ("f13", "F13") };

struct Answer {
    status: u16,
    /// In lowercase.
    head: String,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or("").to_string()
    }

    fn seal(&self) -> Option<&str> {
        self.head.lines().find_map(|line| line.strip_prefix("x-panel-seal: "))
    }
}

/// A request as it is written, whatever it says.
fn raw(port: u16, request: &str) -> Answer {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
    // Long answers come in pieces.
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") {
        let mut lines = body.split("\r\n");
        let mut whole = String::new();
        while let (Some(_), Some(piece)) = (lines.next(), lines.next()) {
            whole.push_str(piece);
        }
        whole
    } else {
        body.to_string()
    };
    Answer { status, head: head.to_lowercase(), body }
}

/// With exactly these headers, besides the ones that say how long it is.
fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
    let headers: String = headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
    raw(port, &format!("{method} {path} HTTP/1.1\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()))
}

struct Room {
    a: App,
    entry: Entry,
    lessons: Arc<Lessons>,
    /// The one of the settings, which is not the one of local control.
    port: u16,
}

impl Room {
    fn new(name: &str, settings: &str, key: Option<&str>) -> Room {
        let a = app(&format!("panel-{name}"), settings, key);
        let lessons = Arc::new(Lessons::in_memory());
        let entry = Entry::start(0, TOKEN.into(), a.shell.clone(), lessons.clone(), a.memory.clone(), a.log.clone(), None).unwrap();
        entry.panel().invitation().unwrap();
        let port = entry.panel().door.address().rsplit(':').next().unwrap().parse().unwrap();
        Room { a, entry, lessons, port }
    }

    fn ticket(&self) -> String {
        let address = self.entry.panel().invitation().unwrap();
        let (page, ticket) = address.split_once('#').unwrap();
        assert_eq!(page, format!("http://127.0.0.1:{}/panel", self.port));
        ticket.to_string()
    }

    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        send(self.port, method, path, headers, body)
    }

    /// Asks local control, at its port.
    fn control(&self, method: &str, path: &str, token: &str, more: &[(&str, &str)]) -> Answer {
        let (host, token) = (format!("127.0.0.1:{}", self.entry.port()), format!("Bearer {token}"));
        let headers: Vec<(&str, &str)> = [("Host", host.as_str()), ("Authorization", &token)].iter().chain(more).copied().collect();
        send(self.entry.port(), method, path, &headers, "")
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// As the page of the panel asks for it in a browser.
    fn page(&self, key: &str, method: &str, path: &str, body: &str) -> Answer {
        let (host, origin) = (self.host(), self.origin());
        let mut headers = vec![("Host", host.as_str()), (door::KEY, key), ("Sec-Fetch-Site", "same-origin"), ("Sec-Fetch-Mode", "cors")];
        if method == "POST" {
            headers.extend([("Origin", origin.as_str()), JSON_BODY]);
        }
        self.ask(method, path, &headers, body)
    }

    fn enter(&self) -> String {
        let answer = self.page("", "POST", "/panel/enter", &json!({"ticket": self.ticket()}).to_string());
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()["key"].as_str().unwrap().to_string()
    }

    fn change(&self, key: &str, what: &str, value: Value) -> Answer {
        self.page(key, "POST", "/panel/change", &json!({"what": what, "value": value}).to_string())
    }

    /// Changes something that has to be fine, and gives the state that comes back.
    fn changed(&self, key: &str, what: &str, value: Value) -> Value {
        let answer = self.change(key, what, value);
        assert_eq!(answer.status, 200, "{what}: {}", answer.body);
        answer.json()["state"].clone()
    }

    fn state(&self, key: &str) -> Value {
        let answer = self.page(key, "GET", "/panel/state", "");
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()
    }

    fn logged(&self) -> String {
        self.a.logged.lock().unwrap().iter().map(|l| format!("{l}\n")).collect()
    }
}

#[test]
fn a_page_of_another_site_gets_nothing() {
    let r = Room::new("attack", "voice_languages = es\nbudget_usd = 2\n", Some("one"));
    let (key, ticket) = (r.enter(), r.ticket());
    let (host, own) = (r.host(), r.origin());
    let before = r.a.text();
    let raise = r#"{"what": "limit", "value": 9999}"#;
    let hold = r#"{"what": "paused", "value": true}"#;
    let come_in = json!({"ticket": ticket}).to_string();
    let keyed = (door::KEY, key.as_str());
    let mine = ("Host", host.as_str());
    let from_here = ("Origin", own.as_str());

    // Even with the key or a good ticket, which it cannot have.
    let refused = |headers: &[(&str, &str)], status: u16, why: &str| {
        for (method, path, body) in [
            ("GET", "/panel/state", ""),
            ("GET", "/panel/memory", ""),
            ("GET", "/panel/screens", ""),
            ("GET", "/panel/texts", ""),
            ("GET", "/panel/page.js", ""),
            ("GET", "/panel/icon.png", ""),
            ("GET", "/panel/drop/idle", ""),
            ("POST", "/panel/change", raise),
            ("POST", "/panel/change", hold),
            ("POST", "/panel/enter", come_in.as_str()),
        ] {
            let answer = r.ask(method, path, headers, body);
            assert_eq!((answer.status, answer.error().as_str()), (status, why), "{method} {path} {headers:?}");
            assert!(!answer.body.contains("key\":") && !answer.head.contains("access-control") && answer.seal().is_none(), "{headers:?}");
        }
    };
    // A name of the attacker that leads here (DNS rebinding): its page is «same-origin» with itself.
    let port = r.port;
    for name in [format!("evil.example:{port}"), "evil.example".into(), format!("localhost:{port}"), "127.0.0.1".into(), format!("127.0.0.1.evil.example:{port}"), format!("[::1]:{port}"), format!("0.0.0.0:{port}"), format!("2130706433:{port}"), String::new()] {
        let itself = format!("http://{name}");
        refused(&[("Host", &name), ("Origin", &itself), ("Sec-Fetch-Site", "same-origin"), JSON_BODY, keyed], 403, "host");
        refused(&[("Host", &name), from_here, JSON_BODY, keyed], 403, "host");
    }
    refused(&[from_here, JSON_BODY, keyed], 403, "host");
    // A page of any other site, also of another port of this computer, or one that hides where it is.
    for origin in ["http://evil.example", "https://evil.example", "null", "", &format!("https://127.0.0.1:{port}"), &format!("http://localhost:{port}"), "http://127.0.0.1", "http://127.0.0.1:1", &format!("{own}.evil.example"), &format!("{own}/"), &format!(" {own}, http://evil.example")] {
        refused(&[mine, ("Origin", origin), JSON_BODY, keyed], 403, "origin");
    }
    // What a browser sends without `Origin`: images, scripts, styles and frames of others.
    for site in ["cross-site", "same-site", "odd"] {
        for (mode, dest) in [("no-cors", "script"), ("no-cors", "image"), ("navigate", "document"), ("navigate", "iframe"), ("cors", "empty")] {
            refused(&[mine, from_here, ("Sec-Fetch-Site", site), ("Sec-Fetch-Mode", mode), ("Sec-Fetch-Dest", dest), JSON_BODY, keyed], 403, "site");
        }
    }
    // Two of something: the browser and the app could each look at one.
    refused(&[mine, mine, from_here, JSON_BODY, keyed], 400, "header");
    refused(&[mine, from_here, ("Origin", "http://evil.example"), JSON_BODY, keyed], 400, "header");
    refused(&[mine, from_here, ("Sec-Fetch-Site", "same-origin"), ("Sec-Fetch-Site", "cross-site"), JSON_BODY, keyed], 400, "header");

    let post = |headers: &[(&str, &str)], body: &str| {
        let answer = r.ask("POST", "/panel/change", headers, body);
        (answer.status, answer.error())
    };
    // A form sends no JSON, and what is not from a page has no business writing here.
    assert_eq!(post(&[mine, JSON_BODY, keyed], raise), (403, "origin".into()));
    for kind in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x", "text/plain; application/json", ""] {
        assert_eq!(post(&[mine, from_here, ("Content-Type", kind), keyed], raise), (415, "type".into()), "{kind}");
    }
    assert_eq!(post(&[mine, from_here, keyed], raise), (415, "type".into()));
    // Without the key, with another one, with two, or with the one of local control.
    for wrong in [&[][..], &[(door::KEY, "")], &[(door::KEY, &key[1..])], &[(door::KEY, TOKEN)], &[("Authorization", &format!("Bearer {TOKEN}"))], &[("Cookie", &format!("key={key}"))]] {
        let headers: Vec<(&str, &str)> = [mine, from_here, JSON_BODY].iter().chain(wrong).copied().collect();
        assert_eq!(post(&headers, raise), (401, "key".into()), "{wrong:?}");
    }
    assert_eq!(post(&[mine, from_here, JSON_BODY, keyed, keyed], raise), (400, "header".into()));
    assert_eq!(r.ask("GET", &format!("/panel/state?key={key}"), &[mine], "").error(), "key");
    // The question that a browser asks before sending a header of its own: nobody says yes.
    let asked = [mine, ("Origin", "http://evil.example"), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "x-panel-key")];
    let answer = r.ask("OPTIONS", "/panel/change", &asked, "");
    assert!(answer.status == 403 && !answer.head.contains("access-control"), "{}", answer.head);

    assert_eq!(r.a.text(), before);
    assert_eq!(r.a.live.config().cap_usd, 2.0);
    assert!(!r.a.shell.is_paused());
    // The ticket was not spent by any of them, and the window goes on.
    assert_eq!(r.page("", "POST", "/panel/enter", &come_in).status, 200);
    assert_eq!(r.page(&key, "GET", "/panel/state", "").status, 200);
}

#[test]
fn the_page_is_empty_and_nobody_can_frame_it() {
    let r = Room::new("page", "words = Agora\n", Some("one"));
    let host = r.host();
    let mine = ("Host", host.as_str());
    // A link of another site can lead the user to it, but not put it inside.
    let from = |dest| [mine, ("Sec-Fetch-Site", "cross-site"), ("Sec-Fetch-Mode", "navigate"), ("Sec-Fetch-Dest", dest)];
    let page = r.ask("GET", "/panel", &from("document"), "");
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<title>Skydive for All</title>") && !page.body.contains("Agora") && !page.body.contains("{app}"));
    for dest in ["iframe", "frame", "embed", "object"] {
        assert_eq!(r.ask("GET", "/panel", &from(dest), "").status, 403, "{dest}");
    }
    // Nothing of the page comes from outside, nor is written inside: the policy would not let it run.
    let (html, css, script) = (PAGE, include_str!("page/page.css"), include_str!("page/page.js"));
    assert!(!html.contains("<style") && !html.contains("style=") && html.matches("<script").count() == 1 && html.contains("<script src=\"/panel/page.js\" defer></script>"));
    for text in [html, css, script] {
        assert!(!text.contains("http:") && !text.contains("https:") && !text.contains("url("));
    }
    for way in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "Function(", "localStorage", "cookie"] {
        assert!(!script.contains(way), "{way}");
    }

    let key = r.enter();
    let answers = [
        r.page("", "GET", "/panel", ""),
        r.page("", "GET", "/panel/page.css", ""),
        r.page("", "GET", "/panel/page.js", ""),
        r.page("", "GET", "/panel/texts", ""),
        r.page(&key, "GET", "/panel/state", ""),
        r.page(&key, "GET", "/panel/nothing", ""),
        r.page(&key, "GET", "/panel/../token", ""),
        r.page(&key, "PUT", "/panel/change", "{}"),
        r.page(&key, "HEAD", "/panel/state", ""),
        r.page("", "GET", "/panel/state", ""),
        r.ask("GET", "/panel", &[("Host", "evil.example")], ""),
    ];
    assert_eq!(answers.iter().map(|a| a.status).collect::<Vec<_>>(), [200, 200, 200, 200, 200, 404, 404, 405, 405, 401, 403]);
    for answer in &answers {
        for (name, value) in HEADERS {
            assert!(answer.head.contains(&format!("{}: {}\r\n", name.to_lowercase(), value.to_lowercase())) || answer.head.ends_with(&format!("{}: {}", name.to_lowercase(), value.to_lowercase())), "{name}\n{}", answer.head);
        }
        assert!(!answer.head.contains("access-control") && !answer.head.contains("set-cookie"));
    }
}

/// With forced colours (the high contrast of Windows) there are no shadows, and the edge of the fields and of the lists is one.
#[test]
fn everything_that_is_written_or_pressed_has_an_edge_in_high_contrast() {
    let css = include_str!("page/page.css");
    let forced = css.split("@media (forced-colors: active) {").nth(1).unwrap().split("\n}").next().unwrap();
    let rules = || forced.lines().filter_map(|line| line.split_once('{'));
    let has_edge = |what: &str| rules().any(|(whom, how)| whom.split(',').any(|w| w.trim() == what) && how.contains("border: 1px solid"));
    let without: Vec<&str> = [".btn", ".main", ".sw", ".txt", "select"].into_iter().filter(|what| !has_edge(what)).collect();
    assert!(without.is_empty(), "nobody sees where these are: {without:?}");
}

#[test]
fn a_ticket_opens_once_and_each_door_has_its_own_key() {
    let r = Room::new("doors", "", Some("one"));
    let ticket = r.ticket();
    let come_in = |ticket: &str| r.page("", "POST", "/panel/enter", &json!({"ticket": ticket}).to_string());
    if cfg!(target_os = "linux") {
        // Another user of the computer has read it, and does not spend it.
        assert_eq!(r.entry.panel().door.enter(&ticket, ([127, 0, 0, 1], 1).into()), Err((401, "ticket")));
    }
    let first = come_in(&ticket);
    assert_eq!(first.status, 200);
    let key = first.json()["key"].as_str().unwrap().to_string();
    assert!(key.len() == 64 && key != ticket);
    for wrong in [ticket.as_str(), "", "0", TOKEN, key.as_str()] {
        assert_eq!((come_in(wrong).status, come_in(wrong).error().as_str()), (401, "ticket"), "{wrong}");
    }
    let late = r.ticket();
    r.entry.panel().door.expire();
    assert_eq!(come_in(&late).status, 401);
    // Neither the key of a window nor a ticket is worth anything at local control, which goes on without web pages.
    for wrong in [key.as_str(), late.as_str()] {
        assert_eq!(r.control("GET", "/status", wrong, &[]).status, 401);
    }
    assert_eq!(r.control("GET", "/status", TOKEN, &[("Origin", &r.origin())]).status, 403);
    assert_eq!(r.control("GET", "/status", TOKEN, &[]).status, 200);
    // Bodies that are not what they should be.
    for (body, why) in [("", "json"), ("[]", "json"), ("{", "json"), ("\"x\"", "json"), (&"x".repeat(70 * 1024), "body")] {
        let answer = r.page(&key, "POST", "/panel/change", body);
        assert_eq!((answer.status, answer.error().as_str()), (400, why));
    }
    // None of the keys is in the log.
    let log = r.logged();
    assert!(log.contains("panel_request"));
    for secret in [&ticket, &key, first.seal().unwrap(), &late, TOKEN] {
        assert!(!log.contains(secret));
    }
}

/// While the app was closed, another user of the computer could have the port that the settings are going to have, if it
/// could be known, and leave something in the browser of this one.
#[test]
fn the_settings_have_a_port_of_their_own_from_the_first_window() {
    let a = app("panel-port", "", Some("one"));
    let new = || Entry::start(0, TOKEN.into(), a.shell.clone(), Arc::new(Lessons::in_memory()), a.memory.clone(), Log::none(), None).unwrap();
    let entry = new();
    let place = |entry: &Entry| entry.panel().invitation().unwrap().split_once("/panel#").unwrap().0.to_string();
    assert_eq!(entry.panel().door.address(), "http://127.0.0.1:0", "nobody has opened them");
    let first = place(&entry);
    assert!(place(&entry) == first && first != format!("http://127.0.0.1:{}", entry.port()) && place(&new()) != first);
    // At the one of local control there is nothing of them.
    let host = format!("127.0.0.1:{}", entry.port());
    for path in ["/panel", "/panel/page.js", "/panel/state"] {
        assert_eq!(send(entry.port(), "GET", path, &[("Host", &host)], "").status, 401);
        assert_eq!(send(entry.port(), "GET", path, &[("Host", &host), ("Authorization", &format!("Bearer {TOKEN}"))], "").status, 404);
    }
    let host = first.strip_prefix("http://").unwrap();
    let port_of = |place: &str| place.rsplit(':').next().unwrap().parse().unwrap();
    assert_eq!(send(port_of(&first), "GET", "/panel", &[("Host", host)], "").status, 200);
    // With the app closed nobody is there. At that very moment, another test can take it.
    let leaves_it = |mut entry: Entry| {
        let port = port_of(&place(&entry));
        entry.close();
        crate::http::listen(port).is_ok()
    };
    assert!(leaves_it(entry) || leaves_it(new()));
}

/// Whoever takes the port once the app is closed does not have it, and the window that is still open tells them nothing.
#[test]
fn each_answer_to_a_window_carries_the_seal_of_the_app() {
    let r = Room::new("seal", "", Some("one"));
    let come_in = || r.page("", "POST", "/panel/enter", &json!({"ticket": r.ticket()}).to_string());
    let (first, second) = (come_in(), come_in());
    let key = |answer: &Answer| answer.json()["key"].as_str().unwrap().to_string();
    let seal = first.seal().unwrap();
    assert!(seal.len() == 64 && seal != key(&first) && Some(seal) != second.seal());
    let ask = |key: &str, method: &str, path: &str, body: &str| r.page(key, method, path, body);
    for (method, path, body, status) in [
        ("GET", "/panel/state", "", 200),
        ("GET", "/panel/memory", "", 200),
        ("GET", "/panel/screens", "", 200),
        ("GET", "/panel/texts", "", 200),
        ("GET", "/panel/nothing", "", 404),
        ("POST", "/panel/change", r#"{"what": "steps", "value": 40}"#, 200),
        ("POST", "/panel/change", r#"{"what": "steps", "value": "x"}"#, 400),
    ] {
        let known = ask(&key(&first), method, path, body);
        assert_eq!((known.status, known.seal()), (status, Some(seal)), "{path}");
        assert!(!known.body.contains(seal), "{path}");
        assert_eq!(ask(&key(&second), method, path, body).seal(), second.seal(), "{path}");
        assert_eq!(ask("wrong", method, path, body).seal(), None, "{path}");
    }
}

/// A page of anybody can lead the user here again and again.
#[test]
fn whoever_has_no_key_does_not_fill_the_log() {
    let r = Room::new("noise", "", None);
    let host = r.host();
    let lines = || r.a.logged.lock().unwrap().iter().filter(|l| l["path"].as_str().is_some_and(|p| p.starts_with("/panel"))).count();
    let mine = ("Host", host.as_str());
    let link = [mine, ("Sec-Fetch-Site", "cross-site"), ("Sec-Fetch-Mode", "navigate"), ("Sec-Fetch-Dest", "document")];
    for path in ["/panel", "/panel?a=1"] {
        assert_eq!(r.ask("GET", path, &link, "").status, 200);
    }
    for path in ["/panel/page.js", "/panel/page.css", "/panel/texts"] {
        assert_eq!(r.page("", "GET", path, "").status, 200);
    }
    assert_eq!(lines(), 0, "it says nothing of anybody");
    for _ in 0..Visits::MOST_REFUSED / 2 {
        for (answer, status) in [
            (r.ask("GET", "/panel", &[mine, mine], ""), 400),
            (r.page("", "POST", "/panel/enter", "{"), 400),
            (r.page("", "GET", "/panel/nothing", ""), 401),
            (r.ask("PUT", "/panel", &[mine], ""), 401),
        ] {
            assert_eq!(answer.status, status, "{}", answer.body);
        }
    }
    assert_eq!(lines(), Visits::MOST_REFUSED);
    r.enter();
    assert_eq!(lines(), Visits::MOST_REFUSED + 1, "whoever comes in is always there");
}

#[test]
fn each_setting_counts_at_once() {
    let first = "# mine\nvoice_languages = es\nwords = Pixel   # my phone\nmystery = 7\nbudget_usd = 2\n";
    let r = Room::new("settings", first, Some("one"));
    let key = r.enter();
    let (a, live) = (&r.a, &r.a.live);
    let s = r.state(&key);
    assert_eq!(s["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!((&s["key"]["is"], &s["app"]["title"], &s["old"]), (&json!("kept"), &json!(ui().ready()), &json!(false)));
    assert_eq!((&s["voice"]["languages"], &s["voice"]["words"], &s["voice"]["auto"]), (&json!(["es"]), &json!(["Pixel"]), &json!(false)));
    a.news();

    // The talk key, in the keyboard of the system.
    let s = r.changed(&key, "talk_key", json!(OTHER_KEY.0));
    assert_eq!(s["voice"]["key"], OTHER_KEY.0);
    assert_eq!(a.news(), [format!("key {:?}", Some((OTHER_KEY.1, true)))]);
    // Not one that the app would not hear.
    let taken = r.change(&key, "talk_key", json!(crate::core::talk::TalkKey::choices().last().unwrap().word()));
    assert_eq!((taken.status, taken.error().as_str()), (409, "taken"));
    assert!(a.news().is_empty() && live.config().talk_key.word() == OTHER_KEY.0);
    // The languages and the names, in the transcription.
    r.changed(&key, "voice_languages", json!(["es", "fr"]));
    assert_eq!(a.news(), [r#"languages ["es", "fr"]"#, r#"voice one ["es", "fr"] ["Pixel"]"#]);
    let s = r.changed(&key, "words", json!(["Pixel", "Agora", "pixel"]));
    assert_eq!(s["voice"]["words"], json!(["Pixel", "Agora"]));
    assert_eq!(a.news(), [r#"voice one ["es", "fr"] ["Pixel", "Agora"]"#]);
    assert_eq!(r.changed(&key, "voice_languages", json!([]))["voice"]["auto"], true);
    // Hands-free, with the microphone.
    assert_eq!(r.changed(&key, "hands_free", json!(true))["voice"]["hands_free"], true);
    assert!(until(|| a.voice.mic.is_open()));
    assert_eq!(r.changed(&key, "hands_free", json!(false))["voice"]["hands_free"], false);
    assert!(until(|| !a.voice.mic.is_open()));
    // The drawing.
    let s = r.changed(&key, "mark_color", json!("green"));
    assert_eq!((&s["pen"]["color"], &s["pen"]["rgb"]), (&json!("green"), &json!("#19b35b")));
    assert_eq!(r.changed(&key, "mark_width", json!(6.5))["pen"]["width"], 6.5);
    assert_eq!((live.config().pen.color, live.config().pen.width), ([25, 179, 91], 6.5));
    assert_eq!(r.changed(&key, "mark_follow", json!(false))["pen"]["follows"], false);
    assert!(!live.config().pen.follows);
    // The memory, the limit and the rest.
    assert_eq!(r.changed(&key, "memory", json!(false))["memory"]["on"], false);
    assert!(!a.memory.is_enabled());
    assert_eq!(r.changed(&key, "memory", json!(true))["memory"]["on"], true);
    assert_eq!(r.changed(&key, "limit", json!("7,50"))["spending"], json!({"total": 0.0, "limit": 7.5}));
    assert_eq!(r.changed(&key, "drop", json!("still"))["general"]["drop"], "still");
    assert_eq!(live.config().companion, Companion::Still);
    assert_eq!(r.changed(&key, "steps", json!(40))["general"]["steps"], 40);
    assert_eq!(a.session.run.max_turns(), 40);
    assert_eq!(r.changed(&key, "autostart", json!(true))["general"]["autostart"], true);
    assert_eq!(r.changed(&key, "autostart", json!(false))["general"]["autostart"], false);
    // The pause: nobody listens, and the key is a normal one.
    a.news();
    let s = r.changed(&key, "paused", json!(true));
    assert_eq!(s["app"]["paused"], true);
    assert_eq!(a.news(), ["key None"]);
    assert!(a.shell.is_paused() && !a.session.run.has_voice());
    // On hold too things are changed, for later.
    assert_eq!(r.changed(&key, "hands_free", json!(true))["voice"]["hands_free"], true);
    assert!(!a.voice.mic.is_open());
    assert_eq!(r.changed(&key, "paused", json!(false))["app"]["paused"], false);
    assert!(until(|| a.voice.mic.is_open()));
    r.changed(&key, "hands_free", json!(false));

    let text = a.text();
    assert!(text.starts_with("# mine\nvoice_languages = auto\nwords = Pixel, Agora    # my phone\nmystery = 7\nbudget_usd = 7.5\n"), "{text}");
    for line in [&format!("talk_key = {}", OTHER_KEY.0), "mark_color = green", "mark_width = 6.5", "mark_follow = no", "memory = yes", "companion = still", "max_steps = 40"] {
        assert_eq!(text.lines().filter(|l| *l == line).count(), 1, "{line}\n{text}");
    }
}

/// It does not say that something is done when it still is not.
#[test]
fn what_is_not_in_place_says_so() {
    let r = Room::new("stuck", "", Some("one"));
    let key = r.enter();
    let control = |path: &str| r.control("POST", path, TOKEN, &[JSON_BODY]);
    let stuck = r.a.stuck();
    let (change, pause) = std::thread::scope(|s| {
        let pause = s.spawn(|| control("/pause"));
        (r.change(&key, "talk_key", json!(OTHER_KEY.0)), pause.join().unwrap())
    });
    for answer in [&change, &pause] {
        assert_eq!((answer.status, answer.error().as_str()), (504, "timeout"), "{}", answer.body);
    }
    assert_eq!(change.json()["message"], ui().panel("not_yet"));
    // The page takes that away once it is in place.
    let state = |after: &str| r.page(&key, "GET", &format!("/panel/state{after}"), "").json();
    let mut seen = state("");
    assert_eq!(seen["settled"], false);
    drop(stuck);
    // One change and then the other.
    for _ in 0..3 {
        if seen["settled"] == false {
            seen = state(&format!("?after={}", seen["now"]));
        }
    }
    assert_eq!(seen["settled"], true);
    assert!(r.a.live.wait(5000.0) && r.a.shell.is_paused());
    assert_eq!((control("/resume").status, r.change(&key, "talk_key", json!(OTHER_KEY.0)).status), (200, 200));
}

#[test]
fn what_fails_is_said_until_something_that_can_fix_it_changes() {
    let r = Room::new("failed", "", Some("one"));
    let key = r.enter();
    r.a.shell.event(&Event::new(EventKind::Failed, 1).reason(Rejection::BudgetSpent));
    let trouble = |state: Value| state["app"]["trouble"].clone();
    let why = json!(Rejection::BudgetSpent.user_text(ui()));
    assert_eq!(trouble(r.state(&key)), why);
    assert_eq!(trouble(r.changed(&key, "mark_width", json!(6.5))), why);
    assert_eq!(trouble(r.changed(&key, "limit", json!(20))), json!(null));
}

#[test]
fn with_learning_turned_off_what_was_asked_leaves_the_disk() {
    let r = Room::new("not-learning", "", Some("one"));
    let (key, file) = (r.enter(), r.a.data.join("conversation.json"));
    let asked = json!({"at": crate::core::clock::wall_ms(now_ms()), "app": "chrome", "asked": ["x"], "end": "Done"});
    r.a.memory.conversation.add(serde_json::from_value(asked).unwrap(), true);
    assert!(file.exists());
    r.changed(&key, "memory", json!(false));
    assert!(!file.exists());
}

#[test]
fn nonsense_changes_nothing() {
    let r = Room::new("nonsense", "voice_languages = es\nbudget_usd = 2\n", Some("one"));
    let key = r.enter();
    let (before, limit) = (r.a.text(), r.a.live.config().cap_usd);
    for (what, value) in [
        ("paused", json!("yes")),
        ("hands_free", json!(1)),
        ("talk_key", json!("escape")),
        ("talk_key", json!("f13\nbudget_usd = 9")),
        ("voice_languages", json!("es")),
        ("voice_languages", json!(["klingon"])),
        ("voice_languages", json!(["es", "auto"])),
        ("words", json!(["a, b"])),
        ("words", json!(["a # b"])),
        ("words", json!(["a\nbudget_usd = 9"])),
        ("words", json!([1])),
        // Only in the phone itself: here it is for the file, with other names.
        ("blocked_apps", json!(["caudal"])),
        ("mark_color", json!("#ff0000")),
        ("mark_color", json!("red; }")),
        ("mark_width", json!(99)),
        ("mark_width", json!("6")),
        ("memory", json!(null)),
        ("catalog", json!("perhaps")),
        ("limit", json!("-1")),
        ("limit", json!("lots")),
        ("limit", json!([])),
        ("key", json!("")),
        ("key", json!("sk- with spaces inside")),
        ("key", json!("x\r\nHost: evil")),
        ("key", json!("x".repeat(500))),
        ("drop", json!("maybe")),
        ("cursor", json!(true)),
        ("steps", json!(-1)),
        ("steps", json!(100000)),
        ("language", json!("fr")),
        ("screen", json!({"id": "DP-1", "seen": false})),
        ("open_on", json!("DP-1")),
        ("open_on", json!("usual\nbudget_usd = 9")),
        ("model", json!("simulated")),
        ("api_url", json!("http://evil.example")),
        ("budget_usd", json!("9")),
        ("", json!(true)),
    ] {
        let answer = r.change(&key, what, value.clone());
        assert_eq!(answer.status, 400, "{what} {value}: {}", answer.body);
        assert!(!answer.json()["message"].as_str().unwrap().is_empty(), "{what} says nothing");
    }
    assert_eq!((r.a.text(), r.a.live.config().cap_usd), (before, limit));
    assert!(!r.a.shell.is_paused() && r.a.news().is_empty() && r.state(&key)["blocked_apps"].is_null());
}

/// The button of the page while it acts.
#[test]
fn the_page_stops_what_it_is_doing() {
    let r = Room::new("stops", "voice_languages = es\n", Some("one"));
    let key = r.enter();
    let app = &r.state(&key)["app"];
    assert_eq!((&app["busy"], &app["stops"], &app["light"]), (&json!(false), &json!(false), &json!("idle")));
    r.a.shell.submit("wait for me");
    r.a.session.wait_for(EventKind::Command);
    r.a.session.events.lock().unwrap().iter().for_each(|e| r.a.shell.event(e));
    let app = &r.state(&key)["app"];
    assert_eq!((&app["busy"], &app["stops"], &app["light"]), (&json!(true), &json!(true), &json!("working")));
    let app = &r.changed(&key, "stop", json!(true))["app"];
    assert_eq!((&app["busy"], &app["stops"], &app["paused"]), (&json!(false), &json!(false), &json!(false)));
    r.a.session.wait_for(EventKind::Stopped);
    assert_eq!(r.a.shell.status()["phase"], "stopped");
    // The hand that goes to the button takes the computer on its way.
    r.a.shell.event(&Event::new(EventKind::Instruction, 98));
    r.a.shell.event(&Event::new(EventKind::Stopped, 98).reason(Rejection::TakeoverMove));
    assert_eq!(r.state(&key)["app"]["stops"], true);
    assert_eq!(r.changed(&key, "stop", json!(true))["app"]["stops"], false);
    assert_eq!((&r.a.shell.status()["phase"], &r.a.shell.status()["resumable"]), (&json!("stopped"), &json!(false)));
    // It ended just before they pressed: how it ended stays.
    r.a.shell.event(&Event::new(EventKind::Finished, 99).note("Calculator open"));
    r.changed(&key, "stop", json!(true));
    assert_eq!(r.a.shell.status()["phase"], "done");
    assert_eq!(r.changed(&key, "paused", json!(true))["app"]["light"], "resting");
}

/// The page has no picture of the drop: it asks for each light.
#[test]
fn the_page_gets_the_drop_that_the_app_paints() {
    let r = Room::new("drop", "", None);
    for word in ["idle", "listening", "thinking", "working", "happy", "worried", "resting"] {
        let answer = r.page("", "GET", &format!("/panel/drop/{word}"), "");
        assert!(answer.status == 200 && answer.head.contains("application/octet-stream"), "{word}: {}", answer.head);
        // Whoever has no key can ask for it as many times as they want: it is painted once.
        let state = GateState::of(word).unwrap();
        assert!(std::ptr::eq(drop_in(state), drop_in(state)) && drop_in(state) == companion::picture(state, DROP_SIDE), "{word}");
    }
    let key = r.enter();
    assert_eq!(r.page(&key, "GET", "/panel/drop/asleep", "").status, 404);
}

/// The model sees this window like any other, and presses where it wants.
#[test]
fn while_it_acts_only_what_quiets_it_works() {
    let r = Room::new("busy", "voice_languages = es\nbudget_usd = 2\n", Some("one"));
    let key = r.enter();
    // The capsule hears what the session tells.
    let tell = || r.a.session.events.lock().unwrap().iter().for_each(|e| r.a.shell.event(e));
    assert_eq!(r.changed(&key, "hands_free", json!(true))["voice"]["hands_free"], true);
    r.a.shell.submit("wait for me");
    r.a.session.wait_for(EventKind::Command);
    tell();
    assert_eq!(r.state(&key)["app"]["busy"], true);
    assert_eq!(r.changed(&key, "hands_free", json!(false))["voice"]["hands_free"], false);
    for (what, value) in [("limit", json!(9999)), ("hands_free", json!(true)), ("key", json!("sk-another-one")), ("forget_asked", json!(true))] {
        let answer = r.change(&key, what, value);
        assert_eq!((answer.status, answer.error().as_str()), (409, "busy"), "{what}");
        assert!(!answer.json()["message"].as_str().unwrap().is_empty());
    }
    assert_eq!(r.a.live.config().cap_usd, 2.0);
    let s = r.changed(&key, "paused", json!(true));
    assert_eq!((&s["app"]["paused"], &s["app"]["busy"]), (&json!(true), &json!(false)));
    r.a.session.wait_for(EventKind::Stopped);
    tell();
    assert_eq!(r.changed(&key, "limit", json!(3))["spending"]["limit"], 3.0);
    // Its last click arrives when the task is already over.
    r.changed(&key, "paused", json!(false));
    for kind in [EventKind::Instruction, EventKind::Posted, EventKind::Answered] {
        r.a.shell.event(&crate::core::event::Event::new(kind, 9));
    }
    assert_eq!(r.state(&key)["app"]["busy"], false);
    assert_eq!(r.change(&key, "limit", json!(9999)).error(), "busy");
    assert!(until(|| r.change(&key, "limit", json!(4)).status == 200));
}

#[test]
fn the_openai_key_goes_in_and_never_comes_out() {
    let openai = Fake::start(true, |_| vec![]);
    let settings = |address: &str| format!("voice_languages = es\napi_url = {address}\n");
    let secret = "sk-a.secret.of.nobody";
    let r = Room::new("key", &settings(&openai.base), None);
    let key = r.enter();
    let s = r.state(&key);
    assert_eq!((&s["key"]["is"], s["voice"]["hands_free"].as_bool()), (&json!("none"), Some(false)));
    assert_eq!(r.change(&key, "hands_free", json!(true)).status, 409);
    // Pasted with a line at the end, as it comes from a page.
    let answer = r.change(&key, "key", json!(format!(" {secret}\n")));
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!((answer.json()["state"]["key"]["is"].as_str(), answer.json()["ok"].as_bool()), (Some("kept"), Some(true)));
    assert_eq!(*openai.seen.authorizations.lock().unwrap(), [format!("Bearer {secret}")]);
    assert!(openai.seen.http.lock().unwrap().is_empty() && openai.seen.socket.lock().unwrap().is_empty(), "asking costs nothing");
    assert!(r.a.news().iter().any(|n| n == &format!("model {secret}")), "it works with it from now on");
    assert!(r.a.session.run.has_voice());

    for path in ["/panel", "/panel/state", "/panel/memory", "/panel/screens", "/panel/texts"] {
        assert!(!r.page(&key, "GET", path, "").body.contains("sk-a"), "{path}");
    }
    assert!(!answer.body.contains("sk-a") && !r.logged().contains("sk-a") && !r.a.text().contains("sk-a"));
    // Asking for it gives nothing: there is no such thing.
    for path in ["/panel/key", "/panel/change?what=key"] {
        assert_eq!(r.page(&key, "GET", path, "").status, 404, "{path}");
    }

    // One that OpenAI refuses changes nothing. It opens the connection with any key, and then it says so; some others who
    // answer in the same way do not open it.
    let refuses = at_the_other_end(|mut stream| {
        let _ = stream.read(&mut [0u8; 4096]);
        let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    for (name, address, wrong) in [("key-refused", &openai.base, "sk-wrong.of.nobody"), ("key-not-open", &refuses, secret)] {
        let r = Room::new(name, &settings(address), Some("sk-the-first-one"));
        let answer = r.change(&r.enter(), "key", json!(wrong));
        assert_eq!((answer.status, answer.error().as_str()), (409, "key"), "{name}");
        assert!(r.a.news().is_empty() && !answer.body.contains(wrong));
    }
    // Without OpenAI at the other end, or with one that says nothing, it is kept and it says so.
    let says_nothing = at_the_other_end(|stream| {
        let _ = tungstenite::accept(stream).map(|mut ws| ws.read());
    });
    for (name, address) in [("key-alone", at_the_other_end(drop)), ("key-silence", says_nothing)] {
        let r = Room::new(name, &settings(&address), Some("sk-the-first-one"));
        let answer = r.change(&r.enter(), "key", json!(secret));
        assert_eq!(answer.json()["message"], ui().panel("key_unchecked"), "{name}");
        assert!(r.a.news().iter().any(|n| n == &format!("model {secret}")));
    }
}

/// The address of somebody who is not OpenAI, and does this with each connection.
fn at_the_other_end(answer: fn(TcpStream)) -> String {
    let there = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", there.local_addr().unwrap());
    std::thread::spawn(move || there.incoming().flatten().for_each(answer));
    address
}

#[test]
fn what_it_learned_is_seen_and_forgotten() {
    let r = Room::new("memory", "", Some("one"));
    let key = r.enter();
    r.a.memory.apply(recipe("play a video about {topic}", "pon un vídeo de {tema}"), &Default::default(), "test").unwrap();
    r.a.memory.apply(Change::Fact { app: "Chrome".into(), text: "ctrl+l goes to the address bar".into() }, &Default::default(), "test").unwrap();
    r.lessons.rewrite("In Calculator, Esc clears\n<img src=x onerror=alert(1)>");
    let mark = r.state(&key)["memory"]["mark"].clone();

    let all = r.page(&key, "GET", "/panel/memory", "").json();
    assert_eq!((&all["recipes"][0]["name"], &all["recipes"][0]["factory"]), (&json!("pon un vídeo de {tema}"), &json!(false)));
    let fact = &all["facts"][0];
    assert_eq!((&fact["app"], &fact["text"]), (&json!("chrome"), &json!("ctrl+l goes to the address bar")));
    assert_eq!(all["lessons"], json!(["In Calculator, Esc clears", "<img src=x onerror=alert(1)>"]));
    assert_eq!((&all["asked"], &all["catalog"]), (&json!(0), &r.a.memory.export()["catalog"]));
    if all["catalog"].is_null() {
        assert_eq!(r.change(&key, "catalog", json!(true)).status, 400, "there is no catalog here");
    }

    sleep_ms(20.0);
    r.changed(&key, "forget_recipe", all["recipes"][0]["id"].clone());
    r.changed(&key, "forget_fact", fact["id"].clone());
    let s =r.changed(&key, "forget_lesson", json!("In Calculator, Esc clears"));
    assert_ne!(s["memory"]["mark"], mark, "the page learns that the list is another");
    let all = r.page(&key, "GET", "/panel/memory", "").json();
    assert_eq!((&all["facts"], all["lessons"].as_array().map(Vec::len)), (&json!([]), Some(1)));
    assert!(all["recipes"].as_array().unwrap().iter().all(|r| r["factory"] == true), "{all}");
    assert!(r.a.memory.search("pon un vídeo de gatos", None, &[]).recipes.is_empty());
}

/// What somebody wrote by hand has no system, or capitals. And what stays on the disk would be back the next time.
#[test]
fn it_forgets_exactly_what_is_shown_or_says_that_it_could_not() {
    let r = Room::new("forget", "", Some("one"));
    let key = r.enter();
    let file = r.a.data.join("recipes.json");
    let known = json!([
        {"app": "Chrome", "text": "by hand"},
        {"app": "chrome", "system": "windows", "text": "on Windows"},
        {"app": "chrome", "system": "linux", "text": "on Linux"},
    ]);
    std::fs::write(&file, json!({"app_facts": known, "recipes": [{"id": "r1", "when": "x"}], "note": "of the user"}).to_string()).unwrap();
    let shown = || r.page(&key, "GET", "/panel/memory", "").json()["facts"].as_array().unwrap().clone();
    for left in [vec!["on Windows", "on Linux"], vec!["on Linux"]] {
        r.changed(&key, "forget_fact", shown()[0]["id"].clone());
        assert_eq!(shown().iter().map(|f| f["text"].as_str().unwrap()).collect::<Vec<_>>(), left);
    }
    assert!(std::fs::read_to_string(&file).unwrap().contains("of the user"));

    // Nothing can be written there now, nor taken away: it all stays, and it is shown.
    let asked = json!({"at": crate::core::clock::wall_ms(now_ms()), "app": "chrome", "asked": ["x"], "end": "Done"});
    r.a.memory.conversation.add(serde_json::from_value(asked).unwrap(), true);
    std::fs::remove_file(r.a.data.join("conversation.json")).unwrap();
    let taken = ["recipes.new", "recipes.json.tmp", "conversation.json"].map(|name| r.a.data.join(name));
    taken.iter().for_each(|path| std::fs::create_dir(path).unwrap());
    let all = || r.page(&key, "GET", "/panel/memory", "").json();
    let (before, fact) = (all(), shown()[0]["id"].clone());
    assert_eq!((before["recipes"][0]["id"].as_str(), before["asked"].as_u64()), (Some("r1"), Some(1)), "{before}");
    for (what, value) in [("forget_fact", fact.clone()), ("forget_recipe", json!("r1")), ("forget_asked", json!(true))] {
        assert_eq!(r.change(&key, what, value).status, 500, "{what}");
        assert_eq!(all(), before, "{what}");
    }
    taken.iter().for_each(|path| std::fs::remove_dir(path).unwrap());
    r.changed(&key, "forget_fact", fact);
    r.changed(&key, "forget_recipe", json!("r1"));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("r1") && shown().is_empty());
}

/// What it was learning from a task of before would bring back what the user makes it forget.
#[test]
fn what_is_forgotten_does_not_come_back_with_what_it_was_learning() {
    use crate::core::model::{Model, ModelOptions, ScriptedModel, TextRequest};
    for (n, way) in ["forget_recipe", "forget_fact", "/recipe/delete", "/app-fact"].into_iter().enumerate() {
        let r = Room::new(&format!("learning-{n}"), "", Some("one"));
        let key = r.enter();
        r.a.memory.apply(recipe("play a video about {topic}", "pon un vídeo de {tema}"), &Default::default(), "test").unwrap();
        r.a.memory.apply(Change::Fact { app: "Chrome".into(), text: "ctrl+l goes to the address bar".into() }, &Default::default(), "test").unwrap();
        let mut model = ScriptedModel::new(|_| vec![]);
        model.reflect_script = Some(Box::new(|_| Ok("learned".into())));
        model.reflect_ms = 20_000.0;
        let model = Arc::new(model);
        r.a.switch.set(Some(model.clone()));
        let learning = r.a.switch.clone();
        let thread = std::thread::spawn(move || {
            let request = TextRequest { options: ModelOptions::default(), instructions: String::new(), input: "a".into(), images: vec![], max_output: 100 };
            learning.reflect(&request, &Log::none(), &std::sync::atomic::AtomicBool::new(false))
        });
        assert!(until(|| model.reflections.lock().unwrap().len() == 1));
        let known = r.page(&key, "GET", "/panel/memory", "").json();
        let (recipe, fact) = (known["recipes"][0]["id"].clone(), known["facts"][0]["id"].clone());
        let (host, token) = (format!("127.0.0.1:{}", r.entry.port()), format!("Bearer {TOKEN}"));
        let delete = |body: Value| {
            let headers = [("Host", host.as_str()), ("Authorization", &token), JSON_BODY];
            send(r.entry.port(), "POST", way, &headers, &body.to_string())
        };
        let answer = match way {
            "forget_recipe" => r.change(&key, way, recipe),
            "forget_fact" => r.change(&key, way, fact),
            "/recipe/delete" => delete(json!({"id": recipe})),
            _ => delete(json!({"app": "Chrome", "text": ""})),
        };
        assert_eq!(answer.status, 200, "{way}: {}", answer.body);
        assert_eq!(thread.join().unwrap().unwrap_err().code, "forgotten", "{way}");
    }
}

/// The file is written by the window and by the memory, each on its own.
#[test]
fn what_is_learned_while_something_is_forgotten_stays() {
    let r = Room::new("both-write", "", Some("one"));
    let key = r.enter();
    let mut lost = vec![];
    for n in 0..300 {
        let fact = Change::Fact { app: format!("app{n}"), text: "ctrl+l goes to the address bar".into() };
        r.a.memory.apply(fact, &Default::default(), "test").unwrap();
        let id = r.page(&key, "GET", "/panel/memory", "").json()["facts"][0]["id"].clone();
        // Each one takes the place of the one before, which is like it.
        let name = format!("open the window number {} of the house", n % 90);
        let (memory, learned) = (r.a.memory.clone(), recipe(&name, &name));
        let learns = std::thread::spawn(move || {
            sleep_ms((n % 40) as f64 / 10.0);
            memory.apply(learned, &Default::default(), "test").unwrap()
        });
        r.changed(&key, "forget_fact", id);
        learns.join().unwrap();
        let known = r.a.memory.export();
        assert_eq!(known["app_facts"], json!([]));
        if !known["recipes"].as_array().unwrap().iter().any(|r| r["when"] == name) {
            lost.push(n);
        }
    }
    assert!(lost.is_empty(), "{lost:?}");
}

fn recipe(when: &str, said: &str) -> Change {
    Change::Recipe {
        id: None,
        when: when.into(),
        said: said.into(),
        app: "chrome".into(),
        steps: vec!["key ctrl+l".into()],
        avoid: vec![],
    }
}

/// The list of screens comes from local control, and is made by another piece of the app.
#[test]
fn screens_are_chosen_by_their_name() {
    let listed = Arc::new(Mutex::new(json!([
        {"id": "DP-1", "name": "Dell U2720Q", "place": "left", "x": -1920, "y": 0, "width": 3840, "height": 2160, "scale": 2.0, "pointer": false, "seen": true},
        {"id": "HDMI-A-1", "name": "LG", "place": "right", "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "pointer": true, "seen": true},
    ])));
    let shown = listed.clone();
    let server = crate::http::Server::start(crate::http::listen(0).unwrap(), move |request| {
        let list = json!({"ok": true, "screens": *shown.lock().unwrap()});
        request.answer(200, &[], list.to_string().as_bytes());
    });
    let server = server.unwrap();
    let port = server.port();
    let a = app("panel-screens", "open_on = usual\n", Some("one"));
    let new = |port| Panel::new((port, TOKEN.into()), a.shell.clone(), Arc::new(Lessons::in_memory()), a.memory.clone(), Log::none(), STARTUP);
    let panel = new(port);
    let screens = panel.screens();
    assert_eq!(screens[0]["at"], if cfg!(windows) { json!([-1920.0, 0.0, 3840.0, 2160.0]) } else { json!([-1920.0, 0.0, 1920.0, 1080.0]) });
    assert_eq!((&screens[0]["pixels"], &screens[0]["model"], &screens[1]["pointer"]), (&json!([3840.0, 2160.0]), &json!("Dell U2720Q"), &json!(true)));
    assert_eq!(screens[1]["name"], json!(ui().place("right")));

    let seen = |id: &str, on: bool| panel.change("screen", &json!({"id": id, "seen": on}));
    let written = || a.live.raw("screens").unwrap_or_default();
    seen("DP-1", false).unwrap();
    assert_eq!(written(), "all, -DP-1");
    listed.lock().unwrap()[0]["seen"] = json!(false);
    assert_eq!(seen("HDMI-A-1", false).unwrap_err().code, "last");
    // One that is not plugged in now stays as it was.
    a.live.write("screens", "HDMI-A-1, eDP-1").unwrap();
    listed.lock().unwrap().as_array_mut().unwrap().push(json!({"id": "DP-9", "name": "", "place": "", "width": 100, "height": 100, "seen": false}));
    seen("DP-9", true).unwrap();
    assert_eq!(written(), "HDMI-A-1, eDP-1, DP-9");
    listed.lock().unwrap()[2]["seen"] = json!(true);
    seen("DP-1", true).unwrap();
    assert_eq!(written(), "HDMI-A-1, eDP-1, DP-9, DP-1", "who wrote names wants only those");
    panel.change("open_on", &json!("DP-1")).unwrap();
    assert_eq!(a.live.raw("open_on").as_deref(), Some("DP-1"));
    for wrong in ["DP-7", "all", ""] {
        assert!(panel.change("open_on", &json!(wrong)).is_err() && seen(wrong, false).is_err(), "{wrong}");
    }
    // In a version without the list there is nothing to choose.
    assert_eq!(new(1).screens(), Value::Null);
}

#[test]
fn a_window_waits_for_what_is_new_and_leaves_when_there_is_another() {
    let r = Room::new("windows", "voice_languages = es\n", Some("one"));
    let door = &r.entry.panel().door;
    assert!(!door.is_open());
    let first = r.enter();
    assert!(door.is_open() && door.entered() == 1);
    let now = r.state(&first)["now"].as_u64().unwrap();
    let started = now_ms();
    let next = std::thread::scope(|threads| {
        let waits = threads.spawn(|| r.page(&first, "GET", &format!("/panel/state?after={now}"), "").json());
        sleep_ms(150.0);
        assert!(door.is_open());
        r.a.shell.set_paused(true);
        waits.join().unwrap()
    });
    let took = now_ms() - started;
    assert!((140.0..2000.0).contains(&took), "{took}");
    assert_eq!(next["app"]["paused"], true);
    // Another window: the first one learns that it is no longer the one.
    assert!(!door.wait_entered(door.entered(), 30.0, &|| false));
    let second = r.enter();
    assert!(door.wait_entered(1, 30.0, &|| false));
    let old = r.page(&first, "GET", &format!("/panel/state?after={}", next["now"]), "").json();
    assert_eq!((&old["old"], &r.state(&second)["old"]), (&json!(true), &json!(false)));
}

/// What the page does with its address, in a browser.
fn come_in(host: &str, address: &str) -> Result<(), String> {
    let body = json!({"ticket": address.split_once("/panel#").unwrap().1}).to_string();
    let head = format!("POST /panel/enter HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nContent-Type: application/json\r\nConnection: close");
    let answer = raw(host.rsplit(':').next().unwrap().parse().unwrap(), &format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
    if answer.status == 200 { Ok(()) } else { Err(answer.body) }
}

/// The first time, a browser can take longer than the app waits before it tries another one.
#[test]
fn a_slow_window_is_of_the_one_that_opened_it() {
    let r = Room::new("slow", "", None);
    let done = Arc::new(Mutex::new(Vec::new()));
    let (seen, host) = (done.clone(), r.host());
    let ways = move || {
        let note = |what: &'static str| {
            let seen = seen.clone();
            move || seen.lock().unwrap().push(what)
        };
        let (asked, (given, its_own)) = (note("slow"), std::sync::mpsc::channel::<String>());
        let mut slow = Way::new("slow", move |address| {
            asked();
            given.send(address.into()).unwrap();
            Ok(())
        });
        slow.front = Some(Box::new(note("slow in front")));
        let (asked, host) = (note("mute"), host.clone());
        let mut mute = Way::new("mute", move |_| {
            asked();
            // It is now that the one of before comes in.
            std::thread::spawn(move || come_in(&host, &its_own.recv().unwrap()).unwrap());
            Ok(())
        });
        mute.front = Some(Box::new(note("mute in front")));
        vec![slow, mute]
    };
    // Coming in takes much longer on a computer that has a lot to do.
    let window = Window::with_wait(r.entry.panel(), Box::new(ways), 2500.0);
    for _ in 0..2 {
        window.open();
        assert!(until(|| done.lock().unwrap().len() == 3) && until(|| !window.is_opening()), "{}", r.logged());
        assert_eq!(std::mem::take(&mut *done.lock().unwrap()), ["slow", "mute", "slow in front"]);
    }
}

#[test]
fn it_opens_with_whatever_brings_a_window_in() {
    let r = Room::new("ways", "", None);
    let tried = Arc::new(Mutex::new(Vec::new()));
    let (seen, host) = (tried.clone(), r.host());
    let ways = move || {
        let way = |name: &'static str, open: Box<dyn FnOnce(&str) -> Result<(), String>>| {
            let seen = seen.clone();
            Way::new(name, move |address| {
                seen.lock().unwrap().push(name);
                open(address)
            })
        };
        let host = host.clone();
        let browser = move |address: &str| come_in(&host, address);
        let mut ended = way("ended", Box::new(|_| Ok(())));
        ended.gone = Some(Box::new(|| true));
        vec![
            way("gone", Box::new(|_| Err("it is not there".into()))),
            ended,
            way("mute", Box::new(|_| Ok(()))),
            way("browser", Box::new(browser)),
            way("last", Box::new(|_| Err("nobody gets here".into()))),
        ]
    };
    let window = Window::with_wait(r.entry.panel(), Box::new(ways), 150.0);
    let entered = |times: u64| until(|| r.entry.panel().door.entered() == times && !window.is_opening());
    window.open();
    // Whoever asks again while it opens gets the same window.
    window.open();
    entered(1);
    assert_eq!(std::mem::take(&mut *tried.lock().unwrap()), ["gone", "ended", "mute", "browser"]);
    // The next time nobody waits for the one that never came. The others may work now, and asking them takes no time.
    window.open();
    entered(2);
    assert_eq!(*tried.lock().unwrap(), ["gone", "ended", "browser"]);
    assert!(!r.logged().contains("/panel#"), "{}", r.logged());

    // With nothing that works, the capsule says so.
    let window = Window::with_wait(r.entry.panel(), Box::new(Vec::new), 50.0);
    window.open();
    until(|| !window.is_opening());
    assert_eq!(r.a.shell.summary().trouble, Some(ui().diagnostic(window::NOT_OPENED)));
    // Until one comes in, later than the app waited.
    r.enter();
    assert_eq!(r.a.shell.summary().trouble, None);
}

/// The window with this in the settings, over these screens: the id and the name of each one, and whether the app sees it.
fn over_screens(name: &str, settings: &str, screens: &[(&str, &str, bool)]) -> (App, Arc<Panel>, crate::http::Server) {
    let one = |(id, name, seen): &(&str, &str, bool)| json!({"id": id, "name": name, "place": "", "width": 100, "height": 100, "seen": seen});
    let listed: Vec<Value> = screens.iter().map(one).collect();
    let server = crate::http::Server::start(crate::http::listen(0).unwrap(), move |request| {
        request.answer(200, &[], json!({"ok": true, "screens": listed}).to_string().as_bytes());
    })
    .unwrap();
    let a = app(name, settings, Some("one"));
    let panel = Panel::new((server.port(), TOKEN.into()), a.shell.clone(), Arc::new(Lessons::in_memory()), a.memory.clone(), Log::none(), STARTUP);
    (a, panel, server)
}

/// By hand, with the name that people know it by. Another one has that name too, and nobody has let it in.
#[test]
fn a_screen_left_out_by_its_name_can_be_let_in_again() {
    let screens = [("DP-1", "Dell", true), ("DP-2", "LG", false), ("DP-3", "LG", false)];
    let (a, panel, _server) = over_screens("by-name", "screens = all, -LG\n", &screens);
    panel.change("screen", &json!({"id": "DP-2", "seen": true})).unwrap();
    assert!(a.text().contains("screens = all, -DP-3\n"), "it says that it is done, and the file says {:?}", a.text());
}

/// What people call one that has just been plugged in can take a moment to come: until then it can be the one that was left out.
#[test]
fn a_screen_that_nobody_has_let_in_does_not_come_in_with_another() {
    let screens = [("DP-1", "Dell", true), ("DP-2", "LG", false), ("DP-3", "DP-3", false)];
    let (a, panel, _server) = over_screens("with-another", "screens = all, -LG\n", &screens);
    let done = panel.change("screen", &json!({"id": "DP-2", "seen": true}));
    assert_eq!(done.err().map(|wrong| wrong.status), Some(409), "the file says {:?}", a.text());
    assert!(a.text().contains("screens = all, -LG\n"), "{:?}", a.text());
}

/// Somebody leaves it out in the file while the window is open.
#[test]
fn a_screen_left_out_by_hand_is_not_let_in_by_a_change_in_the_window() {
    let screens = [("DP-1", "Dell", true), ("DP-2", "LG", true), ("BANK", "BANK", true)];
    let (a, panel, _server) = over_screens("by-hand", "screens = all\n", &screens);
    std::fs::write(a.data.join(crate::config::FILE), "screens = all, -BANK\n").unwrap();
    panel.change("screen", &json!({"id": "DP-2", "seen": false})).unwrap();
    assert!(!a.live.config().rules().seen.allows("BANK"), "the file says {:?}", a.text());
    assert!(a.text().contains("screens = all, -BANK, -DP-2\n"), "{:?}", a.text());
}

/// A screen that the user left out, and is not plugged in now, is still left out when another one is allowed.
#[test]
fn a_screen_left_out_stays_out_while_it_is_unplugged() {
    let one = |id: &str, seen: bool| json!({"id": id, "name": id, "place": "", "x": 0, "y": 0, "width": 100, "height": 100, "scale": 1.0, "pointer": false, "seen": seen});
    let listed = Arc::new(Mutex::new(json!([one("DP-1", true), one("DP-2", true), one("BANK", true)])));
    let shown = listed.clone();
    let server = crate::http::Server::start(crate::http::listen(0).unwrap(), move |request| {
        request.answer(200, &[], json!({"ok": true, "screens": *shown.lock().unwrap()}).to_string().as_bytes());
    })
    .unwrap();
    let a = app("unplugged", "", Some("one"));
    let panel = Panel::new((server.port(), TOKEN.into()), a.shell.clone(), Arc::new(Lessons::in_memory()), a.memory.clone(), Log::none(), STARTUP);
    let set = |id: &str, on: bool| panel.change("screen", &json!({"id": id, "seen": on})).unwrap();
    // The user leaves two of the three out.
    set("BANK", false);
    listed.lock().unwrap()[2]["seen"] = json!(false);
    set("DP-2", false);
    listed.lock().unwrap()[1]["seen"] = json!(false);
    assert!(!a.live.config().rules().seen.allows("BANK"));
    // That one is turned off, and DP-2 is allowed again.
    listed.lock().unwrap().as_array_mut().unwrap().pop();
    set("DP-2", true);
    // It is turned on again.
    let written = a.live.raw("screens").unwrap();
    assert!(!a.live.config().rules().seen.allows("BANK"), "screens = {written}: the app sees the one that was left out");
}
