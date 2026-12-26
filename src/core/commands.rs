//! Commands written by the model, one per line. Port of `Commands.swift` from Open Voice Cursor (MIT, commit
//! f343f64), with two new commands for cross-session memory: `learn` and `lessons_rewrite`, and the marks on
//! the screen. Coordinates are pixels in the image the model saw.

mod drawing;

use super::geometry::{Point, Rect};
use super::marks::Shape;
use super::os::Os;
use super::pen::PenChange;
use super::style::Style;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickKind {
    Left,
    Right,
    Double,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishKind {
    Unverified,
    Stuck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Win,
}

impl Modifier {
    /// On Mac, the logo key is Cmd; elsewhere, it is the Windows or Super key.
    pub fn name(self) -> &'static str {
        match self {
            Modifier::Ctrl => "ctrl",
            Modifier::Shift => "shift",
            Modifier::Alt => "alt",
            Modifier::Win if cfg!(target_os = "macos") => "cmd",
            Modifier::Win => "win",
        }
    }

    /// The key for copy, paste, undo, or select all: Cmd on Mac, Ctrl elsewhere.
    pub const fn primary() -> Modifier {
        if cfg!(target_os = "macos") { Modifier::Win } else { Modifier::Ctrl }
    }
}

/// A key with its modifiers. `key` is a name from `NAMED_KEYS`, a letter, or a digit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChord {
    pub modifiers: Vec<Modifier>,
    pub key: String,
}

/// Punctuation keys (US layout) by the character they type without shift.
pub const PUNCTUATION: [(&str, &str); 11] = [
    (",", "comma"),
    (".", "period"),
    ("/", "slash"),
    (";", "semicolon"),
    ("'", "quote"),
    ("[", "bracketleft"),
    ("]", "bracketright"),
    ("\\", "backslash"),
    ("-", "minus"),
    ("=", "equal"),
    ("`", "grave"),
];

const BASE_KEYS: [&str; 25] = [
    "return",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "plus",
    "numpaddecimal",
    "numpadplus",
    "numpadminus",
    "numpadmultiply",
    "numpaddivide",
    "numpadenter",
    "insert",
    "printscreen",
    "menu",
    "win",
];

pub fn is_named_key(name: &str) -> bool {
    if BASE_KEYS.contains(&name) || PUNCTUATION.iter().any(|(_, n)| *n == name) {
        return true;
    }
    if let Some(n) = name.strip_prefix('f') {
        if let Ok(v) = n.parse::<u32>() {
            return (1..=12).contains(&v) && !n.starts_with('0');
        }
    }
    if let Some(n) = name.strip_prefix("numpad") {
        return n.len() == 1 && n.chars().all(|c| c.is_ascii_digit());
    }
    false
}

impl KeyChord {
    /// Reads «ctrl+shift+t». Outside Mac, `cmd` is Ctrl and `super`/`meta`/`win` is the Windows key.
    pub fn parse(text: &str) -> Option<KeyChord> {
        let mut text = text.to_lowercase();
        if text == "+" || text.ends_with("++") {
            text.pop();
            text.push_str("plus");
        }
        let mut parts: Vec<&str> = text.split('+').collect();
        let typed = parts.pop()?;
        let last = PUNCTUATION
            .iter()
            .find(|(c, _)| *c == typed)
            .map(|(_, n)| n.to_string())
            .unwrap_or_else(|| typed.to_string());
        let single = last.chars().count() == 1 && last.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !is_named_key(&last) && !single {
            return None;
        }
        let mut modifiers = Vec::new();
        for p in parts {
            let m = match p {
                "ctrl" => Modifier::Ctrl,
                "shift" => Modifier::Shift,
                "alt" => Modifier::Alt,
                // «cmd» only reaches here on Mac: elsewhere, `key_alias` has already mapped it to Ctrl.
                "win" | "cmd" => Modifier::Win,
                _ => return None,
            };
            if modifiers.contains(&m) {
                return None;
            }
            modifiers.push(m);
        }
        modifiers.sort();
        Some(KeyChord { modifiers, key: last })
    }

    pub fn has(&self, m: Modifier) -> bool {
        self.modifiers.contains(&m)
    }

    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = self.modifiers.iter().map(|m| m.name().to_string()).collect();
        parts.push(self.key.clone());
        parts.join("+")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Click { x: f64, y: f64, kind: ClickKind },
    Drag { x: f64, y: f64, to_x: f64, to_y: f64 },
    Scroll { x: f64, y: f64, direction: Direction, amount: i32 },
    Type(String),
    Key(KeyChord),
    OpenApp(String),
    Wait { ms: u32 },
    /// Clicks the control with this name when it comes up.
    ClickWhen(String),
    Move { x: f64, y: f64 },
    Hold { x: f64, y: f64 },
    Release { x: f64, y: f64 },
    ListApps,
    /// None requests the full screen.
    Inspect(Option<Rect>),
    AskUser(String),
    Note(String),
    RewriteNotes(String),
    Answer(String, Option<Point>),
    Done,
    Finish(FinishKind, String),
    CancelCurrentTask,
    /// Cross-session memory.
    Learn(String),
    RewriteLessons(String),
    /// A mark on the screen, in image pixels.
    Mark(Shape),
    KeepMarks,
    ClearMarks,
    /// Removes the mark with that name.
    Erase(String),
    /// The strikethrough, with its checkmark.
    Strike(String),
    /// The zone, in image pixels, that the followed line passes through.
    Follow(Rect),
    /// Something to draw when an event occurs. Only draws: never sends input.
    Cue(CueOn, Box<Step>),
    /// Move the mark with that name along these points, in these milliseconds.
    Glide { id: String, path: Vec<Point>, ms: f64, repeats: bool },
    /// What the user asks to change of how everything is drawn.
    Pen(PenChange),
    /// Wait for the user to take the step, with a click in the zone if given.
    WaitUser(Option<Rect>),
    /// The same for a step done with the keyboard.
    WaitKeys,
}

/// When a signal is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CueOn {
    /// The followed line reaches this x in the image.
    Line(f64),
    /// The user clicks in this zone of the image.
    Click(Rect),
    /// These milliseconds go by.
    After(f64),
}

/// The name of an app and the link that goes after it, in `open_app YouTube https://…`. Of any kind, and also without its beginning: which ones are
/// good, the system knows, and in all of them there can be something that is of the user.
pub fn app_and_link(asked: &str) -> (&str, Option<&str>) {
    let is_of_a_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    let from = |mark: usize| {
        asked[..mark].rfind(|c| !is_of_a_scheme(c)).map_or(0, |before| before + asked[before..].chars().next().map_or(0, char::len_utf8))
    };
    let Some(at) = asked.find("://").map(from).or_else(|| bare_link(asked)) else { return (asked, None) };
    let (name, link) = asked.split_at(at);
    // As it can be written after a dash, or in brackets.
    let is_around = |c: char| c.is_whitespace() || "([<:-–—\"".contains(c);
    let link = if name.trim_end().ends_with('(') { link.trim_end().trim_end_matches(')') } else { link.trim_end() };
    (name.trim_end_matches(is_around), Some(link))
}

/// Where a link begins that has no `://`: «wa.me/447700900123», «https:/wa.me/447700900123», «sms:+447700900123» or «mailto:ana@example.org».
fn bare_link(asked: &str) -> Option<usize> {
    let is_host = |host: &str| {
        let parts: Vec<&str> = host.split('.').collect();
        parts.len() > 1 && parts.iter().all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    };
    // A disk has one letter: «C:/».
    let is_scheme = |scheme: &str| scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric());
    // Nor is «Re:Zero» one, that is written as a name.
    let is_small = |scheme: &str| scheme.chars().all(|c| c.is_ascii_lowercase());
    let goes_on = |scheme: &str, c: char| c.is_ascii_digit() || "/+?".contains(c) || (is_small(scheme) && !c.is_whitespace());
    let is_one = |word: &str| {
        word.split_once('/').is_some_and(|(host, _)| is_host(host))
            || word.split_once(':').is_some_and(|(scheme, rest)| is_scheme(scheme) && rest.starts_with(|c| goes_on(scheme, c)))
    };
    let mut end = 0;
    asked.split_inclusive(char::is_whitespace).find_map(|word| {
        end += word.len();
        let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
        is_one(word).then_some(end - word.len())
    })
}

/// A part of a link as it is read, with what goes as a number in it. A `%` that begins none is a `%`: the model writes them too. None if
/// that is no text.
pub fn unescaped(part: &str) -> Option<String> {
    String::from_utf8(unescaped_bytes(part)).ok()
}

pub fn unescaped_bytes(part: &str) -> Vec<u8> {
    let (bytes, mut found) = (part.as_bytes(), Vec::with_capacity(part.len()));
    let mut at = 0;
    while at < bytes.len() {
        let hex = |n: usize| char::from(*bytes.get(at + n)?).to_digit(16);
        let byte = if bytes[at] == b'%' { hex(1).zip(hex(2)).map(|(a, b)| (a * 16 + b) as u8) } else { None };
        found.push(byte.unwrap_or(bytes[at]));
        at += if byte.is_some() { 3 } else { 1 };
    }
    found
}

pub fn is_newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

impl KeyChord {
    /// Sends (Enter), deletes (Delete, and cmd+backspace in the Finder), or closes (alt+F4, ctrl+F4, ctrl+w, ctrl+q, and
    /// super+w/q, which closes the window in Omarchy).
    pub fn commits(&self) -> bool {
        let has = |m: Modifier| self.modifiers.contains(&m);
        match self.key.as_str() {
            "return" | "numpadenter" | "delete" => true,
            "backspace" => has(Modifier::Win),
            "f4" => has(Modifier::Alt) || has(Modifier::Ctrl),
            "w" | "q" => has(Modifier::Ctrl) || has(Modifier::Win),
            _ => false,
        }
    }
}

impl Command {
    /// Not easily undone: sending, deleting, closing, or typing line breaks (which send in a chat). While the user
    /// keeps speaking the action phrase, wait for its end.
    pub fn commits(&self) -> bool {
        match self {
            Command::Key(chord) => chord.commits(),
            Command::Type(text) => text.chars().any(is_newline),
            _ => false,
        }
    }

    /// Sends real input to the desktop.
    pub fn sends_input(&self) -> bool {
        matches!(
            self,
            Command::Click { .. }
                | Command::ClickWhen(_)
                | Command::Drag { .. }
                | Command::Scroll { .. }
                | Command::Type(_)
                | Command::Key(_)
                | Command::OpenApp(_)
                | Command::Move { .. }
                | Command::Hold { .. }
                | Command::Release { .. }
        )
    }

    /// Draws, removes, or waits on screen: does not count toward the cap of input commands in a response.
    pub fn draws(&self) -> bool {
        matches!(
            self,
            Command::Mark(_)
                | Command::KeepMarks
                | Command::ClearMarks
                | Command::Erase(_)
                | Command::Strike(_)
                | Command::Follow(_)
                | Command::Cue(..)
                | Command::Glide { .. }
                | Command::Pen(_)
        )
    }

    pub fn uses_keyboard(&self) -> bool {
        matches!(self, Command::Type(_) | Command::Key(_))
    }

    /// Moves the pointer: the patch and the window under the point are checked before sending it.
    pub fn is_pointer(&self) -> bool {
        matches!(
            self,
            Command::Click { .. } | Command::Drag { .. } | Command::Move { .. } | Command::Hold { .. } | Command::Release { .. }
        )
    }

    pub fn is_scroll(&self) -> bool {
        matches!(self, Command::Scroll { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    pub command: Command,
    /// The name the model gives to what it draws (`card@lyrics`), to change it or remove it.
    pub id: Option<String>,
    /// What a drawing has that is not as usual: its colour, its size, how it moves.
    pub style: Style,
}

/// `message` returns to the model; only `code`, a fixed name, goes to the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError {
    pub message: String,
    pub code: &'static str,
}

pub const NOT_A_COMMAND: &str = "not_a_command";
pub const BAD_ARGUMENTS: &str = "bad_arguments";
pub const TOO_LONG: &str = "too_long";
pub const MISSING_VALUE: &str = "missing_value";
pub const BAD_NUMBER: &str = "bad_number";
pub const UNSUPPORTED_VALUE: &str = "unsupported_value";
pub const UNSUPPORTED_KEY: &str = "unsupported_key";
pub const TOO_MANY_VALUES: &str = "too_many_values";

fn err(message: impl Into<String>, code: &'static str) -> CommandError {
    CommandError { message: message.into(), code }
}

#[derive(Clone, Debug)]
pub enum Kind {
    Number,
    Word(&'static [&'static str]),
    Rest,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub help: &'static str,
    pub optional: bool,
}

#[derive(Clone, Debug)]
pub struct CommandSpec {
    pub name: &'static str,
    pub help: String,
    pub params: Vec<Param>,
}

const fn p(name: &'static str, kind: Kind, help: &'static str) -> Param {
    Param { name, kind, help, optional: false }
}

const fn opt(name: &'static str, kind: Kind, help: &'static str) -> Param {
    Param { name, kind, help, optional: true }
}

fn xy() -> Vec<Param> {
    vec![
        p("x", Kind::Number, "Image pixels from the left."),
        p("y", Kind::Number, "Image pixels from the top."),
    ]
}

const CLICK_WHEN: &str = "Click what comes up with exactly this name, such as an entry of the menu that the click before it opens, \
or a button of the page that it brings. It saves a new image: use it whenever you can tell the name, because the user says it \
or because that app always calls it so. Such as click 40 12 and, in the next line, click_when Save as. If nothing with exactly \
that name comes up, nothing is clicked and you get the new image. Never for what sends, buys, deletes or confirms something: \
look at that first. After it, only wait, click_when or done.";

impl CommandSpec {
    /// Commands, each one once: this is where the prompt syntax and parser come from.
    pub fn all(os: Os) -> Vec<CommandSpec> {
        let key_help = match os {
            Os::Windows => "Press one key or chord, such as return, ctrl+a, shift+tab, ctrl+l, win, f5 or numpad1.",
            Os::Linux => "Press one key or chord, such as return, ctrl+a, shift+tab, ctrl+l, f5 or numpad1.",
            // The OVC one.
            Os::Mac => "Press one key or chord, such as return, cmd+a, shift+tab, cmd+comma, f5 or numpad1.",
        };
        let spec = |name: &'static str, help: &str, params: Vec<Param>| CommandSpec { name, help: help.to_string(), params };
        let mut click = xy();
        click.push(opt("kind", Kind::Word(&["left", "right", "double"]), "Default left."));
        let mut drag = xy();
        drag.push(p("to_x", Kind::Number, "Image pixels."));
        drag.push(p("to_y", Kind::Number, "Image pixels."));
        let mut scroll = xy();
        scroll.push(p("direction", Kind::Word(&["up", "down"]), "Where the view moves."));
        scroll.push(opt("amount", Kind::Number, "Lines, not pixels: 1 to 30. Default 5."));
        let mut point = xy();
        point.push(opt("label", Kind::Rest, ""));
        let mut circle = xy();
        circle.push(p("r", Kind::Number, "Radius in image pixels."));
        let xywh = || {
            let mut v = xy();
            v.push(p("w", Kind::Number, ""));
            v.push(p("h", Kind::Number, ""));
            v
        };
        let maybe_xywh = || ["x", "y", "w", "h"].map(|name| opt(name, Kind::Number, "")).to_vec();
        let arrow = vec![
            p("x1", Kind::Number, ""),
            p("y1", Kind::Number, ""),
            p("x2", Kind::Number, ""),
            p("y2", Kind::Number, ""),
        ];
        let mut callout = xy();
        callout.push(p("text", Kind::Rest, ""));
        let with_text = |mut v: Vec<Param>| {
            let mut all = xy();
            all.append(&mut v);
            all.push(p("text", Kind::Rest, ""));
            all
        };
        // The marks and the guides.
        let marks = vec![
            spec("point", "Point at a place without clicking: a ring there, with an optional short label.", point),
            spec("circle", "Draw a circle around a place.", circle),
            spec("box", "Draw a rectangle around an area: its top left corner, width and height.", xywh()),
            spec("arrow", "Draw an arrow from x1 y1 to x2 y2.", arrow),
            spec("highlight", "Mark an area like a highlighter pen, such as a line of text to underline.", xywh()),
            spec("callout", "Put a short text box on the screen, pointing at x y.", callout),
            spec("keep_marks", "Keep your marks on the screen until the user removes them.", vec![]),
            spec("clear_marks", "Remove all your marks from the screen.", vec![]),
            // Live guides.
            spec("card", "A dark card of text with its top left corner at x y: the first line is its title, more lines after \\n. For lyrics, notes, instructions or a summary, placed on an empty part of the screen.", with_text(vec![])),
            spec("pill", "A short label in a dark pill with its top left corner at x y.", with_text(vec![])),
            spec("now", "A pill that says it is the moment, NOW by default, and goes away by itself.", {
                let mut v = xy();
                v.push(opt("text", Kind::Rest, ""));
                v
            }),
            spec("step", "A numbered circle centred at x y, with an optional short instruction to its right: put it on an empty spot, such as below its target, so neither covers a control or text.", {
                let mut v = xy();
                v.push(p("n", Kind::Number, "The step number."));
                v.push(opt("text", Kind::Rest, ""));
                v
            }),
            spec("check", "A green tick at x y.", xy()),
            spec("cross", "A red cross at x y.", xy()),
            spec("word", "One word, syllable or beat: a tick at x, where it must happen on the followed line, and the word below it at y. It lights up when the line reaches x.", with_text(vec![])),
            spec("follow", "Watch the area x y w h along which a vertical line moves (a playback cursor or a progress bar), so words light up and on_line commands run exactly on time. Give the whole height of the track.", xywh()),
            spec("on_line", "Run a drawing command (or erase or strike) when the followed line reaches image column x, such as: on_line 640 now 600 300 NOW", vec![p("x", Kind::Number, ""), p("command", Kind::Rest, "")]),
            spec("after_ms", "Run a drawing command after ms milliseconds.", vec![p("ms", Kind::Number, ""), p("command", Kind::Rest, "")]),
            spec("on_click", "Run a drawing command when the user clicks inside x y w h: the next step of a walk whose targets are all visible already. Areas are armed one at a time, in order.", {
                let mut v = xywh();
                v.push(p("command", Kind::Rest, ""));
                v
            }),
            spec("erase", "Remove the mark with that id.", vec![p("id", Kind::Rest, "")]),
            spec("strike", "Cross out and tick the mark with that id, such as a finished step.", vec![p("id", Kind::Rest, "")]),
            spec("wait_user", "Wait for the user to do the step you showed, with a click inside x y w h if given; then your marks are removed and you get a new image to show the next step. Never clicks for them. Last line of a reply.", maybe_xywh()),
            spec("wait_keys", "The same for a step done with the keyboard, such as typing a name or pressing a shortcut: it ends when they pause, and clicks do not count. Last line of a reply.", vec![]),
        ];
        let mut all = vec![
            spec("click", "Click a point.", click),
            spec("drag", "Press at x y, release at to_x to_y.", drag),
            spec("scroll", "Scroll at a point.", scroll),
            spec(
                "type",
                "Type text into the focused field. A line break presses Return.",
                vec![p("text", Kind::Rest, "Exact text.")],
            ),
            spec("key", key_help, vec![p("keys", Kind::Rest, "Joined with +.")]),
            spec("open_app", "Open an app or bring it to the front.", vec![p("name", Kind::Rest, "App name.")]),
            spec("wait", "Wait for the screen to change.", vec![p("ms", Kind::Number, "Milliseconds, up to 5000.")]),
            spec("move", "Move the pointer without clicking, for example to show a menu or tooltip.", xy()),
            spec(
                "hold",
                "Press the mouse button and keep it down. Only move, wait and release may follow; it is let go at the end of your reply at the latest. Use drag for a plain drag.",
                xy(),
            ),
            spec("release", "Let go of the held mouse button at a point.", xy()),
            spec("list_apps", "Get the names of the running apps. Last line of a reply.", vec![]),
            spec(
                "inspect",
                "Get a new image of the screen, and with x y w h also that part of it in full resolution, to read small text. Last line of a reply.",
                vec![
                    opt("x", Kind::Number, ""),
                    opt("y", Kind::Number, ""),
                    opt("w", Kind::Number, ""),
                    opt("h", Kind::Number, ""),
                ],
            ),
            spec(
                "note",
                "Remember what an image shows for later turns; earlier images are not kept. Write it before you scroll or move on from what you will need. Does not end the reply.",
                vec![p("text", Kind::Rest, "")],
            ),
            spec(
                "notes_rewrite",
                "Replace all your notes with a shorter version of them, when they are nearly full.",
                vec![p("text", Kind::Rest, "")],
            ),
            spec(
                "learn",
                "Save one short lesson in English for later tasks on this computer, only when the user asks you to remember something, such as how they want a thing done. Not what this task is about. Does not end the reply.",
                vec![p("text", Kind::Rest, "")],
            ),
            spec(
                "lessons_rewrite",
                "Replace all lessons with a shorter version of them in English, when they are nearly full or one is wrong.",
                vec![p("text", Kind::Rest, "")],
            ),
            spec(
                "answer",
                "End the task by showing the user your reply, such as a summary or the answer to a question, in their language, in a bubble on the screen. x y: a point on what the reply is about, such as the article, chart, message or setting, so the bubble appears next to it. Leave them out only when the reply is about nothing on the screen. Last line of a reply.",
                vec![opt("x", Kind::Number, ""), opt("y", Kind::Number, ""), p("text", Kind::Rest, "")],
            ),
            spec(
                "ask_user",
                "Ask the user one short question, in their language, only when what to send or type is missing, or when a wrong guess could not be taken back, such as sending, deleting, buying or sharing the wrong thing. Last line of a reply.",
                vec![p("question", Kind::Rest, "")],
            ),
            spec("done", "The image shows that the instruction is finished, or nothing needs doing.", vec![]),
            spec(
                "finish",
                "End without success: unverified when everything was sent but the image does not show whether it worked, stuck when you cannot go on.",
                vec![p("status", Kind::Word(&["unverified", "stuck"]), ""), p("remark", Kind::Rest, "")],
            ),
            spec(
                "cancel_current_task",
                "The user's newest words tell you to stop or drop the work you are doing for them. It ends the task at once and nothing after it runs. Not for cancelling something inside an app, such as a Cancel button, an order or a meeting: that is ordinary work. Not for words that only mention or quote stopping, or that are text to type.",
                vec![],
            ),
        ];
        // Only where the app can look for a control by its name.
        if os != Os::Linux {
            let after = all.iter().position(|s| s.name == "wait").map_or(all.len(), |wait| wait + 1);
            all.insert(after, spec("click_when", CLICK_WHEN, vec![p("name", Kind::Rest, "Its name on the screen.")]));
        }
        // The marks, before the ones that end the task.
        let at = all.iter().position(|s| s.name == "answer").unwrap_or(all.len());
        all.splice(at..at, marks.into_iter().chain(drawing::specs()));
        all
    }

    pub fn usage(&self) -> String {
        let mut s = String::from(self.name);
        for param in &self.params {
            if param.optional {
                s.push_str(&format!(" [{}]", param.name));
            } else {
                s.push_str(&format!(" <{}>", param.name));
            }
        }
        s.push_str(" - ");
        s.push_str(&self.help);
        for param in &self.params {
            if let Kind::Word(words) = param.kind {
                s.push_str(&format!(" {}: {}.", param.name, words.join("|")));
            }
        }
        s
    }
}

pub const COMMAND_NAMES: [&str; 56] = [
    "click",
    "drag",
    "scroll",
    "type",
    "key",
    "open_app",
    "wait",
    "click_when",
    "move",
    "hold",
    "release",
    "list_apps",
    "inspect",
    "note",
    "notes_rewrite",
    "learn",
    "lessons_rewrite",
    "point",
    "circle",
    "box",
    "arrow",
    "highlight",
    "callout",
    "keep_marks",
    "clear_marks",
    "card",
    "pill",
    "now",
    "step",
    "check",
    "cross",
    "word",
    "follow",
    "on_line",
    "after_ms",
    "on_click",
    "erase",
    "strike",
    "wait_user",
    "wait_keys",
    "line",
    "path",
    "polygon",
    "ellipse",
    "text",
    "spotlight",
    "zoom",
    "countdown",
    "glide",
    "pen",
    "answer",
    "ask_user",
    "done",
    "finish",
    "cancel_current_task",
    // Reserved for tests: the model never writes it.
    "",
];

fn is_known(name: &str) -> bool {
    !name.is_empty() && COMMAND_NAMES.contains(&name)
}

/// Key names the model can use, mapped to `KeyChord` names.
fn key_alias(name: &str) -> &str {
    // On Mac, Cmd is its own key (the logo key), and Control, Control.
    if cfg!(target_os = "macos") {
        match name {
            "command" | "cmd" | "meta" | "super" | "windows" | "logo" | "win" => return "cmd",
            "control" => return "ctrl",
            _ => {}
        }
    }
    match name {
        "command" | "cmd" | "control" => "ctrl",
        "meta" | "super" | "windows" | "logo" => "win",
        "option" | "opt" => "alt",
        "enter" => "return",
        "esc" => "escape",
        // «delete» is Del, like on a PC keyboard; the Mac name for Del also works.
        "del" | "forwarddelete" => "delete",
        "page_up" => "pageup",
        "page_down" => "pagedown",
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        "backtick" => "grave",
        "forward_delete" => "delete",
        "ins" => "insert",
        "print" | "print_screen" | "prtsc" | "prtscn" => "printscreen",
        other => other,
    }
}

pub fn parse_chord(text: &str) -> Result<KeyChord, CommandError> {
    let trimmed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parts: Vec<String> = trimmed
        .split('+')
        .filter(|s| !s.is_empty())
        .map(|part| key_alias(&part.to_lowercase()).to_string())
        .collect();
    // "+" separates keys: "ctrl++" or a lone "+" is the plus key.
    if trimmed == "+" || trimmed.ends_with("++") {
        parts.push("plus".into());
    }
    let mut seen = std::collections::HashSet::new();
    let unique = parts.iter().all(|p| seen.insert(p.clone()));
    let short: String = text.chars().take(30).collect();
    match (unique, KeyChord::parse(&parts.join("+"))) {
        (true, Some(chord)) if !parts.is_empty() => Ok(chord),
        _ => Err(err(format!("key: cannot press {short}"), UNSUPPORTED_KEY)),
    }
}

fn number(name: &str, key: &str, value: Option<&Value>) -> Result<f64, CommandError> {
    match value {
        Some(Value::Num(v)) if v.is_finite() => Ok(*v),
        None => Err(err(format!("{name}: {key} must be a number"), MISSING_VALUE)),
        _ => Err(err(format!("{name}: {key} must be a number"), BAD_NUMBER)),
    }
}

fn text(name: &str, key: &str, value: Option<&Value>) -> Result<String, CommandError> {
    match value {
        Some(Value::Text(s)) if !s.is_empty() => Ok(s.clone()),
        _ => Err(err(format!("{name}: {key} is missing"), MISSING_VALUE)),
    }
}

#[derive(Clone, Debug)]
enum Value {
    Num(f64),
    Text(String),
}

type Args = Vec<(&'static str, Value)>;

fn get<'a>(args: &'a Args, key: &str) -> Option<&'a Value> {
    args.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn build(name: &str, args: &Args) -> Result<Command, CommandError> {
    let n = |k: &str| number(name, k, get(args, k));
    let t = |k: &str| text(name, k, get(args, k));
    Ok(match name {
        "click" => {
            let kind = match get(args, "kind") {
                None => ClickKind::Left,
                Some(_) => match t("kind")?.as_str() {
                    "left" => ClickKind::Left,
                    "right" => ClickKind::Right,
                    "double" => ClickKind::Double,
                    _ => return Err(err(format!("{name}: kind must be left or right or double"), UNSUPPORTED_VALUE)),
                },
            };
            Command::Click { x: n("x")?, y: n("y")?, kind }
        }
        "drag" => Command::Drag { x: n("x")?, y: n("y")?, to_x: n("to_x")?, to_y: n("to_y")? },
        "scroll" => {
            let amount = if get(args, "amount").is_none() { 5.0 } else { n("amount")? };
            let (x, y) = (n("x")?, n("y")?);
            let direction = match t("direction")?.as_str() {
                "up" => Direction::Up,
                "down" => Direction::Down,
                _ => return Err(err(format!("{name}: direction must be up or down"), UNSUPPORTED_VALUE)),
            };
            Command::Scroll { x, y, direction, amount: amount.clamp(1.0, 30.0) as i32 }
        }
        "type" => Command::Type(t("text")?),
        "key" => Command::Key(parse_chord(&t("keys")?)?),
        "open_app" => Command::OpenApp(t("name")?),
        "wait" => Command::Wait { ms: n("ms")?.clamp(0.0, 5000.0) as u32 },
        "click_when" => Command::ClickWhen(unquote(&t("name")?)),
        "move" => Command::Move { x: n("x")?, y: n("y")? },
        "hold" => Command::Hold { x: n("x")?, y: n("y")? },
        "release" => Command::Release { x: n("x")?, y: n("y")? },
        "list_apps" => Command::ListApps,
        "inspect" => {
            if get(args, "x").is_none() {
                Command::Inspect(None)
            } else {
                Command::Inspect(Some(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?)))
            }
        }
        "ask_user" => Command::AskUser(t("question")?),
        "note" => Command::Note(t("text")?),
        "notes_rewrite" => Command::RewriteNotes(t("text")?),
        "learn" => Command::Learn(t("text")?),
        "lessons_rewrite" => Command::RewriteLessons(t("text")?),
        "answer" => {
            let at = if get(args, "x").is_none() { None } else { Some(Point::new(n("x")?, n("y")?)) };
            Command::Answer(t("text")?, at)
        }
        "point" => {
            let label = match get(args, "label") {
                Some(Value::Text(s)) => Some(unquote(s)).filter(|s| !s.is_empty()),
                _ => None,
            };
            Command::Mark(Shape::Point { at: Point::new(n("x")?, n("y")?), label })
        }
        "circle" => Command::Mark(Shape::Circle { center: Point::new(n("x")?, n("y")?), r: n("r")? }),
        "box" => Command::Mark(Shape::Box(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?))),
        "highlight" => Command::Mark(Shape::Highlight(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?))),
        "arrow" => Command::Mark(Shape::Arrow { from: Point::new(n("x1")?, n("y1")?), to: Point::new(n("x2")?, n("y2")?) }),
        "callout" => {
            let at = Point::new(n("x")?, n("y")?);
            let text = unquote(&t("text")?);
            if text.is_empty() {
                return Err(err(format!("{name}: text is missing"), MISSING_VALUE));
            }
            Command::Mark(Shape::Callout { at, text })
        }
        "keep_marks" => Command::KeepMarks,
        "clear_marks" => Command::ClearMarks,
        "card" | "pill" | "word" => {
            let at = Point::new(n("x")?, n("y")?);
            let text = unquote(&t("text")?);
            if text.is_empty() {
                return Err(err(format!("{name}: text is missing"), MISSING_VALUE));
            }
            Command::Mark(match name {
                "card" => Shape::Card { at, text },
                "pill" => Shape::Pill { at, text },
                _ => Shape::Word { at, text },
            })
        }
        "now" => {
            let at = Point::new(n("x")?, n("y")?);
            let text = optional_text(get(args, "text")).unwrap_or_else(|| "NOW".into());
            Command::Mark(Shape::Now { at, text })
        }
        "step" => {
            let at = Point::new(n("x")?, n("y")?);
            let number = n("n")?.clamp(0.0, 999.0) as u32;
            Command::Mark(Shape::Step { at, n: number, text: optional_text(get(args, "text")) })
        }
        "check" => Command::Mark(Shape::Check { at: Point::new(n("x")?, n("y")?) }),
        "cross" => Command::Mark(Shape::Cross { at: Point::new(n("x")?, n("y")?) }),
        "follow" => Command::Follow(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?)),
        "erase" => Command::Erase(mark_id(&t("id")?).ok_or_else(|| err(format!("{name}: not an id"), BAD_ARGUMENTS))?),
        "strike" => Command::Strike(mark_id(&t("id")?).ok_or_else(|| err(format!("{name}: not an id"), BAD_ARGUMENTS))?),
        "wait_user" => {
            if get(args, "x").is_none() {
                Command::WaitUser(None)
            } else {
                Command::WaitUser(Some(Rect::new(n("x")?, n("y")?, n("w")?, n("h")?)))
            }
        }
        "wait_keys" => Command::WaitKeys,
        "done" => Command::Done,
        "finish" => {
            let kind = match t("status")?.as_str() {
                "unverified" => FinishKind::Unverified,
                "stuck" => FinishKind::Stuck,
                _ => return Err(err(format!("{name}: status must be unverified or stuck"), UNSUPPORTED_VALUE)),
            };
            let remark = match get(args, "remark") {
                Some(Value::Text(s)) => s.clone(),
                _ => String::new(),
            };
            Command::Finish(kind, remark)
        }
        "cancel_current_task" => Command::CancelCurrentTask,
        _ => return Err(err(format!("unknown command {name}"), BAD_ARGUMENTS)),
    })
}

fn params_of(name: &str) -> Vec<Param> {
    // Parameters are OS-agnostic; only the `key` help is.
    CommandSpec::all(Os::Windows)
        .into_iter()
        .find(|s| s.name == name)
        .map(|s| s.params)
        .unwrap_or_default()
}

const MULTILINE: [&str; 4] = ["note", "notes_rewrite", "learn", "lessons_rewrite"];
/// Marks with text after the numbers.
const MARK_TEXTS: [&str; 7] = ["point", "callout", "card", "pill", "word", "now", "step"];
/// Named drawing commands (`command@name`).
const DRAWINGS: [&str; 13] = ["point", "circle", "box", "arrow", "highlight", "callout", "card", "pill", "now", "step", "check", "cross", "word"];
/// Common words: if not followed by numbers (or a single name), it is prose, not a command.
const PROSE_LIKE: [&str; 7] = ["card", "pill", "now", "step", "check", "cross", "word"];

fn mark_id(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c| c == '@' || c == '.' || c == ',');
    let ok = !t.is_empty() && t.len() <= 32 && t.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c));
    ok.then(|| t.to_string())
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Text(s)) => Some(unquote(s)).filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Separated `command@name`. None: not a command (a name in something that is not drawn).
fn split_id(head: &str) -> Option<(&str, Option<String>)> {
    match head.split_once('@') {
        None => Some((head, None)),
        Some((name, id)) => {
            if !DRAWINGS.contains(&name) && !drawing::can_be_named(name) {
                return None;
            }
            Some((name, Some(mark_id(id)?)))
        }
    }
}

/// `on_line x command…`, `after_ms ms command…` and `on_click x y w h command…`: the command, which can only draw or erase.
fn cue(name: &str, rest: &str) -> Result<Command, CommandError> {
    let count = if name == "on_click" { 4 } else { 1 };
    let words: Vec<&str> = rest.split(' ').filter(|s| !s.is_empty()).collect();
    if words.len() <= count {
        return Err(err(format!("{name}: the command to run is missing"), MISSING_VALUE));
    }
    let mut numbers = [0.0; 4];
    for (i, word) in words.iter().take(count).enumerate() {
        numbers[i] = word
            .trim_matches(|c| ",();".contains(c))
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| err(format!("{name}: a number is missing"), BAD_NUMBER))?;
    }
    let inner = Step::parse(skip_words(rest, count).trim_start_matches(' '))?;
    let allowed = matches!(inner.command, Command::Mark(_) | Command::Erase(_) | Command::Strike(_) | Command::Glide { .. });
    if !allowed {
        return Err(err(format!("{name}: it can only draw, erase or strike"), UNSUPPORTED_VALUE));
    }
    let on = match name {
        "on_line" => CueOn::Line(numbers[0]),
        "after_ms" => CueOn::After(numbers[0].clamp(0.0, 600_000.0)),
        _ => CueOn::Click(Rect::new(numbers[0], numbers[1], numbers[2], numbers[3])),
    };
    Ok(Command::Cue(on, Box::new(inner)))
}

/// Text without its surrounding quotes, if any: "…", «…», “…”, '…', ‘…’ or `…`.
fn unquote(text: &str) -> String {
    let t = text.trim();
    for (open, close) in [('"', '"'), ('«', '»'), ('“', '”'), ('\'', '\''), ('‘', '’'), ('`', '`')] {
        if t.chars().count() >= 2 && t.starts_with(open) && t.ends_with(close) {
            let inner = &t[open.len_utf8()..t.len() - close.len_utf8()];
            return inner.trim().to_string();
        }
    }
    t.to_string()
}

impl Step {
    /// A line of compact text, e.g. `click 640 400 double`, `key return`, `type hola\n`.
    pub fn parse(raw: &str) -> Result<Step, CommandError> {
        if raw.chars().count() > 2000 {
            return Err(err("line too long", TOO_LONG));
        }
        let line = normalize(raw);
        let head: String = line.chars().take_while(|c| *c != ' ').collect();
        let prose = || {
            let short: String = head.chars().take(20).collect();
            err(format!("not a command, ignored: {short}"), NOT_A_COMMAND)
        };
        let Some((name, id)) = split_id(&head) else { return Err(prose()) };
        let name = name.to_string();
        if !is_known(&name) {
            return Err(prose());
        }
        let rest: &str = if line.len() > head.len() { &line[head.len() + 1..] } else { "" };
        if drawing::OWN.contains(&name.as_str()) {
            return drawing::read(&name, rest, id)?.ok_or_else(prose);
        }
        // The options of a drawing go apart: what is left is read as always.
        let (plain, style) = if DRAWINGS.contains(&name.as_str()) { drawing::options(rest) } else { Default::default() };
        let rest = if DRAWINGS.contains(&name.as_str()) { plain.as_str() } else { rest };
        if let Some(shape) = drawing::bent_arrow(rest).filter(|_| name == "arrow") {
            return Ok(Step { name, command: Command::Mark(shape), id, style });
        }
        let first = rest.split(' ').find(|s| !s.is_empty()).unwrap_or("");
        if PROSE_LIKE.contains(&name.as_str()) && first.trim_matches(|c| ",();".contains(c)).parse::<f64>().is_err() {
            return Err(prose());
        }
        if matches!(name.as_str(), "erase" | "strike") && rest.split_whitespace().count() != 1 {
            return Err(prose());
        }
        if matches!(name.as_str(), "on_line" | "after_ms" | "on_click") {
            let command = cue(&name, rest)?;
            return Ok(Step { name, command, id: None, style });
        }
        let params = params_of(&name);
        let mut args: Args = Vec::new();
        if name == "answer" {
            // The dot is optional, so the response can start immediately, even with a number.
            let parts: Vec<&str> = rest.split(' ').filter(|s| !s.is_empty()).collect();
            let mut used = false;
            if parts.len() >= 3 {
                if let (Ok(x), Ok(y)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
                    // The text starts after the two numbers, with its spaces.
                    let after = skip_words(rest, 2);
                    args.push(("x", Value::Num(x)));
                    args.push(("y", Value::Num(y)));
                    args.push(("text", Value::Text(unescape(after.trim_matches(' ')))));
                    used = true;
                }
            }
            if !used {
                args.push(("text", Value::Text(unescape(rest.trim_matches(' ')))));
            }
        } else if let Some(first) = params.first().filter(|p| matches!(p.kind, Kind::Rest)) {
            // The written text keeps its spaces; the rest may have newlines but no surrounding spaces.
            let value = if name == "type" {
                unescape(rest)
            } else if MULTILINE.contains(&name.as_str()) {
                unescape(rest.trim_matches(' '))
            } else {
                rest.trim_matches(' ').to_string()
            };
            args.push((first.name, Value::Text(value)));
        } else {
            let limit = if matches!(params.last().map(|p| &p.kind), Some(Kind::Rest)) {
                params.len().saturating_sub(1)
            } else {
                usize::MAX
            };
            let words = split_limited(rest, limit);
            // `done` can have a comment after it, and `wait_keys` a place, like `wait_user`; other commands must match
            // their syntax.
            if words.len() > params.len() && !matches!(name.as_str(), "done" | "wait_keys") {
                return Err(err(format!("{name}: too many values"), TOO_MANY_VALUES));
            }
            for (param, word) in params.iter().zip(words.iter()) {
                match param.kind {
                    // Commas and parentheses around a number are redundant: «point (640, 400) Precio».
                    Kind::Number => {
                        let number = word.trim_matches(|c| ",();".contains(c));
                        args.push((param.name, Value::Num(number.parse::<f64>().unwrap_or(f64::NAN))));
                    }
                    // The text of a mark can have line breaks, like a note.
                    Kind::Rest if MARK_TEXTS.contains(&name.as_str()) => {
                        args.push((param.name, Value::Text(unescape(word.trim_matches(' ')))));
                    }
                    _ => args.push((param.name, Value::Text(word.clone()))),
                }
            }
        }
        let command = build(&name, &args)?;
        Ok(Step { name, command, id, style })
    }

    /// The verb shown in the capsule and the timings.
    pub fn verb(&self) -> &str {
        match &self.command {
            Command::Click { kind, .. } => match kind {
                ClickKind::Left => "click",
                ClickKind::Double => "double_click",
                ClickKind::Right => "right_click",
            },
            Command::ClickWhen(_) => "click",
            _ => &self.name,
        }
    }

    pub fn coordinates(&self) -> Vec<Point> {
        match &self.command {
            Command::Click { x, y, .. }
            | Command::Scroll { x, y, .. }
            | Command::Move { x, y }
            | Command::Hold { x, y }
            | Command::Release { x, y } => vec![Point::new(*x, *y)],
            Command::Drag { x, y, to_x, to_y } => vec![Point::new(*x, *y), Point::new(*to_x, *to_y)],
            _ => vec![],
        }
    }

    /// Where the command lands: a click, or the start of a drag or a held button.
    pub fn pressed_at(&self) -> Option<Point> {
        match &self.command {
            Command::Click { x, y, .. } | Command::Drag { x, y, .. } | Command::Hold { x, y } => Some(Point::new(*x, *y)),
            _ => None,
        }
    }

    /// The command points to a spot in the image the model saw, even if it does not send input there.
    pub fn has_point(&self) -> bool {
        match &self.command {
            Command::Inspect(r) => r.is_some(),
            Command::Answer(_, p) => p.is_some(),
            Command::Mark(_) | Command::Follow(_) | Command::Cue(..) | Command::Glide { .. } => true,
            Command::WaitUser(r) => r.is_some(),
            _ => !self.coordinates().is_empty(),
        }
    }
}

/// What a `scroll` line asked for when it exceeded what a single scroll can do.
pub fn capped_scroll(line: &str) -> Option<f64> {
    let n = normalize(line);
    let words: Vec<&str> = n.split(' ').filter(|s| !s.is_empty()).collect();
    if words.first() != Some(&"scroll") || words.len() < 5 {
        return None;
    }
    let asked: f64 = words[4].parse().ok()?;
    (asked > 30.0).then_some(asked)
}

/// The command that started a rejected line, used as a fixed name for the log.
pub fn known_name(raw: &str) -> Option<&'static str> {
    let head: String = raw.chars().take(200).collect();
    let n = normalize(&head);
    let head: String = n.chars().take_while(|c| *c != ' ').collect();
    let name = split_id(&head).map_or(head.as_str(), |s| s.0);
    COMMAND_NAMES.iter().copied().find(|c| !c.is_empty() && *c == name)
}

/// `screen <n>`: what comes next is for that monitor. These are the words after `screen`, without what surrounds them. It is not
/// among the commands of the fixed instructions, because it only means something with several monitors: there, the brain asks
/// this about each line before reading it as a command.
pub fn chosen_screen(raw: &str) -> Option<String> {
    let line = normalize(raw).to_lowercase();
    let rest = line.strip_prefix("screen").filter(|r| r.starts_with([' ', ':']))?;
    let words: Vec<&str> = rest.split(|c| " <>().,;:".contains(c)).filter(|w| !w.is_empty()).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Prose or a list item. After a note, this is more note text with real line breaks.
pub fn reads_as_text(line: &str) -> bool {
    let line = line.trim_matches(|c| c == ' ' || c == '\t');
    known_name(line).is_none() || list_marker_len(line).is_some()
}

/// Byte length of a list marker at the start: `- `, `* `, `• `, `1. `, `12) `.
fn list_marker_len(line: &str) -> Option<usize> {
    let mut chars = line.char_indices().peekable();
    let (_, c) = *chars.peek()?;
    let after_marker = if c == '-' || c == '*' || c == '\u{2022}' {
        chars.next();
        c.len_utf8()
    } else {
        let mut digits = 0;
        let mut end = 0;
        while let Some((i, d)) = chars.peek().copied() {
            if d.is_ascii_digit() && digits < 2 {
                digits += 1;
                end = i + 1;
                chars.next();
            } else {
                break;
            }
        }
        if digits == 0 {
            return None;
        }
        match chars.next() {
            Some((i, '.')) | Some((i, ')')) => i + 1,
            _ => {
                let _ = end;
                return None;
            }
        }
    };
    // At least one space after.
    let rest = &line[after_marker..];
    let spaces = rest.len() - rest.trim_start_matches(|c: char| c.is_whitespace()).len();
    (spaces > 0).then_some(after_marker + spaces)
}

const POINTER_VERBS: [&str; 8] = ["click", "drag", "scroll", "wait", "move", "hold", "release", "inspect"];

fn starts_with_pointer_verb(line: &str) -> bool {
    POINTER_VERBS.iter().any(|v| {
        line.starts_with(v)
            && line[v.len()..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    })
}

/// Strips harmless formatting models add around a command: list markers, backticks, and commas, parentheses, or a
/// final period around coordinates. The text to type never changes.
pub fn normalize(raw: &str) -> String {
    // Only the leading space is removed: one at the end may be part of the text.
    let trimmed_cr = raw.trim_matches('\r');
    let mut line: String = trimmed_cr.trim_start_matches([' ', '\t']).to_string();
    if line.chars().count() >= 2 && line.starts_with('`') && line.ends_with('`') && !line.starts_with("```") {
        line = line[1..line.len() - 1].trim_matches(' ').to_string();
    }
    if let Some(len) = list_marker_len(&line) {
        line = line[len..].to_string();
    }
    let pointer = starts_with_pointer_verb(&line);
    if pointer {
        line = line.chars().map(|c| if ",()".contains(c) { ' ' } else { c }).collect();
    }
    if pointer || line.starts_with("key ") || line.starts_with("open_app ") {
        // A "." or ";" right after "+" or the verb is the key itself, as in key ctrl+. or key ;
        while let Some(last) = line.chars().last().filter(|c| ".;".contains(*c)) {
            let before = line[..line.len() - last.len_utf8()].chars().last().unwrap_or(' ');
            if line.starts_with("key ") && " +".contains(before) {
                break;
            }
            line.pop();
        }
        line = line.trim_matches(' ').to_string();
    }
    line
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut escaped = false;
    for c in text.chars() {
        if escaped {
            match c {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else {
            out.push(c);
        }
    }
    if escaped {
        out.push('\\');
    }
    out
}

/// Splits by spaces into at most `limit + 1` pieces (the last one keeps the rest), with no empty pieces.
fn split_limited(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start_matches(' ');
    while !rest.is_empty() {
        if out.len() == limit {
            out.push(rest.to_string());
            break;
        }
        match rest.find(' ') {
            Some(i) => {
                out.push(rest[..i].to_string());
                rest = rest[i..].trim_start_matches(' ');
            }
            None => {
                out.push(rest.to_string());
                break;
            }
        }
    }
    out
}

/// The text after the first `n` words.
fn skip_words(text: &str, n: usize) -> &str {
    let mut rest = text.trim_start_matches(' ');
    for _ in 0..n {
        match rest.find(' ') {
            Some(i) => rest = rest[i..].trim_start_matches(' '),
            None => return "",
        }
    }
    rest
}

/// Converts streaming text chunks into complete lines.
#[derive(Default)]
pub struct LineAssembler {
    buffer: String,
}

impl LineAssembler {
    pub fn push(&mut self, piece: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for c in piece.chars() {
            if c == '\n' {
                lines.extend(self.flush());
            } else {
                self.buffer.push(c);
            }
        }
        lines
    }

    /// The last line may lack a newline. Only when the response ended successfully.
    pub fn flush(&mut self) -> Vec<String> {
        let line = std::mem::take(&mut self.buffer);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            vec![]
        } else {
            vec![line.trim_end_matches('\r').to_string()]
        }
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(line: &str) -> Command {
        Step::parse(line).unwrap().command
    }

    #[test]
    fn a_link_goes_after_the_name_of_the_app() {
        for (asked, name, link) in [
            ("Reminders", "Reminders", None),
            ("Google Maps", "Google Maps", None),
            ("WhatsApp https://wa.me/447700900123?text=a b", "WhatsApp", Some("https://wa.me/447700900123?text=a b")),
            // As it is written after a dash or in brackets.
            ("Waze (https://waze.com/ul?q=Toledo)", "Waze", Some("https://waze.com/ul?q=Toledo")),
            ("YouTube: HTTPS://www.youtube.com/results?search_query=a", "YouTube", Some("HTTPS://www.youtube.com/results?search_query=a")),
            // Without its beginning it is one too, and what it says is as much of the user.
            ("WhatsApp wa.me/447700900123?text=a b", "WhatsApp", Some("wa.me/447700900123?text=a b")),
            ("WhatsApp https:/wa.me/447700900123?text=a b", "WhatsApp", Some("https:/wa.me/447700900123?text=a b")),
            ("WhatsApp (wa.me/447700900123)", "WhatsApp", Some("wa.me/447700900123")),
            ("Mensajes — sms:7700900123", "Mensajes", Some("sms:7700900123")),
            ("Mail mailto:ana@example.org?subject=a b", "Mail", Some("mailto:ana@example.org?subject=a b")),
            ("WhatsApp whatsapp:send?text=a b", "WhatsApp", Some("whatsapp:send?text=a b")),
            ("FaceTime (facetime:ana@example.org)", "FaceTime", Some("facetime:ana@example.org")),
            ("Telegram tg:resolve?domain=nobodycanhaveanameaslongasthisone", "Telegram", Some("tg:resolve?domain=nobodycanhaveanameaslongasthisone")),
            ("AC/DC", "AC/DC", None),
            ("draw.io", "draw.io", None),
            ("Half-Life: Alyx", "Half-Life: Alyx", None),
            ("Re:Zero", "Re:Zero", None),
            ("notas: compra", "notas: compra", None),
            ("C:/Games/a.exe", "C:/Games/a.exe", None),
            // Whatever the scheme is, it is a link and not a part of the name.
            ("WhatsApp whatsapp://send?phone=447700900123", "WhatsApp", Some("whatsapp://send?phone=447700900123")),
            ("Música «itms-apps://a»", "Música «", Some("itms-apps://a»")),
            ("https://wa.me/447700900123", "", Some("https://wa.me/447700900123")),
            ("://", "", Some("://")),
        ] {
            assert_eq!(app_and_link(asked), (name, link), "{asked}");
        }
    }

    #[test]
    fn what_cannot_be_undone_waits_for_the_end_of_the_sentence() {
        for line in ["key return", "key enter", "key ctrl+enter", "key shift+return", "key numpadenter", "key del", "key alt+f4", "key ctrl+w", "key ctrl+q", "key super+w", "key super+backspace", "type hola\\n"] {
            assert!(step(line).commits(), "{line}");
        }
        for line in ["key backspace", "key ctrl+l", "key tab", "key w", "key f4", "type hola", "click 1 2", "open_app Calculadora", "scroll 1 2 down 3"] {
            assert!(!step(line).commits(), "{line}");
        }
    }

    #[test]
    fn print_screen_has_its_names() {
        for name in ["printscreen", "Print Screen", "print_screen", "PrtSc", "prtscn", "print"] {
            assert_eq!(parse_chord(name).unwrap().key, "printscreen", "{name}");
        }
        assert_eq!(parse_chord("alt+printscreen").unwrap(), KeyChord { modifiers: vec![Modifier::Alt], key: "printscreen".into() });
    }

    /// The app looks for what it clicks by its name, and only offers it where it can.
    #[test]
    fn a_click_can_wait_for_what_it_clicks() {
        for line in ["click_when Save as", "click_when \"Save as\"", "`click_when Save as`", "- click_when «Save as»"] {
            assert_eq!(step(line), Command::ClickWhen("Save as".into()), "{line}");
        }
        assert!(step("click_when OK").sends_input() && !step("click_when OK").uses_keyboard());
        assert!(Step::parse("click_when").is_err());
        let is_offered = |os| CommandSpec::all(os).iter().any(|s| s.name == "click_when");
        assert!(is_offered(Os::Windows) && is_offered(Os::Mac) && !is_offered(Os::Linux));
    }

    // The names of the keys of a PC; those of a Mac have their own test in `safety`.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn delete_is_the_delete_key_of_a_pc() {
        // To delete a file in the Explorer, the model sent «key delete», and the backspace key (the Mac name) came
        // out, which there goes up a folder.
        for (name, key) in [("delete", "delete"), ("del", "delete"), ("forwarddelete", "delete"), ("backspace", "backspace")] {
            assert_eq!(parse_chord(name).unwrap().key, key, "{name}");
        }
        assert_eq!(crate::keys::windows_key("delete"), Some(crate::keys::WinKey::Code { vk: 0x2E, extended: true }));
        assert_eq!(crate::keys::windows_key("backspace"), Some(crate::keys::WinKey::Code { vk: 0x08, extended: false }));
        assert!(step("key delete").commits());
        assert!(crate::core::safety::is_blocked_chord(&parse_chord("ctrl+alt+backspace").unwrap()));
        assert!(crate::core::safety::is_blocked_chord(&parse_chord("ctrl+alt+delete").unwrap()));
    }

    #[test]
    fn clicks_and_kinds() {
        assert_eq!(step("click 640 400"), Command::Click { x: 640.0, y: 400.0, kind: ClickKind::Left });
        assert_eq!(step("click 640 400 double"), Command::Click { x: 640.0, y: 400.0, kind: ClickKind::Double });
        assert_eq!(step("- click (640, 400)."), Command::Click { x: 640.0, y: 400.0, kind: ClickKind::Left });
        assert_eq!(step("`click 1 2 right`"), Command::Click { x: 1.0, y: 2.0, kind: ClickKind::Right });
        assert_eq!(Step::parse("click 1 2 left 3").unwrap_err().code, TOO_MANY_VALUES);
        assert_eq!(Step::parse("click 1 2 3").unwrap_err().code, UNSUPPORTED_VALUE);
        assert_eq!(Step::parse("click 1").unwrap_err().code, MISSING_VALUE);
        assert_eq!(Step::parse("click a b").unwrap_err().code, BAD_NUMBER);
        assert_eq!(Step::parse("click 1 2 middle").unwrap_err().code, UNSUPPORTED_VALUE);
    }

    #[test]
    fn text_keeps_spaces_and_escapes() {
        assert_eq!(step("type hola mundo \\n"), Command::Type("hola mundo \n".into()));
        assert_eq!(step("type  dos espacios"), Command::Type(" dos espacios".into()));
        assert_eq!(step("type ruta\\\\x"), Command::Type("ruta\\x".into()));
        assert_eq!(step("note uno\\ndos "), Command::Note("uno\ndos".into()));
        assert_eq!(step("learn El ajuste está en Sistema"), Command::Learn("El ajuste está en Sistema".into()));
        assert_eq!(Step::parse("type").unwrap_err().code, MISSING_VALUE);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn keys_map_to_pc_modifiers() {
        let Command::Key(k) = step("key cmd+a") else { panic!() };
        assert_eq!(k.describe(), "ctrl+a");
        let Command::Key(k) = step("key super+e") else { panic!() };
        assert_eq!(k.describe(), "win+e");
        let Command::Key(k) = step("key Enter") else { panic!() };
        assert_eq!(k.describe(), "return");
        let Command::Key(k) = step("key ctrl+.") else { panic!() };
        assert_eq!(k.describe(), "ctrl+period");
        let Command::Key(k) = step("key ctrl++") else { panic!() };
        assert_eq!(k.describe(), "ctrl+plus");
        let Command::Key(k) = step("key option+shift+t") else { panic!() };
        assert_eq!(k.describe(), "shift+alt+t");
        let Command::Key(k) = step("key win") else { panic!() };
        assert_eq!(k.describe(), "win");
        assert_eq!(Step::parse("key ctrl+ctrl").unwrap_err().code, UNSUPPORTED_KEY);
        assert_eq!(Step::parse("key hyper+x").unwrap_err().code, UNSUPPORTED_KEY);
        assert_eq!(Step::parse("key f13").unwrap_err().code, UNSUPPORTED_KEY);
        assert!(Step::parse("key f12").is_ok());
    }

    #[test]
    fn answer_point_is_optional() {
        assert_eq!(step("answer 10 20 Son 3 euros"), Command::Answer("Son 3 euros".into(), Some(Point::new(10.0, 20.0))));
        assert_eq!(step("answer 3 euros"), Command::Answer("3 euros".into(), None));
        assert_eq!(step("answer Hola\\nqué tal"), Command::Answer("Hola\nqué tal".into(), None));
    }

    #[test]
    fn guide_commands_take_ids_cues_and_waits() {
        let at = Point::new(640.0, 400.0);
        let parsed = |line: &str| Step::parse(line).unwrap();
        let card = parsed("card@letra 640 400 Letra\\nHold on");
        assert_eq!(card.command, Command::Mark(Shape::Card { at, text: "Letra\nHold on".into() }));
        assert_eq!(card.id.as_deref(), Some("letra"));
        assert_eq!(parsed("pill 640 400 SING HERE").command, Command::Mark(Shape::Pill { at, text: "SING HERE".into() }));
        assert_eq!(parsed("now 640 400").command, Command::Mark(Shape::Now { at, text: "NOW".into() }));
        assert_eq!(parsed("now 640 400 ¡Ya!").command, Command::Mark(Shape::Now { at, text: "¡Ya!".into() }));
        assert_eq!(parsed("step 640 400 2 Pulsa Exportar").command, Command::Mark(Shape::Step { at, n: 2, text: Some("Pulsa Exportar".into()) }));
        assert_eq!(parsed("word 640 400 Hold").command, Command::Mark(Shape::Word { at, text: "Hold".into() }));
        assert_eq!(parsed("check 640, 400").command, Command::Mark(Shape::Check { at }));
        assert_eq!(parsed("cross (640, 400)").command, Command::Mark(Shape::Cross { at }));
        assert_eq!(parsed("follow 10 20 300 40").command, Command::Follow(Rect::new(10.0, 20.0, 300.0, 40.0)));
        assert_eq!(parsed("erase letra").command, Command::Erase("letra".into()));
        assert_eq!(parsed("strike @s1").command, Command::Strike("s1".into()));
        assert_eq!(parsed("wait_user").command, Command::WaitUser(None));
        assert_eq!(parsed("wait_user 10, 20, 30, 40").command, Command::WaitUser(Some(Rect::new(10.0, 20.0, 30.0, 40.0))));
        // The model may give it a place too.
        assert!(["wait_keys", "wait_keys 10 20 30 40"].iter().all(|line| parsed(line).command == Command::WaitKeys));
        let cue = |line: &str| match parsed(line).command {
            Command::Cue(on, inner) => (on, inner.command, inner.id),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            cue("on_line 640 now@n 640 400 NOW"),
            (CueOn::Line(640.0), Command::Mark(Shape::Now { at, text: "NOW".into() }), Some("n".into()))
        );
        assert_eq!(cue("after_ms 1500 erase letra"), (CueOn::After(1500.0), Command::Erase("letra".into()), None));
        assert_eq!(
            cue("on_click 1 2 3 4 step@s 640 400 2"),
            (CueOn::Click(Rect::new(1.0, 2.0, 3.0, 4.0)), Command::Mark(Shape::Step { at, n: 2, text: None }), Some("s".into()))
        );
        // A signal never sends input or waits for anything.
        for line in ["on_line 5 click 1 2", "on_click 1 2 3 4 type hola", "after_ms 10 wait_user", "on_line 5 on_line 6 check 1 2"] {
            assert_eq!(Step::parse(line).unwrap_err().code, UNSUPPORTED_VALUE, "{line}");
        }
        // Prose that starts like a command: ignored without cutting the response.
        for line in ["now click the button", "step one is done", "check the image first", "card with the lyrics", "erase all of it", "click@x 1 2"] {
            assert_eq!(Step::parse(line).unwrap_err().code, NOT_A_COMMAND, "{line}");
        }
        assert_eq!(known_name("card@letra 1 2 x"), Some("card"));
        assert!(CommandSpec::all(Os::Linux).iter().any(|s| s.name == "wait_user"));
        assert!(CommandSpec::all(Os::Mac).iter().any(|s| s.name == "card"));
        // None of these send input.
        for line in ["card 1 2 x", "follow 1 2 3 4", "wait_user", "on_line 1 check 1 2", "erase a"] {
            assert!(!parsed(line).command.sends_input(), "{line}");
        }
    }

    #[test]
    fn a_line_can_choose_the_screen() {
        let asked = |line| chosen_screen(line).unwrap_or_else(|| panic!("{line}"));
        for line in ["screen 3", " Screen 3", "screen <3>", "`screen 3`", "- screen 3", "screen 3.", "screen 3 ", "screen: 3"] {
            assert_eq!(asked(line), "3", "{line}");
        }
        // As the app itself writes them before each image.
        for line in ["screen 3 (top right)", "Screen 3 (top right):", "screen 3, top right", "screen <3> top  right"] {
            assert_eq!(asked(line), "3 top right", "{line}");
        }
        assert_eq!(asked("screen right"), "right");
        assert_eq!(asked("screen 3 is on the right"), "3 is on the right");
        for line in ["screen", "screen ", "screenshot 3", "the screen 3", "type screen 3"] {
            assert_eq!(chosen_screen(line), None, "{line}");
        }
        // Only the brain, and only with several monitors, reads it as a command: with one it is still prose.
        assert_eq!(Step::parse("screen 3").unwrap_err().code, NOT_A_COMMAND);
        assert!(reads_as_text("screen 3"));
        assert!(!CommandSpec::all(Os::Windows).iter().any(|s| s.name == "screen"));
    }

    #[test]
    fn marks_take_image_points_and_short_texts() {
        use crate::core::marks::Shape;
        let at = Point::new(640.0, 400.0);
        assert_eq!(step("point 640 400"), Command::Mark(Shape::Point { at, label: None }));
        assert_eq!(step("point 640 400 The blue button"), Command::Mark(Shape::Point { at, label: Some("The blue button".into()) }));
        // Label quotes are removed; commas between numbers, too.
        assert_eq!(step("point 640, 400 \"Precio\""), Command::Mark(Shape::Point { at, label: Some("Precio".into()) }));
        assert_eq!(step("point (640, 400) «Here»"), Command::Mark(Shape::Point { at, label: Some("Here".into()) }));
        assert_eq!(step("circle 640 400 60"), Command::Mark(Shape::Circle { center: at, r: 60.0 }));
        assert_eq!(step("circle (640, 400), 60."), Command::Mark(Shape::Circle { center: at, r: 60.0 }));
        assert_eq!(step("box 10 20 300 40"), Command::Mark(Shape::Box(Rect::new(10.0, 20.0, 300.0, 40.0))));
        assert_eq!(step("highlight 10 20 300 40"), Command::Mark(Shape::Highlight(Rect::new(10.0, 20.0, 300.0, 40.0))));
        assert_eq!(step("arrow 1 2 3 4"), Command::Mark(Shape::Arrow { from: Point::new(1.0, 2.0), to: Point::new(3.0, 4.0) }));
        assert_eq!(
            step("callout 640 400 Call John (tomorrow)\\nbefore 10"),
            Command::Mark(Shape::Callout { at, text: "Call John (tomorrow)\nbefore 10".into() })
        );
        assert_eq!(step("keep_marks"), Command::KeepMarks);
        assert_eq!(step("clear_marks"), Command::ClearMarks);
        assert_eq!(Step::parse("callout 640 400").unwrap_err().code, MISSING_VALUE);
        assert_eq!(Step::parse("circle 640 400").unwrap_err().code, MISSING_VALUE);
        assert_eq!(Step::parse("box 1 2 3 4 5").unwrap_err().code, TOO_MANY_VALUES);
        assert_eq!(Step::parse("point a b").unwrap_err().code, BAD_NUMBER);
        // They do not send input or move the pointer, but they point to a location in the image.
        let s = Step::parse("circle 640 400 60").unwrap();
        assert!(!s.command.sends_input() && !s.command.is_pointer() && s.has_point() && s.coordinates().is_empty());
        assert!(!Step::parse("clear_marks").unwrap().has_point());
        // The memory note remains the same, even if it starts with numbers.
        assert_eq!(step("note 3 4 items left"), Command::Note("3 4 items left".into()));
    }

    #[test]
    fn scroll_wait_inspect_finish() {
        assert_eq!(step("scroll 5 6 down"), Command::Scroll { x: 5.0, y: 6.0, direction: Direction::Down, amount: 5 });
        assert_eq!(step("scroll 5 6 up 99"), Command::Scroll { x: 5.0, y: 6.0, direction: Direction::Up, amount: 30 });
        assert_eq!(capped_scroll("scroll 5 6 up 99"), Some(99.0));
        assert_eq!(step("wait 9000"), Command::Wait { ms: 5000 });
        assert_eq!(step("inspect"), Command::Inspect(None));
        assert_eq!(step("inspect 1 2 3 4"), Command::Inspect(Some(Rect::new(1.0, 2.0, 3.0, 4.0))));
        assert_eq!(step("finish stuck no veo el botón"), Command::Finish(FinishKind::Stuck, "no veo el botón".into()));
        assert_eq!(step("done todo bien"), Command::Done);
        assert_eq!(step("cancel_current_task"), Command::CancelCurrentTask);
    }

    #[test]
    fn prose_is_not_a_command() {
        assert_eq!(Step::parse("Voy a abrir la calculadora").unwrap_err().code, NOT_A_COMMAND);
        assert!(reads_as_text("Esto es prosa"));
        assert!(reads_as_text("- click 1 2"));
        assert!(reads_as_text("1. click 1 2"));
        assert!(!reads_as_text("click 1 2"));
        assert_eq!(known_name("- type hola"), Some("type"));
    }

    #[test]
    fn assembler_splits_lines() {
        let mut a = LineAssembler::default();
        assert_eq!(a.push("click 1 2\nty"), vec!["click 1 2".to_string()]);
        assert_eq!(a.push("pe hola\n```\n"), vec!["type hola".to_string()]);
        assert_eq!(a.push("done"), Vec::<String>::new());
        assert_eq!(a.flush(), vec!["done".to_string()]);
    }

    #[test]
    fn usage_lines() {
        let all = CommandSpec::all(Os::Windows);
        let click = all.iter().find(|s| s.name == "click").unwrap();
        assert_eq!(
            click.usage(),
            "click <x> <y> [kind] - Click a point. kind: left|right|double."
        );
        let finish = all.iter().find(|s| s.name == "finish").unwrap();
        assert!(finish.usage().ends_with("status: unverified|stuck."));
    }
}
