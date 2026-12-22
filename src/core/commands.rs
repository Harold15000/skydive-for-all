//! Commands written by the model, one per line. Port of `Commands.swift` from Open Voice Cursor (MIT, commit
//! f343f64), with two new commands for cross-session memory: `learn` and `lessons_rewrite`. Coordinates are pixels in
//! the image the model saw.

use super::geometry::{Point, Rect};
use super::os::Os;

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

const BASE_KEYS: [&str; 24] = [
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
}

pub fn is_newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

impl KeyChord {
    /// Sends (Enter), deletes (Delete), or closes (alt+F4, ctrl+F4, ctrl+w, ctrl+q, and super+w/q, which closes the
    /// window in Omarchy).
    pub fn commits(&self) -> bool {
        let has = |m: Modifier| self.modifiers.contains(&m);
        match self.key.as_str() {
            "return" | "numpadenter" | "delete" => true,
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
        vec![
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
        ]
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

pub const COMMAND_NAMES: [&str; 22] = [
    "click",
    "drag",
    "scroll",
    "type",
    "key",
    "open_app",
    "wait",
    "move",
    "hold",
    "release",
    "list_apps",
    "inspect",
    "note",
    "notes_rewrite",
    "learn",
    "lessons_rewrite",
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

impl Step {
    /// A line of compact text, e.g. `click 640 400 double`, `key return`, `type hola\n`.
    pub fn parse(raw: &str) -> Result<Step, CommandError> {
        if raw.chars().count() > 2000 {
            return Err(err("line too long", TOO_LONG));
        }
        let line = normalize(raw);
        let name: String = line.chars().take_while(|c| *c != ' ').collect();
        if !is_known(&name) {
            let short: String = name.chars().take(20).collect();
            return Err(err(format!("not a command, ignored: {short}"), NOT_A_COMMAND));
        }
        let rest: &str = if line.len() > name.len() { &line[name.len() + 1..] } else { "" };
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
            // `done` can have a comment after it; other commands must match their syntax.
            if words.len() > params.len() && name != "done" {
                return Err(err(format!("{name}: too many values"), TOO_MANY_VALUES));
            }
            for (param, word) in params.iter().zip(words.iter()) {
                match param.kind {
                    Kind::Number => args.push((param.name, Value::Num(word.parse::<f64>().unwrap_or(f64::NAN)))),
                    _ => args.push((param.name, Value::Text(word.clone()))),
                }
            }
        }
        let command = build(&name, &args)?;
        Ok(Step { name, command })
    }

    /// The verb shown in the capsule and the timings.
    pub fn verb(&self) -> &str {
        match &self.command {
            Command::Click { kind, .. } => match kind {
                ClickKind::Left => "click",
                ClickKind::Double => "double_click",
                ClickKind::Right => "right_click",
            },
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
    let name: String = n.chars().take_while(|c| *c != ' ').collect();
    COMMAND_NAMES.iter().copied().find(|c| !c.is_empty() && *c == name)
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
    fn what_cannot_be_undone_waits_for_the_end_of_the_sentence() {
        for line in ["key return", "key enter", "key ctrl+enter", "key shift+return", "key numpadenter", "key del", "key alt+f4", "key ctrl+w", "key ctrl+q", "key super+w", "type hola\\n"] {
            assert!(step(line).commits(), "{line}");
        }
        for line in ["key backspace", "key ctrl+l", "key tab", "key w", "key f4", "type hola", "click 1 2", "open_app Calculadora", "scroll 1 2 down 3"] {
            assert!(!step(line).commits(), "{line}");
        }
    }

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
