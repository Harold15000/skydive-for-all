//! `skydive-for-all ctl …`: the client of local control, for an assistant and for tests. It reads the token and the port
//! from the data folder of the same user, speaks HTTP/1.1 with 127.0.0.1 and prints the JSON answer.

use std::io::{BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{Config, data_dir};

/// With `{bin}`, which `usage` fills in.
const USAGE: &str = "{bin} ctl status
{bin} ctl task \"text\" [--wait] [--max SECONDS]
{bin} ctl result [--after N] [--max SECONDS]
{bin} ctl stop | quit
{bin} ctl pause                puts the app on hold: it does not listen, look or spend, and the talk key is a normal key
{bin} ctl resume               ends the pause; without one, goes on with the task that was interrupted
{bin} ctl panel                opens the settings
{bin} ctl windows              the app windows, with their rectangle in screen pixels
{bin} ctl screen FILE.jpg [--region X Y WIDTH HEIGHT]
{bin} ctl screens              the monitors: the id for screens and open_on, where they are and whether it may see them
{bin} ctl lessons
{bin} ctl learn \"text\"         in English, like everything the model reads
{bin} ctl rewrite              the new lessons, one per line, from standard input
{bin} ctl recipes              what it learned: recipes and app facts
{bin} ctl recipe 'JSON'        adds or improves one: {\"id\", \"when\", \"said\", \"app\", \"steps\": [], \"avoid\": []}; in English, except
                               said: the request as people say it, with the same gaps. Without JSON, from standard input
{bin} ctl delete-recipe ID
{bin} ctl app-fact APP \"text\"  in English; an empty text deletes it
{bin} ctl memory yes|no        learn and use what it learned, until the app is closed
{bin} ctl conversation         what was asked in the last two days and how it ended, which every task starts with
{bin} ctl forget               forgets it
{bin} ctl talk MS              for tests: holds the talk key for MS milliseconds; only with test_voice
{bin} ctl hands-free yes|no    for tests: hands-free with the sentence of test_voice; only with it";

pub fn usage() -> String {
    crate::brand::fill(USAGE)
}

/// The header with the geometry of a `ctl pantalla` capture.
pub const META_HEADER: &str = concat!("X-", tech_name!(), "-meta");

#[derive(Debug, PartialEq)]
struct Call {
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// How long the response may take.
    wait_s: f64,
    /// Where to save an image.
    save_to: Option<String>,
}

/// How much. `nan`, `inf` and less than nothing are also numbers for the language.
fn amount(text: &str) -> Option<f64> {
    text.parse().ok().filter(|n: &f64| n.is_finite() && *n >= 0.0)
}

fn flag_value(args: &[String], name: &str) -> Result<Option<f64>, String> {
    match args.iter().position(|a| a == name) {
        None => Ok(None),
        Some(i) => args.get(i + 1).and_then(|v| amount(v)).map(Some).ok_or(format!("{name} needs a number")),
    }
}

/// The words that are not options (nor their count).
fn words(args: &[String]) -> String {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        match a.as_str() {
            "--max" | "--after" => skip = true,
            "--wait" => {}
            _ => out.push(a.as_str()),
        }
    }
    out.join(" ")
}

/// `yes` or `no`, as the first word.
fn switch(args: &[String]) -> Option<bool> {
    match args.first()?.to_lowercase().as_str() {
        "yes" | "on" => Some(true),
        "no" | "off" => Some(false),
        _ => None,
    }
}

fn call(method: &'static str, path: impl Into<String>, body: Option<Value>, wait_s: f64) -> Call {
    Call { method, path: path.into(), body, wait_s, save_to: None }
}

fn parse(args: &[String], stdin: impl FnOnce() -> String) -> Result<Call, String> {
    let (command, rest) = args.split_first().ok_or("a command is missing")?;
    let max = flag_value(rest, "--max")?;
    let simple = |method, path: &str| Ok(call(method, path, None, 10.0));
    match command.as_str() {
        "status" => simple("GET", "/status"),
        "stop" => simple("POST", "/stop"),
        "talk" => {
            let ms = rest.first().and_then(|v| amount(v)).ok_or("usage: ctl talk MS")?;
            Ok(call("POST", "/talk", Some(json!({"ms": ms})), 10.0))
        }
        "hands-free" => {
            let on = switch(rest).ok_or("usage: ctl hands-free yes|no")?;
            Ok(call("POST", "/hands-free", Some(json!({"on": on})), 10.0))
        }
        "pause" => simple("POST", "/pause"),
        "resume" => simple("POST", "/resume"),
        "panel" => simple("POST", "/show-panel"),
        "lessons" => simple("GET", "/lessons"),
        "windows" => simple("GET", "/windows"),
        "screens" => simple("GET", "/screens"),
        "quit" => simple("POST", "/quit"),
        "screen" => {
            let file = rest.first().filter(|f| !f.starts_with("--")).ok_or("the file for the image is missing")?;
            let path = match rest.iter().position(|a| a == "--region") {
                None => "/screen".to_string(),
                Some(i) => {
                    let n: Vec<f64> = rest.iter().skip(i + 1).take(4).filter_map(|v| v.parse().ok()).collect();
                    if n.len() != 4 {
                        return Err("--region needs X Y WIDTH HEIGHT".into());
                    }
                    format!("/screen?x={}&y={}&w={}&h={}", n[0], n[1], n[2], n[3])
                }
            };
            Ok(Call { save_to: Some(file.clone()), ..call("GET", path, None, 15.0) })
        }
        "task" => {
            let text = words(rest);
            if text.trim().is_empty() {
                return Err("the text of the task is missing".into());
            }
            let wait = rest.iter().any(|a| a == "--wait");
            let max = max.unwrap_or(crate::entry::DEFAULT_WAIT_S);
            let body = json!({"text": text, "wait": wait, "max_s": max});
            Ok(call("POST", "/task", Some(body), if wait { max + 10.0 } else { 10.0 }))
        }
        "result" => {
            let after = flag_value(rest, "--after")?.unwrap_or(0.0) as u64;
            let max = max.unwrap_or(crate::entry::DEFAULT_WAIT_S);
            Ok(call("GET", format!("/result?after={after}&max_s={max}"), None, max + 10.0))
        }
        "learn" => {
            let text = words(rest);
            if text.trim().is_empty() {
                return Err("the text of the lesson is missing".into());
            }
            Ok(call("POST", "/lessons", Some(json!({"text": text})), 10.0))
        }
        "rewrite" => Ok(call("PUT", "/lessons", Some(json!({"text": stdin()})), 10.0)),
        "recipes" => simple("GET", "/recipes"),
        "conversation" => simple("GET", "/conversation"),
        "forget" => simple("POST", "/forget"),
        "recipe" => {
            let text = words(rest);
            let text = if text.trim().is_empty() { stdin() } else { text };
            let body: Value = serde_json::from_str(&text).map_err(|_| "the recipe is not JSON".to_string())?;
            Ok(call("POST", "/recipe", Some(body), 10.0))
        }
        "delete-recipe" => {
            let id = rest.first().ok_or("usage: ctl delete-recipe ID")?;
            Ok(call("POST", "/recipe/delete", Some(json!({"id": id})), 10.0))
        }
        "app-fact" => {
            let (app, text) = rest.split_first().ok_or("usage: ctl app-fact APP \"text\"")?;
            Ok(call("POST", "/app-fact", Some(json!({"app": app, "text": words(text)})), 10.0))
        }
        "memory" => {
            let on = switch(rest).ok_or("usage: ctl memory yes|no")?;
            Ok(call("POST", "/memory", Some(json!({"enabled": on})), 10.0))
        }
        other => Err(format!("unknown command: {other}")),
    }
}

/// Removes chunked encoding from an HTTP/1.1 body.
fn unchunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
        let size = String::from_utf8_lossy(&rest[..end]).to_string();
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else { break };
        let after = &rest[end + 2..];
        if n == 0 || after.len() < n {
            break;
        }
        out.extend_from_slice(&after[..n]);
        rest = after[n..].strip_prefix(b"\r\n").unwrap_or(&after[n..]);
    }
    out
}

struct Answer {
    status: u16,
    /// The headers, in lowercase.
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim() == name).map(|(_, v)| v.trim()))
    }
}

fn send(port: u16, token: &str, call: &Call) -> Result<Answer, String> {
    let address: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|_| format!("{} is not running (nothing listens on 127.0.0.1:{port}).", crate::brand::NAME))?;
    // More than what fits in a clock is without an end.
    let _ = stream.set_read_timeout(Duration::try_from_secs_f64(call.wait_s).ok());
    let body = call.body.as_ref().map(Value::to_string).unwrap_or_default();
    let request = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        call.method,
        call.path,
        body.len()
    );
    stream.write_all(request.as_bytes()).map_err(|e| format!("could not send: {e}"))?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("no answer came: {e}"))?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("the answer has no headers")?;
    // The headers in lowercase for lookup; the geometry one carries JSON, which does not change meaning because of
    // that.
    let head = String::from_utf8_lossy(&raw[..split]).to_lowercase();
    let body = &raw[split + 4..];
    let status = head.get(9..12).and_then(|s| s.parse::<u16>().ok()).ok_or("the answer has no status")?;
    let chunked = head.lines().any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked"));
    Ok(Answer { status, head, body: if chunked { unchunk(body) } else { body.to_vec() } })
}

/// What local control answers to a question, for another piece of the app: the settings ask it which screens there are.
pub fn ask(port: u16, token: &str, path: &str) -> Result<Value, String> {
    let answer = send(port, token, &call("GET", path, None, 5.0))?;
    if !(200..300).contains(&answer.status) {
        return Err(format!("{path}: {}", answer.status));
    }
    serde_json::from_slice(&answer.body).map_err(|e| format!("{path}: {e}"))
}

/// The port and the token of the app of this data folder. The token is read first: the app writes it the last, so a new one
/// never goes to a port of before.
fn address(data: &Path) -> Result<(u16, String), String> {
    let token = std::fs::read_to_string(data.join(crate::entry::TOKEN_FILE))
        .map_err(|_| concat!("there is no token: start ", app_name!(), " once.").to_string())?;
    let port = crate::entry::port(data).map_or_else(|| Config::load(data).map(|c| c.port), Ok)?;
    Ok((port, token.trim().to_string()))
}

fn order(path: &str, body: Option<Value>) -> Result<(), String> {
    let (port, token) = address(&data_dir()?)?;
    let answer = send(port, &token, &call("POST", path, body, 10.0))?;
    if (200..300).contains(&answer.status) {
        Ok(())
    } else {
        let body: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
        // The message is for programs; this is for somebody who has just written a task.
        let paused = (body["error"] == "paused").then_some("The app is paused.");
        Err(paused.or(body["message"].as_str()).or(body["error"].as_str()).unwrap_or("the app refused it").to_string())
    }
}

/// Sends a task to the running session, without waiting for it to finish.
pub fn send_task(text: &str) -> Result<(), String> {
    order("/task", Some(json!({"text": text})))
}

/// «Type a task…» in a terminal, for the capsule on Linux: it reads a line and sends it; if it is empty, it sends nothing.
/// What cannot be sent, because the app is on hold, is not lost: it asks again. Returns the exit code.
pub fn type_task(input: &mut dyn BufRead, send: &mut dyn FnMut(&str) -> Result<(), String>) -> i32 {
    let lang = crate::locale::ui();
    let title = lang.text(
        concat!("Task for ", app_name!(), " (Enter sends it; empty, nothing):"),
        concat!("Tarea para ", app_name!(), " (Intro la manda; vacía, nada):"),
    );
    println!("{title}");
    let mut task = String::new();
    loop {
        print!("> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) if task.is_empty() => return 0,
            Ok(0) | Err(_) => return 1,
            Ok(_) => {}
        }
        if !line.trim().is_empty() {
            task = line.trim().to_string();
        }
        if task.is_empty() {
            return 0;
        }
        let Err(e) = send(&task) else { return 0 };
        eprintln!("{}: {}", lang.text("The task was not sent", "No se mandó"), lang.diagnostic(&e));
        eprintln!("{}", lang.text("Enter sends it again; if you write another one, that one goes.", "Intro la manda otra vez; si escribes otra, va esa."));
    }
}

/// There is one app open at most, the one that has the place that `take` gives. If somebody else has it, whoever opens the app
/// again wants its settings (`show`), and that one opens them; one that opens with the session has nothing else to do. `data`
/// is the data folder of the one that has it.
pub fn only_one<T>(
    show: bool,
    take: impl FnMut() -> Result<Option<T>, String>,
    data: impl Fn() -> Result<PathBuf, String>,
) -> Result<Option<T>, String> {
    let question = if show { call("POST", "/show-panel", None, 10.0) } else { call("GET", "/status", None, 5.0) };
    let asked = || {
        let (port, token) = address(&data().ok()?).ok()?;
        match send(port, &token, &question).ok()?.status {
            200..300 => Some(true),
            // It is of a version that has no such window.
            404 => Some(false),
            _ => None,
        }
    };
    let taken = place(take, asked, Duration::from_secs(10))?;
    // The one that has it shows nothing. Nobody is waiting for one that opens with the session.
    if taken.is_none() && show { Err(concat!(app_name!(), " is already running.").into()) } else { Ok(taken.flatten()) }
}

/// The place, or that the one that has it did what it was asked. None if it cannot do it (`Some(false)`), or if it does not
/// answer: that is so while it starts and also while it closes, and then it leaves the place.
fn place<T>(
    mut take: impl FnMut() -> Result<Option<T>, String>,
    mut asked: impl FnMut() -> Option<bool>,
    wait: Duration,
) -> Result<Option<Option<T>>, String> {
    let until = Instant::now() + wait;
    loop {
        let taken = take()?;
        if taken.is_some() {
            return Ok(Some(taken));
        }
        match asked() {
            Some(true) => return Ok(Some(None)),
            None if Instant::now() < until => std::thread::sleep(wait / 50),
            _ => return Ok(None),
        }
    }
}

/// Returns the exit code: 0 ok, 1 input said no, 2 usage, 3 no connection.
pub fn main(args: &[String]) -> i32 {
    let call = match parse(args, || {
        let mut text = String::new();
        let _ = std::io::stdin().read_to_string(&mut text);
        text
    }) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{} ctl: {e}\n\n{}", crate::brand::TECH, usage());
            return 2;
        }
    };
    let data = match data_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{} ctl: {e}", crate::brand::TECH);
            return 3;
        }
    };
    let (port, token) = match address(&data) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{} ctl: {e}", crate::brand::TECH);
            return 3;
        }
    };
    match send(port, &token, &call) {
        Ok(answer) if answer.header("content-type") == Some("image/jpeg") => {
            let Some(file) = &call.save_to else { return 1 };
            if let Err(e) = std::fs::write(file, &answer.body) {
                eprintln!("{} ctl: could not save {file}: {e}", crate::brand::TECH);
                return 1;
            }
            let header = META_HEADER.to_lowercase();
            let meta = answer.header(&header).and_then(|m| serde_json::from_str::<Value>(m).ok()).unwrap_or(Value::Null);
            println!("{}", json!({"ok": true, "file": file, "bytes": answer.body.len(), "geometry": meta}));
            0
        }
        Ok(answer) => {
            let body = String::from_utf8_lossy(&answer.body).to_string();
            let shown = serde_json::from_str::<Value>(&body).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or(body);
            println!("{shown}");
            if (200..300).contains(&answer.status) { 0 } else { 1 }
        }
        Err(e) => {
            eprintln!("{} ctl: {e}", crate::brand::TECH);
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn commands_become_requests() {
        let c = parse(&args(&["task", "open", "the", "calculator", "--wait", "--max", "60"]), String::new).unwrap();
        assert_eq!((c.method, c.path.as_str()), ("POST", "/task"));
        assert_eq!(c.body.unwrap(), json!({"text": "open the calculator", "wait": true, "max_s": 60.0}));
        assert_eq!(c.wait_s, 70.0);
        let c = parse(&args(&["result", "--after", "12"]), String::new).unwrap();
        assert_eq!(c.path, "/result?after=12&max_s=120");
        let c = parse(&args(&["rewrite"]), || "one\ntwo\n".into()).unwrap();
        assert_eq!((c.method, c.path.as_str()), ("PUT", "/lessons"));
        assert_eq!(c.body.unwrap()["text"], "one\ntwo\n");
        assert!(parse(&args(&["task", "--wait"]), String::new).is_err());
        assert!(parse(&args(&["fly"]), String::new).is_err());
        assert!(parse(&args(&["task", "x", "--max"]), String::new).is_err());
        for odd in ["nan", "inf", "-20", "x"] {
            assert!(parse(&args(&["task", "x", "--max", odd]), String::new).is_err(), "{odd}");
            assert!(parse(&args(&["talk", odd]), String::new).is_err(), "{odd}");
        }
    }

    /// Nobody waits so long, but it is what the user asked for.
    #[test]
    fn a_wait_without_an_end_is_one() {
        let there = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = there.local_addr().unwrap().port();
        let answers = std::thread::spawn(move || {
            let (mut stream, _) = there.accept().unwrap();
            let _ = stream.read(&mut [0u8; 1024]);
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n{}").unwrap();
        });
        let call = parse(&args(&["task", "x", "--wait", "--max", "1e300"]), String::new).unwrap();
        assert_eq!(send(port, "token", &call).unwrap().status, 200);
        answers.join().unwrap();
    }

    #[test]
    fn every_command_of_the_usage_exists() {
        for line in USAGE.lines().filter_map(|l| l.strip_prefix("{bin} ctl ")) {
            for name in line.split("  ").next().unwrap().split('|').map(|n| n.split_whitespace().next().unwrap()) {
                if name == "no" {
                    continue;
                }
                let words = args(&[name, "1", "2"]);
                let answer = parse(&words, || "{}".into());
                assert!(!matches!(&answer, Err(e) if e.starts_with("unknown")), "{name}");
            }
        }
    }

    #[test]
    fn recipes_and_memory_commands() {
        let c = parse(&args(&["recipe", r#"{"when": "open {x}", "steps": ["key ctrl+o"]}"#]), String::new).unwrap();
        assert_eq!((c.method, c.path.as_str()), ("POST", "/recipe"));
        assert_eq!(c.body.unwrap()["steps"][0], "key ctrl+o");
        let c = parse(&args(&["recipe"]), || r#"{"when": "w", "steps": ["k"]}"#.into()).unwrap();
        assert_eq!(c.body.unwrap()["when"], "w");
        assert!(parse(&args(&["recipe", "not json"]), String::new).is_err());
        let c = parse(&args(&["app-fact", "chrome", "ctrl+l", "goes", "to", "the", "bar"]), String::new).unwrap();
        assert_eq!(c.body.unwrap(), json!({"app": "chrome", "text": "ctrl+l goes to the bar"}));
        assert_eq!(parse(&args(&["memory", "no"]), String::new).unwrap().body.unwrap(), json!({"enabled": false}));
        assert!(parse(&args(&["memory", "maybe"]), String::new).is_err());
        assert_eq!(parse(&args(&["delete-recipe", "r3"]), String::new).unwrap().body.unwrap(), json!({"id": "r3"}));
    }

    #[test]
    fn a_task_that_could_not_be_sent_is_not_lost() {
        let run = |typed: &str, refused: usize| {
            let mut sent = Vec::new();
            let code = type_task(&mut typed.as_bytes(), &mut |text| {
                sent.push(text.to_string());
                if sent.len() > refused { Ok(()) } else { Err("The app is paused.".into()) }
            });
            (code, sent.join("|"))
        };
        assert_eq!(run("", 0), (0, String::new()));
        assert_eq!(run("\n", 0), (0, String::new()));
        assert_eq!(run(" open the mail \n", 0), (0, "open the mail".into()));
        // Enter sends the same one, and another takes its place.
        assert_eq!(run("one\n\ntwo\n", 2), (0, "one|one|two".into()));
        // From a script, there is nobody to ask again.
        assert_eq!(run("one\n", 1), (1, "one".into()));
    }

    #[test]
    fn there_is_one_app_open_and_never_none() {
        let wait = Duration::from_millis(100);
        // Turns of asking until the place is free, or until the one that has it answers, and what it answers.
        let run = |free_at: usize, answers_at: usize, answer: bool| {
            let (mut takes, mut asks) = (0, 0);
            let take = || {
                takes += 1;
                Ok((takes > free_at).then_some("mine"))
            };
            let asked = || {
                asks += 1;
                (asks > answers_at).then_some(answer)
            };
            let place = place(take, asked, wait);
            (place, asks)
        };
        const NEVER: usize = usize::MAX;
        assert_eq!(run(0, NEVER, true), (Ok(Some(Some("mine"))), 0));
        assert_eq!(run(NEVER, 0, true), (Ok(Some(None)), 1));
        // It is still starting.
        assert_eq!(run(NEVER, 3, true), (Ok(Some(None)), 4));
        // It is closing: it does not answer any more, and it leaves the place a bit later.
        assert_eq!(run(3, NEVER, true), (Ok(Some(Some("mine"))), 3));
        assert_eq!(run(NEVER, NEVER, true).0, Ok(None));
        // It is one that does not know how to do it: there is nothing to wait for.
        assert_eq!(run(NEVER, 0, false), (Ok(None), 1));
        // Without a folder for the place, the app does not start, and says it.
        for show in [true, false] {
            assert_eq!(only_one::<()>(show, || Err("no folder".into()), crate::config::data_path), Err("no folder".into()));
        }
    }

    /// Each copy of the app can have its own data folder: the one to ask is the one that is open.
    #[test]
    fn the_app_that_is_open_is_asked_for_its_settings() {
        let data = std::env::temp_dir().join(format!("skydive-open-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        // What the other copy answers, and what it was asked.
        let open = |status: u16| {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            std::fs::write(data.join(crate::config::FILE), format!("port = {}\n", listener.local_addr().unwrap().port())).unwrap();
            std::fs::write(data.join(crate::entry::TOKEN_FILE), "its token").unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = [0u8; 1024];
                let n = stream.read(&mut asked).unwrap();
                stream.write_all(format!("HTTP/1.1 {status} x\r\n\r\n").as_bytes()).unwrap();
                String::from_utf8_lossy(&asked[..n]).to_string()
            })
        };
        let again = |show: bool| only_one::<()>(show, || Ok(None), || Ok(data.clone()));
        let other = open(202);
        assert_eq!(again(true), Ok(None));
        let asked = other.join().unwrap();
        assert!(asked.starts_with("POST /show-panel ") && asked.contains("Bearer its token"), "{asked}");
        // One that opens with the session only looks whether it is there.
        let other = open(200);
        assert_eq!(again(false), Ok(None));
        assert!(other.join().unwrap().starts_with("GET /status "));
        // A version without that window says at once that it does not know what is asked.
        let (other, started) = (open(404), Instant::now());
        assert!(again(true).unwrap_err().contains("already running"));
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        other.join().unwrap();
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn chunked_bodies_are_joined() {
        assert_eq!(unchunk(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), b"hello world");
    }

    #[test]
    fn a_picture_goes_to_a_file() {
        let c = parse(&args(&["screen", "p.jpg", "--region", "10", "20", "300", "200"]), String::new).unwrap();
        assert_eq!(c.path, "/screen?x=10&y=20&w=300&h=200");
        assert_eq!(c.save_to.as_deref(), Some("p.jpg"));
        assert!(parse(&args(&["screen"]), String::new).is_err());
        assert!(parse(&args(&["screen", "p.jpg", "--region", "1", "2"]), String::new).is_err());
    }
}
