//! A made-up phone that speaks `phone/PROTOCOL.md`, for the tests: nothing here needs a Mac or a simulator. It has a small world (its
//! apps, what is on the screen, who has the keyboard) that a test lays out and changes, and it answers as the hand of a real one.
//!
//! ```ignore
//! let fake = Fake::start();
//! {
//!     // Nobody else sees the phone while a test has it: keep it for some lines, and never while waiting for the app.
//!     let mut phone = fake.phone();
//!     phone.open(NOTES);
//!     phone.show(vec![Item::field("Title", [16.0, 120.0, 370.0, 44.0]), Item::button("Done", [300.0, 60.0, 80.0, 44.0])]);
//!     phone.when_touched("Done", |phone| phone.notice("Saved", &["OK"]));
//! }
//! // … what is tested, with `fake.port()` and `fake.token()`, or with the file that `fake.link(folder)` writes …
//! assert_eq!(fake.done(), ["tap Title", "type Buy milk", "tap Done"]);
//! assert_eq!(fake.phone().item("Title").value, "Buy milk");
//! ```
//!
//! By itself, a field that is touched takes the keyboard, an icon of the home screen opens its app, a switch changes, a button of a notice
//! takes it away, the keys of the keyboard write, and what is taller than its place moves with the finger. The rest is what the test says:
//! `when_touched` and the others like it, `later`, and `before_the_next_order` for what changes at the last moment.
//!
//! It uses nothing of the app, since two use it: the tests of the pieces, in `src/phone`, and the ones of the whole app, in
//! `tests/phone.rs`.

// Each of the two leaves something without use.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The tests keep many made-up servers open at once: more files than the 256 that a Mac gives a process, or the 1024 of
/// many Linux. Without them, connections fail and some test waits for ever.
pub fn more_files() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: two calls of the system, with a structure of its own size.
        ONCE.call_once(|| unsafe {
            let mut limit: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < 8192 {
                limit.rlim_cur = limit.rlim_max.min(8192);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        });
    }
}

pub const HOME: &str = "com.apple.springboard";
pub const SETTINGS: &str = "com.apple.Preferences";
pub const SAFARI: &str = "com.apple.mobilesafari";
pub const NOTES: &str = "com.apple.mobilenotes";
pub const REMINDERS: &str = "com.apple.reminders";
pub const PASSWORDS: &str = "com.apple.Passwords";

/// The colour, as red, green and blue, of what is written in a password field and of the key that has just been touched for it. Nothing
/// else has it: a picture where it is seen has leaked a letter.
pub const SECRET: [u8; 3] = [255, 0, 255];

/// What the contract says.
const MOST_HEAD: usize = 16 * 1024;
const MOST_BODY: usize = 64 * 1024;
const MOST_CONNECTIONS: usize = 16;
const MOST_FINGERS: usize = 10;
const LONGEST_MS: f64 = 10_000.0;
const MOST_LETTERS: usize = 200;
const MOST_LINEAGE: usize = 12;
/// What the hand gives the system to answer a question.
const LONGEST_QUESTION_MS: f64 = 2_000.0;
/// For how long it asks again an app that says nothing of itself, as one that is leaving or has just been opened.
const INSISTS_MS: f64 = 1_000.0;
/// The parts of an element, as they come back in `on` and `into`. The last ones are true or false.
const PARTS: [&str; 9] = ["id", "role", "label", "frame", "enabled", "selected", "secure", "lines", "search"];
const NAMED_KEYS: [&str; 10] = ["return", "tab", "space", "backspace", "delete", "escape", "left", "right", "up", "down"];
const MODIFIERS: [&str; 4] = ["cmd", "shift", "option", "control"];
/// With another key held, iOS does nothing with these.
const ERASERS: [&str; 2] = ["backspace", "delete"];
/// The roles of what can be touched.
const CONTROLS: [&str; 10] =
    ["Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ListItem", "Edit", "ComboBox", "Slider"];

/// How iOS tells one gesture from another: a finger that strays more than this moves, and one that waits this long holds.
const STRAYS: f64 = 10.0;
const HOLDS_MS: f64 = 500.0;
/// What goes by between a tap and the next one of the same gesture: the least, as the contract says, and the most.
const TWICE_MS: std::ops::RangeInclusive<f64> = 40.0..=350.0;
/// What a finger goes before iOS knows that it moves a page: the page does not go that far.
const LOST: f64 = 12.0;
/// A finger that was faster than this the last time that it moved, in points each millisecond, leaves what it moved sliding. To be still
/// before it goes up does not change that: iOS hears nothing of a finger that is still.
const STOPS: f64 = 0.1;
/// A button that does not move with the finger is still pressed if that goes up this close to it.
const SLIPS: f64 = 70.0;

/// How high the line at the bottom of the screen is.
const LINE: f64 = 8.0;

const KEYBOARD: &str = "keyboard";
/// How far out of the keyboard the letter of a key of its first row comes, and how much of what is around a field is covered with it.
const KEY_POPS: f64 = 80.0;
const FIELD_EDGE: f64 = 4.0;
/// Where the bar of a screen that slides can be. They are few, so that each picture is drawn once: that is what takes the longest, and on a
/// busy computer the last ones would come when nobody waits for them any more.
const BAR_PLACES: usize = 5;
const KEPT_PICTURES: usize = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn ms(time: f64) -> Duration {
    Duration::from_secs_f64(time.max(0.0) / 1000.0)
}

fn sleep(time: f64) {
    if time > 0.0 {
        std::thread::sleep(ms(time));
    }
}

// MARK: What is on the screen

/// Something on the screen. Rectangles are `[x, y, w, h]`, in points of the screen as it is turned.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// It gets one when it is put on the screen, and another one when it is drawn again.
    pub id: String,
    /// The id of what it is in.
    pub parent: Option<String>,
    pub role: String,
    pub label: String,
    pub frame: [f64; 4],
    pub is_enabled: bool,
    pub is_selected: bool,
    pub is_secure: bool,
    /// Return writes another line in it.
    pub takes_lines: bool,
    /// It is a field to search in: Return searches.
    pub is_search: bool,
    /// What is written in it.
    pub value: String,
    /// How tall what it has inside is. If it is taller than its place, a finger moves it.
    pub inside: f64,
    /// How much of what it has inside is over its top edge.
    pub offset: f64,
}

impl Item {
    pub fn new(role: &str, label: &str, frame: [f64; 4]) -> Item {
        Item {
            id: String::new(),
            parent: None,
            role: role.into(),
            label: label.into(),
            frame,
            is_enabled: true,
            is_selected: false,
            is_secure: false,
            takes_lines: false,
            is_search: false,
            value: String::new(),
            inside: 0.0,
            offset: 0.0,
        }
    }

    pub fn button(label: &str, frame: [f64; 4]) -> Item {
        Item::new("Button", label, frame)
    }

    pub fn text(label: &str, frame: [f64; 4]) -> Item {
        Item::new("Text", label, frame)
    }

    pub fn field(label: &str, frame: [f64; 4]) -> Item {
        Item::new("Edit", label, frame)
    }

    pub fn password(label: &str, frame: [f64; 4]) -> Item {
        Item { is_secure: true, ..Item::field(label, frame) }
    }

    pub fn search(label: &str, frame: [f64; 4]) -> Item {
        Item { is_search: true, ..Item::field(label, frame) }
    }

    /// Something that scrolls, with this much inside.
    pub fn list(label: &str, frame: [f64; 4], inside: f64) -> Item {
        Item { inside, ..Item::new("List", label, frame) }
    }

    /// In this other one, by its label or its id, which has to be on the screen before.
    pub fn within(self, parent: &str) -> Item {
        Item { parent: Some(parent.into()), ..self }
    }

    pub fn with(self, value: &str) -> Item {
        Item { value: value.into(), ..self }
    }

    pub fn with_lines(self) -> Item {
        Item { takes_lines: true, ..self }
    }

    pub fn off(self) -> Item {
        Item { is_enabled: false, ..self }
    }

    fn is_called(&self, name: &str) -> bool {
        self.id == name || self.label == name
    }

    /// As the hand gives it, and as it comes back in `on` and in `into`.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id, "role": self.role, "label": self.label, "frame": self.frame, "enabled": self.is_enabled,
            "selected": self.is_selected, "secure": self.is_secure, "lines": self.takes_lines, "search": self.is_search,
        })
    }

    /// Whether it is the one that was given before: it is called the same, and has that id or is in that place, in the same app. The id is
    /// not enough, since a list that moves gives the one of a row that goes to another that comes; nor is it needed, since what is drawn
    /// again gets another.
    fn is_the(&self, given: &Value) -> bool {
        let place: Option<Vec<f64>> = given["frame"].as_array().map(|n| n.iter().filter_map(Value::as_f64).collect());
        let is_near = place.is_some_and(|p| p.len() == 4 && p.iter().zip(self.frame).all(|(then, now)| (then - now).abs() <= 2.0));
        let id = given["id"].as_str().unwrap_or_default();
        let has_its_id = id == self.id;
        let is_there = is_near && process(id) == process(&self.id);
        let label = given["label"].as_str().unwrap_or_default();
        // The name of a field goes away while what is written in it begins as it does.
        let has_lost_it = self.takes_text() && has_its_id && (label.is_empty() || self.label.is_empty());
        given["role"] == self.role.as_str() && (label == self.label || has_lost_it) && (has_its_id || is_there)
    }

    /// A finger does something to it by touching it.
    fn is_control(&self) -> bool {
        CONTROLS.contains(&self.role.as_str())
    }

    /// The finger does not go through it to what it is in.
    fn takes_the_finger(&self) -> bool {
        self.is_control() || self.role == "Key"
    }

    fn takes_text(&self) -> bool {
        self.role == "Edit" || self.role == "ComboBox"
    }

    /// Whether this point is before the end of what is written in it, with small letters.
    fn is_before_its_end(&self, [x, y]: [f64; 2]) -> bool {
        const LETTER: [f64; 2] = [8.0, 22.0];
        x - self.frame[0] < LETTER[0] * self.value.chars().count() as f64 && (!self.takes_lines || y - self.frame[1] < LETTER[1])
    }

    /// It takes with it the finger that goes down on it.
    fn moves(&self) -> bool {
        ["List", "Pane", "Document"].contains(&self.role.as_str())
    }

    /// A finger that goes down on it and up here presses it.
    fn is_pressed_from(&self, [x, y]: [f64; 2]) -> bool {
        let is_one = ["Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ComboBox"].contains(&self.role.as_str());
        let [left, top, w, h] = self.frame;
        is_one && has([left - SLIPS, top - SLIPS, w + 2.0 * SLIPS, h + 2.0 * SLIPS], x, y)
    }

    /// Touching it writes a letter, or takes one away: the keyboard, or a key of the ones that an app draws for a passcode.
    fn writes(&self) -> bool {
        let is_digit = self.label.len() == 1 && self.label.bytes().all(|b| b.is_ascii_digit());
        self.role == "Key" || self.role == "Keyboard" || (self.is_control() && is_digit)
    }
}

/// The part of an id that says the process of what has it.
fn process(id: &str) -> &str {
    id.split('.').next().unwrap_or_default()
}

fn overlap(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (w, h) = ((a[0] + a[2]).min(b[0] + b[2]) - x, (a[1] + a[3]).min(b[1] + b[3]) - y);
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

fn has(frame: [f64; 4], x: f64, y: f64) -> bool {
    x >= frame[0] && x < frame[0] + frame[2] && y >= frame[1] && y < frame[1] + frame[3]
}

/// Without capitals or accents.
fn plain(text: &str) -> String {
    const ACCENTS: [(&str, char); 7] =
        [("áàâäãå", 'a'), ("éèêë", 'e'), ("íìîï", 'i'), ("óòôöõ", 'o'), ("úùûü", 'u'), ("ñ", 'n'), ("ç", 'c')];
    let bare = |c: char| ACCENTS.iter().find(|(with, _)| with.contains(c)).map_or(c, |(_, without)| *without);
    text.to_lowercase().chars().map(bare).collect()
}

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub name: String,
    pub pid: u32,
    /// It is among those that a person can open. One that is not can be opened too, by its identifier.
    pub is_listed: bool,
    /// What it shows, or will show when it comes to the front. What is in another one comes after it, and the last one is over the rest.
    pub items: Vec<Item>,
}

/// What a finger, or Return, does to something.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Deed {
    Touched,
    TouchedTwice,
    Held,
    /// It was held, and let go somewhere else.
    Dropped,
    Swiped,
    Written,
    Returned,
}

type Reaction = Arc<dyn Fn(&mut Phone, [f64; 2]) + Send + Sync>;

/// The phone, as it is now.
pub struct Phone {
    /// Upright, in points.
    pub size: [f64; 2],
    /// Pixels in each point. A real one has 3. Here there is 1, because a test draws and reads nine times fewer in the time it has.
    pub scale: f64,
    /// As `UIInterfaceOrientation`. With `turn_to`, what is on the screen is laid out again.
    pub turn: u8,
    pub is_locked: bool,
    pub apps: Vec<App>,
    /// What the system shows over the app in front: a notice.
    pub over: Vec<Item>,
    /// There is a line at the bottom of its screen, as in all that have no button there: a finger that goes along it brings the app of before.
    pub has_line: bool,
    /// The processes that it was asked not to stop when they are not in front.
    pub kept_awake: Vec<u32>,
    /// iOS does not want to keep any.
    pub keeps_none: bool,
    /// The apps switcher is open. It shows pages of any of them: here, what there is of the app in front.
    pub is_switching: bool,
    /// The id of what has the keyboard.
    pub focus: Option<String>,
    focused_at: Instant,
    /// Where the keyboard comes up when something takes it. None: it does not, as with one that is plugged in.
    pub keyboard: Option<[f64; 4]>,
    /// It only has digits, as the one of a field for a phone number.
    pub only_digits: bool,
    /// From when a gesture ends until the app takes it. In a real one, some 80.
    pub lands_ms: f64,
    /// From when a gesture ends until the phone says that it is done. In a real one, 235.
    pub confirms_ms: f64,
    /// How long it takes to say no to what a test tells it to refuse.
    pub refuses_after_ms: f64,
    /// How long it takes to write each letter. In a real one, 2.
    pub letter_ms: f64,
    /// How much more the first key of metal that an app gets takes: one with another held, an arrow, `escape` or `delete`. In a real one,
    /// 1,300.
    pub wakes_ms: f64,
    /// For how long the keyboard of the screen goes away with each of them. In a real one it can be a second.
    pub hides_ms: f64,
    /// How long an app that is opened takes to be in front, and the home screen.
    pub opens_ms: f64,
    /// How long two apps are seen while one gives its place to the other: before the change it says that the one that comes is seen too, and
    /// after it, the one that leaves. In a real one, less than a second in all.
    pub swaps_ms: f64,
    /// From when its side button is pressed until it says that it is locked. In a real one, 1,500.
    pub locks_ms: f64,
    /// How long the answer to a question is on its way.
    pub answers_ms: f64,
    /// How long the phone takes to take a picture, of what there is when it is asked for. While an app opens, it can be busy. With more
    /// than what a question can take, there is a 504 by then.
    pub pictures_ms: f64,
    /// How long a password has to have the keyboard before there is a picture: the page goes up with it, and meanwhile the phone says where it
    /// is going to be. In a real one, from 700 to 1,200.
    pub secrets_ms: f64,
    /// How long who has not shown the token can stay, from when it comes. In a real one it is this.
    pub strangers_ms: f64,
    /// The questions that the system leaves without an answer, by their path: for them there is a 504.
    pub unanswered: Vec<&'static str>,
    /// The ones that it fails, with a 500 if they still do after asking again for a second: all that are about the screen, for as long as
    /// an app that starts says nothing of itself.
    pub failing: Vec<&'static str>,
    /// The identifier of the app in front, whatever the system shows over it.
    front: String,
    /// The one that was there before it. The home screen is not one.
    before: Option<String>,
    /// The other one that is seen while it takes its place, or loses it, and until when.
    beside: Option<(String, Instant)>,
    is_all_selected: bool,
    /// What was touched last on the keyboard: it is seen for a moment.
    last_key: Option<String>,
    /// The processes of the apps that have already had a key of metal.
    awake: Vec<u32>,
    /// Until when the keyboard of the screen is not there, though something has it.
    hidden_until: Option<Instant>,
    slides_until: Option<Instant>,
    /// Where the bar that crosses it while it slides was in the last picture.
    bar_at: usize,
    later: Vec<(Instant, Box<dyn FnOnce(&mut Phone) + Send>)>,
    reactions: Vec<(Deed, String, Reaction)>,
    refusals: VecDeque<(u16, String)>,
    surprises: VecDeque<Box<dyn FnOnce(&mut Phone) + Send>>,
    /// The page that a link leads to, and how long after the app is in front it is there.
    leads: Option<(f64, Vec<Item>)>,
    made: u64,
}

impl Phone {
    /// Some apps, and the home screen in front.
    fn new() -> Phone {
        let mut phone = Phone {
            size: [402.0, 874.0],
            scale: 1.0,
            turn: 1,
            is_locked: false,
            apps: vec![App { id: HOME.into(), name: "Home Screen".into(), pid: 41, is_listed: false, items: Vec::new() }],
            over: Vec::new(),
            has_line: true,
            kept_awake: Vec::new(),
            keeps_none: false,
            is_switching: false,
            focus: None,
            focused_at: Instant::now(),
            keyboard: Some([0.0, 568.0, 402.0, 306.0]),
            only_digits: false,
            lands_ms: 2.0,
            confirms_ms: 10.0,
            refuses_after_ms: 0.0,
            letter_ms: 0.0,
            wakes_ms: 0.0,
            hides_ms: 0.0,
            opens_ms: 10.0,
            swaps_ms: 0.0,
            locks_ms: 10.0,
            answers_ms: 0.0,
            pictures_ms: 0.0,
            secrets_ms: 0.0,
            strangers_ms: 10_000.0,
            unanswered: Vec::new(),
            failing: Vec::new(),
            front: HOME.into(),
            before: None,
            beside: None,
            is_all_selected: false,
            last_key: None,
            awake: Vec::new(),
            hidden_until: None,
            slides_until: None,
            bar_at: 0,
            later: Vec::new(),
            reactions: Vec::new(),
            refusals: VecDeque::new(),
            surprises: VecDeque::new(),
            leads: None,
            made: 0,
        };
        for (id, name) in [(SETTINGS, "Settings"), (SAFARI, "Safari"), (NOTES, "Notes"), (REMINDERS, "Reminders"), (PASSWORDS, "Passwords")] {
            phone.install(id, name);
        }
        phone
    }

    /// The times of a real one.
    pub fn slow_as_a_real_one(&mut self) {
        (self.lands_ms, self.confirms_ms, self.letter_ms) = (80.0, 235.0, 2.0);
        (self.wakes_ms, self.hides_ms) = (1_300.0, 1_000.0);
        (self.opens_ms, self.swaps_ms, self.locks_ms) = (300.0, 300.0, 1_500.0);
        (self.pictures_ms, self.secrets_ms) = (50.0, 700.0);
    }

    /// One more app, with its icon in the home screen. It shows its name until it is told something else.
    pub fn install(&mut self, id: &str, name: &str) {
        let n = self.apps.len() - 1;
        let place = [27.0 + 94.0 * (n % 4) as f64, 90.0 + 100.0 * (n / 4) as f64, 66.0, 84.0];
        let icon = self.with_id(Item::button(name, place), self.apps[0].pid);
        self.apps[0].items.push(icon);
        let pid = 900 + n as u32;
        let title = self.with_id(Item::text(name, [16.0, 70.0, 370.0, 40.0]), pid);
        self.apps.push(App { id: id.into(), name: name.into(), pid, is_listed: true, items: vec![title] });
    }

    /// One more app, that is in no list and has no icon: a real iPhone does not tell all that it has.
    pub fn install_untold(&mut self, id: &str, name: &str) {
        self.install(id, name);
        self.apps[0].items.pop();
        self.apps.iter_mut().filter(|a| a.id == id).for_each(|a| a.is_listed = false);
    }

    /// `pid`: the process that it is of, which goes first. Two apps can have something at the same address.
    fn with_id(&mut self, item: Item, pid: u32) -> Item {
        self.made += 1;
        if item.id.is_empty() { Item { id: format!("{pid}.4389091072.{}", self.made), ..item } } else { item }
    }

    /// The app in front, whatever the system shows over it.
    pub fn app(&self) -> &App {
        self.apps.iter().find(|a| a.id == self.front).expect("the app in front is one of the installed ones")
    }

    fn app_mut(&mut self) -> &mut App {
        self.apps.iter_mut().find(|a| a.id == self.front).expect("the app in front is one of the installed ones")
    }

    /// The app in front, or the system: the one that has a notice up, the one of the apps switcher and the one of the lock screen.
    fn told(&self) -> &App {
        if self.is_locked || self.is_switching || !self.over.is_empty() { &self.apps[0] } else { self.app() }
    }

    /// The one that is seen besides the one in front, behind what is of the system or while one gives its place to the other: its
    /// identifier, its name and its process. The home screen is none.
    fn under(&self) -> Option<(&str, &str, u32)> {
        let beside = || self.beside.as_ref().filter(|(_, until)| self.front != HOME && *until > Instant::now()).map(|(id, _)| id);
        let id = match () {
            () if self.is_locked => None,
            () if self.is_switching => return Some(("*", "", 0)),
            () if self.over.is_empty() => beside(),
            () => Some(&self.front),
        };
        self.apps.iter().find(|a| a.id != HOME && Some(&a.id) == id).map(|a| (a.id.as_str(), a.name.as_str(), a.pid))
    }

    /// What the app in front shows from now on, in the place of what it showed.
    pub fn show(&mut self, items: Vec<Item>) {
        self.app_mut().items.clear();
        for item in items {
            self.put(item);
        }
    }

    /// One thing more on the screen, over the rest. Gives its id.
    pub fn put(&mut self, item: Item) -> String {
        let parent = item.parent.as_ref().map(|name| self.item(name).id.clone());
        let item = self.with_id(Item { parent, ..item }, self.app().pid);
        let id = item.id.clone();
        self.app_mut().items.push(item);
        id
    }

    pub fn remove(&mut self, name: &str) {
        let id = self.item(name).id.clone();
        self.app_mut().items.retain(|i| i.id != id && i.parent.as_ref() != Some(&id));
    }

    /// Another one in the place of this one, which is no more. The keyboard goes with the one that leaves.
    pub fn replace(&mut self, name: &str, item: Item) {
        let old = self.item(name).id.clone();
        let item = self.with_id(item, self.app().pid);
        let items = &mut self.app_mut().items;
        items.iter_mut().filter(|i| i.parent.as_ref() == Some(&old)).for_each(|i| i.parent = Some(item.id.clone()));
        let at = items.iter().position(|i| i.id == old).expect("it is of the app in front");
        items[at] = Item { parent: items[at].parent.clone(), ..item };
    }

    /// The same one, drawn again: only its id is another.
    pub fn redraw(&mut self, name: &str) {
        let again = Item { id: String::new(), ..self.item(name).clone() };
        let had_keyboard = self.focus == Some(self.item(name).id.clone());
        let place = self.app().items.iter().position(|i| i.is_called(name));
        self.replace(name, again);
        if had_keyboard {
            self.focus = place.map(|at| self.app().items[at].id.clone());
        }
    }

    /// What is on the screen with this label or this id.
    pub fn find(&self, name: &str) -> Option<&Item> {
        let mut all = self.app().items.iter().chain(&self.over);
        all.clone().find(|i| i.id == name).or_else(|| all.find(|i| i.label == name))
    }

    pub fn item(&self, name: &str) -> &Item {
        self.find(name).unwrap_or_else(|| panic!("«{name}» is not on the screen of the made-up phone"))
    }

    pub fn item_mut(&mut self, name: &str) -> &mut Item {
        let id = self.item(name).id.clone();
        let front = self.apps.iter().position(|a| a.id == self.front).expect("the app in front is one of the installed ones");
        self.apps[front].items.iter_mut().chain(&mut self.over).find(|i| i.id == id).expect("it was just there")
    }

    pub fn keyboard_to(&mut self, name: &str) {
        let before = self.focus.replace(self.item(name).id.clone());
        if self.focus != before {
            self.focused_at = Instant::now();
        }
        self.is_all_selected = false;
        self.last_key = None;
    }

    /// Nothing has the keyboard any more.
    pub fn hide_keyboard(&mut self) {
        (self.focus, self.is_all_selected, self.last_key) = (None, false, None);
    }

    /// The app with this identifier comes to the front, as it was.
    pub fn open(&mut self, id: &str) {
        assert!(self.apps.iter().any(|a| a.id == id), "{id} is not installed in the made-up phone");
        if self.front != id {
            self.hide_keyboard();
            let leaves = std::mem::replace(&mut self.front, id.into());
            if leaves != HOME {
                self.before = Some(leaves.clone());
            }
            self.beside = Some((leaves, Instant::now() + ms(self.swaps_ms)));
        }
        // The home screen is always upright.
        if id == HOME {
            self.turn_to(1);
        }
    }

    /// The system puts this over the app, whatever it is doing. Touching any of the buttons takes it away.
    pub fn notice(&mut self, text: &str, buttons: &[&str]) {
        let [w, h] = self.turned();
        let tall = 80.0 + 50.0 * buttons.len() as f64;
        let place = [w / 2.0 - 135.0, h / 2.0 - tall / 2.0, 270.0, tall];
        let system = self.apps[0].pid;
        let whole = self.with_id(Item::new("Group", text, place), system);
        let said = Item::text(text, [place[0] + 16.0, place[1] + 16.0, 238.0, 48.0]).within(&whole.id);
        let mut over = vec![self.with_id(said, system)];
        for (n, button) in buttons.iter().enumerate() {
            let place = [place[0], place[1] + 80.0 + 50.0 * n as f64, 270.0, 50.0];
            over.push(self.with_id(Item::button(button, place).within(&whole.id), system));
        }
        over.insert(0, whole);
        self.over = over;
    }

    pub fn dismiss(&mut self) {
        self.over.clear();
    }

    /// Turns it, and what is on the screen is laid out again: each thing keeps its part of the width and of the height.
    pub fn turn_to(&mut self, turn: u8) {
        let before = self.turned();
        self.turn = turn;
        let after = self.turned();
        let (x, y) = (after[0] / before[0], after[1] / before[1]);
        let again = |frame: &mut [f64; 4]| *frame = [frame[0] * x, frame[1] * y, frame[2] * x, frame[3] * y];
        self.apps.iter_mut().flat_map(|a| &mut a.items).chain(&mut self.over).for_each(|i| again(&mut i.frame));
        if let Some(keyboard) = &mut self.keyboard {
            again(keyboard);
        }
    }

    /// The person presses its side button.
    pub fn press_side_button(&mut self) {
        self.later(self.locks_ms, |phone| phone.is_locked = !phone.is_locked);
    }

    /// The size of the screen as it is turned.
    pub fn turned(&self) -> [f64; 2] {
        if self.turn > 2 { [self.size[1], self.size[0]] } else { self.size }
    }

    /// The app in front has just started: for this long, the system fails whatever is asked about the screen.
    pub fn start_for(&mut self, for_ms: f64) {
        self.failing = vec!["/v1/state", "/v1/screen", "/v1/at", "/v1/controls"];
        self.later(for_ms, |phone| phone.failing.clear());
    }

    /// Something that happens by itself, after this long.
    pub fn later(&mut self, after_ms: f64, happens: impl FnOnce(&mut Phone) + Send + 'static) {
        self.later.push((Instant::now() + ms(after_ms), Box::new(happens)));
    }

    /// Something that happens at the last moment: when the finger is about to go down for the next order, and before it is seen what is
    /// under it. For two orders, it is said twice.
    pub fn before_the_next_order(&mut self, happens: impl FnOnce(&mut Phone) + Send + 'static) {
        self.surprises.push_back(Box::new(happens));
    }

    /// The app that is opened with a link shows this, so long after it is in front. Until then, what it had.
    pub fn leads_to(&mut self, after_ms: f64, items: Vec<Item>) {
        self.leads = Some((after_ms, items));
    }

    /// The screen moves for this long, and no two pictures of it that come one after another are the same.
    pub fn slide(&mut self, for_ms: f64) {
        self.slides_until = Some(Instant::now() + ms(for_ms));
    }

    /// The next order is refused with this status, as if the system had not wanted it.
    pub fn refuse_next(&mut self, status: u16, code: &str) {
        self.refusals.push_back((status, code.into()));
    }

    /// When this is touched, by its label or its id, this happens in the place of what would happen by itself.
    pub fn when_touched(&mut self, name: &str, happens: impl Fn(&mut Phone) + Send + Sync + 'static) {
        self.when(Deed::Touched, name, move |phone, _| happens(phone));
    }

    pub fn when_touched_twice(&mut self, name: &str, happens: impl Fn(&mut Phone) + Send + Sync + 'static) {
        self.when(Deed::TouchedTwice, name, move |phone, _| happens(phone));
    }

    pub fn when_held(&mut self, name: &str, happens: impl Fn(&mut Phone) + Send + Sync + 'static) {
        self.when(Deed::Held, name, move |phone, _| happens(phone));
    }

    /// When this is held and let go somewhere else: where.
    pub fn when_dropped(&mut self, name: &str, happens: impl Fn(&mut Phone, [f64; 2]) + Send + Sync + 'static) {
        self.when(Deed::Dropped, name, happens);
    }

    /// When a finger passes over this, in the place of moving what scrolls: where it went up.
    pub fn when_swiped(&mut self, name: &str, happens: impl Fn(&mut Phone, [f64; 2]) + Send + Sync + 'static) {
        self.when(Deed::Swiped, name, happens);
    }

    /// Each time that something has been written in this field.
    pub fn when_written(&mut self, name: &str, happens: impl Fn(&mut Phone) + Send + Sync + 'static) {
        self.when(Deed::Written, name, move |phone, _| happens(phone));
    }

    /// When Return is pressed in this field, which takes one line.
    pub fn when_returned(&mut self, name: &str, happens: impl Fn(&mut Phone) + Send + Sync + 'static) {
        self.when(Deed::Returned, name, move |phone, _| happens(phone));
    }

    fn when(&mut self, deed: Deed, name: &str, happens: impl Fn(&mut Phone, [f64; 2]) + Send + Sync + 'static) {
        self.reactions.retain(|(d, n, _)| (*d, n.as_str()) != (deed, name));
        self.reactions.push((deed, name.into(), Arc::new(happens)));
    }

    /// What had to have happened by now.
    fn catch_up(&mut self) {
        loop {
            let now = Instant::now();
            let due = self.later.iter().enumerate().filter(|(_, (at, _))| *at <= now).min_by_key(|(_, (at, _))| *at).map(|(n, _)| n);
            let Some(n) = due else { return };
            let (_, happens) = self.later.remove(n);
            happens(self);
        }
    }

    // MARK: What it is asked

    /// What has the keyboard, for whoever is in front.
    pub fn focused(&self) -> Option<&Item> {
        let id = self.focus.as_ref().filter(|_| !self.is_locked && self.over.is_empty())?;
        self.app().items.iter().find(|i| i.id == *id)
    }

    fn is_secure(&self) -> bool {
        self.focused().is_some_and(|i| i.is_secure)
    }

    /// The keyboard on the screen, with its keys.
    fn keys(&self) -> Vec<Item> {
        const LETTERS: [&[&str]; 5] = [
            &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
            &["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
            &["a", "s", "d", "f", "g", "h", "j", "k", "l"],
            &["z", "x", "c", "v", "b", "n", "m"],
            &["delete", "space", "return"],
        ];
        const DIGITS: [&[&str]; 4] = [&["1", "2", "3"], &["4", "5", "6"], &["7", "8", "9"], &["0", "delete"]];
        let rows: &[&[&str]] = if self.only_digits { &DIGITS } else { &LETTERS };
        let Some(at) = self.keyboard_now() else { return Vec::new() };
        let mut all = vec![Item { id: KEYBOARD.into(), ..Item::new("Keyboard", "", at) }];
        let high = at[3] / rows.len() as f64;
        for (row, names) in rows.iter().enumerate() {
            let wide = at[2] / names.len() as f64;
            for (n, name) in names.iter().enumerate() {
                let place = [at[0] + wide * n as f64, at[1] + high * row as f64, wide, high];
                all.push(Item { id: format!("key {name}"), parent: Some(KEYBOARD.into()), ..Item::new("Key", name, place) });
            }
        }
        all
    }

    /// What there is for a finger, the last one over the rest. With a notice of the system, nothing else.
    fn within_reach(&self) -> Vec<Item> {
        named(if !self.over.is_empty() { self.over.clone() } else { [self.app().items.clone(), self.keys()].concat() })
    }

    /// The part of it that is seen: what scrolls cuts what is in it.
    fn seen(&self, item: &Item, all: &[Item]) -> Option<[f64; 4]> {
        let [w, h] = self.turned();
        let mut seen = overlap(item.frame, [0.0, 0.0, w, h])?;
        for around in lineage(item, all).iter().skip(1).filter(|i| i.inside > 0.0) {
            seen = overlap(seen, around.frame)?;
        }
        Some(seen)
    }

    /// What a finger there would reach, and what that is in, from the inside out.
    pub fn at(&self, x: f64, y: f64) -> Vec<Item> {
        self.reached(&self.within_reach(), x, y)
    }

    fn reached(&self, all: &[Item], x: f64, y: f64) -> Vec<Item> {
        let front = all.iter().rev().find(|i| self.seen(i, all).is_some_and(|seen| has(seen, x, y)));
        let mut found = front.map(|i| lineage(i, all)).unwrap_or_default();
        // What is inside a field, and cannot be touched, is what is written in it.
        let field = found.iter().position(Item::takes_text).filter(|at| !found[..*at].iter().any(Item::is_control));
        found.drain(..field.unwrap_or(0));
        // What only holds others and has no name tells nothing, unless it is what is touched.
        let first = found.first().map(|i| i.id.clone());
        found.retain(|i| i.role != "Group" || !i.label.is_empty() || Some(&i.id) == first.as_ref());
        found.truncate(MOST_LINEAGE);
        found
    }

    /// What has this in its name and is what a touch in the middle of its place is for. `with_hidden`: also what no finger reaches now.
    fn controls(&self, name: &str, with_hidden: bool) -> Vec<Item> {
        let (all, name) = (self.within_reach(), plain(name));
        let is_wanted = |i: &&Item| i.is_control() && plain(&i.label).contains(&name);
        let is_reached = |i: &Item| {
            let [x, y, w, h] = i.frame;
            self.reached(&all, x + w / 2.0, y + h / 2.0).iter().find(|there| there.is_control()).is_some_and(|there| there.id == i.id)
        };
        all.iter().filter(is_wanted).filter(|i| is_reached(i) || (with_hidden && is_made(i, &all))).cloned().collect()
    }

    fn state(&self) -> Value {
        let app = self.told();
        json!({
            "app": {"id": app.id, "name": app.name, "pid": app.pid}, "size": self.turned(), "scale": self.scale, "turn": self.turn,
            "under": self.under().map(|(id, name, pid)| json!({"id": id, "name": name, "pid": pid})),
            "locked": self.is_locked, "focus": self.focused().map(Item::json),
        })
    }

    // MARK: What it is told to do

    /// Why this cannot be done now, if it cannot. It is seen at the last moment.
    fn objection(&mut self, what: &What) -> Option<Answer> {
        if self.is_locked {
            return Some(locked());
        }
        let secure = || Some(refusal(403, "secure_field", "the keyboard is in a password field"));
        let moved = |message| Some(refusal(409, "moved", message));
        match what {
            What::Touch { fingers, on } => {
                let [w, h] = self.turned();
                if fingers.iter().flatten().any(|[x, y, _]| !has([0.0, 0.0, w, h], *x, *y)) {
                    return moved("there is no such point on the screen as it is now");
                }
                if self.is_secure() && fingers.iter().any(|f| self.at(f[0][0], f[0][1]).iter().any(Item::writes)) {
                    return secure();
                }
                let there = self.at(fingers[0][0][0], fingers[0][0][1]);
                // Where what is expected is, from the inside out. If there was nothing, it is after all that there is.
                let expected = match on {
                    None => Some(0),
                    Some(Value::Null) => Some(there.len()),
                    Some(on) => there.iter().position(|i| i.is_the(on)),
                };
                let is_reached = expected.is_some_and(|n| !there[..n].iter().any(Item::takes_the_finger));
                if is_reached { None } else { moved("something else is there") }
            }
            What::Type { into, .. } | What::Key { into, .. } => match self.focused() {
                Some(field) if field.is_secure => secure(),
                Some(field) if into.as_ref().is_some_and(|into| !field.is_the(into)) => moved("something else has the keyboard"),
                Some(field) if what.selects_all() && !self.hears_it(field) => Some(refusal(422, "not_selected", "it could not be selected")),
                // A key that is for nobody is pressed all the same.
                None if into.is_some() || matches!(what, What::Type { .. }) => moved("nothing has the keyboard"),
                _ => None,
            },
            What::Open(id, _) if self.apps.iter().all(|a| a.id != *id) => Some(refusal(404, "no_app", "there is no app with that id")),
            _ => None,
        }
    }

    /// Whether `cmd+a` selects what is written in it, when the hand insists. In a page a real one does sometimes; here, never.
    fn hears_it(&self, field: &Item) -> bool {
        field.value.is_empty() || !(self.only_digits || self.is_of_a_page(field))
    }

    fn is_of_a_page(&self, field: &Item) -> bool {
        process(&field.id) != self.app().pid.to_string()
    }

    /// Whether a finger goes along the line at the bottom, to the right: it is for the system, whatever there is under it.
    fn goes_along_the_line(&self, fingers: &[Vec<[f64; 3]>]) -> bool {
        let is_on_it = |[_, y, _]: &[f64; 3]| *y > self.turned()[1] - LINE;
        let [finger] = fingers else { return false };
        let ([from, _], [to, _]) = ends(finger);
        self.has_line && finger.iter().all(is_on_it) && to - from > 100.0
    }

    /// `reached`: what the first finger came down on, and what that is in.
    fn happen(&mut self, what: &What, reached: &[Item]) {
        match what {
            What::Touch { fingers, .. } if self.goes_along_the_line(fingers) => {
                if let Some(before) = self.before.clone() {
                    self.later(self.opens_ms, move |phone| phone.open(&before));
                }
            }
            What::Touch { fingers, .. } => {
                let (_, to) = ends(&fingers[0]);
                match gesture(fingers) {
                    Gesture::Tap => self.touched(reached, to),
                    // Whatever does nothing special with two takes them as one and one.
                    Gesture::Double if self.react(Deed::TouchedTwice, reached, to) => {}
                    Gesture::Double => (0..2).for_each(|_| self.touched(reached, to)),
                    // In a field, they select the paragraph that is there. After its last letter, only the last word: here, nothing.
                    Gesture::Triple => {
                        (0..3).for_each(|_| self.touched(reached, to));
                        let is_all = |field: &Item| !field.value.contains('\n') && field.is_before_its_end(to);
                        self.is_all_selected = self.focused().is_some_and(|field| is_all(field) && reached.iter().any(|i| i.id == field.id));
                    }
                    Gesture::Hold => _ = self.react(Deed::Held, reached, to),
                    Gesture::Drag => _ = self.react(Deed::Dropped, reached, to),
                    Gesture::Swipe if self.react(Deed::Swiped, reached, to) => {}
                    Gesture::Swipe => fingers.iter().enumerate().for_each(|(n, finger)| {
                        let ([x, y], end) = ends(finger);
                        // The ones that come after the first come down on what that one has brought.
                        let there = if n == 0 { reached.to_vec() } else { self.at(x, y) };
                        if there.iter().any(Item::moves) {
                            let up = y - end[1];
                            self.swiped(&there, up - up.clamp(-LOST, LOST), !stops(finger));
                        } else if there.iter().any(|i| i.is_pressed_from(end)) {
                            self.touched(&there, end);
                        }
                    }),
                    Gesture::Other => {}
                }
            }
            What::Type { text, .. } => {
                let field = self.focused().cloned();
                self.write(text);
                field.into_iter().for_each(|field| _ = self.react(Deed::Written, &[field], [0.0, 0.0]));
            }
            What::Key { key, modifiers, .. } => {
                if what.is_of_metal() {
                    // A field of a page loses most of them, and then nothing is seen.
                    if self.focused().is_some_and(|field| self.is_of_a_page(field)) {
                        return;
                    }
                    self.hidden_until = Some(Instant::now() + ms(self.hides_ms));
                }
                self.press(key, modifiers.iter().any(|m| m == "cmd"));
            }
            What::Home => self.later(self.opens_ms, |phone| phone.open(HOME)),
            What::Open(id, link) => {
                if let Some((after, page)) = self.leads.clone().filter(|_| link.is_some()) {
                    self.later(self.opens_ms + after, move |phone| phone.show(page));
                }
                let (id, coming) = (id.clone(), id.clone());
                self.later(self.opens_ms - self.swaps_ms, move |phone| phone.beside = Some((coming, Instant::now() + ms(phone.swaps_ms))));
                self.later(self.opens_ms, move |phone| phone.open(&id));
            }
        }
    }

    /// What the test said that happens. The innermost one that has something to do does it, as on a real one, and one that is off
    /// does nothing. True if there is nothing else to do.
    fn react(&mut self, deed: Deed, reached: &[Item], at: [f64; 2]) -> bool {
        for item in reached {
            if !item.is_enabled {
                return true;
            }
            let found = self.reactions.iter().find(|(d, name, _)| *d == deed && item.is_called(name)).map(|(.., happens)| happens.clone());
            if let Some(happens) = found {
                happens(self, at);
                return true;
            }
        }
        false
    }

    fn touched(&mut self, reached: &[Item], at: [f64; 2]) {
        if self.react(Deed::Touched, reached, at) {
            return;
        }
        for item in reached {
            match item.role.as_str() {
                // The one on the screen that is called so is the one that erases what is before.
                "Key" => return self.press(if item.label == "delete" { "backspace" } else { &item.label }, false),
                "Button" if self.over.iter().any(|i| i.id == item.id) => return self.dismiss(),
                "Button" if self.front == HOME => {
                    let id = self.apps.iter().find(|a| a.name == item.label).map(|a| a.id.clone());
                    return id.into_iter().for_each(|id| self.open(&id));
                }
                "Edit" | "ComboBox" => return self.keyboard_to(&item.id),
                "CheckBox" => {
                    if let Some(now) = self.app_mut().items.iter_mut().find(|i| i.id == item.id) {
                        now.is_selected = !now.is_selected;
                    }
                    return;
                }
                _ => {}
            }
        }
    }

    /// The page went up this much with the finger. One that does not stop before it lifts leaves it going on by itself.
    fn swiped(&mut self, reached: &[Item], up: f64, is_flung: bool) {
        let Some(list) = reached.iter().find(|i| i.inside > i.frame[3]).map(|i| i.id.clone()) else { return };
        self.scroll(&list, up);
        if is_flung {
            self.slide(300.0);
            self.later(300.0, move |phone| phone.scroll(&list, up / 2.0));
        }
    }

    /// What this has inside goes up this much, or as far as it can. As in the lists of iOS, the rows that come are the ones that go, with
    /// other things in them: they have their ids.
    pub fn scroll(&mut self, name: &str, up: f64) {
        let Some(list) = self.find(name).cloned() else { return };
        let is_seen = |row: &Item| overlap(row.frame, list.frame).is_some();
        let before: Vec<bool> = self.app().items.iter().map(is_seen).collect();
        self.move_inside(&list, up);
        let rows = self.app().items.iter().zip(before).filter(|(row, _)| row.parent.as_ref() == Some(&list.id));
        let (mut went, mut came) = (Vec::new(), Vec::new());
        for (row, was_seen) in rows {
            match (was_seen, is_seen(row)) {
                (true, false) => went.push(row.id.clone()),
                (false, true) => came.push(row.id.clone()),
                _ => {}
            }
        }
        for (one, other) in went.iter().zip(&came) {
            let swap = |id: &mut String| if id == one { id.clone_from(other) } else if id == other { id.clone_from(one) };
            self.app_mut().items.iter_mut().for_each(|i| { swap(&mut i.id); i.parent.iter_mut().for_each(swap) });
            self.focus.iter_mut().for_each(swap);
        }
    }

    fn move_inside(&mut self, list: &Item, up: f64) {
        let to = (list.offset + up).clamp(0.0, (list.inside - list.frame[3]).max(0.0));
        let items = &mut self.app_mut().items;
        let inside: Vec<bool> = items.iter().map(|i| i.id != list.id && lineage(i, items).iter().any(|a| a.id == list.id)).collect();
        for (item, is_inside) in items.iter_mut().zip(inside) {
            if is_inside {
                item.frame[1] -= to - list.offset;
            } else if item.id == list.id {
                item.offset = to;
            }
        }
    }

    fn press(&mut self, key: &str, with_cmd: bool) {
        match key {
            "a" if with_cmd => self.is_all_selected = true,
            _ if with_cmd => {}
            "return" => self.write("\n"),
            "tab" => self.write("\t"),
            "space" => self.write(" "),
            "backspace" | "delete" => {
                let is_all = std::mem::take(&mut self.is_all_selected);
                if let Some(field) = self.field() {
                    // What is written is always before the cursor, and `delete` erases what is after it.
                    if is_all { field.value.clear() } else if key == "backspace" { _ = field.value.pop() }
                }
            }
            _ if key.chars().count() == 1 => self.write(key),
            _ => self.is_all_selected = false,
        }
        self.last_key = Some(key.into());
    }

    /// What has the keyboard, to write in it.
    fn field(&mut self) -> Option<&mut Item> {
        let id = self.focused()?.id.clone();
        self.app_mut().items.iter_mut().find(|i| i.id == id)
    }

    /// Each letter goes to what has the keyboard at that moment: Return can take it somewhere else.
    fn write(&mut self, text: &str) {
        for c in text.chars() {
            let is_all = std::mem::take(&mut self.is_all_selected);
            let Some(field) = self.field() else { return };
            if !field.takes_lines && (c == '\n' || c == '\t') {
                let field = field.clone();
                if c == '\t' { self.pass_to_next_field() } else { _ = self.react(Deed::Returned, &[field], [0.0, 0.0]) }
                continue;
            }
            if is_all {
                field.value.clear();
            }
            field.value.push(c);
        }
    }

    /// As the tab does in a page.
    fn pass_to_next_field(&mut self) {
        let items = &self.app().items;
        let after = items.iter().position(|i| Some(&i.id) == self.focus.as_ref()).map_or(0, |at| at + 1);
        let next = items[after..].iter().find(|i| i.takes_text() && i.is_enabled).map(|i| i.id.clone());
        next.into_iter().for_each(|id| self.keyboard_to(&id));
    }

    /// What is done of this before looking again at what has the keyboard, and what is left for after: a Return or a tab can take it
    /// somewhere else.
    fn cut(&self, what: &What) -> (What, Option<What>) {
        let What::Type { text, into } = what else { return (what.clone(), None) };
        let takes_lines = self.focused().is_some_and(|field| field.takes_lines);
        let end = text.find(|c| c == '\t' || (c == '\n' && !takes_lines)).map_or(text.len(), |at| at + 1);
        let (now, after) = text.split_at(end);
        let after = (!after.is_empty()).then(|| What::Type { text: after.into(), into: None });
        (What::Type { text: now.into(), into: into.clone() }, after)
    }

    /// What this order does, in words, for the tests to read.
    fn words(&self, what: &What) -> String {
        match what {
            What::Touch { fingers, .. } if self.goes_along_the_line(fingers) => "app of before".into(),
            What::Touch { fingers, .. } => {
                let [x, y, _] = fingers[0][0];
                let there = self.at(x, y);
                let name = there.iter().map(|i| i.label.as_str()).find(|l| !l.is_empty()).map(str::to_string);
                format!("{} {}", gesture(fingers).name(), name.unwrap_or_else(|| format!("{x},{y}")))
            }
            What::Type { text, .. } => format!("type {text}"),
            What::Key { key, modifiers, .. } => format!("key {}", modifiers.iter().chain([key]).cloned().collect::<Vec<_>>().join("+")),
            What::Home => "home".into(),
            What::Open(id, None) => format!("open {id}"),
            What::Open(id, Some(link)) => format!("open {id} {link}"),
        }
    }

    // MARK: Its picture

    /// What must not be seen in the picture: the field, and the keyboard, where the last letter is seen for a moment over its key.
    fn cover(&self) -> Vec<[f64; 4]> {
        let Some(field) = self.focused().filter(|i| i.is_secure) else { return Vec::new() };
        let [wide, high] = self.turned();
        let [x, y, w, h] = field.frame;
        let around = [x - FIELD_EDGE, y - FIELD_EDGE, w + 2.0 * FIELD_EDGE, h + 2.0 * FIELD_EDGE];
        let keyboard = self.keyboard.map(|[_, top, ..]| [0.0, top - KEY_POPS, wide, high]);
        [Some(around), keyboard].into_iter().flatten().filter_map(|part| self.in_points(part)).collect()
    }

    /// The place of the keyboard on the screen, if it is there: whatever it is that it writes in.
    fn keyboard_now(&self) -> Option<[f64; 4]> {
        let is_hidden = self.hidden_until.is_some_and(|until| until > Instant::now());
        self.keyboard.filter(|_| self.focused().is_some() && !is_hidden)
    }

    fn keyboard_at(&self) -> Option<[f64; 4]> {
        self.in_points(self.keyboard_now()?)
    }

    /// The part of it that is on the screen, in whole points: none of it is left out.
    fn in_points(&self, [x, y, w, h]: [f64; 4]) -> Option<[f64; 4]> {
        let [wide, high] = self.turned();
        let whole = [x.floor(), y.floor(), (x + w).ceil() - x.floor(), (y + h).ceil() - y.floor()];
        overlap(whole, [0.0, 0.0, wide, high])
    }

    fn view(&mut self, quality: u8) -> View {
        self.bar_at = (self.bar_at + 1) % BAR_PLACES;
        let all = [self.app().items.clone(), self.keys()].concat();
        let seen = |all: &[Item]| all.iter().filter_map(|i| Some(Item { frame: self.seen(i, all)?, ..i.clone() })).collect();
        View {
            size: self.size,
            scale: self.scale,
            turn: self.turn,
            app: self.front.clone(),
            items: seen(&all),
            over: seen(&self.over),
            last_key: self.last_key.clone().filter(|_| self.is_secure()),
            bar: self.slides_until.filter(|until| *until > Instant::now()).map(|_| self.bar_at),
            quality,
        }
    }
}

/// This one and all that it is in, from the inside out.
fn lineage(item: &Item, all: &[Item]) -> Vec<Item> {
    let mut found = vec![item.clone()];
    while let Some(parent) = found[found.len() - 1].parent.as_ref().and_then(|id| all.iter().find(|i| i.id == *id)) {
        found.push(parent.clone());
    }
    found
}

/// A list makes only the rows that are seen: of the others the phone knows nothing.
fn is_made(item: &Item, all: &[Item]) -> bool {
    !lineage(item, all).iter().skip(1).any(|around| around.role == "List" && overlap(item.frame, around.frame).is_none())
}

/// Rows and some buttons have no name of their own: they are called as the texts that they have inside or, without any, as their pictures.
/// Not as what is in another one that can be touched.
fn named(mut all: Vec<Item>) -> Vec<Item> {
    let is_nameless = |i: &Item| i.is_control() && !i.takes_text() && i.label.is_empty();
    for at in 0..all.len() {
        if !is_nameless(&all[at]) {
            continue;
        }
        let is_its_own = |i: &&Item| {
            let around = lineage(i, &all).into_iter().skip(1).find(Item::is_control);
            !i.is_control() && !i.label.is_empty() && around.is_some_and(|control| control.id == all[at].id)
        };
        let (texts, pictures): (Vec<&Item>, _) = all.iter().filter(is_its_own).partition(|i| i.role == "Text");
        let mut names: Vec<&str> = if texts.is_empty() { &pictures } else { &texts }.iter().map(|i| i.label.as_str()).collect();
        names.dedup();
        all[at].label = names.join(", ");
    }
    all
}

// MARK: Its picture

/// All that its picture depends on: the same one gives the same picture.
#[derive(Clone, Debug, PartialEq)]
struct View {
    size: [f64; 2],
    scale: f64,
    turn: u8,
    app: String,
    items: Vec<Item>,
    over: Vec<Item>,
    last_key: Option<String>,
    /// While it slides, where the bar that crosses it is.
    bar: Option<usize>,
    quality: u8,
}

/// A number for a text, always the same one.
fn number(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The colour of something, by its name: dark, so that it is told from the paper that it is on.
pub fn colour(name: &str) -> [u8; 3] {
    let n = number(name.as_bytes());
    [n >> 8, n >> 24, n >> 40].map(|part| 40 + (part % 100) as u8)
}

impl View {
    /// In the pixels of the phone upright, whatever its turn: red, green and blue.
    fn paint(&self) -> (usize, usize, Vec<u8>) {
        let [w, h] = self.size.map(|side| (side * self.scale).round() as usize);
        let paper = colour(&self.app).map(|part| 205 + part / 4);
        // Whole rows are copied: one pixel after another takes long in a program that is not optimised, as the tests are.
        let mut picture = paper.repeat(w * h);
        let mut fill = |frame: [f64; 4], colour: [u8; 3]| {
            let [x, y, wide, high] = self.upright(frame).map(|side| side * self.scale);
            let across = |v: f64, most: usize| (v.round().max(0.0) as usize).min(most);
            let (from, to) = (across(x, w), across(x + wide, w));
            let line = colour.repeat(to.saturating_sub(from));
            for row in across(y, h)..across(y + high, h) {
                let start = (row * w + from) * 3;
                picture[start..start + line.len()].copy_from_slice(&line);
            }
        };
        for item in &self.items {
            self.draw(item, &mut fill);
        }
        if let Some(bar) = self.bar {
            let [wide, high] = if self.turn > 2 { [self.size[1], self.size[0]] } else { self.size };
            let step = wide / BAR_PLACES as f64;
            fill([bar as f64 * step, high * 0.2, step, high * 0.6], [20, 20, 20]);
        }
        for item in &self.over {
            self.draw(item, &mut fill);
        }
        (w, h, picture)
    }

    fn draw(&self, item: &Item, fill: &mut impl FnMut([f64; 4], [u8; 3])) {
        const WHITE: [u8; 3] = [250, 250, 250];
        const BLACK: [u8; 3] = [30, 30, 30];
        let [x, y, w, h] = item.frame;
        let is_last_key = item.role == "Key" && self.last_key.as_ref() == Some(&item.label);
        let ink = match item.role.as_str() {
            "Text" => BLACK,
            "Edit" | "ComboBox" => {
                fill(item.frame, colour(&item.label));
                fill([x + 2.0, y + 2.0, w - 4.0, h - 4.0], WHITE);
                BLACK
            }
            _ => {
                let own = colour(&item.label);
                fill(item.frame, if is_last_key { SECRET } else if item.is_selected { own.map(|part| part / 2) } else { own });
                WHITE
            }
        };
        // Each letter has its own dots: another text is another picture, also for who looks for it all over the screen.
        let (text, ink) = match (item.value.is_empty(), item.is_secure) {
            (true, _) => (&item.label, ink),
            (false, true) => (&item.value, SECRET),
            (false, false) => (&item.value, ink),
        };
        for (n, letter) in text.chars().enumerate().filter(|(_, c)| !c.is_whitespace()) {
            // This number spreads the ones that come one after another, as letters do.
            let dots = u64::from(letter).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 48;
            // Five rows of three, of two points each.
            for dot in (0..15).filter(|dot| dots >> dot & 1 == 1) {
                let (right, down) = (8 + 8 * n + 2 * (dot % 3), 2 * (dot / 3));
                let place = [x + right as f64, y + h / 2.0 - 5.0 + down as f64, 2.0, 2.0];
                overlap(place, item.frame).into_iter().for_each(|place| fill(place, ink));
            }
        }
    }

    /// Where this is with the phone upright.
    fn upright(&self, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let [wide, high] = self.size;
        match self.turn {
            2 => [wide - x - w, high - y - h, w, h],
            3 => [wide - y - h, x, h, w],
            4 => [y, high - x - w, h, w],
            _ => [x, y, w, h],
        }
    }
}

struct Picture {
    jpeg: Vec<u8>,
    hash: String,
}

fn picture(view: &View) -> Picture {
    let (w, h, pixels) = view.paint();
    let mut jpeg = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, view.quality);
    encoder.encode(&pixels, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).expect("the screen of a phone fits in a JPEG");
    Picture { hash: format!("{:016x}", number(&jpeg)), jpeg }
}

// MARK: What it is asked to do

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// `on`: null, if it is written, says that there was nothing to touch.
    Touch { fingers: Vec<Vec<[f64; 3]>>, on: Option<Value> },
    Type { text: String, into: Option<Value> },
    Key { key: String, modifiers: Vec<String>, into: Option<Value> },
    Home,
    /// The app, and the link that takes it somewhere if there is one.
    Open(String, Option<String>),
}

impl What {
    /// What the hand has to know before it does this, by its path.
    fn looks_at(&self) -> &[&str] {
        match self {
            What::Touch { on: Some(_), .. } => &["/v1/state", "/v1/at"],
            What::Touch { .. } | What::Type { .. } | What::Key { .. } => &["/v1/state"],
            What::Home | What::Open(..) => &[],
        }
    }

    /// It is pressed as on a keyboard that is plugged in, and not as on that of the screen.
    fn is_of_metal(&self) -> bool {
        const ONLY_THERE: [&str; 6] = ["delete", "escape", "left", "right", "up", "down"];
        matches!(self, What::Key { key, modifiers, .. } if !modifiers.is_empty() || ONLY_THERE.contains(&key.as_str()))
    }

    fn selects_all(&self) -> bool {
        matches!(self, What::Key { key, modifiers, .. } if key == "a" && *modifiers == ["cmd"])
    }

    /// Until the last finger is up, or the last letter written.
    fn lasts_ms(&self, letter_ms: f64) -> f64 {
        match self {
            What::Touch { fingers, .. } => fingers.iter().flatten().map(|[.., at]| *at).fold(0.0, f64::max),
            What::Type { text, .. } => letter_ms * text.chars().count() as f64,
            _ => 0.0,
        }
    }
}

/// One order, from when it came until it was answered.
#[derive(Clone, Debug)]
pub struct Order {
    pub what: What,
    /// The same in words: `tap Add`, `double Add`, `triple Name`, `hold Mail`, `drag Mail`, `swipe Messages`, `app of before`, `type Buy milk`,
    /// `key cmd+a`, `home`, `open com.apple.Preferences`. A touch has the name of what was under the finger or, without one, the point.
    pub words: String,
    pub came: Instant,
    /// When it began to be done. None: it is still waiting for its turn, or it was refused.
    pub began: Option<Instant>,
    /// When it was answered.
    pub ended: Option<Instant>,
    /// What it was answered: 200, or why it was not done.
    pub status: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Tap,
    Double,
    Triple,
    Hold,
    /// Or several, one after another: as a person goes far down a list.
    Swipe,
    /// It holds before it moves, as to take an icon somewhere else.
    Drag,
    Other,
}

impl Gesture {
    fn name(self) -> &'static str {
        match self {
            Gesture::Tap => "tap",
            Gesture::Double => "double",
            Gesture::Triple => "triple",
            Gesture::Hold => "hold",
            Gesture::Swipe => "swipe",
            Gesture::Drag => "drag",
            Gesture::Other => "gesture",
        }
    }
}

fn strays([x, y, _]: [f64; 3], from: [f64; 3]) -> bool {
    (x - from[0]).hypot(y - from[1]) > STRAYS
}

/// Where a finger comes down and where it goes up.
fn ends(finger: &[[f64; 3]]) -> ([f64; 2], [f64; 2]) {
    let place = |[x, y, _]: [f64; 3]| [x, y];
    (place(finger[0]), place(finger[finger.len() - 1]))
}

/// Whether what it moves stays where the finger goes up.
fn stops(finger: &[[f64; 3]]) -> bool {
    let far = |two: &[[f64; 3]]| (two[1][0] - two[0][0]).hypot(two[1][1] - two[0][1]);
    let last = finger.windows(2).rev().find(|two| far(two) > 0.0);
    last.is_none_or(|two| far(two) / (two[1][2] - two[0][2]).max(1.0) <= STOPS)
}

/// What iOS would take it for.
pub fn gesture(fingers: &[Vec<[f64; 3]>]) -> Gesture {
    let between = |one: &[[f64; 3]], other: &[[f64; 3]]| other[0][2] - one[one.len() - 1][2];
    let are_all = |one: Gesture| fingers.iter().all(|finger| alone(finger) == one);
    let are_together = || fingers.windows(2).all(|two| !strays(two[1][0], two[0][0]) && TWICE_MS.contains(&between(&two[0], &two[1])));
    match fingers {
        [finger] => alone(finger),
        [_, _] if are_all(Gesture::Tap) && are_together() => Gesture::Double,
        [_, _, _] if are_all(Gesture::Tap) && are_together() => Gesture::Triple,
        // At the same time they would do something else, as making it bigger.
        _ if are_all(Gesture::Swipe) && fingers.windows(2).all(|two| between(&two[0], &two[1]) >= 0.0) => Gesture::Swipe,
        _ => Gesture::Other,
    }
}

fn alone(finger: &[[f64; 3]]) -> Gesture {
    let since_it_came = |p: &[f64; 3]| p[2] - finger[0][2];
    // The last moment in which it had not left yet.
    let waited = finger.iter().take_while(|p| !strays(**p, finger[0])).last().map_or(0.0, since_it_came);
    match (finger.iter().any(|p| strays(*p, finger[0])), waited >= HOLDS_MS) {
        (true, true) => Gesture::Drag,
        (true, false) => Gesture::Swipe,
        (false, true) => Gesture::Hold,
        (false, false) => Gesture::Tap,
    }
}

/// The parts of an object, if it has no others: one with another name would be a check that nobody makes.
fn parts<'a>(given: &'a Value, names: &[&str]) -> Result<&'a serde_json::Map<String, Value>, Answer> {
    let parts = given.as_object().ok_or_else(|| bad("it has to be a JSON object"))?;
    match parts.keys().find(|name| !names.contains(&name.as_str())) {
        Some(odd) => Err(bad(&format!("there is nothing called {odd}"))),
        None => Ok(parts),
    }
}

/// An element that comes with an order. An error if it is not one.
fn element(body: &Value, name: &str) -> Result<Option<Value>, Answer> {
    let given = &body[name];
    if given.is_null() {
        return Ok(None);
    }
    parts(given, &PARTS)?;
    let has_place = given["frame"].as_array().is_some_and(|sides| sides.len() == 4 && sides.iter().all(Value::is_number));
    // These change while it is the same one, and are not compared.
    let has_flags = PARTS[4..].iter().all(|part| given.get(part).is_none_or(Value::is_boolean));
    let is_one = has_place && has_flags && PARTS[..3].iter().all(|part| given[part].is_string());
    if is_one { Ok(Some(given.clone())) } else { Err(bad(&format!("{name} is not an element"))) }
}

/// It is not to be read, as the arrows of Apple, which are letters that nobody sees.
fn is_hidden(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t') || ('\u{f700}'..='\u{f8ff}').contains(&c)
}

/// What a body asks for. An error if it cannot be read.
fn read_order(path: &str, body: &[u8]) -> Result<What, Answer> {
    let names: &[&str] = match path {
        "/v1/touch" => &["fingers", "on"],
        "/v1/type" => &["text", "into"],
        "/v1/key" => &["key", "modifiers", "into"],
        "/v1/button" => &["button"],
        "/v1/open" => &["id", "link"],
        _ => return Err(not_found()),
    };
    let body: Value = serde_json::from_slice(body).map_err(|e| bad(&format!("the body is not JSON: {e}")))?;
    parts(&body, names)?;
    let text = |name: &str| body[name].as_str().map(str::to_string).ok_or_else(|| bad(&format!("{name} has to be a text")));
    match path {
        "/v1/touch" => {
            let fingers: Vec<Vec<[f64; 3]>> = serde_json::from_value(body["fingers"].clone()).map_err(|e| bad(&format!("fingers: {e}")))?;
            // It goes down in one place and goes up in another, even if it is the same one.
            let goes_on = |f: &Vec<[f64; 3]>| f.len() > 1 && f[0][2] >= 0.0 && f.windows(2).all(|two| two[0][2] <= two[1][2]);
            if fingers.is_empty() || fingers.len() > MOST_FINGERS || !fingers.iter().all(goes_on) {
                return Err(bad("the fingers do not make a gesture"));
            }
            let on = element(&body, "on")?.or_else(|| body.get("on").cloned());
            let what = What::Touch { fingers, on };
            if what.lasts_ms(0.0) > LONGEST_MS { Err(bad("the gesture is too long")) } else { Ok(what) }
        }
        "/v1/type" => {
            let text = text("text")?.replace("\r\n", "\n");
            if text.is_empty() || text.chars().count() > MOST_LETTERS {
                return Err(bad("there has to be some text, and 200 letters at most"));
            }
            if text.chars().any(is_hidden) {
                return Err(bad("the text brings keys: those go in /v1/key"));
            }
            Ok(What::Type { text, into: element(&body, "into")? })
        }
        "/v1/key" => {
            let key = text("key")?;
            let modifiers = if body["modifiers"].is_null() { json!([]) } else { body["modifiers"].clone() };
            let modifiers: Vec<String> = serde_json::from_value(modifiers).map_err(|e| bad(&format!("modifiers: {e}")))?;
            let is_key = (key.chars().count() == 1 && !key.chars().any(is_hidden)) || NAMED_KEYS.contains(&key.as_str());
            let is_known = is_key && modifiers.iter().all(|m| MODIFIERS.contains(&m.as_str()));
            let does_something = modifiers.is_empty() || !ERASERS.contains(&key.as_str());
            if !is_known || !does_something {
                return Err(refusal(422, "bad_key", "there is no such key"));
            }
            Ok(What::Key { key, modifiers, into: element(&body, "into")? })
        }
        "/v1/button" if text("button")? == "home" => Ok(What::Home),
        "/v1/button" => Err(bad("there is no such button")),
        _ => {
            let link = if body["link"].is_null() { None } else { Some(text("link")?) };
            // As what comes from a page: with nothing that is not of a link.
            let is_one = |link: &String| link.starts_with("https://") && link.bytes().all(|b| b.is_ascii_graphic());
            if link.as_ref().is_some_and(|link| !is_one(link)) {
                return Err(bad("link has to be one of the web"));
            }
            Ok(What::Open(text("id")?, link))
        }
    }
}

// MARK: How it is spoken to

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

/// `%20` and the like. A `+` is a `+`. None if it is not well written.
fn decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let is_code = bytes[at] == b'%';
        out.push(if is_code { u8::from_str_radix(text.get(at + 1..at + 3)?, 16).ok()? } else { bytes[at] });
        at += if is_code { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

impl Request {
    /// Its headers are looked at before anything else: who has no token is told nothing about the rest.
    fn read(head: &str, token: &str) -> Result<Request, Answer> {
        let (first, headers) = head.split_once("\r\n").unwrap_or((head, ""));
        let headers = headers.split("\r\n").filter_map(|line| line.split_once(':'));
        let headers: Vec<_> = headers.map(|(name, value)| (name.to_lowercase(), value.trim().to_string())).collect();
        let mut request = Request { method: String::new(), path: String::new(), query: Vec::new(), headers };
        let shown = request.headers.iter().filter(|(name, _)| name == "authorization").map(|(_, value)| value.split_once(' '));
        if !matches!(shown.collect::<Vec<_>>()[..], [Some((scheme, other))] if scheme.eq_ignore_ascii_case("bearer") && other == token) {
            return Err(refusal(401, "no_token", "the token is missing or is not the right one"));
        }
        if request.header("origin").is_some() {
            return Err(refusal(403, "from_a_page", "web pages are not listened to"));
        }
        let [method, url, "HTTP/1.1"] = first.split(' ').collect::<Vec<_>>()[..] else { return Err(bad("it is not HTTP/1.1")) };
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        let pairs = query.split('&').filter(|pair| !pair.is_empty()).map(|pair| pair.split_once('=').unwrap_or((pair, "")));
        let query = pairs.map(|(name, value)| Some((decoded(name)?, decoded(value)?))).collect::<Option<_>>();
        (request.method, request.path) = (method.into(), path.into());
        request.query = query.ok_or_else(|| bad("the address cannot be read"))?;
        Ok(request)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    fn asked(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.asked(name)?.parse().ok().filter(|n: &f64| n.is_finite())
    }
}

struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

fn said(status: u16, body: &Value) -> Answer {
    Answer { status, headers: vec![("Content-Type", "application/json".into())], body: body.to_string().into_bytes() }
}

fn refusal(status: u16, code: &str, message: &str) -> Answer {
    said(status, &json!({"error": code, "message": message}))
}

fn bad(message: &str) -> Answer {
    refusal(400, "bad_request", message)
}

fn not_found() -> Answer {
    refusal(404, "not_found", "there is no such question")
}

fn locked() -> Answer {
    refusal(423, "locked", "the phone is locked")
}

impl Answer {
    fn bytes(&self, is_last: bool) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {} {}\r\n", self.status, if self.status == 200 { "OK" } else { "Other" });
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        // Also with a 304, which never has one.
        out.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        out.push_str(if is_last { "Connection: close\r\n\r\n" } else { "\r\n" });
        [out.into_bytes(), self.body.clone()].concat()
    }
}

/// A connection, for whoever cuts it.
struct Open {
    number: u64,
    stream: TcpStream,
    /// It has shown the token.
    is_known: bool,
}

/// Whether nobody waits at the other side any more.
fn has_left(stream: &TcpStream) -> bool {
    let _ = stream.set_nonblocking(true);
    let found = stream.peek(&mut [0]);
    let _ = stream.set_nonblocking(false);
    found.map_or_else(|e| e.kind() != ErrorKind::WouldBlock, |n| n == 0)
}

/// What comes through a connection.
struct Incoming {
    stream: TcpStream,
    got: Vec<u8>,
    /// When nothing else is waited for. None: it can stay for as long as it wants.
    until: Option<Instant>,
}

impl Incoming {
    fn more(&mut self) -> bool {
        // What is left is less each time: to send a letter now and then does not make it longer. With nothing left, this is an error.
        if self.stream.set_read_timeout(self.until.map(|until| until.saturating_duration_since(Instant::now()))).is_err() {
            return false;
        }
        let mut piece = [0; 16 * 1024];
        let n = self.stream.read(&mut piece).unwrap_or(0);
        self.got.extend_from_slice(&piece[..n]);
        n > 0
    }

    /// The first line and the headers of the next request. None if nobody asks anything else; an error if it is too long.
    fn head(&mut self) -> Option<Result<String, Answer>> {
        loop {
            if let Some(end) = self.got.windows(4).position(|four| four == b"\r\n\r\n").filter(|end| *end <= MOST_HEAD) {
                let head = String::from_utf8_lossy(&self.got[..end]).into_owned();
                self.got.drain(..end + 4);
                return Some(Ok(head));
            }
            if self.got.len() > MOST_HEAD {
                return Some(Err(bad("the headers are too long")));
            }
            if !self.more() {
                return None;
            }
        }
    }

    fn body(&mut self, request: &Request) -> Result<Vec<u8>, Answer> {
        let length = request.header("content-length").unwrap_or("0").parse::<usize>().ok();
        let length = length.filter(|n| *n <= MOST_BODY && request.header("transfer-encoding").is_none());
        let length = length.ok_or_else(|| bad("the body is too long, or does not say how long it is"))?;
        while self.got.len() < length {
            if !self.more() {
                return Err(bad("the body is not all here"));
            }
        }
        Ok(self.got.drain(..length).collect())
    }

    /// The last thing that is said here. What is left unread would make the system throw the answer away, so it is read for a while.
    fn finish(mut self, answer: &Answer) {
        let _ = self.stream.write_all(&answer.bytes(true)).and_then(|()| self.stream.shutdown(Shutdown::Write));
        self.until = Some(Instant::now() + ms(200.0));
        while self.got.len() < 4 * MOST_BODY && self.more() {}
    }
}

// MARK: The hand

struct Hand {
    token: String,
    phone: Mutex<Phone>,
    orders: Mutex<Vec<Order>>,
    /// Which one of them has its turn: one gesture at a time.
    turn: Mutex<usize>,
    turned: Condvar,
    asked: Mutex<HashMap<String, usize>>,
    open: Mutex<Vec<Open>>,
    opened: AtomicU64,
    is_plugged: AtomicBool,
    is_mute: AtomicBool,
    /// The last pictures, the newest first.
    pictures: Mutex<VecDeque<(View, Arc<Picture>)>>,
}

impl Hand {
    fn phone(&self) -> MutexGuard<'_, Phone> {
        let mut phone = lock(&self.phone);
        phone.catch_up();
        phone
    }

    /// The number of this connection. None if there is no place for it. Who has not shown the token gives its place up.
    fn let_in(&self, stream: &TcpStream) -> Option<u64> {
        let mut open = lock(&self.open);
        if open.len() >= MOST_CONNECTIONS {
            let stranger = open.iter().position(|o| !o.is_known)?;
            let _ = open.remove(stranger).stream.shutdown(Shutdown::Both);
        }
        let number = self.opened.fetch_add(1, Ordering::SeqCst);
        open.push(Open { number, stream: stream.try_clone().ok()?, is_known: false });
        Some(number)
    }

    /// Answers until the other side leaves.
    fn attend(&self, stream: TcpStream) {
        let until = Instant::now() + ms(self.phone().strangers_ms);
        let number = self.let_in(&stream);
        let incoming = Incoming { stream, got: Vec::new(), until: Some(until) };
        let Some(number) = number else { return incoming.finish(&refusal(503, "busy", "too many connections are open")) };
        self.converse(number, incoming);
        lock(&self.open).retain(|o| o.number != number);
    }

    fn converse(&self, number: u64, mut incoming: Incoming) {
        while let Some(head) = incoming.head() {
            let request = match head.and_then(|head| Request::read(&head, &self.token)) {
                Ok(request) => request,
                Err(answer) => return incoming.finish(&answer),
            };
            lock(&self.open).iter_mut().filter(|o| o.number == number).for_each(|o| o.is_known = true);
            incoming.until = None;
            let body = match incoming.body(&request) {
                Ok(body) => body,
                Err(answer) => return incoming.finish(&answer),
            };
            let answer = self.answer(&request, &body, &incoming.stream);
            while self.is_mute.load(Ordering::SeqCst) && self.is_plugged.load(Ordering::SeqCst) {
                sleep(2.0);
            }
            if incoming.stream.write_all(&answer.bytes(false)).is_err() {
                return;
            }
        }
    }

    fn answer(&self, request: &Request, body: &[u8], from: &TcpStream) -> Answer {
        match request.method.as_str() {
            "GET" => {
                *lock(&self.asked).entry(request.path.clone()).or_default() += 1;
                let on_its_way = self.phone().answers_ms;
                sleep(on_its_way);
                self.question(request)
            }
            "POST" if request.path == "/v1/simulator" => self.simulate(body).unwrap_or_else(|answer| answer),
            "POST" if request.path == "/v1/awake" => self.keep_awake(body).unwrap_or_else(|answer| answer),
            "POST" => match read_order(&request.path, body) {
                Ok(what) => self.order(what, from),
                Err(answer) => answer,
            },
            _ => not_found(),
        }
    }

    /// What the person does to the phone itself. It is not of the hand, and waits for nothing.
    fn simulate(&self, body: &[u8]) -> Result<Answer, Answer> {
        let body: Value = serde_json::from_slice(body).map_err(|e| bad(&format!("the body is not JSON: {e}")))?;
        parts(&body, &["turn", "press"])?;
        match (body["turn"].as_u64(), body["press"].as_str()) {
            (Some(turn @ 1..=4), _) => self.phone().turn_to(turn as u8),
            (_, Some("lock")) => self.phone().press_side_button(),
            _ => return Err(bad("either \"turn\", from 1 to 4, or \"press\": \"lock\"")),
        }
        Ok(said(200, &json!({})))
    }

    /// It is no gesture either.
    fn keep_awake(&self, body: &[u8]) -> Result<Answer, Answer> {
        let body: Value = serde_json::from_slice(body).map_err(|e| bad(&format!("the body is not JSON: {e}")))?;
        parts(&body, &["process"])?;
        let number = body["process"].as_f64().filter(|n| n.fract() == 0.0 && (1.0..=f64::from(i32::MAX)).contains(n));
        let process = number.ok_or_else(|| bad("process has to be the number of one"))? as u32;
        let mut phone = self.phone();
        if phone.keeps_none {
            return Err(refusal(500, "failed", "refused"));
        }
        phone.kept_awake.push(process);
        Ok(said(200, &json!({})))
    }

    /// The phone, once it can answer all of this, by its path. An error if it does not in the time that there is.
    fn insist(&self, paths: &[&str]) -> Result<MutexGuard<'_, Phone>, Answer> {
        let until = Instant::now() + ms(INSISTS_MS);
        loop {
            let phone = self.phone();
            if paths.iter().any(|path| phone.unanswered.contains(path)) {
                return Err(refusal(504, "timeout", "the system did not answer"));
            }
            if !paths.iter().any(|path| phone.failing.contains(path)) {
                return Ok(phone);
            }
            if Instant::now() > until {
                return Err(refusal(500, "failed", "there is no server of accessibility"));
            }
            drop(phone);
            sleep(20.0);
        }
    }

    fn question(&self, request: &Request) -> Answer {
        let phone = match self.insist(&[&request.path]) {
            Ok(phone) => phone,
            Err(answer) => return answer,
        };
        let elements = |name: &str, all: Vec<Item>| said(200, &json!({name: all.iter().map(Item::json).collect::<Vec<_>>()}));
        match request.path.as_str() {
            "/v1/hello" => said(200, &json!({"hand": 1, "system": "iOS 27.0", "model": "iPhone18,1", "simulator": true})),
            "/v1/state" => said(200, &phone.state()),
            "/v1/apps" => {
                let apps: Vec<_> = phone.apps.iter().filter(|a| a.is_listed).map(|a| json!({"id": a.id, "name": a.name})).collect();
                said(200, &json!({"apps": apps}))
            }
            "/v1/screen" | "/v1/at" | "/v1/controls" | "/v1/value" if phone.is_locked => locked(),
            "/v1/screen" => {
                let is_secret = phone.focused().is_some_and(|field| field.is_secure);
                let rests = ms(phone.secrets_ms).saturating_sub(phone.focused_at.elapsed());
                drop(phone);
                if is_secret {
                    std::thread::sleep(rests);
                }
                self.screen(request)
            }
            "/v1/at" => match (request.number("x"), request.number("y")) {
                (Some(x), Some(y)) => elements("lineage", phone.at(x, y)),
                _ => bad("x and y are missing"),
            },
            "/v1/controls" => match (request.asked("name").unwrap_or(""), request.asked("hidden").unwrap_or("0")) {
                (name, hidden @ ("0" | "1")) => elements("controls", phone.controls(name, hidden == "1")),
                _ => bad("hidden is 0 or 1"),
            },
            "/v1/value" => match (request.asked("id"), phone.focused()) {
                (None, _) => bad("id is missing"),
                // Whichever it is asked for.
                (_, Some(field)) if field.is_secure => refusal(403, "secure_field", "the keyboard is in a password field"),
                (Some(id), Some(field)) if field.id == id => said(200, &json!({"value": field.value})),
                _ => refusal(409, "moved", "it does not have the keyboard"),
            },
            _ => not_found(),
        }
    }

    fn screen(&self, request: &Request) -> Answer {
        let quality = if request.asked("quality").is_some() { request.number("quality") } else { Some(60.0) };
        let Some(quality) = quality.filter(|q| (1.0..=100.0).contains(q)) else { return bad("quality goes from 1 to 100") };
        let (view, headers, keyboard, pictures_ms) = {
            let mut phone = self.phone();
            let [w, h] = phone.turned();
            let mut headers = vec![("X-Turn", phone.turn.to_string()), ("X-Size", format!("{w}x{h}")), ("X-App", phone.told().id.clone())];
            if let Some((id, ..)) = phone.under() {
                headers.push(("X-Under", id.to_string()));
            }
            let told = |[x, y, w, h]: [f64; 4]| format!("{x},{y},{w},{h}");
            let cover: Vec<String> = phone.cover().into_iter().map(told).collect();
            if !cover.is_empty() {
                headers.push(("X-Cover", cover.join(";")));
            }
            let keyboard = phone.keyboard_at().map(|place| ("X-Keyboard", told(place)));
            (phone.view(quality as u8), headers, keyboard, phone.pictures_ms)
        };
        sleep(pictures_ms.min(LONGEST_QUESTION_MS));
        if pictures_ms > LONGEST_QUESTION_MS {
            return refusal(504, "timeout", "the system did not answer");
        }
        // Drawing it takes a while, and the phone goes on meanwhile.
        let kept = lock(&self.pictures).iter().find(|(of, _)| *of == view).map(|(_, picture)| picture.clone());
        let shot = kept.unwrap_or_else(|| {
            let shot = Arc::new(picture(&view));
            let mut pictures = lock(&self.pictures);
            pictures.truncate(KEPT_PICTURES - 1);
            pictures.push_front((view, shot.clone()));
            shot
        });
        let is_known = request.asked("seen") == Some(shot.hash.as_str());
        let headers = headers.into_iter().chain([("X-Hash", shot.hash.clone())]);
        if is_known {
            return Answer { status: 304, headers: headers.collect(), body: Vec::new() };
        }
        let headers = headers.chain(keyboard).chain([("Content-Type", "image/jpeg".to_string())]).collect();
        Answer { status: 200, headers, body: shot.jpeg.clone() }
    }

    fn order(&self, what: What, from: &TcpStream) -> Answer {
        let n = {
            let words = self.phone().words(&what);
            let mut orders = lock(&self.orders);
            orders.push(Order { what: what.clone(), words, came: Instant::now(), began: None, ended: None, status: None });
            orders.len() - 1
        };
        // The others wait for their turn.
        let mut turn = lock(&self.turn);
        while *turn != n {
            turn = self.turned.wait(turn).unwrap_or_else(|e| e.into_inner());
        }
        drop(turn);
        // Who asked for it may have gone while it waited: then it does not begin.
        let answer = if has_left(from) { refusal(504, "timeout", "nobody waits for it") } else { self.obey(n, &what) };
        {
            let mut orders = lock(&self.orders);
            (orders[n].ended, orders[n].status) = (Some(Instant::now()), Some(answer.status));
        }
        *lock(&self.turn) += 1;
        self.turned.notify_all();
        answer
    }

    fn obey(&self, n: usize, what: &What) -> Answer {
        let began = Instant::now();
        {
            let mut phone = self.phone();
            if let Some(happens) = phone.surprises.pop_front() {
                happens(&mut phone);
            }
            // It can have been waiting: what is under the finger is what there is now.
            lock(&self.orders)[n].words = phone.words(what);
            if let Some((status, code)) = phone.refusals.pop_front() {
                let wait = phone.refuses_after_ms;
                drop(phone);
                sleep(wait);
                return refusal(status, &code, "the test said so");
            }
        }
        let mut left = Some(what.clone());
        while let Some(what) = left.take() {
            let (now, reached, lasts_ms, lands_ms, confirms_ms) = {
                let mut phone = match self.insist(what.looks_at()) {
                    Ok(phone) => phone,
                    Err(answer) => return answer,
                };
                if let Some(refusal) = phone.objection(&what) {
                    return refusal;
                }
                lock(&self.orders)[n].began.get_or_insert(began);
                let (now, after) = phone.cut(&what);
                left = after;
                let reached = if let What::Touch { fingers, .. } = &now { phone.at(fingers[0][0][0], fingers[0][0][1]) } else { Vec::new() };
                let is_first = now.is_of_metal() && !phone.awake.contains(&phone.app().pid);
                if is_first {
                    let pid = phone.app().pid;
                    phone.awake.push(pid);
                }
                let lasts_ms = now.lasts_ms(phone.letter_ms) + if is_first { phone.wakes_ms } else { 0.0 };
                (now, reached, lasts_ms, phone.lands_ms, phone.confirms_ms)
            };
            sleep(lasts_ms + lands_ms);
            self.phone().happen(&now, &reached);
            sleep(confirms_ms - lands_ms);
        }
        said(200, &json!({"ms": began.elapsed().as_millis() as u64}))
    }
}

/// The made-up phone, with its hand listening. When it is dropped, it goes, and with it its connections.
pub struct Fake {
    hand: Arc<Hand>,
    port: u16,
    /// Who takes the connections, while it is plugged in.
    door: Mutex<Option<JoinHandle<()>>>,
}

impl Fake {
    /// In a free port of 127.0.0.1, with a token of its own and the home screen in front.
    pub fn start() -> Arc<Fake> {
        more_files();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("there is a free port");
        let port = listener.local_addr().expect("it has just been given").port();
        // Each one is born with other numbers.
        let token = (0..3).map(|_| format!("{:016x}", RandomState::new().build_hasher().finish())).collect();
        let hand = Arc::new(Hand {
            token,
            phone: Mutex::new(Phone::new()),
            orders: Mutex::default(),
            turn: Mutex::default(),
            turned: Condvar::new(),
            asked: Mutex::default(),
            open: Mutex::default(),
            opened: AtomicU64::new(0),
            is_plugged: AtomicBool::new(false),
            is_mute: AtomicBool::new(false),
            pictures: Mutex::default(),
        });
        let fake = Fake { hand, port, door: Mutex::default() };
        fake.listen(listener);
        Arc::new(fake)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.hand.token
    }

    /// Writes in this folder the file for `phone --link`, as `phone/ios/start` does, and says where it is.
    pub fn link(&self, folder: &Path) -> PathBuf {
        self.link_in(&folder.join("link.json"))
    }

    /// The same, in this file.
    pub fn link_in(&self, file: &Path) -> PathBuf {
        self.write_link(file, json!({"place": "local", "port": self.port, "token": self.token()}))
    }

    /// The same, as with a real iPhone: the Mac says in it which apps there are, by identifier and name.
    pub fn link_with_apps(&self, folder: &Path, apps: &[(&str, &str)]) -> PathBuf {
        let apps: Vec<_> = apps.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
        self.write_link(&folder.join("link.json"), json!({"place": "local", "port": self.port, "token": self.token(), "apps": apps}))
    }

    fn write_link(&self, file: &Path, link: Value) -> PathBuf {
        file.parent().map_or(Ok(()), std::fs::create_dir_all).expect("the folder of the test can be written");
        // Whoever waits for the file finds it whole.
        let half = file.with_extension("half");
        std::fs::write(&half, link.to_string()).expect("it fits");
        #[cfg(unix)]
        std::fs::set_permissions(&half, std::os::unix::fs::PermissionsExt::from_mode(0o600)).expect("it is of this user");
        std::fs::rename(&half, file).expect("it is in the same folder");
        file.to_path_buf()
    }

    /// The phone as it is now, to look at it and to change it. Who has it twice in the same line would wait for itself for ever: after a
    /// while, that is a failure.
    pub fn phone(&self) -> MutexGuard<'_, Phone> {
        let until = Instant::now() + Duration::from_secs(10);
        let mut phone = loop {
            match self.hand.phone.try_lock() {
                Ok(phone) => break phone,
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() > until => panic!("the made-up phone is not free: is it twice in a line?"),
                Err(TryLockError::WouldBlock) => sleep(1.0),
            }
        };
        phone.catch_up();
        phone
    }

    /// What it has been asked to do, in order: also what was refused, and what has not been done yet.
    pub fn orders(&self) -> Vec<Order> {
        lock(&self.hand.orders).clone()
    }

    /// What it has done, in words.
    pub fn done(&self) -> Vec<String> {
        self.orders().into_iter().filter(|o| o.status == Some(200)).map(|o| o.words).collect()
    }

    /// How many times it has been asked this: `/v1/state`.
    pub fn asked(&self, path: &str) -> usize {
        lock(&self.hand.asked).get(path).copied().unwrap_or(0)
    }

    /// How many connections there are.
    pub fn connections(&self) -> usize {
        lock(&self.hand.open).len()
    }

    /// Waits until the phone is so, 5 seconds at most. False if it is not.
    pub fn wait_for(&self, is_so: impl Fn(&Phone) -> bool) -> bool {
        self.wait(|| is_so(&self.phone()))
    }

    /// Waits until it has been asked to do this many things, 5 seconds at most. False if it has not.
    pub fn wait_for_orders(&self, many: usize) -> bool {
        self.wait(|| lock(&self.hand.orders).len() >= many)
    }

    /// Waits until whoever looks has had a picture of how the phone is now, 5 seconds at most. False if nobody looks.
    pub fn wait_for_pictures(&self) -> bool {
        let before = self.asked("/v1/screen");
        // There can be one on its way that is from before. When the next one is asked for, the one of now has come.
        self.wait(|| self.asked("/v1/screen") >= before + 2)
    }

    fn wait(&self, is_so: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while !is_so() {
            if Instant::now() > until {
                return false;
            }
            sleep(2.0);
        }
        true
    }

    /// Cuts every connection, and nobody else comes in. What the finger is doing, it goes on doing.
    pub fn unplug(&self) {
        let Some(door) = lock(&self.door).take() else { return };
        self.hand.is_plugged.store(false, Ordering::SeqCst);
        // It is waiting for somebody to come. With many tests at once a connection can fail for lack of files (a Mac
        // lets a process have 256): again, until it has left.
        while !door.is_finished() {
            let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
            sleep(5.0);
        }
        let _ = door.join();
        for open in lock(&self.hand.open).iter() {
            let _ = open.stream.shutdown(Shutdown::Both);
        }
    }

    /// In the same port, with the same token, and the phone as it is by now.
    pub fn plug(&self) {
        if lock(&self.door).is_some() {
            return;
        }
        let until = Instant::now() + Duration::from_secs(5);
        let listener = loop {
            match TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)) {
                Ok(listener) => break listener,
                Err(e) if Instant::now() > until => panic!("the port of the made-up phone was taken: {e}"),
                Err(_) => sleep(10.0),
            }
        };
        self.listen(listener);
    }

    /// With `true`, it takes what it is asked and says nothing, as if something on the way had stopped.
    pub fn mute(&self, on: bool) {
        self.hand.is_mute.store(on, Ordering::SeqCst);
    }

    fn listen(&self, listener: TcpListener) {
        self.hand.is_plugged.store(true, Ordering::SeqCst);
        let hand = self.hand.clone();
        let door = move || {
            for stream in listener.incoming() {
                if !hand.is_plugged.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let _ = stream.set_nodelay(true);
                let hand = hand.clone();
                std::thread::spawn(move || hand.attend(stream));
            }
        };
        *lock(&self.door) = Some(std::thread::spawn(door));
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.unplug();
    }
}
