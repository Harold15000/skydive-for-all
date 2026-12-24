//! The connection with the hand: what `phone/PROTOCOL.md` says, in Rust.

use std::path::Path;
use std::sync::Arc;

use crate::core::geometry::{Point, Rect};
use crate::core::safety::Pid;

/// Where the hand listens.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// This port of 127.0.0.1 of this computer: a simulator, or one that something else forwards.
    Local(u16),
    /// This port of the iPhone with this identifier, over the cable. Without one, the only iPhone there is.
    Cable { device: Option<String>, port: u16 },
}

/// Where the hand listens, and what opens it.
#[derive(Clone, PartialEq)]
pub struct Address {
    pub place: Place,
    pub token: String,
}

/// Without the token, so that it cannot end in a log.
impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Address").field("place", &self.place).finish_non_exhaustive()
    }
}

impl Address {
    /// What `phone/ios/start` left written: `{"place": "local" | "cable", "port": 47630, "device": "…", "token": "…"}`.
    pub fn load(path: &Path) -> Result<Address, String> {
        let _ = path;
        todo!()
    }
}

/// Something on the screen, as the phone tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// The same for as long as it lives.
    pub id: String,
    /// `Button`, `Edit`…: with the names of Windows, which the core already knows.
    pub role: String,
    /// What it is called. For a field, never what is written in it.
    pub label: String,
    pub frame: Rect,
    pub is_enabled: bool,
    pub is_selected: bool,
    /// It takes a password or a passcode.
    pub is_secure: bool,
    /// Return writes another line in it.
    pub takes_lines: bool,
}

/// An app that can be opened.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
}

/// The app in front. With a notice of the system over it, and at the home screen, `com.apple.springboard`.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub id: String,
    pub name: String,
    pub pid: Pid,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub app: Front,
    pub look: Look,
    pub is_locked: bool,
    /// What has the keyboard.
    pub focus: Option<Element>,
}

/// How the screen is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// In points, as it is turned.
    pub size: (f64, f64),
    /// Pixels in each point.
    pub scale: f64,
    /// As `UIInterfaceOrientation`: 1 upright, 2 upside down, 3 and 4 on its side.
    pub turn: u8,
}

/// A picture of the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// None: it is the same one as the last.
    pub jpeg: Option<Vec<u8>>,
    pub hash: String,
    pub look: Look,
    /// The identifier of the app in front.
    pub app: String,
    /// What must not be seen in it, in points: it has to be painted over before it is kept anywhere.
    pub cover: Vec<Rect>,
    /// When it was asked for: the screen was so then or a little later.
    pub asked_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hello {
    pub version: u32,
    pub system: String,
    pub model: String,
    pub is_simulator: bool,
}

/// Why there is no answer, or not the one that was wanted.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// The hand does not answer: the cable, the phone or the hand itself.
    Gone(String),
    /// The hand says no: its status, its code and its words.
    Refused { status: u16, code: String, message: String },
}

impl Trouble {
    /// For the person, in English: whoever shows it translates it if it can.
    pub fn for_user(&self) -> String {
        match self {
            Trouble::Gone(why) => format!("the iPhone does not answer ({why})"),
            Trouble::Refused { code, .. } if code == "locked" => "the iPhone is locked".into(),
            Trouble::Refused { message, .. } => format!("the iPhone says: {message}"),
        }
    }
}

/// Where a finger is, and at which millisecond.
pub type Finger = Vec<(Point, f64)>;

/// Something to do in the phone.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// `on`: what has to be still under the first point.
    Touch { fingers: Vec<Finger>, on: Option<Element> },
    /// `into`: what has to have still the keyboard.
    Type { text: String, into: Option<Element> },
    Key { key: String, modifiers: Vec<&'static str> },
    /// The button that goes to the home screen.
    Home,
    /// The app with this identifier.
    Open(String),
}

pub struct Link {}

impl Link {
    pub fn new(address: Address) -> Arc<Link> {
        let _ = address;
        todo!()
    }

    pub fn hello(&self) -> Result<Hello, Trouble> {
        todo!()
    }

    /// How the phone is now: at most, how it was some milliseconds ago, if nothing has been asked of it since.
    pub fn state(&self) -> Result<Arc<State>, Trouble> {
        todo!()
    }

    /// How the screen was the last time it was heard of, without asking.
    pub fn look(&self) -> Option<Look> {
        todo!()
    }

    /// `seen`: the hash of the last one.
    pub fn screen(&self, seen: Option<&str>) -> Result<Shot, Trouble> {
        let _ = seen;
        todo!()
    }

    /// What a touch there would reach, and what that is in, from the inside out.
    pub fn at(&self, p: Point) -> Result<Vec<Element>, Trouble> {
        let _ = p;
        todo!()
    }

    /// What can be touched now and has this in its name, each one after those that contain it.
    pub fn controls(&self, name: &str) -> Result<Vec<Element>, Trouble> {
        let _ = name;
        todo!()
    }

    /// What is written in the field that has the keyboard, if it is this one.
    pub fn value(&self, id: &str) -> Result<String, Trouble> {
        let _ = id;
        todo!()
    }

    pub fn apps(&self) -> Result<Vec<App>, Trouble> {
        todo!()
    }

    /// Does it, and comes back when the phone says that it is done.
    pub fn order(&self, order: &Order) -> Result<(), Trouble> {
        let _ = order;
        todo!()
    }
}
