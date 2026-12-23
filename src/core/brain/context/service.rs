//! The two settings of the user's own context, read again each time so that a change counts at once, and the calls to
//! their service: a POST with JSON to each path, with the key of `context-key.txt` if there is one. Without TLS, only
//! inside a private network.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::MOST_TEXT;
use crate::core::clock::now_ms;
use crate::openai::http;
use crate::openai::net::{self, Url, is_loopback};

/// The key that the service asks for, in the data folder.
pub const KEY_FILE: &str = "context-key.txt";
/// How long the service can take to accept the connection.
const CONNECT_MS: u64 = 1_000;
const MOST_ANSWER: usize = 512 * 1024;
/// Why it failed, with a fixed name for the log. It could not even connect, so nothing arrived.
pub const NOT_THERE: &str = "not_there";
/// Once connected, it did not have to go any more.
pub const NOT_SENT: &str = "not_sent";
/// It does not have that path.
pub const NO_PATH: &str = "no_path";
/// It does not want what it was sent, nor will it if it comes again.
pub const REFUSED: &str = "refused";
/// It failed with that, and may not with something else.
pub const FAILED: &str = "status";
const KEY_REFUSED: &str = "key_refused";
const BUSY: &str = "busy";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub files: Vec<PathBuf>,
    pub service: Option<Service>,
    /// There is an address that cannot be used.
    pub is_wrong: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub base: Url,
    pub key: Option<String>,
}

/// `http` goes in the clear, so it is only for this computer and for the addresses of a private network: a home, a VPN.
fn is_private(host: &str) -> bool {
    is_loopback(host)
        || match host.parse::<IpAddr>() {
            // 100.64.0.0/10 is what the VPNs between computers use.
            Ok(IpAddr::V4(a)) => a.is_private() || (a.octets()[0] == 100 && a.octets()[1] & 0xC0 == 64),
            Ok(IpAddr::V6(a)) => a.is_unique_local(),
            Err(_) => false,
        }
}

fn address(text: &str) -> Option<Url> {
    let text = text.trim();
    let mut url = match text.get(..7).filter(|s| s.eq_ignore_ascii_case("http://")) {
        Some(_) => {
            let rest = &text[7..];
            let mut url = Url::parse(&format!("https://{rest}")).ok().filter(|u| is_private(&u.host))?;
            let authority = rest.split(['/', '?']).next().unwrap_or("");
            // The port of https is only the one that was put in for want of another.
            if url.port == 443 && !authority.ends_with(":443") {
                url.port = 80;
            }
            url.tls = false;
            url
        }
        None => Url::parse(text).ok().filter(|u| u.tls)?,
    };
    url.path = url.path.trim_end_matches('/').to_string();
    Some(url)
}

impl Settings {
    pub fn is_set(&self) -> bool {
        !self.files.is_empty() || self.service.is_some()
    }

    /// Those of the data folder. None: there is a file and it cannot be read now.
    pub fn read(folder: &Path) -> Option<Settings> {
        let text = match std::fs::read_to_string(folder.join(crate::brand::CONFIG_FILE)) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(_) => return None,
        };
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let mut settings = Settings::parse(&text, folder, home);
        if let Some(service) = &mut settings.service {
            let key = std::fs::read_to_string(folder.join(KEY_FILE)).unwrap_or_default();
            let key = key.trim_start_matches('\u{feff}').trim();
            // It goes in a header: nothing that ends one.
            service.key = Some(key.to_string()).filter(|k| !k.is_empty() && !k.chars().any(char::is_control));
        }
        Some(settings)
    }

    /// `~` is the folder of the user, and a path that does not start at the root starts at the data folder.
    pub fn parse(text: &str, folder: &Path, home: Option<PathBuf>) -> Settings {
        let mut settings = Settings::default();
        // Some editors put a mark at the start of the file.
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((key, value)) = line.split('#').next().unwrap_or("").split_once('=') else { continue };
            match key.trim().to_lowercase().as_str() {
                "context_files" => {
                    let place = |file: &str| match (file.strip_prefix("~/").or_else(|| file.strip_prefix("~\\")), &home) {
                        (Some(rest), Some(home)) => home.join(rest),
                        _ => folder.join(file),
                    };
                    settings.files = value.split(',').map(str::trim).filter(|f| !f.is_empty()).map(place).collect();
                }
                "context_service" => {
                    settings.service = address(value).map(|base| Service { base, key: None });
                    settings.is_wrong = settings.service.is_none() && !value.trim().is_empty();
                }
                _ => {}
            }
        }
        settings
    }
}

/// The name of a file and what it says now. None if it cannot be read.
pub fn text(path: &Path) -> Option<(String, String)> {
    let mut bytes = vec![];
    // However large it is, no more than what can go of it: a letter has 4 bytes at most.
    File::open(path).ok()?.take(4 * MOST_TEXT as u64 + 4).read_to_end(&mut bytes).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((name, String::from_utf8_lossy(&bytes).into_owned()))
}

/// Whether what was sent was not taken, by why it failed. If not, nobody knows: it can have arrived.
pub fn was_not_taken(why: &str) -> bool {
    [NOT_THERE, NOT_SENT, NO_PATH, REFUSED, KEY_REFUSED, BUSY].contains(&why)
}

impl Service {
    /// What it answers to `body`, whole, within `ms` plus what connecting can take. The error is a fixed name, for the log.
    pub fn ask(&self, path: &str, body: &Value, ms: u64) -> Result<Value, &'static str> {
        self.ask_if(path, body, ms, &|| true)
    }

    /// The same, if it still has to go once there is a connection: from there on, it can have arrived.
    pub fn ask_if(&self, path: &str, body: &Value, ms: u64, goes: &dyn Fn() -> bool) -> Result<Value, &'static str> {
        let until = now_ms() + (CONNECT_MS + ms) as f64;
        let mut answer = self.post(path, body, ms, goes)?;
        let text = answer.whole(MOST_ANSWER, until - now_ms()).ok_or("not_whole")?;
        serde_json::from_str(&text).map_err(|_| "not_json")
    }

    /// Tells it something. That it took it is enough: what it answers does not matter, nor if it answers nothing.
    pub fn tell(&self, path: &str, body: &Value) -> Result<(), &'static str> {
        let mut answer = self.post(path, body, 5_000, &|| true)?;
        // It is read so that the service does not find the door closed.
        let _ = answer.whole(4_096, 500.0);
        Ok(())
    }

    fn post(&self, path: &str, body: &Value, ms: u64, goes: &dyn Fn() -> bool) -> Result<http::Response, &'static str> {
        let url = self.base.with_path(&format!("{}{path}", self.base.path));
        let key = self.key.as_ref().map(|k| format!("Bearer {k}"));
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(key) = &key {
            headers.push(("Authorization", key));
        }
        let mut conn = net::connect(&url, CONNECT_MS).map_err(|_| NOT_THERE)?;
        conn.shake_hands().map_err(|_| NOT_THERE)?;
        if !goes() {
            return Err(NOT_SENT);
        }
        let answer = http::send(&AtomicBool::new(false), &mut conn, &url, &headers, body.to_string().as_bytes(), ms)
            .and_then(|()| http::answer(conn, ms))
            .map_err(|_| "no_answer")?;
        match answer.status {
            200..=299 => Ok(answer),
            401 | 403 => Err(KEY_REFUSED),
            404 | 405 | 501 => Err(NO_PATH),
            408 | 425 | 429 | 503 => Err(BUSY),
            400..=499 => Err(REFUSED),
            _ => Err(FAILED),
        }
    }

    /// What it has about `words`. With `wait` it can take its time: the model asked for it.
    pub fn search(&self, words: &str, wait: bool) -> Result<Vec<Value>, &'static str> {
        let answer = self.ask("/search", &json!({"words": words, "wait": wait}), if wait { 4_000 } else { 1_500 })?;
        Ok(answer["found"].as_array().cloned().unwrap_or_default())
    }
}
