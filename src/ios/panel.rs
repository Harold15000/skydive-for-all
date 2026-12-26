//! The settings, without the page, the port or the window of the computer: the app of the phone shows them itself, and asks for them through
//! the door. What there is to see and what can be changed is the same, in the same files.

// In the tests, which run on a computer, its own window of the settings is there too.
#[allow(clippy::duplicate_mod)]
#[path = "../panel/changes.rs"]
mod changes;
#[allow(clippy::duplicate_mod)]
#[path = "../panel/door.rs"]
pub mod door;
#[allow(clippy::duplicate_mod)]
#[path = "../panel/state.rs"]
mod state;

use std::sync::Arc;

use serde_json::{Value, json};

use crate::app::{NoVoice, Shell};
use crate::core::lessons::Lessons;
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::locale::ui;
use door::{Door, Refusal};

/// Opening with the computer. A phone has nothing like it.
#[derive(Clone, Copy)]
pub struct Startup {
    pub is_on: fn() -> bool,
    pub set: fn(bool) -> Result<(), String>,
    pub by_hand: fn() -> Option<String>,
}

pub const STARTUP: Startup = Startup { is_on: || false, set: |_| Err("iOS does not let an app open by itself".into()), by_hand: || None };

/// What the capsule of a computer says when the window of the settings does not come.
pub mod window {
    pub const NOT_OPENED: &str = "The window of the settings could not be opened.";
}

/// Why something was not done: the status, a fixed code and what to tell the person.
#[derive(Debug, PartialEq)]
pub struct Wrong {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl Wrong {
    /// With a text of the panel.
    fn say(status: u16, code: &'static str, text: &str) -> Wrong {
        Wrong { status, code, message: ui().panel(text).to_string() }
    }
}

impl From<Refusal> for Wrong {
    fn from((status, code): Refusal) -> Wrong {
        Wrong { status, code, message: String::new() }
    }
}

pub struct Panel {
    /// Nobody comes in through it.
    door: Door,
    /// The port and the token of local control, if there is one.
    control: (u16, String),
    shell: Arc<Shell>,
    lessons: Arc<Lessons>,
    memory: Arc<Memory>,
    log: Log,
    startup: Startup,
}

impl Panel {
    pub fn new(control: (u16, String), shell: Arc<Shell>, lessons: Arc<Lessons>, memory: Arc<Memory>, log: Log, startup: Startup) -> Arc<Panel> {
        Arc::new(Panel { door: Door::new(), control, shell, lessons, memory, log, startup })
    }

    /// There is nothing open.
    pub fn close(&self) {}

    /// How the settings are, as the page of a computer gets them.
    pub fn all(&self) -> Result<Value, Wrong> {
        self.state(0, self.shell.shown(None, 0.0))
    }

    /// Whether it can do what it is told. Without a key there is no model. The one that only follows a script hears nothing: `by_voice`.
    pub fn can_be_told(&self, by_voice: bool) -> Result<(), Wrong> {
        match self.live()?.no_voice() {
            Some(why) if by_voice || why == NoVoice::NoKey => Err(Wrong { status: 409, code: "voice", message: why.hint(ui()).into() }),
            _ => Ok(()),
        }
    }

    /// What it has learned from the tasks of before.
    pub fn known(&self) -> Value {
        self.learned()
    }

    /// Changes one thing, and comes back when it is in place: it can take seconds. With what there is to say of it, if there is something.
    pub fn put(&self, what: &str, value: &Value) -> Result<Value, Wrong> {
        // A key that OpenAI accepts is seen where it was missing: there is nothing to read of it.
        let said = self.change(what, value)?.filter(|text| *text != "key_kept");
        Ok(json!({"message": said.map_or("", |text| ui().panel(text)), "settings": self.all()?}))
    }
}
