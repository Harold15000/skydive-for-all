//! The agent of the person: a program of theirs that gives texts to the model, searches in their things and takes the long jobs
//! (`docs/OWN-CONTEXT.md`). On a computer its address goes in the file of the settings and its key in another one. Here nobody can open them: the app
//! asks the person for both and this puts them there, where each order reads them again.
//!
//! An order on a phone looks for the two where it keeps what it has learned, and not in the folder of the rest of the settings. So they are alone there.

use std::io::{Error, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::panel::Wrong;
use crate::config;
use crate::core::brain::context::{Service, Settings};
use crate::core::files::replace_private;
use crate::locale::ui;
use crate::openai::net::is_loopback;
use crate::phone;

const SETTING: &str = "context_service";
const KEY_FILE: &str = "context-key.txt";
/// How to make one, for the person.
const GUIDE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/main/docs/OWN-CONTEXT.md");
/// What it can take to answer, as in an order.
const ANSWERS_MS: u64 = 2_000;
/// The first time, iOS asks the person whether the app can go out to their network. Until they say so, nobody answers there.
const ASKS_THEM: Duration = Duration::from_secs(6);

/// Which one there is. Its key does not come out again.
pub fn now(data: &Path) -> Value {
    let folder = phone::folder(data).unwrap_or_default();
    let text = config::read_text(&folder).ok().flatten().unwrap_or_default();
    let service = Settings::read(&folder).and_then(|now| now.service);
    let has_key = service.is_some_and(|service| service.key.is_some());
    json!({"address": config::raw(&text, SETTING).unwrap_or_default(), "has_key": has_key, "guide": GUIDE})
}

/// Connects this one, if it answers: what cannot be used, or does not answer in an order, is only in the log. With no address there is none any more,
/// and all is as if there had never been one.
pub fn connect(data: &Path, address: &str, key: &str) -> Result<(), Wrong> {
    let (address, key) = (address.trim(), key.trim());
    if !address.is_empty() {
        let service = service(address, key).ok_or_else(|| {
            wrong(400, "address", "That address cannot be used. Without https, it has to be one of your own network.", "Esa dirección no sirve. Sin https, tiene que ser una de tu propia red.")
        })?;
        meet(&service)?;
    }
    let kept = phone::folder(data).map_err(Error::other).and_then(|folder| keep(&folder, address, key));
    kept.map_err(|_| wrong(500, "not_kept", "It could not be kept.", "No se pudo guardar."))
}

fn wrong(status: u16, code: &'static str, en: &str, es: &str) -> Wrong {
    Wrong { status, code, message: ui().text(en, es).into() }
}

fn service(address: &str, key: &str) -> Option<Service> {
    // Both go in a line: that of a setting, where what is after a `#` does not count, and that of a header.
    if address.contains(|c: char| c == '#' || c.is_whitespace() || c.is_control()) || key.contains(char::is_control) {
        return None;
    }
    let service = Settings::parse(&format!("{SETTING} = {address}"), Path::new(""), None).service?;
    Some(Service { key: Some(key.to_string()).filter(|key| !key.is_empty()), ..service })
}

fn meet(service: &Service) -> Result<(), Wrong> {
    let until = Instant::now() + if is_loopback(&service.base.host) { Duration::ZERO } else { ASKS_THEM };
    let answer = loop {
        let answer = service.ask("/context", &json!({}), ANSWERS_MS);
        if answer != Err("not_there") || Instant::now() >= until {
            break answer;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    match answer {
        Ok(Value::Object(_)) => Ok(()),
        Err("not_there") => Err(wrong(
            502,
            "not_there",
            "Nobody answers at that address. If it is in your network, this iPhone has to be in it too, with leave to use the local network. Nothing has \
             changed.",
            "Nadie contesta en esa dirección. Si está en tu red, este iPhone tiene que estar en ella y tener permiso para usar la red local. No ha \
             cambiado nada.",
        )),
        Err("key_refused") => {
            Err(wrong(401, "key", "Your agent does not accept that key. Nothing has changed.", "Tu agente no acepta esa clave. No ha cambiado nada."))
        }
        _ => Err(wrong(
            502,
            "not_an_agent",
            "What answers at that address is not an agent. Nothing has changed.",
            "Lo que contesta en esa dirección no es un agente. No ha cambiado nada.",
        )),
    }
}

/// While its key changes there is no address: no order takes it to another one.
fn keep(folder: &Path, address: &str, key: &str) -> Result<(), Error> {
    let write = |name: &str, text: &str| {
        let file = folder.join(name);
        if !text.is_empty() {
            return replace_private(&file, text.as_bytes());
        }
        std::fs::remove_file(&file).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })
    };
    write(config::FILE, "")?;
    write(KEY_FILE, key)?;
    let setting = if address.is_empty() { String::new() } else { format!("{SETTING} = {address}\n") };
    write(config::FILE, &setting)
}
