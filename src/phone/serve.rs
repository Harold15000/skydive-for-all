//! The phone without the screen or the microphone of this computer, for a server: the tasks come from `ctl`, and what happens is in the
//! log and in `ctl status`.

use std::path::Path;

use serde_json::json;

use super::link::Address;
use super::session::{Around, Session, begin, windows};
use crate::config::{data_dir, data_path};
use crate::entry::{Entry, Looks};
#[cfg(target_os = "linux")]
use crate::linux::{app::single_instance, key};
#[cfg(target_os = "macos")]
use crate::mac::{app::single_instance, key};

pub fn main(address: Address) -> Result<(), String> {
    let Some(_single) = crate::ctl::only_one(false, single_instance, data_path)? else {
        return Err(concat!(app_name!(), " is already running.").into());
    };
    session(&data_dir()?, address)
}

fn session(data: &Path, address: Address) -> Result<(), String> {
    let (config, log) = begin(data)?;
    let phone = super::connect(address, &log)?;
    let key = if config.is_simulated() { None } else { key::load(data) };
    // Nobody speaks to a server, or looks at it.
    let around = Around { key, microphone: None, render: Box::new(|_| {}), on_event: Box::new(|_| {}) };
    let session = Session::start(data, &config, &log, &phone, around)?;

    let looks = Looks { frames: phone.frames.clone(), windows: windows(phone.desktop.clone()), system: Box::new(|| json!({"driving": "iPhone"})) };
    let (shell, lessons, memory) = (session.shell.clone(), session.lessons.clone(), session.memory.clone());
    let mut entry = Entry::open(data, config.port, shell, lessons, memory, log, Some(looks))?;
    session.shell.wait_quit();
    entry.close();
    session.close();
    Ok(())
}
