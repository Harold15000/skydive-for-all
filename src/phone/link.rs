//! The connection with the hand: what `phone/PROTOCOL.md` says, in Rust.
//!
//! There are three of them, since each one answers in order and a gesture or a picture takes its time: one for the questions, one for
//! the pictures and one for the orders. A question that is cut off is asked again in another connection. An order never is: it can have
//! been done.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::hands::HOME;
use super::scroll::Scroll;
use super::{guard, is_own, select};
use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::safety::Pid;

/// The version of the contract that is spoken here.
const VERSION: u32 = 1;
/// Where the hand listens in the phone, if nobody has said anything else.
const PORT: u16 = 47_630;
/// The hand answers a question in two seconds at most, and an order in three more than what it lasts. What is over them is for the way.
const QUESTION: Duration = Duration::from_millis(2_500);
const ORDER: Duration = Duration::from_millis(4_000);
/// How often whoever waits for an order that can be left halfway looks at whether it is still wanted.
const ASKS_EVERY: Duration = Duration::from_millis(100);
/// What a letter takes to be written, at the very most.
const LETTER_MS: f64 = 25.0;
const CONNECTS: Duration = Duration::from_secs(1);
/// How long what the phone says of itself is good for, in ms: several look at it for the same thing.
const STATE_LASTS: f64 = 25.0;
/// When it has not answered in all the time it had, nothing is asked for this long, in ms: with one question after another, whoever
/// asks would wait for ever.
const LEFT_ALONE: f64 = 1_000.0;
/// What a picture of the phone loses. The one that the model gets is written again.
const QUALITY: u8 = 60;
const MOST_HEAD: usize = 16 * 1024;
const MOST_BODY: usize = 16 * 1024 * 1024;
const SHORTEST_TOKEN: usize = 32;

pub const LOCKED: &str = "the iPhone is locked, or its notices are open";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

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
    /// The apps that the Mac sees in the phone: a real one does not tell the hand.
    pub apps: Vec<App>,
    /// Where it is written. Each start of the hand writes it again, with another token.
    pub file: Option<PathBuf>,
}

/// Without the token, so that it cannot end in a log.
impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Address").field("place", &self.place).finish_non_exhaustive()
    }
}

/// An `Address` as it is written.
#[derive(Deserialize)]
struct Written {
    place: String,
    port: u16,
    device: Option<String>,
    token: String,
    #[serde(default)]
    apps: Vec<App>,
}

impl Address {
    /// Where the hand will be, for whoever starts before it: at its usual port. What opens it is in the file, once there is one.
    pub fn awaited(path: &Path) -> Address {
        Address { place: Place::Local(PORT), token: String::new(), apps: Vec::new(), file: Some(path.to_path_buf()) }
    }

    /// What `phone/ios/start` left written: `{"place": "local" | "cable", "port": 47630, "device": "…", "token": "…", "apps": […]}`.
    pub fn load(path: &Path) -> Result<Address, String> {
        let text = std::fs::read_to_string(path).map_err(|e| match e.kind() {
            ErrorKind::NotFound => "there is no iPhone set up yet: run phone/ios/start".to_string(),
            _ => format!("{}: {e}", path.display()),
        })?;
        // The error of the JSON has words of the file, and one of them could be the token.
        let odd = |what: &str| format!("{}: {what}. Run phone/ios/start again", path.display());
        let written: Written = serde_json::from_str(&text).map_err(|e| odd(&format!("line {} cannot be read", e.line())))?;
        let place = match written.place.as_str() {
            "local" => Place::Local(written.port),
            "cable" => Place::Cable { device: written.device.filter(|id| !id.is_empty()), port: written.port },
            _ => return Err(odd("the place is neither local nor cable")),
        };
        // It goes in a line of its own, which it cannot break.
        if written.token.len() < SHORTEST_TOKEN || !written.token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(odd("the token is not one"));
        }
        Ok(Address { place, token: written.token, apps: written.apps, file: Some(path.to_path_buf()) })
    }
}

/// Something on the screen, as the phone tells it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    /// The same for as long as it lives.
    pub id: String,
    /// `Button`, `Edit`…: with the names of Windows, which the core already knows.
    pub role: String,
    /// What it is called. For a field, never what is written in it.
    pub label: String,
    #[serde(with = "corners")]
    pub frame: Rect,
    #[serde(rename = "enabled")]
    pub is_enabled: bool,
    #[serde(rename = "selected")]
    pub is_selected: bool,
    /// It takes a password or a passcode.
    #[serde(rename = "secure")]
    pub is_secure: bool,
    /// Return writes another line in it.
    #[serde(rename = "lines")]
    pub takes_lines: bool,
    /// It is a field to search in: Return searches.
    #[serde(rename = "search")]
    pub is_search: bool,
}

impl Element {
    /// What draws it. Inside an app there can be more than one: each site of a browser has its own.
    pub fn process(&self) -> &str {
        self.id.split('.').next().unwrap_or_default()
    }

    /// A finger that touches it does something, as `PROTOCOL.md` understands it.
    pub fn is_control(&self) -> bool {
        const CONTROLS: [&str; 11] = [
            "Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ListItem", "Edit", "ComboBox", "Slider", "Key",
        ];
        CONTROLS.contains(&self.role.as_str())
    }
}

/// Of all that there is at a point, what has to be there still when a finger goes down. The picture of a button has no name, and what goes
/// in a list is not always the same. None: there is nothing to touch.
pub fn mark(there: &[Element]) -> Option<&Element> {
    let holds_others = |e: &Element| matches!(e.role.as_str(), "List" | "Pane" | "Document" | "Keyboard");
    let is_told = |e: &&Element| !e.label.is_empty() && !holds_others(e);
    there.iter().find(|e| e.is_control()).or_else(|| there.iter().find(is_told))
}

/// A rectangle as `[x, y, w, h]`.
mod corners {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::core::geometry::Rect;

    pub fn serialize<S: Serializer>(r: &Rect, to: S) -> Result<S::Ok, S::Error> {
        [r.x, r.y, r.w, r.h].serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Rect, D::Error> {
        <[f64; 4]>::deserialize(from).map(|[x, y, w, h]| Rect::new(x, y, w, h))
    }
}

/// An app that can be opened.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct App {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// The app in front. With a notice of the system over it, and at the home screen, `com.apple.springboard`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Front {
    pub id: String,
    pub name: String,
    pub pid: Pid,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct State {
    pub app: Front,
    /// The one that is still seen behind what is in front, if that is of the system.
    pub under: Option<Front>,
    #[serde(flatten)]
    pub look: Look,
    #[serde(rename = "locked")]
    pub is_locked: bool,
    /// What has the keyboard.
    pub focus: Option<Element>,
}

/// What is in front, for the app that this runs in.
#[derive(Clone, Copy, PartialEq)]
enum Ahead {
    Own,
    Home,
    Other,
}

/// How the screen is now.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Look {
    /// In points, as it is turned.
    pub size: (f64, f64),
    /// Pixels in each point.
    pub scale: f64,
    /// As `UIInterfaceOrientation`: 1 upright, 2 upside down, 3 and 4 on its side.
    pub turn: u8,
}

impl Look {
    /// No screen is of any other size, and what is worked out from it makes sense.
    fn is_possible(&self) -> bool {
        let is_side = |side: f64| (100.0..=4_000.0).contains(&side);
        is_side(self.size.0) && is_side(self.size.1) && (0.5..=4.0).contains(&self.scale) && (1..=4).contains(&self.turn)
    }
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
    /// The one of the app that is still seen behind it, if what is in front is of the system.
    pub under: Option<String>,
    /// What must not be seen in it, in points: it has to be painted over before it is kept anywhere.
    pub cover: Vec<Rect>,
    /// Where the keyboard is, in points, if it is on the screen.
    pub keyboard: Option<Rect>,
    /// When it was asked for: the screen was so then or a little later.
    pub asked_at: f64,
    pub came_at: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Hello {
    #[serde(rename = "hand")]
    pub version: u32,
    pub system: String,
    pub model: String,
    #[serde(rename = "simulator")]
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
            Trouble::Gone(why) => format!("the iPhone does not answer: {why}"),
            trouble if trouble.is_locked() => LOCKED.into(),
            Trouble::Refused { status: 401, .. } => "the iPhone does not know this computer any more. Run phone/ios/start again".into(),
            Trouble::Refused { status: 504, .. } => "the iPhone did not answer in time".into(),
            Trouble::Refused { message, .. } => format!("the iPhone says: {message}"),
        }
    }

    pub fn is_locked(&self) -> bool {
        matches!(self, Trouble::Refused { status: 423, .. })
    }

    /// The hand is there and iOS does not tell it anything, as it happens while an app starts. It can by itself in a moment.
    pub fn is_passing(&self) -> bool {
        matches!(self, Trouble::Refused { status: 500 | 504, .. })
    }
}

/// Where a finger is, and at which millisecond.
pub type Finger = Vec<(Point, f64)>;

/// A finger along the line at the bottom of the screen: how far, as a part of its width, and when. And how high that line is, in points.
const ALONG_THE_LINE: [(f64, f64); 3] = [(0.15, 0.0), (0.82, 120.0), (0.82, 140.0)];
const ON_THE_LINE: f64 = 6.0;
/// When the finger is up, the phone takes half a second to say that there is another app in front, and longer if it has a lot to do. With nothing new
/// for this long, nothing else comes.
const PASSES: Duration = Duration::from_millis(1_500);

/// Something to do in the phone.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// `on`: what has to be still under the first point. None: nothing that can be touched.
    Touch { fingers: Vec<Finger>, on: Option<Element> },
    /// Where its finger goes down is not known until its turn comes.
    Scroll(Scroll),
    /// `into`: what has to have still the keyboard.
    Type { text: String, into: Option<Element> },
    Key { key: String, modifiers: Vec<&'static str>, into: Option<Element> },
    /// The button that goes to the home screen.
    Home,
    /// The app with this identifier.
    Open(String),
    /// The same, where a link of it leads: one of `links`.
    Follow { id: String, link: String },
    /// The app that this runs in leaves the front, for the one that the person was in before.
    Away,
}

impl Order {
    /// Whether it can press Return. It does not matter how: with the key, in a text, or by touching it on the screen, where which of the keys
    /// with a word on them it is depends on the language of the phone.
    fn presses_return(&self) -> bool {
        match self {
            Order::Key { key, .. } => key == "return",
            Order::Type { text, .. } => text.contains('\n'),
            Order::Touch { on: Some(on), .. } => on.role == "Key" && on.label.chars().count() > 1,
            _ => false,
        }
    }

    /// How it is asked for on the phone as it is now, and how long it lasts, in ms.
    fn spoken(&self, link: &Link) -> Result<(&'static str, Value, f64), Trouble> {
        let with = |mut body: Value, into: &Option<Element>| {
            if let Some(into) = into {
                body["into"] = json!(into);
            }
            body
        };
        Ok(match self {
            Order::Touch { fingers, on } => {
                let finger = |f: &Finger| f.iter().map(|(p, at)| [p.x, p.y, *at]).collect::<Vec<_>>();
                let fingers: Vec<Vec<[f64; 3]>> = fingers.iter().map(finger).collect();
                let lasts = fingers.iter().flatten().map(|[.., at]| *at).fold(0.0, f64::max);
                // As null, it says that there was nothing.
                ("/v1/touch", json!({"fingers": fingers, "on": on}), lasts)
            }
            Order::Scroll(scroll) => return scroll.touch(link)?.spoken(link),
            Order::Type { text, into } => ("/v1/type", with(json!({"text": text}), into), text.chars().count() as f64 * LETTER_MS),
            Order::Key { key, modifiers, into } => {
                let field = into.as_ref().filter(|_| key == "a" && modifiers[..] == ["cmd"]);
                if let Some(taps) = field.map_or(Ok(None), |field| select::taps(field, link))? {
                    return taps.spoken(link);
                }
                ("/v1/key", with(json!({"key": key, "modifiers": modifiers}), into), 0.0)
            }
            Order::Home => ("/v1/button", json!({"button": "home"}), 0.0),
            Order::Open(id) => ("/v1/open", json!({"id": id}), 0.0),
            Order::Follow { id, link } => ("/v1/open", json!({"id": id, "link": link}), 3_000.0),
            Order::Away => {
                // Along the line at the bottom, which goes from one app to the one before. There is nothing of the app there.
                let (w, h) = link.look().map_or_else(|| link.state().map(|state| state.look.size), |look| Ok(look.size))?;
                let finger = ALONG_THE_LINE.map(|(x, at)| [(x * w).round(), h - ON_THE_LINE, at]);
                ("/v1/touch", json!({"fingers": [finger]}), finger[2][2])
            }
        })
    }
}

/// What carries the bytes to the phone and back.
trait Carrier: Read + Write + Send {
    fn wait_at_most(&self, time: Duration) -> io::Result<()>;
    fn set_waits(&self, on: bool) -> io::Result<()>;
}

macro_rules! carrier {
    ($stream:ty) => {
        impl Carrier for $stream {
            fn wait_at_most(&self, time: Duration) -> io::Result<()> {
                self.set_read_timeout(Some(time))?;
                self.set_write_timeout(Some(time))
            }

            fn set_waits(&self, on: bool) -> io::Result<()> {
                self.set_nonblocking(!on)
            }
        }
    };
}

carrier!(TcpStream);
#[cfg(unix)]
carrier!(UnixStream);

fn connect(place: &Place) -> io::Result<Box<dyn Carrier>> {
    match place {
        Place::Local(port) => {
            let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, *port).into(), CONNECTS)?;
            // A question is some bytes: without this, the system would wait for more to go with them.
            stream.set_nodelay(true)?;
            Ok(Box::new(stream))
        }
        #[cfg(unix)]
        Place::Cable { device, port } => Ok(Box::new(super::usb::connect(device.as_deref(), *port)?)),
        #[cfg(not(unix))]
        Place::Cable { .. } => Err(io::Error::other("an iPhone on a cable is reached from macOS or Linux, not from Windows")),
    }
}

/// What the hand said.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    /// The first line and the headers. None if they are not of HTTP.
    fn begun(head: &str) -> Option<Answer> {
        let mut lines = head.split("\r\n");
        let status = lines.next()?.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
        let header = |line: &str| line.split_once(':').map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()));
        Some(Answer { status, headers: lines.map(header).collect::<Option<_>>()?, body: Vec::new() })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(its, _)| its == name).map(|(_, value)| value.as_str())
    }

    /// How long its body is. None if it does not say so: the hand always does.
    fn length(&self) -> Option<usize> {
        if self.status == 304 {
            return Some(0);
        }
        self.header("content-length")?.parse().ok().filter(|n| *n <= MOST_BODY)
    }

    /// What it was asked for, or why not.
    fn wanted(self) -> Result<Answer, Trouble> {
        if matches!(self.status, 200 | 304) {
            return Ok(self);
        }
        let said: Value = serde_json::from_slice(&self.body).unwrap_or_default();
        let word = |name: &str| said[name].as_str().unwrap_or_default().chars().take(200).collect::<String>();
        let message = Some(word("message")).filter(|m| !m.is_empty()).unwrap_or_else(|| format!("no ({})", self.status));
        Err(Trouble::Refused { status: self.status, code: word("error"), message })
    }

    fn all<T: DeserializeOwned>(&self) -> Result<T, Trouble> {
        serde_json::from_slice(&self.body).map_err(|_| odd())
    }

    /// What goes with this name.
    fn part<T: DeserializeOwned>(&self, name: &str) -> Result<T, Trouble> {
        let mut all: Value = self.all()?;
        serde_json::from_value(all.get_mut(name).map(Value::take).unwrap_or_default()).map_err(|_| odd())
    }

    /// The picture that comes in it. `scale` is the one of the phone.
    fn shot(self, scale: f64, asked_at: f64) -> Option<Shot> {
        let number = |text: &str| text.trim().parse().ok().filter(|n: &f64| n.is_finite());
        let numbers = |text: &str, between: char| text.split(between).map(number).collect::<Option<Vec<f64>>>();
        let rect = |text: &str| <[f64; 4]>::try_from(numbers(text, ',')?).ok().map(|[x, y, w, h]| Rect::new(x, y, w, h));
        let size: [f64; 2] = numbers(self.header("x-size")?, 'x')?.try_into().ok()?;
        let cover = self.header("x-cover").filter(|all| !all.is_empty());
        let cover = cover.map_or(Some(Vec::new()), |all| all.split(';').map(rect).collect())?;
        // Unlike what has to be covered, nobody comes to harm if this is not understood.
        let keyboard = self.header("x-keyboard").and_then(rect);
        let look = Look { size: size.into(), scale, turn: self.header("x-turn")?.parse().ok()? };
        let (hash, app) = (self.header("x-hash")?.to_string(), self.header("x-app")?.to_string());
        let under = self.header("x-under").map(String::from);
        let jpeg = (self.status == 200).then_some(self.body);
        Some(Shot { jpeg, hash, look, app, under, cover, keyboard, asked_at, came_at: now_ms() })
    }
}

/// One of the connections, which stays for the next thing.
struct Connection {
    carrier: Box<dyn Carrier>,
    /// Which of the addresses that there have been it is with.
    with: u64,
    /// What has come and has not been read.
    got: Vec<u8>,
}

impl Connection {
    fn open(place: &Place, with: u64) -> io::Result<Connection> {
        Ok(Connection { carrier: connect(place)?, with, got: Vec::new() })
    }

    /// None if the other end has closed it, as far as this one has been told.
    fn if_open(mut self) -> Option<Connection> {
        // Nothing is on its way, so that there is something to read only if it is the end.
        let is_quiet = self.got.is_empty()
            && self.carrier.set_waits(false).is_ok()
            && matches!(self.carrier.read(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock)
            && self.carrier.set_waits(true).is_ok();
        is_quiet.then_some(self)
    }

    /// `is_wanted`: with it, the answer is waited for only as long as somebody wants it.
    fn exchange(&mut self, request: &[u8], until: Instant, is_wanted: Option<&dyn Fn() -> bool>) -> io::Result<Answer> {
        self.carrier.wait_at_most(until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)))?;
        self.carrier.write_all(request)?;
        let odd = || io::Error::from(ErrorKind::InvalidData);
        let end = loop {
            if let Some(end) = self.got.windows(4).position(|four| four == b"\r\n\r\n") {
                break end;
            }
            if self.got.len() > MOST_HEAD {
                return Err(odd());
            }
            self.more(until, is_wanted)?;
        };
        let mut answer = std::str::from_utf8(&self.got[..end]).ok().and_then(Answer::begun).ok_or_else(odd)?;
        let whole = end + 4 + answer.length().ok_or_else(odd)?;
        while self.got.len() < whole {
            self.more(until, is_wanted)?;
        }
        answer.body = self.got[end + 4..whole].to_vec();
        self.got.drain(..whole);
        // The hand has no room for one more connection, and closes this one.
        if answer.status == 503 { Err(ErrorKind::ConnectionAborted.into()) } else { Ok(answer) }
    }

    fn more(&mut self, until: Instant, is_wanted: Option<&dyn Fn() -> bool>) -> io::Result<()> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.carrier.wait_at_most(if is_wanted.is_some() { left.min(ASKS_EVERY) } else { left })?;
        let mut piece = [0; 64 * 1024];
        match self.carrier.read(&mut piece) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                self.got.extend_from_slice(&piece[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(e) if is_slow(&e) && is_wanted.is_some_and(|is_wanted| is_wanted()) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// What is asked for. The token goes with it at the end, since it can be another one by then.
struct Request {
    /// `GET /v1/state`
    line: String,
    body: Option<String>,
    /// Halfway through, the hand looks at whether somebody still waits for it. The rest is done whole once it has begun.
    can_be_left: bool,
}

impl Request {
    fn question(what: &str) -> Request {
        Request { line: format!("GET {what}"), body: None, can_be_left: false }
    }

    fn order(path: &str, body: &Value) -> Request {
        Request { line: format!("POST {path}"), body: Some(body.to_string()), can_be_left: false }
    }

    fn written(&self, token: &str) -> Vec<u8> {
        let body = self.body.as_deref().unwrap_or_default();
        let about = match &self.body {
            Some(body) => format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()),
            None => String::new(),
        };
        format!("{} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n{about}\r\n{body}", self.line).into_bytes()
    }
}

/// For a part of a question: whatever is not a letter or a digit goes as its number.
pub fn encoded(text: &str) -> String {
    let is_plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    text.bytes().map(|b| if is_plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Of an order that has been forgotten before it went out.
fn unwanted() -> Trouble {
    Trouble::Gone("nobody wants it any more".into())
}

fn is_slow(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

fn is_cut(e: &io::Error) -> bool {
    use ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe)
}

/// Why there has been no answer, for a person.
fn gone(e: &io::Error) -> Trouble {
    Trouble::Gone(match e.kind() {
        // The ones that are written here, like those of the cable, are for a person already.
        _ if e.get_ref().is_some() => e.to_string(),
        _ if is_slow(e) => "it takes too long".into(),
        _ if is_cut(e) => "the connection was cut off".into(),
        ErrorKind::ConnectionRefused => "the hand is not running. Run phone/ios/start".into(),
        ErrorKind::InvalidData => "what it says cannot be understood".into(),
        _ => e.to_string(),
    })
}

/// It answered, but not what `PROTOCOL.md` says.
fn odd() -> Trouble {
    gone(&ErrorKind::InvalidData.into())
}

/// One of the three ways to the hand, for one at a time.
#[derive(Default)]
struct Wire {
    connection: Option<Connection>,
    /// Until when nothing is asked.
    left_alone: f64,
}

/// The address, and how many there have been: what is connected with another one is of no use any more.
struct Known {
    address: Arc<Address>,
    times: u64,
}

pub struct Link {
    known: Mutex<Known>,
    questions: Mutex<Wire>,
    pictures: Mutex<Wire>,
    orders: Mutex<Wire>,
    /// The last thing that the phone said of itself, and when it was asked.
    state: Mutex<Option<(f64, Arc<State>)>>,
    /// When the last order began or ended, as bits: what was known from before may not be so any more.
    changed_at: AtomicU64,
    look: Mutex<Option<(f64, Look)>>,
    /// Of the last picture.
    keyboard: Mutex<Option<Rect>>,
    is_locked: AtomicBool,
    /// When the finger that takes this app away was up, the last time, as bits: never yet, or infinity while it is on its way.
    finger_at: AtomicU64,
}

impl Link {
    /// It connects when it is asked for something.
    pub fn new(address: Address) -> Arc<Link> {
        Arc::new(Link {
            known: Mutex::new(Known { address: Arc::new(address), times: 0 }),
            questions: Mutex::default(),
            pictures: Mutex::default(),
            orders: Mutex::default(),
            state: Mutex::default(),
            changed_at: AtomicU64::new(0),
            look: Mutex::default(),
            keyboard: Mutex::default(),
            is_locked: AtomicBool::new(false),
            finger_at: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
        })
    }

    pub fn hello(&self) -> Result<Hello, Trouble> {
        let hello: Hello = self.ask("/v1/hello")?.all()?;
        let is_known = hello.version == VERSION;
        is_known.then_some(hello).ok_or_else(|| Trouble::Gone("the hand is of another version. Run phone/ios/start again".into()))
    }

    /// How the phone is now: at most, how it was some milliseconds ago, if nothing has been asked of it since.
    pub fn state(&self) -> Result<Arc<State>, Trouble> {
        let from = now_ms() - STATE_LASTS;
        // Whoever comes while it is being asked waits here, and takes the same answer.
        let mut kept = lock(&self.state);
        if let Some((asked_at, state)) = &*kept
            && *asked_at >= from.max(f64::from_bits(self.changed_at.load(Ordering::SeqCst)))
        {
            return Ok(state.clone());
        }
        let asked_at = now_ms();
        let state: Arc<State> = Arc::new(self.ask("/v1/state")?.all()?);
        self.saw(asked_at, state.look)?;
        self.is_locked.store(state.is_locked, Ordering::SeqCst);
        *kept = Some((asked_at, state.clone()));
        Ok(state)
    }

    /// How the screen was the last time it was heard of, without asking.
    pub fn look(&self) -> Option<Look> {
        lock(&self.look).map(|(_, look)| look)
    }

    /// Where the keyboard was in the last picture, if it was on the screen, with all that comes out with it.
    pub fn keyboard(&self) -> Option<Rect> {
        *lock(&self.keyboard)
    }

    /// Whether it was locked the last time it was heard of, without asking.
    pub fn is_locked(&self) -> bool {
        self.is_locked.load(Ordering::SeqCst)
    }

    /// `seen`: the hash of the last one.
    pub fn screen(&self, seen: Option<&str>) -> Result<Shot, Trouble> {
        // The picture does not say it, and it is always the same one.
        let scale = self.look().map_or_else(|| self.state().map(|state| state.look.scale), |look| Ok(look.scale))?;
        let seen = seen.map(|hash| format!("&seen={}", encoded(hash))).unwrap_or_default();
        let asked_at = now_ms();
        let answer = self.exchange(&self.pictures, &Request::question(&format!("/v1/screen?quality={QUALITY}{seen}")), QUESTION, None)?;
        // Without having seen any, one that is the same is none.
        let shot = answer.shot(scale, asked_at).filter(|shot| shot.jpeg.is_some() || !seen.is_empty()).ok_or_else(odd)?;
        self.saw(asked_at, shot.look)?;
        // The same picture does not say it again.
        if shot.jpeg.is_some() {
            *lock(&self.keyboard) = shot.keyboard;
        }
        self.is_locked.store(false, Ordering::SeqCst);
        Ok(shot)
    }

    /// What a touch there would reach, and what that is in, from the inside out.
    pub fn at(&self, p: Point) -> Result<Vec<Element>, Trouble> {
        self.ask(&format!("/v1/at?x={}&y={}", p.x, p.y))?.part("lineage")
    }

    /// What can be touched now and has this in its name, each one after those that contain it.
    pub fn controls(&self, name: &str) -> Result<Vec<Element>, Trouble> {
        self.ask(&format!("/v1/controls?name={}", encoded(name)))?.part("controls")
    }

    /// The same with any name, and also with what a finger does not reach now, because the keyboard or something else covers it or because it is
    /// out of the screen.
    fn every_control(&self) -> Result<Vec<Element>, Trouble> {
        self.ask("/v1/controls?hidden=1")?.part("controls")
    }

    /// Why this one, that presses Return, is not done, if it would press a button that only the person may press or open an app that is off limits.
    /// In a field that takes several lines it begins another one, and in one to search in it searches: only that of the phone opens what it finds.
    fn return_refused(&self, order: &Order) -> Result<Option<&'static str>, Trouble> {
        let state = self.state()?;
        let field = state.focus.as_ref();
        if let Some(field) = field.filter(|_| guard::has_icons(&state.app.id)) {
            // What the order writes before it is not there yet.
            let more = if let Order::Type { text, .. } = order { text.split('\n').next().unwrap_or_default() } else { "" };
            let written = self.value(&field.id)? + more;
            if guard::is_found_by_return(&written, field, &state.app.id, &self.every_control()?, &self.apps().unwrap_or_default()) {
                return Ok(Some("Return could open an app that is off limits"));
            }
        }
        if field.is_some_and(|field| field.is_search || field.takes_lines) {
            return Ok(None);
        }
        let is_one = guard::is_return_only_for_the_user(field, &self.every_control()?, &state.app);
        Ok(is_one.then_some("Return could press a button that pays"))
    }

    /// What is written in the field that has the keyboard, if it is this one.
    pub fn value(&self, id: &str) -> Result<String, Trouble> {
        self.ask(&format!("/v1/value?id={}", encoded(id)))?.part("value")
    }

    /// The apps that can be opened: the ones that the Mac saw when the hand was started, and the ones that the phone tells of.
    pub fn apps(&self) -> Result<Vec<App>, Trouble> {
        let told = self.ask("/v1/apps").and_then(|answer| answer.part::<Vec<App>>("apps"));
        // After asking, which can have read them again.
        let mut all = self.known().0.apps.clone();
        let told = if all.is_empty() { told? } else { told.unwrap_or_default() };
        for app in told {
            match all.iter_mut().find(|known| known.id == app.id) {
                Some(known) if known.name.is_empty() => known.name = app.name,
                Some(_) => {}
                None => all.push(app),
            }
        }
        Ok(all)
    }

    /// Does it, and comes back when the phone says that it is done.
    pub fn order(&self, order: &Order) -> Result<(), Trouble> {
        self.order_if(order, || true)
    }

    /// The same, if it is still wanted once the phone has said what there is to know before it.
    pub fn order_if(&self, order: &Order, is_wanted: impl Fn() -> bool) -> Result<(), Trouble> {
        if *order == Order::Away { self.leave(&is_wanted) } else { self.ask_for(order, &is_wanted) }
    }

    /// The app that this runs in leaves the front, if it is there. If there was none before it, this phone has no line at the bottom or it cannot be
    /// touched now, since the keyboard of a password covers it, it is for the home screen.
    fn leave(&self, is_wanted: &dyn Fn() -> bool) -> Result<(), Trouble> {
        let mut seen = self.ahead()?;
        for way in [Order::Away, Order::Home] {
            if seen != Ahead::Own {
                break;
            }
            let is_finger = way == Order::Away;
            if is_finger {
                self.finger_at.store(f64::INFINITY.to_bits(), Ordering::SeqCst);
            }
            let told = self.ask_for(&way, is_wanted);
            if is_finger {
                self.finger_at.store(now_ms().to_bits(), Ordering::SeqCst);
            }
            let most = match told {
                Err(Trouble::Refused { .. }) if is_finger => Duration::ZERO,
                told => told.map(|()| PASSES)?,
            };
            let mut since = Instant::now();
            seen = self.ahead_now()?;
            // One that has to start again is on its way for as long as there is only the home screen.
            while (seen == Ahead::Own || seen == Ahead::Home && is_finger) && since.elapsed() < most {
                std::thread::sleep(Duration::from_millis(20));
                let now = self.ahead_now()?;
                if now != seen {
                    (seen, since) = (now, Instant::now());
                }
            }
        }
        if seen == Ahead::Own { Err(Trouble::Gone("the app does not leave the front".into())) } else { Ok(()) }
    }

    /// Whether the finger that takes this app away can be what has just brought it to the front: if the person had gone home by themselves, the app of
    /// before is this one. `within`: how long it can take since that finger was up.
    pub fn brings_back(&self, within: Duration) -> bool {
        now_ms() - f64::from_bits(self.finger_at.load(Ordering::SeqCst)) < within.as_secs_f64() * 1000.0
    }

    /// Also with a notice of the system over it.
    fn ahead(&self) -> Result<Ahead, Trouble> {
        let state = self.state()?;
        let mut all = [Some(&state.app), state.under.as_ref()].into_iter().flatten();
        Ok(match () {
            () if all.clone().any(|app| is_own(&app.id)) => Ahead::Own,
            () if all.all(|app| app.id == HOME) => Ahead::Home,
            () => Ahead::Other,
        })
    }

    /// The same, once the phone has been told to take this app away. If it cannot say what is in front, that is another one, which is still starting:
    /// this one would have answered.
    fn ahead_now(&self) -> Result<Ahead, Trouble> {
        match self.ahead() {
            Err(trouble) if trouble.is_passing() => Ok(Ahead::Other),
            told => told,
        }
    }

    fn ask_for(&self, order: &Order, is_wanted: &dyn Fn() -> bool) -> Result<(), Trouble> {
        if order.presses_return()
            && let Some(why) = self.return_refused(order)?
        {
            return Err(Trouble::Refused { status: 403, code: "secure_field".into(), message: why.into() });
        }
        let (path, body, lasts) = order.spoken(self)?;
        if !is_wanted() {
            return Err(unwanted());
        }
        let changes = || self.changed_at.store(now_ms().to_bits(), Ordering::SeqCst);
        changes();
        let most = ORDER + Duration::from_secs_f64(lasts / 1000.0);
        let request = Request { can_be_left: matches!(order, Order::Follow { .. }), ..Request::order(path, &body) };
        let told = self.exchange(&self.orders, &request, most, Some(is_wanted));
        changes();
        told.map(|_| ())
    }

    /// Asks the hand to keep this process, an app of the phone, from being suspended when it is not in front. To ask for it again does nothing else.
    pub fn keep_awake(&self, process: u32) -> Result<(), Trouble> {
        self.exchange(&self.questions, &Request::order("/v1/awake", &json!({"process": process})), QUESTION, None).map(|_| ())
    }

    fn saw(&self, at: f64, look: Look) -> Result<(), Trouble> {
        if !look.is_possible() {
            return Err(odd());
        }
        let mut kept = lock(&self.look);
        if kept.is_none_or(|(before, _)| before <= at) {
            *kept = Some((at, look));
        }
        Ok(())
    }

    fn known(&self) -> (Arc<Address>, u64) {
        let known = lock(&self.known);
        (known.address.clone(), known.times)
    }

    /// Something has gone wrong with the address that was the last one so many times ago: it reads again where the hand is. Whether it is
    /// in another place, or opens with another token.
    fn has_moved_since(&self, times: u64) -> bool {
        let mut known = lock(&self.known);
        if known.times != times {
            return true;
        }
        let Some(Ok(address)) = known.address.file.as_deref().map(Address::load) else { return false };
        let is_another = (&address.place, &address.token) != (&known.address.place, &known.address.token);
        *known = Known { address: Arc::new(address), times: times + u64::from(is_another) };
        is_another
    }

    fn ask(&self, what: &str) -> Result<Answer, Trouble> {
        self.exchange(&self.questions, &Request::question(what), QUESTION, None)
    }

    /// `is_wanted`: only an order has one, and it is not sent if it is not wanted once there is a connection, which can take seconds. None: it is
    /// a question, that changes nothing, so that it can be asked again if the connection is cut off.
    fn exchange(
        &self,
        wire: &Mutex<Wire>,
        request: &Request,
        patience: Duration,
        is_wanted: Option<&dyn Fn() -> bool>,
    ) -> Result<Answer, Trouble> {
        let is_question = is_wanted.is_none();
        let mut wire = lock(wire);
        if is_question && now_ms() < wire.left_alone {
            return Err(gone(&ErrorKind::TimedOut.into()));
        }
        let until = Instant::now() + patience;
        let (mut can_repeat, mut can_move) = (is_question, true);
        loop {
            let (address, times) = self.known();
            // One that was closed meanwhile is seen before anything is asked through it: afterwards, who knows if it was done.
            let kept = wire.connection.take().filter(|c| c.with == times).and_then(Connection::if_open);
            let e = match kept.map_or_else(|| Connection::open(&address.place, times), Ok) {
                // Nothing has been asked yet.
                Err(_) if std::mem::take(&mut can_move) && self.has_moved_since(times) => continue,
                Err(e) => e,
                Ok(connection) if is_wanted.is_some_and(|is_wanted| !is_wanted()) => {
                    wire.connection = Some(connection);
                    return Err(unwanted());
                }
                Ok(mut connection) => match connection.exchange(&request.written(&address.token), until, is_wanted.filter(|_| request.can_be_left)) {
                    // It does not even look at what comes with another token.
                    Ok(answer) if answer.status == 401 && std::mem::take(&mut can_move) && self.has_moved_since(times) => continue,
                    Ok(answer) => {
                        wire.connection = (answer.header("connection") != Some("close")).then_some(connection);
                        self.is_locked.fetch_or(answer.status == 423, Ordering::SeqCst);
                        return answer.wanted();
                    }
                    // The hand sees that the connection is closed.
                    Err(_) if request.can_be_left && is_wanted.is_some_and(|is_wanted| !is_wanted()) => return Err(unwanted()),
                    Err(e) => {
                        self.has_moved_since(times);
                        if is_cut(&e) && std::mem::take(&mut can_repeat) {
                            continue;
                        }
                        e
                    }
                },
            };
            if is_slow(&e) {
                wire.left_alone = now_ms() + LEFT_ALONE;
            }
            return Err(gone(&e));
        }
    }
}

#[cfg(test)]
impl Link {
    /// With the made-up phone.
    pub fn with(fake: &super::fake::Fake) -> Arc<Link> {
        Link::new(Address { place: Place::Local(fake.port()), token: fake.token().into(), apps: Vec::new(), file: None })
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    use super::super::bench::{DONE, TITLE, element};
    use super::super::fake::{Fake, HOME, Item, NOTES, REMINDERS, SETTINGS};
    use super::super::jpeg;
    use super::*;
    use crate::core::clock::sleep_ms;

    const TOKEN: &str = "a_token_of_the_tests_of_32_or_more";

    /// A folder of one test only.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("skydive-link-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn tap(x: f64, y: f64, on: Option<Element>) -> Order {
        Order::Touch { fingers: vec![vec![(Point::new(x, y), 0.0), (Point::new(x, y), 50.0)]], on }
    }

    /// A hand that says this as it is, each time in another connection, and hangs up. Also how many times it has been asked.
    fn one_that_says(answers: Vec<String>) -> (Arc<Link>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let place = Place::Local(listener.local_addr().unwrap().port());
        let asked = Arc::new(AtomicUsize::new(0));
        let times = asked.clone();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut got = Vec::new();
                while !got.windows(4).any(|four| four == b"\r\n\r\n") {
                    let mut piece = [0; 1024];
                    let n = stream.read(&mut piece).unwrap();
                    got.extend_from_slice(&piece[..n]);
                }
                times.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (Link::new(Address { place, token: "x".repeat(32), apps: Vec::new(), file: None }), asked)
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn what_the_phone_says_is_understood() {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![
                Item::field("Title", TITLE).with("Tomorrow").with_lines(),
                Item::list("All", [0.0, 200.0, 402.0, 300.0], 900.0),
                Item::button("Milk & «pan»?", [16.0, 220.0, 370.0, 52.0]).within("All").off(),
            ]);
            phone.keyboard_to("Title");
        }
        let link = Link::with(&fake);
        let hello = link.hello().unwrap();
        assert_eq!((hello.version, hello.system.as_str(), hello.is_simulator), (1, "iOS 27.0", true));

        let state = link.state().unwrap();
        assert_eq!((state.app.id.as_str(), state.app.name.as_str(), state.is_locked), (NOTES, "Notes", false));
        assert_eq!(state.look, Look { size: (402.0, 874.0), scale: 1.0, turn: 1 });
        let title = state.focus.clone().unwrap();
        assert_eq!((title.role.as_str(), title.label.as_str(), title.takes_lines), ("Edit", "Title", true));
        assert_eq!((title.is_enabled, title.is_selected, title.is_secure), (true, false, false));
        assert_eq!(link.value(&title.id), Ok("Tomorrow".into()));

        let there = link.at(Point::new(200.0, 240.5)).unwrap();
        assert_eq!(there.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Milk & «pan»?", "All"]);
        assert_eq!((there[0].frame, there[0].is_enabled), (Rect::new(16.0, 220.0, 370.0, 52.0), false));
        assert_eq!(link.controls("MILK & «Pan»?").unwrap(), there[..1]);
        assert_eq!(link.controls("Bread"), Ok(Vec::new()));
        assert_eq!(link.at(Point::new(1.0, 1.0)), Ok(Vec::new()));
        assert!(link.apps().unwrap().contains(&App { id: REMINDERS.into(), name: "Reminders".into() }));
    }

    #[test]
    fn several_that_look_at_the_same_time_ask_the_phone_once() {
        let fake = Fake::start();
        fake.phone().answers_ms = 30.0;
        let link = Link::with(&fake);
        let begin = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    begin.wait();
                    link.state().unwrap()
                });
            }
        });
        // Not one: some of them can have come late, if the computer is busy.
        let asked = fake.asked("/v1/state");
        assert!(asked < 8, "{asked}");
    }

    #[test]
    fn what_was_known_before_an_order_is_of_no_use_after_it() {
        let fake = Fake::start();
        let link = Link::with(&fake);
        for app in [NOTES, SETTINGS, REMINDERS] {
            assert_ne!(link.state().unwrap().app.id, app);
            fake.phone().opens_ms = 0.0;
            link.order(&Order::Open(app.into())).unwrap();
            assert_eq!(link.state().unwrap().app.id, app);
        }
    }

    #[test]
    fn a_picture_comes_only_when_it_is_another() {
        let fake = Fake::start();
        let link = Link::with(&fake);
        assert_eq!(link.look(), None);
        let first = link.screen(None).unwrap();
        let picture = jpeg::decode(first.jpeg.as_deref().unwrap()).unwrap();
        assert_eq!((picture.width, picture.height), (402, 874));
        assert_eq!((first.app.as_str(), first.cover.len()), (HOME, 0));

        let same = link.screen(Some(&first.hash)).unwrap();
        assert_eq!((same.jpeg, &same.hash), (None, &first.hash));
        fake.phone().open(NOTES);
        let other = link.screen(Some(&first.hash)).unwrap();
        assert!(other.jpeg.is_some() && other.hash != first.hash);
        assert_eq!(other.app, NOTES);

        // What it says of the screen is known without asking for anything else.
        fake.phone().turn_to(3);
        let asked = fake.asked("/v1/state");
        assert_eq!(link.screen(None).unwrap().look, Look { size: (874.0, 402.0), scale: 1.0, turn: 3 });
        assert_eq!(link.look().unwrap().turn, 3);
        assert_eq!(fake.asked("/v1/state"), asked);
    }

    #[test]
    fn a_picture_says_what_must_not_be_seen_in_it() {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::password("Password", TITLE)]);
            phone.keyboard_to("Password");
        }
        let covered = Link::with(&fake).screen(None).unwrap().cover;
        // The field with its edge, and the keyboard with the letters that come out of its first row.
        assert_eq!(covered, [Rect::new(12.0, 116.0, 378.0, 52.0), Rect::new(0.0, 488.0, 402.0, 386.0)]);
    }

    #[test]
    fn each_order_is_done_as_it_was_asked_for() {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE)]);
        }
        let link = Link::with(&fake);
        let title = link.at(Point::new(30.0, 130.0)).unwrap().remove(0);
        link.order(&tap(30.0, 130.0, Some(title.clone()))).unwrap();
        link.order(&Order::Type { text: "Buy \"milk\"\nñ".into(), into: Some(title.clone()) }).unwrap();
        assert_eq!(link.value(&title.id), Ok("Buy \"milk\"ñ".into()));
        link.order(&Order::Key { key: "a".into(), modifiers: vec!["cmd"], into: None }).unwrap();
        link.order(&Order::Home).unwrap();
        link.order(&Order::Open(NOTES.into())).unwrap();
        assert_eq!(fake.done(), ["tap Title", "type Buy \"milk\"\nñ", "key cmd+a", "home", "open com.apple.mobilenotes"]);

        // What is there is not what was seen.
        let e = link.order(&tap(320.0, 80.0, Some(title))).unwrap_err();
        assert!(matches!(&e, Trouble::Refused { status: 409, code, .. } if code == "moved"), "{e:?}");
        assert!(matches!(link.order(&Order::Open("none".into())), Err(Trouble::Refused { status: 404, .. })));
        assert_eq!(fake.done().len(), 5);
    }

    #[test]
    fn what_has_to_be_there_still_is_what_tells_it_from_anything_else() {
        let told = |there: &[(&str, &str)]| {
            let there: Vec<Element> = there.iter().map(|(role, label)| element(role, label, DONE)).collect();
            mark(&there).map(|e| format!("{} {}", e.role, e.label))
        };
        assert_eq!(told(&[("Image", ""), ("Button", "Reply"), ("Group", "Toolbar")]).as_deref(), Some("Button Reply"));
        assert_eq!(told(&[("Text", "3"), ("ListItem", "Milk, 3"), ("List", "Groceries")]).as_deref(), Some("ListItem Milk, 3"));
        // It does not say that it can be touched, and it could be.
        assert_eq!(told(&[("Image", ""), ("Group", "A card"), ("Pane", "")]).as_deref(), Some("Group A card"));
        for nothing in [&[][..], &[("List", "Groceries")], &[("Image", ""), ("Group", ""), ("Document", "A page")], &[("Keyboard", "")]] {
            assert_eq!(told(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_locked_phone_says_so() {
        let fake = Fake::start();
        let link = Link::with(&fake);
        fake.phone().is_locked = true;
        let e = link.screen(None).unwrap_err();
        assert!(link.is_locked(), "it is known without asking again");
        assert_eq!((link.state().unwrap().is_locked, e.for_user().as_str()), (true, LOCKED));
        fake.phone().is_locked = false;
        link.screen(None).unwrap();
        assert!(!link.is_locked());
        fake.phone().is_locked = true;
        assert!(matches!(link.order(&Order::Home), Err(Trouble::Refused { status: 423, .. })));
        assert!(link.is_locked() && fake.done().is_empty());
    }

    #[test]
    fn a_cable_that_comes_out_and_goes_in_again_is_enough_to_go_on() {
        let fake = Fake::start();
        let link = Link::with(&fake);
        link.state().unwrap();
        link.order(&Order::Home).unwrap();
        // The connections that there were are of no use any more, and nobody has said so.
        fake.unplug();
        fake.plug();
        link.order(&Order::Open(NOTES.into())).unwrap();
        link.state().unwrap();

        fake.unplug();
        let e = link.at(Point::new(1.0, 1.0)).unwrap_err();
        assert_eq!(e.for_user(), "the iPhone does not answer: the hand is not running. Run phone/ios/start");
        assert!(link.order(&Order::Home).is_err());
        fake.plug();
        link.order(&Order::Home).unwrap();
        assert_eq!(fake.done(), ["home", "open com.apple.mobilenotes", "home"]);
    }

    #[test]
    fn a_question_that_is_cut_off_is_asked_again_and_an_order_never_is() {
        let (link, asked) = one_that_says(vec![String::new(), ok("{\"value\": \"milk\"}")]);
        assert_eq!(link.value("7"), Ok("milk".into()));
        assert_eq!(asked.load(Ordering::SeqCst), 2);

        let (link, asked) = one_that_says(vec![String::new(), ok("{\"ms\": 285}")]);
        assert_eq!(link.order(&Order::Home), Err(Trouble::Gone("the connection was cut off".into())));
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        // One connection too many for the hand.
        let busy = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
        let (link, asked) = one_that_says(vec![busy.clone(), ok("{\"value\": \"milk\"}")]);
        assert_eq!((link.value("7"), asked.load(Ordering::SeqCst)), (Ok("milk".into()), 2));
        let (link, asked) = one_that_says(vec![busy.clone(), ok("{\"ms\": 285}")]);
        assert_eq!(link.order(&Order::Home), Err(Trouble::Gone("the connection was cut off".into())));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        let (link, _) = one_that_says(vec![busy.clone(), busy]);
        assert_eq!(link.value("7"), Err(Trouble::Gone("the connection was cut off".into())));

        // Also with a hand that does it and does not live to tell.
        let fake = Fake::start();
        fake.phone().confirms_ms = 5_000.0;
        let link = Link::with(&fake);
        std::thread::scope(|scope| {
            let told = scope.spawn(|| link.order(&Order::Home));
            assert!(fake.wait_for_orders(1));
            sleep_ms(50.0);
            fake.unplug();
            assert_eq!(told.join().unwrap(), Err(Trouble::Gone("the connection was cut off".into())));
        });
        assert_eq!(fake.orders().len(), 1);
    }

    #[test]
    fn one_that_says_nothing_is_not_waited_for_again_and_again() {
        let fake = Fake::start();
        let link = Link::with(&fake);
        let there = Point::new(1.0, 1.0);
        link.at(there).unwrap();
        fake.mute(true);
        let from = Instant::now();
        assert_eq!(link.at(there), Err(Trouble::Gone("it takes too long".into())));
        let first = from.elapsed();
        assert!(first >= Duration::from_secs(2) && first < Duration::from_secs(5), "{first:?}");
        for _ in 0..20 {
            assert!(link.at(there).is_err() && link.state().is_err());
        }
        assert!(from.elapsed() - first < Duration::from_secs(2), "{:?}", from.elapsed());
        fake.mute(false);
        sleep_ms(LEFT_ALONE);
        link.at(there).unwrap();
    }

    #[test]
    fn a_hand_that_is_started_again_is_found_where_it_is_now() {
        let folder = folder("again");
        let first = Fake::start();
        let link = Link::new(Address::load(&first.link(&folder)).unwrap());
        assert_eq!(link.state().unwrap().app.id, HOME);
        link.screen(None).unwrap();
        // It listens somewhere else, and with another token.
        first.unplug();
        // Until then, how it is is known without asking.
        sleep_ms(STATE_LASTS);
        assert!(matches!(link.state(), Err(Trouble::Gone(_))));
        let second = Fake::start();
        second.phone().open(NOTES);
        second.link(&folder);
        assert_eq!(link.state().unwrap().app.id, NOTES);
        assert_eq!(link.screen(None).unwrap().app, NOTES);

        // An order as well: nothing had been asked of the one that is not there.
        second.unplug();
        let third = Fake::start();
        third.link(&folder);
        link.order(&Order::Home).unwrap();
        assert_eq!((second.done().len(), third.done()), (0, vec!["home".to_string()]));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_token_that_is_not_the_one_any_more_is_read_again() {
        let folder = folder("token");
        let fake = Fake::start();
        let file = folder.join("link.json");
        let old = |apps: &str| {
            std::fs::write(&file, format!("{{\"place\": \"local\", \"port\": {}, \"token\": \"{TOKEN}\"{apps}}}", fake.port())).unwrap();
            Link::new(Address::load(&file).unwrap())
        };
        let link = old("");
        let e = link.state().unwrap_err();
        assert!(matches!(e, Trouble::Refused { status: 401, .. }), "there is no other one yet: {e:?}");
        assert_eq!(e.for_user(), "the iPhone does not know this computer any more. Run phone/ios/start again");
        fake.link(&folder);
        link.state().unwrap();

        // The order was not even looked at, so that it can be asked for again. And the list of apps is the new one.
        let link = old(", \"apps\": [{\"id\": \"old\", \"name\": \"Old\"}]");
        fake.link_with_apps(&folder, &[("new", "New")]);
        link.order(&Order::Home).unwrap();
        assert_eq!(fake.done(), ["home"]);
        let apps = link.apps().unwrap();
        assert!(apps.iter().any(|a| a.id == "new") && apps.iter().all(|a| a.id != "old"), "{apps:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// The hand opens the app first and then the link, if whoever asked for it is still there: that it is not is seen in the connection.
    #[test]
    fn a_link_is_left_as_soon_as_nobody_wants_it_and_the_rest_ends_by_itself() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let link = Link::new(Address { place: Place::Local(listener.local_addr().unwrap().port()), token: TOKEN.into(), apps: Vec::new(), file: None });
        let left_after = |order: Order| {
            let is_wanted = AtomicBool::new(true);
            std::thread::scope(|all| {
                let asks = all.spawn(|| link.order_if(&order, || is_wanted.load(Ordering::SeqCst)));
                let (mut hand, _) = listener.accept().unwrap();
                assert!(hand.read(&mut [0; 4_096]).unwrap() > 0, "it has the order");
                sleep_ms(300.0);
                is_wanted.store(false, Ordering::SeqCst);
                hand.set_read_timeout(Some(Duration::from_millis(1_000))).unwrap();
                let is_left = matches!(hand.read(&mut [0; 4_096]), Ok(0));
                drop(hand);
                (is_left, asks.join().unwrap())
            })
        };
        let follow = Order::Follow { id: "net.whatsapp.WhatsApp".into(), link: "https://wa.me/447700900123?text=voy".into() };
        assert_eq!(left_after(follow), (true, Err(unwanted())));
        // Half a word is not better than the whole of it.
        assert!(!left_after(Order::Type { text: "hello".into(), into: None }).0);
    }

    /// To find the hand again, or to open the cable, takes a while, and the person can have said stop by then.
    #[test]
    fn an_order_that_nobody_wants_by_the_time_that_there_is_a_connection_never_goes_out() {
        let folder = folder("stopped");
        let fake = Fake::start();
        let file = fake.link(&folder);
        let gone = Err(unwanted());
        // The first time.
        let link = Link::with(&fake);
        let looked = AtomicUsize::new(0);
        assert_eq!(link.order_if(&Order::Home, || looked.fetch_add(1, Ordering::SeqCst) == 0), gone);
        assert!(fake.orders().is_empty());
        // The connection that there is by then is of use for the next one.
        link.order(&Order::Home).unwrap();
        assert_eq!((fake.done(), fake.connections()), (vec!["home".to_string()], 1));

        // They say it while a hand of before answers that it does not know this token.
        let (before, asked) = one_that_says(vec!["HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n\r\n{}".into()]);
        let place = before.known().0.place.clone();
        let link = Link::new(Address { place, token: TOKEN.into(), apps: Vec::new(), file: Some(file) });
        assert_eq!(link.order_if(&Order::Home, || asked.load(Ordering::SeqCst) == 0), gone);
        assert_eq!((asked.load(Ordering::SeqCst), fake.orders().len()), (1, 1));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_apps_are_those_that_the_mac_saw_and_those_that_the_phone_tells() {
        let folder = folder("apps");
        let fake = Fake::start();
        fake.phone().install("com.example.nameless", "");
        let known = [("com.example.bank", "Bank"), (NOTES, "Notas"), (REMINDERS, ""), ("com.example.nameless", "Named")];
        let link = Link::new(Address::load(&fake.link_with_apps(&folder, &known)).unwrap());
        let names = |link: &Link| link.apps().unwrap().into_iter().map(|a| (a.id, a.name)).collect::<Vec<_>>();
        let all = names(&link);
        let has = |id: &str, name: &str| all.iter().filter(|(its, _)| its == id).eq([&(id.to_string(), name.to_string())]);
        assert!(has("com.example.bank", "Bank"), "the phone does not tell of it: {all:?}");
        assert!(has(SETTINGS, "Settings"), "the Mac does not: {all:?}");
        assert!(has(NOTES, "Notas") && has(REMINDERS, "Reminders") && has("com.example.nameless", "Named"), "{all:?}");

        // Without the phone, what the Mac saw is worth it. Without either of them, there is nothing to say.
        fake.unplug();
        assert_eq!(names(&link).len(), 4);
        assert!(matches!(Link::with(&fake).apps(), Err(Trouble::Gone(_))));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_is_not_an_answer_is_an_error() {
        let odd = Trouble::Gone("what it says cannot be understood".into());
        let cut = Trouble::Gone("the connection was cut off".into());
        let head = "HTTP/1.1 200 OK\r\n";
        let state = |size: &str, turn: u8| {
            let app = "{\"id\": \"a\", \"name\": \"A\", \"pid\": 1}";
            ok(&format!("{{\"app\": {app}, \"size\": {size}, \"scale\": 3, \"turn\": {turn}, \"locked\": false, \"focus\": null}}"))
        };
        let (link, _) = one_that_says(vec![state("[402, 874]", 1)]);
        assert_eq!(link.state().map(|s| s.app.pid), Ok(1));
        for (answer, told) in [
            ("SSH-2.0-OpenSSH_9.6\r\n\r\n".to_string(), &odd),
            (format!("{head}\r\n{{}}"), &odd),
            (format!("{head}Content-Length: 99999999999\r\n\r\n"), &odd),
            (format!("{head}Transfer-Encoding: chunked\r\n\r\n2\r\n{{}}\r\n0\r\n\r\n"), &odd),
            (format!("{head}{}", "X-Long: 1234567890\r\n".repeat(4_000)), &odd),
            (ok("[]"), &odd),
            (ok("{\"app\": 1}"), &odd),
            (state("[0, 874]", 1), &odd),
            (state("[402, 874]", 5), &odd),
            (format!("{head}Content-Length: 10\r\n\r\n{{"), &cut),
        ] {
            let (link, _) = one_that_says(vec![answer.clone(); 2]);
            assert_eq!(link.state().unwrap_err(), *told, "{answer:.80}");
        }
        for answer in ["[]", "7", "{}", "{\"value\": 7}"] {
            let (link, _) = one_that_says(vec![ok(answer)]);
            assert_eq!(link.value("7"), Err(odd.clone()), "{answer}");
        }
        // Something to cover that cannot be read is not nothing to cover.
        let picture = |cover: &str| {
            format!("{head}X-Hash: 1\r\nX-Turn: 1\r\nX-Size: 402x874\r\nX-App: a\r\nX-Cover: {cover}\r\nContent-Length: 1\r\n\r\nj")
        };
        for (cover, told) in [("1,2,3,4;5,6,7,8.5", Ok(2)), ("", Ok(0)), ("1,2,3", Err(odd.clone())), ("1,2,3,NaN", Err(odd.clone()))] {
            let (link, _) = one_that_says(vec![state("[402, 874]", 1), picture(cover)]);
            assert_eq!(link.screen(None).map(|shot| shot.cover.len()), told, "{cover}");
        }
    }

    #[test]
    fn the_address_is_read_as_it_was_left_written() {
        let folder = folder("address");
        let file = folder.join("link.json");
        let read = |text: &str| {
            std::fs::write(&file, text).unwrap();
            Address::load(&file)
        };
        let token = TOKEN;
        let local = read(&format!("{{\"place\": \"local\", \"port\": 47630, \"token\": \"{token}\"}}")).unwrap();
        assert_eq!((&local.place, local.token.as_str(), local.apps.len()), (&Place::Local(47630), token, 0));
        let more = "\"device\": \"00008150-000A1B2C3D4E5F60\", \"apps\": [{\"id\": \"a\"}]";
        let cable = read(&format!("{{\"place\": \"cable\", \"port\": 1, \"token\": \"{token}\", {more}}}")).unwrap();
        assert_eq!(cable.place, Place::Cable { device: Some("00008150-000A1B2C3D4E5F60".into()), port: 1 });
        assert_eq!(cable.apps, [App { id: "a".into(), name: String::new() }]);
        let only = read(&format!("{{\"place\": \"cable\", \"port\": 1, \"token\": \"{token}\"}}")).unwrap();
        assert_eq!(only.place, Place::Cable { device: None, port: 1 });

        for wrong in [
            String::new(),
            format!("{{\"place\": \"local\", \"port\": 47630, \"token\": \"{token}\""),
            format!("{{\"place\": \"cloud\", \"port\": 47630, \"token\": \"{token}\"}}"),
            format!("{{\"place\": \"local\", \"port\": 476300, \"token\": \"{token}\"}}"),
            format!("{{\"place\": \"local\", \"port\": \"{token}\", \"token\": \"{token}\"}}"),
            "{\"place\": \"local\", \"port\": 47630, \"token\": \"short\"}".to_string(),
            format!("{{\"place\": \"local\", \"port\": 47630, \"token\": \"{token}\\r\\nOrigin: x\"}}"),
        ] {
            let e = read(&wrong).unwrap_err();
            assert!(e.ends_with("Run phone/ios/start again") && !e.contains(token), "{e}");
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(Address::load(&file).unwrap_err(), "there is no iPhone set up yet: run phone/ios/start");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_token_is_never_shown() {
        let fake = Fake::start();
        let address = Address { place: Place::Local(fake.port()), token: TOKEN.into(), apps: Vec::new(), file: None };
        assert!(!format!("{address:?}").contains(TOKEN));
        let e = Link::new(address).state().unwrap_err();
        assert!(!format!("{e:?} {}", e.for_user()).contains(TOKEN));
    }
}
