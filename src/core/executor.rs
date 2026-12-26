//! Executes a model command after checking it. Port of `Executor` from OVC (MIT, commit f343f64): the quick guard of
//! the patch before each click, the window under the point, the focus before each key, the capsule that moves aside,
//! the text in 8-character chunks, and the wait that ends early if the screen changes.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use super::clock::{now_ms, sleep_ms};
use super::commands::{ClickKind, Command, Direction, KeyChord, Step, app_and_link, is_newline};
use super::desktop::{AppLaunch, Desktop, Opening, Outcome, Refusal};
use super::gate::{Gate, InputAction, InputSink};
use super::geometry::{Geometry, Point, Rect};
use super::glue::rows;
use super::motion::{ECHO_MS, Moving, WINDOW_MS};
use super::os::Os;
use super::rejection::Rejection;
use super::safety::{
    can_copy_any_screen, edits, hit, is_blocked_app, is_blocked_chord, keeps_focus, quick_check, window_top, ElementRef, Hit, MENU_LAYER,
    Pid, Target, Verdict, WindowStamp,
};
use super::screen::{Frame, FrameSource, MATERIAL_CELLS, PATCH_H, PATCH_W, Screen, capture_of, still};
use super::screens::{OpenAt, holding};

mod answer;
mod placing;
mod when;
pub use placing::Placed;
use answer::Sent;
use placing::Placing;

/// What is told to the model when the command would open a file with a blocked app.
const OPENS_IN_BLOCKED_APP: &str = "that would open a file in an app that is off limits; check which file or menu entry \
                                    is under the pointer";

/// What is told to the model when the command lands in a window of the app or the app has the keyboard.
const OWN_WINDOW: &str = concat!(app_name!(), "'s own window is at the target");
const OWN_KEYBOARD: &str = concat!(app_name!(), " has the keyboard; type into the target app");

const ANOTHER_ROW: &str = "the list has moved and another row is at the target; look at the new image";

/// What is told to the model when the keys would go to a screen it may not see.
const KEYBOARD_HIDDEN: &str = "the app with the keyboard is on a screen you may not see; click or open the one you need first";

const COPIES_HIDDEN: &str = "it can copy a screen that you may not see, and so can the other shortcuts that take a screenshot";

/// A capture that has not looked for this long may have stopped because nobody needed it, and what it has is old: with several
/// monitors, the work was on another one, or the model took its time to answer.
const UNWATCHED_MS: f64 = 1_000.0;
/// The most a command waits for that capture to start again. It does as soon as it can, and the command goes on then.
const WATCH_AGAIN_MS: f64 = 1_000.0;
/// When the app wakes up, what the screen sent meanwhile comes all at once, first of all that nothing had changed. This is what it
/// takes, and more.
const CATCH_UP_MS: f64 = 200.0;
/// How often a wait asks where the window in front is.
const FRONT_EVERY_MS: f64 = 100.0;
/// With several monitors, the most that an app that is opened is waited for: each look at its windows can take a while.
const COMES_UP_MS: f64 = 2_000.0;

/// What the executor needs from the brain for a command.
#[derive(Clone)]
pub struct StepContext {
    pub run: u64,
    pub turn: usize,
    pub frame: Arc<Frame>,
    /// The windows of all layers when the turn started; the quick guard compares against them.
    pub windows: Arc<Vec<WindowStamp>>,
    /// The front app and what had the keyboard when the model looked.
    pub front: Option<Pid>,
    pub focus: Option<ElementRef>,
    pub around: Around,
}

impl StepContext {
    /// Up to when the model has seen the screen. It can take longer to answer than what the screen takes to change.
    fn seen_at(&self) -> f64 {
        self.frame.captured_at.max(self.around.asked_at)
    }
}

/// What the model knew of what is around its image. Of the other monitors, nothing if there is only one.
#[derive(Clone, Default)]
pub struct Around {
    /// The window with the keyboard, on whichever monitor it was. It is not always the first one of its app.
    pub in_front: Option<WindowStamp>,
    /// The images it has in mind, one of each screen it saw, and when each one was sent.
    pub shown: Vec<(Arc<Frame>, f64)>,
    /// When it was asked with its image, which was how the screen was then: one that has not changed since keeps the time of when it came. 0: nobody says.
    pub asked_at: f64,
    /// It wrote `screen <n>`: the keys are for that one too.
    pub is_chosen: bool,
    /// Where an app opened now has to be. None: wherever it opens.
    pub open_at: Option<OpenAt>,
    /// All that the user has said in this task, in their words. Nothing of what is on the screen.
    pub said: Vec<String>,
    /// The steps of the recipes that came with the app and were found with those words, if it opens an app.
    pub tested: Vec<String>,
}

impl Around {
    fn images(&self) -> impl Iterator<Item = &Arc<Frame>> {
        self.shown.iter().map(|(image, _)| image)
    }
}

/// What already proves the last command worked, without looking at the screen again.
#[derive(Clone, Debug, PartialEq)]
pub enum Evidence {
    None,
    Confirmed,
    /// A click in a text field proves nothing, and it does not need its own proof once text arrives there.
    Focusing,
    /// The text is confirmed when the same field contains it one more time than before.
    Typed(String, ElementRef, usize),
    /// An app is there, and only its page says whether it is where its link leads. What was sent in this turn, the model sees in the next one.
    Shown(usize),
}

#[derive(Clone)]
struct Click {
    turn: usize,
    /// It was in a field, to write in it. A double click on the name of a file is not.
    is_in_field: bool,
    target: Target,
    pid: Option<Pid>,
    focus_before: Option<ElementRef>,
    /// The keyboard already had its time to follow this click. The next key does not wait again.
    waited: bool,
    /// A double click outside a text opens something (a folder, a file): the image before it and when it
    /// appeared, until a key has waited for what it opens.
    opens: Option<(Arc<Frame>, f64)>,
    /// When the model was told that this click had not put the keyboard where it should, and what had it.
    told: Option<(usize, Option<ElementRef>)>,
    /// When it was told that another app has the keyboard since this click, and which one.
    told_app: Option<(usize, Pid)>,
}

/// An app that was opened with a link.
struct Led {
    app: String,
    /// None if it was in another task.
    turn: Option<usize>,
    at: f64,
    /// The app was not there yet when the model was told so.
    is_late: bool,
}

/// An app that was opened with a link can take this long to go where it leads. If nothing has changed by then, it was there already.
pub const LANDS_MS: f64 = 4_000.0;
/// And this long after, what comes is not of the link: one that starts can take longer.
const LED_MS: f64 = 15_000.0;

fn unseen_link() -> Refusal {
    refuse("unseen", "you have not seen yet where that link leads; look at the new image first", Rejection::FocusChanged)
}

/// The most a key waits to see what a double click from the same response opened.
const OPEN_WAIT_MS: f64 = 1_000.0;
/// And how long the screen must stay still, once it changed, to consider it open.
const OPEN_QUIET_MS: f64 = 120.0;

/// Where the keys of a response go: what the model saw and what the commands themselves did with it. None (external)
/// for what one of those commands could reasonably change.
#[derive(Clone)]
struct Keyboard {
    turn: usize,
    front: Option<Option<Pid>>,
    focus: Option<Option<ElementRef>>,
    frame: Arc<Frame>,
    windows: Arc<Vec<WindowStamp>>,
    /// From an `open_app` that brought another app to the front to the first key after it: when that key can fire.
    opening: Option<f64>,
    /// The app that the response brought to the front: the image points the model saw are no longer valid.
    opened: Option<Pid>,
    /// With several monitors, what was on each one before that app opened.
    before: Vec<Arc<Frame>>,
}

#[derive(Default)]
struct Inspection {
    targets: Vec<Target>,
    fronts: Vec<Hit>,
    app: Option<Pid>,
}

pub type UserCheck = Box<dyn Fn() -> Result<(), Refusal> + Send>;
/// What the app draws on the monitor that is there. None if it does not come out in the captures of this system.
pub type Drawn = Box<dyn Fn(Rect) -> Option<Vec<Rect>> + Send>;

pub struct Executor {
    pub sink: Arc<dyn InputSink>,
    pub gate: Arc<Gate>,
    pub desktop: Arc<dyn Desktop>,
    pub frames: Arc<dyn FrameSource>,
    pub os: Os,
    /// Fails when the user stopped, took control, or a new instruction arrived.
    pub check_user: UserCheck,
    pub drawn: Drawn,
    /// The captures have the windows of the app, also where they do not have its marks.
    pub app_in_captures: bool,
    /// The user knows that it is done, and has the computer in their hands or can have it. Not to be asked with the state locked.
    pub is_handed_over: Box<dyn Fn() -> bool + Send>,
    /// How long the last quick guard took.
    pub guard_ms: Option<f64>,
    /// Actual input sent by the last command, even if it was partially rejected: (first, count).
    pub posted: Option<(f64, usize)>,
    /// The newest image before the last command, when it is a left click.
    pub before_click: Option<Arc<Frame>>,
    /// The name of what the last command clicked, if the system says it.
    pub clicked: Option<String>,
    /// The last command clicked a field, and that only puts the cursor in it.
    pub is_to_write: bool,
    /// Accessibility could not describe what is in the target. The command runs anyway.
    pub unreadable: bool,
    pub evidence: Evidence,
    /// Consecutive keys held back because the screen changed significantly.
    pub held_back: usize,
    /// The last wait ended because the screen changed.
    pub woke_early: bool,
    /// The last key waited for what a double click opened: whether the screen changed, and how long it waited (ms).
    pub open_wait: Option<(bool, f64)>,
    /// Screen cells that were moving on their own in the last check (a video), for the log.
    pub moving_cells: Option<usize>,
    /// `click_when` had to wait for a capture that had stopped: how long it had said nothing (ms), and whether it went on.
    pub silence: Option<(f64, bool)>,
    /// The click of `click_when` was refused, and it looked for it once more: why. If it does not say how much of the target had
    /// changed, it was not the image: accessibility said that something else was there.
    pub looked_again: Option<Refusal>,
    /// The last click was on something that moves on its own, with the same element underneath as before the model looked.
    pub second_look: bool,
    /// The patch of a changed click, split: which part was static and how much of it changed. For the log.
    pub patch_split: Option<(f64, f64)>,
    /// The capture closed in the middle of the checks of the last command, and they had to start again. For the log.
    pub started_again: bool,
    /// A check has found no image: the ones before it may have been about another one.
    is_image_lost: bool,
    /// When the app woke up, if the system had put it to sleep.
    woke_at: Option<f64>,
    early_wakes: usize,
    sent: Option<Sent>,
    /// Where the windows of the app were by the image that the model is looking at.
    own_seen: Vec<Rect>,
    last_click: Option<Click>,
    /// The menus that the last Esc or click found open, and when it went out.
    closing: Option<(Vec<u64>, f64)>,
    /// The windows in the layer of the menus that did not go when they should: an app can have there one that is always on top.
    staying: Vec<u64>,
    keyboard: Option<Keyboard>,
    /// With several monitors, the turn of the last command and the window it wrote in. No window if it did something else, like
    /// a click: the keyboard is then wherever that took it.
    wrote_in: Option<(usize, Option<WindowStamp>)>,
    /// With several monitors, the windows there were when each of the images that the model has in mind was sent.
    windows_then: Vec<(f64, Arc<Vec<WindowStamp>>)>,
    /// With several monitors, what was on each one when the last app was asked to open.
    before_launch: Vec<Arc<Frame>>,
    /// When the last app was asked to open.
    launched_at: Option<f64>,
    /// The last command opened an app that had to be on a given monitor: how that went, for the log.
    pub placed: Option<Placed>,
    placing: Option<Placing>,
    /// The turn of the last `click_when` that clicked. The model has seen nothing of what came of it.
    unseen_click: Option<usize>,
    /// The last time that an app was opened with a link, until something is done in the page that it leads to.
    led: Option<Led>,
    came_up: Option<when::Clicked>,
    /// Where the last reply that clicked did it and what was there, with what that was in. Each one with its turn.
    clicks: Vec<(usize, Point, Vec<ElementRef>)>,
    /// While a `click_when` clicks, what it has found at that point: it has to be there still.
    aimed_at: Option<when::Aim>,
    /// Where the last command clicked, if it was a `click_when`: until then nobody knows it.
    pub found_at: Option<Point>,
    held_at: Point,
    /// When we send something: what changes right after in a static zone is because of that, not moving on its own.
    acted: VecDeque<f64>,
    /// What was under the last points where action was attempted.
    readings: VecDeque<Reading>,
    /// Knows if another row of a list has come to the target: round their buttons, all of them look the same.
    rows: rows::Guard,
    /// The same, of where what is dragged is dropped.
    drops: rows::Guard,
    /// Where the button was pressed, and the last image before what is held began to move: from then on, what changes can be its own doing.
    taken: Option<(Point, Arc<Frame>)>,
}

/// What accessibility said about a point (in the model image) and when.
#[derive(Clone, Debug)]
struct Reading {
    at: Point,
    geometry: Geometry,
    window: Option<u64>,
    element: Option<ElementRef>,
    read_at: f64,
}

/// A click point where the image changed since the model looked.
#[derive(Clone, Copy, Debug)]
struct Changed {
    index: usize,
    fraction: f64,
    /// Only changed what moves on its own.
    moving: bool,
}

const READINGS: usize = 16;
const READING_MS: f64 = 60_000.0;
/// How long a modifier can be held down after the user stopped talking.
const KEYS_HELD_MS: f64 = 10_000.0;
/// What the keyboard can take to come back to the field that was checked, before writing in it.
const FIELD_BACK_MS: f64 = 200.0;
const ACTED_MS: f64 = WINDOW_MS + ECHO_MS + 2_000.0;
/// What a menu can take to close after Esc or a click. It was measured in 230 ms after Esc.
const MENU_CLOSES_MS: f64 = 500.0;
/// A wait is over when nothing else has changed for this part of the time asked for, within these limits. A page loads in
/// steps, with nothing new for up to half a second between two of them, and who waits for one asks for more time than who
/// waits for a menu.
const CALM_SHARE: f64 = 0.12;
const CALM_LEAST_MS: f64 = 200.0;
const CALM_MOST_MS: f64 = 600.0;
/// On a screen that does not rest it is over when this part of the time asked for has gone by since its first change.
const RESTLESS_SHARE: f64 = 0.4;

fn refuse(code: &str, message: &str, reason: Rejection) -> Refusal {
    Refusal::new(code, message, reason)
}

/// An app whose window is on a monitor that the user does not let it see.
fn out_of_sight(app: &str) -> Refusal {
    let message = format!("{app} is on a screen you may not see, so you cannot work in it; tell the user");
    refuse("hidden_screen", &message, Rejection::HiddenScreen)
}

fn has_break(text: &str) -> bool {
    text.chars().any(|c| is_newline(c) || c == '\t')
}

/// How this key or text would open files in the file explorer: Intro opens the selection, and each line written and
/// ended with a newline selects and opens the first item starting that way. Without a newline, it only selects.
fn openings(command: &Command) -> Vec<Opening> {
    match command {
        Command::Key(chord) if chord.key == "return" || chord.key == "numpadenter" => vec![Opening::Enter],
        Command::Type(text) => {
            let mut out = Vec::new();
            let mut line = String::new();
            for c in text.chars() {
                if is_newline(c) {
                    out.push(if line.is_empty() { Opening::Enter } else { Opening::TypeAhead(line.clone()) });
                    line.clear();
                } else {
                    line.push(c);
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn occurrences(text: &str, field: &str) -> usize {
    if text.is_empty() { 0 } else { field.matches(text).count() }
}

/// The place of a window in this image, and one pixel more: where the image is smaller than the screen, its edge is mixed with what is
/// next to it.
fn place_in(image: &Frame, window: &Rect) -> Rect {
    let at = |x, y| image.geometry.to_image(Point::new(x, y));
    let (first, last) = (at(window.x, window.y), at(window.max_x(), window.max_y()));
    Rect::new(first.x - 1.0, first.y - 1.0, last.x - first.x + 2.0, last.y - first.y + 2.0)
}

/// Characters as a person sees them: a letter with its marks, an emoji with its joins, and «\r\n» together.
pub fn clusters(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut join_next = false;
    for c in text.chars() {
        let extends = matches!(c as u32,
            0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0x200D);
        let crlf = c == '\n' && out.last().is_some_and(|l| l == "\r");
        if let Some(last) = out.last_mut().filter(|_| extends || join_next || crlf) {
            last.push(c);
        } else {
            out.push(c.to_string());
        }
        join_next = c == '\u{200D}';
    }
    out
}

impl Executor {
    pub fn new(
        sink: Arc<dyn InputSink>,
        gate: Arc<Gate>,
        desktop: Arc<dyn Desktop>,
        frames: Arc<dyn FrameSource>,
        os: Os,
    ) -> Executor {
        Executor {
            sink,
            gate,
            desktop,
            frames,
            os,
            check_user: Box::new(|| Ok(())),
            drawn: Box::new(|_| None),
            app_in_captures: false,
            is_handed_over: Box::new(|| false),
            guard_ms: None,
            posted: None,
            before_click: None,
            clicked: None,
            is_to_write: false,
            unreadable: false,
            evidence: Evidence::None,
            held_back: 0,
            woke_early: false,
            open_wait: None,
            moving_cells: None,
            silence: None,
            looked_again: None,
            second_look: false,
            patch_split: None,
            started_again: false,
            is_image_lost: false,
            woke_at: None,
            early_wakes: 0,
            sent: None,
            own_seen: Vec::new(),
            last_click: None,
            closing: None,
            staying: Vec::new(),
            keyboard: None,
            wrote_in: None,
            windows_then: Vec::new(),
            before_launch: Vec::new(),
            launched_at: None,
            placed: None,
            placing: None,
            unseen_click: None,
            led: None,
            came_up: None,
            clicks: Vec::new(),
            aimed_at: None,
            found_at: None,
            held_at: Point::default(),
            acted: VecDeque::new(),
            readings: VecDeque::new(),
            rows: rows::Guard::default(),
            drops: rows::Guard::default(),
            taken: None,
        }
    }

    /// An app receives the text a moment after it is sent.
    pub fn confirm(&self, evidence: &Evidence) -> bool {
        let Evidence::Typed(text, element, before) = evidence else { return *evidence == Evidence::Confirmed };
        let deadline = now_ms() + 200.0;
        loop {
            if let Some(field) = self.desktop.text_of(element) {
                if occurrences(text, &field) > *before {
                    return true;
                }
            }
            if now_ms() >= deadline {
                return false;
            }
            sleep_ms(20.0);
        }
    }

    pub fn perform(&mut self, step: &Step, ctx: &StepContext) -> Outcome {
        self.posted = None;
        self.before_click = None;
        self.clicked = None;
        self.is_to_write = false;
        self.evidence = Evidence::None;
        self.unreadable = false;
        self.guard_ms = None;
        self.open_wait = None;
        self.moving_cells = None;
        (self.silence, self.looked_again) = (None, None);
        self.second_look = false;
        self.patch_split = None;
        self.started_again = false;
        self.placed = None;
        self.found_at = None;
        self.note_windows(&ctx.around.shown, &ctx.windows);
        match self.run(step, ctx) {
            Ok(outcome) => outcome,
            Err(refusal) => refusal.into(),
        }
    }

    /// Of the images that the model has in mind, the ones that are new since the last time were sent with these windows.
    pub fn note_windows(&mut self, shown: &[(Arc<Frame>, f64)], windows: &Arc<Vec<WindowStamp>>) {
        let known = std::mem::take(&mut self.windows_then);
        let then = |sent: f64| known.iter().find(|(at, _)| *at == sent).map_or(windows, |(_, windows)| windows).clone();
        self.windows_then = shown.iter().map(|(_, sent)| (*sent, then(*sent))).collect();
    }

    /// With several monitors, the windows there were when the model got this image. It can be from some requests ago.
    fn windows_with(&self, ctx: &StepContext, image: &Frame) -> Option<&Arc<Vec<WindowStamp>>> {
        let (_, sent) = ctx.around.shown.iter().find(|(shown, _)| shown.id == image.id)?;
        self.windows_then.iter().find(|(at, _)| at == sent).map(|(_, windows)| windows)
    }

    /// This window is on the screen of this image, and it did not exist yet when the model got it.
    fn has_come_since(&self, image: &Frame, window: &WindowStamp, ctx: &StepContext) -> bool {
        if self.windows_with(ctx, image).is_none_or(|then| then.iter().any(|w| w.id == window.id)) {
            return false;
        }
        self.screen_of(|| Some(window.clone())).is_some_and(|s| s.monitor.rect == image.geometry.display)
    }

    fn user(&self) -> Result<(), Refusal> {
        (self.check_user)()
    }

    /// The name of the app for `pid`, if it is blocked.
    fn blocked_name(&self, pid: Pid) -> Option<String> {
        let name = self.desktop.app_name(pid);
        is_blocked_app(self.os, name.as_deref()).then(|| name.unwrap_or_default())
    }

    /// After a link, nothing is touched until the model has seen the page that it leads to. The app can take seconds to go there, and it
    /// shows meanwhile the one that it had, with the same buttons in the same places. So it is given time, and if the page comes now the
    /// model has not seen it.
    fn wait_for_link(&mut self, command: &Command, ctx: &StepContext) -> Result<(), Refusal> {
        self.check_followed()?;
        // One that starts takes its time to come, and its page has the same time from the first image of it on.
        if let Some(led) = self.led.as_mut().filter(|led| led.is_late && led.turn != Some(ctx.turn)) {
            (led.at, led.is_late) = (led.at.max(ctx.frame.captured_at), false);
        }
        let Some(led) = self.led.as_ref().filter(|led| ctx.seen_at() < led.at + LED_MS) else { return Ok(()) };
        if led.turn == Some(ctx.turn) {
            return Err(unseen_link());
        }
        // It looks at the page by itself, and it would click in one that nobody has seen.
        if matches!(command, Command::ClickWhen(_)) {
            return Err(refuse("unseen", "right after a link nothing is clicked without having seen it; click what is in the image", Rejection::FocusChanged));
        }
        let at = led.at;
        while !matches!(command, Command::OpenApp(_)) && now_ms() < at + LANDS_MS {
            self.check_link(ctx)?;
            sleep_ms(20.0);
            self.user()?;
        }
        self.check_followed()
    }

    /// The link was not followed, as far as the phone knows. If it can come all the same, its page has the same time from now on.
    fn keep_led(&mut self, can_come: bool) {
        self.led = self.led.take().filter(|_| can_come).map(|led| Led { turn: None, at: now_ms(), ..led });
    }

    /// With the app in front because it was already, it can be known late that the link was not followed: what there is then is the page of before.
    fn check_followed(&mut self) -> Result<(), Refusal> {
        let Some(can_come) = self.led.as_ref().and_then(|_| self.desktop.lost_link()) else { return Ok(()) };
        self.keep_led(can_come);
        let why = "the phone did not follow the link of before: what you see is what there was, and not where it leads; go on without it";
        Err(refuse("no_link", why, Rejection::Invalid))
    }

    /// Whether an app was opened with a link, and it can still be on its way there.
    pub fn is_led(&self) -> bool {
        self.led.is_some()
    }

    /// Before it is said that it is done: only the phone knows whether it went where the link leads, and it can take a while to say so. What it is told,
    /// if it did not.
    pub fn lost_link(&mut self) -> Option<Refusal> {
        let until = now_ms() + LED_MS;
        while self.led.is_some() && self.desktop.is_on_a_link() && now_ms() < until && self.user().is_ok() {
            sleep_ms(20.0);
        }
        self.check_followed().err()
    }

    fn check_link(&self, ctx: &StepContext) -> Result<(), Refusal> {
        if self.led.as_ref().is_none_or(|led| ctx.seen_at() >= led.at + LED_MS) {
            return Ok(());
        }
        let mut own: Vec<Rect> = ctx.windows.iter().filter(|w| w.is_own).map(|w| w.bounds).collect();
        own.extend(self.marks_on(&ctx.frame));
        match self.latest(&ctx.frame) {
            Some(now) if self.is_different(&ctx.frame, &now, &mut own) => Err(unseen_link()),
            _ => Ok(()),
        }
    }

    /// The first blocked app that would open a file this way.
    fn blocked_opening(&self, how: &Opening) -> Option<String> {
        self.desktop.opened_with(how).into_iter().find(|name| is_blocked_app(self.os, Some(name)))
    }

    fn front_pid(&self) -> Option<Pid> {
        self.desktop.front_app().map(|a| a.pid)
    }

    /// A capture that was about to close when somebody looked, because nobody had for a while, takes its image away in the middle of
    /// the checks. There is another one in a moment, and they all start again with it: nothing has been sent yet.
    fn run(&mut self, step: &Step, ctx: &StepContext) -> Result<Outcome, Refusal> {
        self.is_image_lost = false;
        let mut outcome = self.check_and_send(step, ctx);
        if std::mem::take(&mut self.is_image_lost) && self.posted.is_none() {
            self.started_again = true;
            outcome = self.check_and_send(step, ctx);
        }
        outcome
    }

    /// Without an image of the screen, nothing can be checked.
    fn without_image(&mut self) -> Refusal {
        self.is_image_lost = true;
        Rejection::StreamStalled.into()
    }

    fn check_and_send(&mut self, step: &Step, ctx: &StepContext) -> Result<Outcome, Refusal> {
        self.user()?;
        let command = &step.command;
        if command.sends_input() {
            self.wait_for_link(command, ctx)?;
        }
        if command.uses_keyboard() && self.unseen_click == Some(ctx.turn) {
            let message = "you have not seen what click_when opened; look at the new image before you write";
            return Err(refuse("unseen", message, Rejection::FocusChanged));
        }
        // Opening an app does not send input: it exits even if the user is holding the talk key.
        if command.sends_input() && !matches!(command, Command::OpenApp(_)) {
            self.wait_keys_up(ctx.run)?;
        }
        if command.commits() {
            self.wait_speech_end(ctx.run)?;
        }
        if command.uses_keyboard() {
            self.finish_opening(ctx)?;
        }
        let frame = &ctx.frame;
        let mut points = Vec::new();
        for p in step.coordinates() {
            let Some(point) = frame.geometry.point(p.x, p.y) else {
                return Err(refuse("outside", "point is outside the image", Rejection::OutOfBounds));
            };
            points.push(point);
        }
        // The screen this command lands on: every check is about that one.
        let on = if command.uses_keyboard() { self.expected(ctx).frame } else { frame.clone() };
        if self.has_lost_display(&on, !points.is_empty(), command.uses_keyboard()) {
            return Err(refuse("display_changed", "the display changed, use the new image", Rejection::DisplayChanged));
        }
        let is_watched = self.watch(&on);
        if !is_watched && command.sends_input() && !matches!(command, Command::OpenApp(_)) {
            return Err(Rejection::StreamStalled.into());
        }
        // The windows of the app as the newest image can still have them: they change size with what they say, and one steps aside.
        let mut own: Vec<Rect> = ctx.windows.iter().filter(|w| w.is_own).map(|w| w.bounds).collect();
        if command.is_pointer() || command.is_scroll() {
            own.extend(self.clear_capsule(&points)?);
        }
        // While the button is held, the dragged item moves with the pointer: what is in front says nothing.
        let holding = self.gate.is_holding();
        self.taken = self.taken.take().filter(|_| holding);
        match command {
            Command::Move { .. } | Command::Wait { .. } => {}
            Command::Release { .. } => {
                if !holding {
                    return Err(refuse("not_held", "no mouse button is held", Rejection::Invalid));
                }
            }
            _ => {
                if holding {
                    return Err(refuse("held", "the mouse button is held; release it first", Rejection::Invalid));
                }
            }
        }
        if let Command::ClickWhen(name) = command {
            return self.click_when(step, name, &self.waits_from(ctx), ctx);
        }
        let mut changed = None;
        let mut moved = Vec::new();
        if command.is_pointer() && !holding {
            self.wait_for_menus(points.first().copied())?;
            let (worst, at) = self.guard_point(step, ctx)?;
            changed = Some(worst);
            moved = at;
        }
        if holding && !points.is_empty() {
            self.guard_drop(step, points[0], ctx)?;
        }
        self.wait_for_open(step, ctx.turn)?;
        self.wait_for_focus(step, ctx.turn)?;
        if command.uses_keyboard() {
            self.check_screen(ctx)?;
        }
        let inspected = self.inspect(step, &points, ctx.turn)?;
        if self.aimed_at.as_ref().is_some_and(|aim| !inspected.targets.first().is_some_and(|now| aim.is_there(now))) {
            return Err(refuse("stale", "the screen changed at the target; look at the new image", Rejection::StaleTarget));
        }
        if command.is_pointer() && !holding {
            self.look_again(step, ctx, &inspected, &moved)?;
        }
        let target = inspected.targets.first().cloned().unwrap_or_default();
        let fronts = inspected.fronts;
        self.user()?;
        if command.uses_keyboard() {
            self.check_keyboard(ctx, target.element.as_ref()).map_err(|refusal| self.said_of_its_screen(refusal, ctx))?;
        }
        // Something may have opened over the target since the last query: a menu, a notice, a dropdown.
        let mut over = Vec::new();
        if !points.is_empty() && !holding {
            let now = self.desktop.windows();
            for (point, before) in points.iter().zip(fronts.iter()) {
                if hit(*point, &now) != *before {
                    return Err(refuse(
                        "window_changed",
                        "something new is in front of the target; look at the new image",
                        Rejection::WindowChanged,
                    ));
                }
            }
            over = now;
        }
        let started = now_ms();
        let windows = if command.uses_keyboard() { Arc::new(self.desktop.windows()) } else { Arc::new(vec![]) };
        let front = self.front_pid();
        let writes_in = if command.uses_keyboard() && !self.frames.screens().is_empty() { self.desktop.front_window() } else { None };
        // What the keyboard had before a click, to know if the click moved it.
        let before = if command.is_pointer() { self.desktop.focused_element() } else { None };
        let mut typed = None;
        if let Command::Type(text) = command {
            if !has_break(text) {
                if let Some(element) = &target.element {
                    if let Some(field) = self.desktop.text_of(element) {
                        typed = Some(Evidence::Typed(text.clone(), element.clone(), occurrences(text, &field)));
                    }
                }
            }
        }
        let seen = self.waits_from(ctx);
        if command.sends_input() {
            own.extend(self.own_windows());
        }
        // How the screen is right before. If there is no image by now, there may have been none for some of the checks.
        let latest = self.latest(&on);
        if command.sends_input() && latest.is_none() {
            return Err(self.without_image());
        }
        if command.sends_input() && !matches!(command, Command::OpenApp(_)) {
            self.check_link(ctx)?;
            self.led = None;
        }
        if let Command::Click { kind: ClickKind::Left, .. } = command {
            self.before_click = latest.clone();
        }
        let opens = match command {
            Command::Click { kind: ClickKind::Double, .. } if target.opens() => latest.clone().map(|f| (f, now_ms())),
            _ => None,
        };
        self.inject(command, &points, &target, &seen, ctx)?;
        if command.sends_input() {
            self.note_sent(step, ctx, latest.clone(), own, holding);
        }
        // Both close the menus that are open, whatever is clicked.
        let there = match command {
            Command::Key(chord) if chord.key == "escape" => Some(&*windows),
            Command::Click { .. } => Some(&over),
            _ => None,
        };
        if let Some(there) = there {
            let menus: Vec<u64> = there.iter().filter(|w| w.layer == MENU_LAYER).map(|w| w.id).collect();
            self.staying.retain(|id| menus.contains(id));
            let closing: Vec<u64> = menus.into_iter().filter(|id| !self.staying.contains(id)).collect();
            self.closing = (!closing.is_empty()).then_some((closing, now_ms()));
        }
        if !matches!(command, Command::Wait { .. }) {
            self.early_wakes = 0;
            self.wrote_in = Some((ctx.turn, writes_in));
        }
        if let Some(typed) = typed {
            self.evidence = typed;
        }
        self.note_keyboard(command, ctx, target.element.clone(), started, latest, windows, front);
        match command {
            Command::Click { kind, .. } => {
                self.unseen_click = None;
                self.clicks.retain(|(turn, ..)| *turn == ctx.turn);
                self.clicks.extend(points.first().map(|at| (ctx.turn, *at, target.lineage.clone())));
                if *kind == ClickKind::Left && target.is_field() {
                    self.evidence = Evidence::Focusing;
                }
                self.clicked = Some(target.label.trim().to_string()).filter(|name| !name.is_empty());
                self.is_to_write = target.is_itself_a_field();
                self.last_click = Some(Click {
                    turn: ctx.turn,
                    is_in_field: target.is_field() && !(*kind == ClickKind::Double && target.opens()),
                    target: target.clone(),
                    pid: inspected.app,
                    focus_before: before,
                    waited: false,
                    opens,
                    told: None,
                    told_app: None,
                });
            }
            Command::Wait { .. } | Command::Scroll { .. } | Command::Move { .. } => {}
            // Tab, Return, and most shortcuts move the keyboard on purpose.
            Command::Key(chord) => {
                if !keeps_focus(chord) {
                    self.last_click = None;
                }
            }
            Command::Type(text) => {
                if has_break(text) {
                    self.last_click = None;
                }
            }
            Command::OpenApp(_) => {
                self.last_click = None;
                // That it is in front does not say that it is where its link leads.
                let is_led = self.led.as_ref().is_some_and(|led| led.turn == Some(ctx.turn));
                self.evidence = if is_led { Evidence::Shown(ctx.turn) } else { Evidence::Confirmed };
            }
            _ => self.last_click = None,
        }
        Ok(Outcome::Executed { started_at: started, finished_at: now_ms(), changed })
    }

    /// A wait is about what the commands before it did, wherever that was: the image of there. An app that is opening can come up on
    /// any screen.
    fn waits_from(&self, ctx: &StepContext) -> Arc<Frame> {
        match self.keyboard.as_ref().filter(|k| k.turn == ctx.turn) {
            Some(k) if k.opening.is_none() => k.frame.clone(),
            Some(_) => self.expected(ctx).frame,
            None => ctx.frame.clone(),
        }
    }

    /// A new task starts from what the user focused in the meantime.
    pub fn forget_click(&mut self) {
        self.last_click = None;
        self.sent = None;
        self.early_wakes = 0;
        self.keyboard = None;
        self.wrote_in = None;
        self.held_back = 0;
        self.placing = None;
        self.unseen_click = None;
        if let Some(led) = &mut self.led {
            led.turn = None;
        }
        self.came_up = None;
        self.clicks.clear();
    }

    /// Much of the screen is different: another page, or a dialog covering most of it. What moves on its own (a
    /// video, a GIF) does not count: with it in front, a key is only stopped by the focus, the window, the app in
    /// front, or a large change in the static parts. None if there is no image to tell.
    pub fn has_changed_much(&mut self, since: &Frame) -> Option<bool> {
        self.has_changed_much_but(since, now_ms())
    }

    /// The same, for what is given for done. What goes on changing after an app is asked for can be that app, which comes up bit by
    /// bit, and not a video: only what was already moving then does it on its own. It can wait for an image of now, and without one
    /// nobody can say that it is the same screen.
    pub fn is_another_screen(&mut self, since: &Frame) -> bool {
        let launched_at = self.launched_at.filter(|at| *at > since.captured_at);
        // If its capture was closing, the image can go right after it has been waited for.
        for _ in 0..2 {
            if !self.watch(since) {
                break;
            }
            if let Some(is_another) = self.has_changed_much_but(since, launched_at.unwrap_or_else(now_ms)) {
                return is_another;
            }
        }
        true
    }

    /// Without what was moving on its own by then.
    fn has_changed_much_but(&mut self, since: &Frame, time: f64) -> Option<bool> {
        let latest = self.latest(since)?;
        let moving = self.moving_by(since, time);
        self.moving_cells = Some(moving.count());
        Some(moving.changed_much(since, &latest))
    }

    fn expected(&self, ctx: &StepContext) -> Keyboard {
        let mut k = self.keyboard.clone().filter(|k| k.turn == ctx.turn).unwrap_or_else(|| Keyboard {
            turn: ctx.turn,
            front: Some(ctx.front),
            focus: Some(ctx.focus.clone()),
            frame: ctx.frame.clone(),
            windows: ctx.windows.clone(),
            opening: None,
            opened: None,
            before: Vec::new(),
        });
        // With several monitors, the keys land where the window in front is. An app that is opening can show up on one and jump to
        // the one where it was closed.
        let there = if k.opening.is_some() { self.image_in_front(k.before.iter()) } else { self.image_in_front(ctx.around.images()) };
        if let Some(there) = there.filter(|f| f.geometry.display != k.frame.geometry.display) {
            k.frame = there;
        }
        k
    }

    /// Makes sure that the last image of this screen is from now: its capture closes when nobody has looked for a while, and a model
    /// can take longer than that to answer. False if it is not.
    fn watch(&self, seen: &Frame) -> bool {
        // On one that is off limits there is nothing to watch, and the checks after this one say so.
        let Some(capture) = self.capture(seen) else { return true };
        // One that has just come is, even if what was done last goes on and nobody knows yet how the screen stays.
        let is_from = |time: f64| capture.latest().is_some_and(|last| last.captured_at >= time || capture.checked_at() >= time);
        let now = now_ms();
        let caught_up = self.woke_at.map_or(f64::MIN, |at| at + CATCH_UP_MS);
        if is_from(caught_up.max(now - UNWATCHED_MS)) {
            return true;
        }
        capture.wake();
        let since = caught_up.max(now);
        while !is_from(since) {
            if now_ms() >= since + WATCH_AGAIN_MS || self.user().is_err() {
                return false;
            }
            sleep_ms(5.0);
        }
        true
    }

    /// The system had put the app to sleep, and it has just woken up. What its captures say first is from before.
    pub fn has_slept(&mut self) {
        self.woke_at = Some(now_ms());
    }

    /// With several monitors, the keys go to the window in front, wherever it is. If the model chose a screen, or clicked on
    /// one in this response, they are for there: a click takes the keyboard there a moment later. On any other one, it has to
    /// know what is there. After `open_app` they are for that app, wherever it opened, until it chooses a screen again.
    fn check_screen(&self, ctx: &StepContext) -> Result<(), Refusal> {
        if self.frames.screens().is_empty() {
            return Ok(());
        }
        if !ctx.around.is_chosen && self.has_jumped(ctx) {
            let message = "another window has the keyboard now, on another screen; look at the new image";
            return Err(refuse("keyboard_elsewhere", message, Rejection::FocusChanged));
        }
        if self.has_switched_app(ctx.turn) && !ctx.around.is_chosen {
            return Ok(());
        }
        let here = ctx.frame.geometry.display;
        let clicked = self.last_click.as_ref().is_some_and(|c| c.turn == ctx.turn);
        let deadline = now_ms() + if clicked { 300.0 } else { 0.0 };
        loop {
            let Some(there) = self.screen_in_front().filter(|s| s.monitor.rect != here) else { return Ok(()) };
            if now_ms() < deadline {
                sleep_ms(10.0);
                self.user()?;
                continue;
            }
            // On one that is off limits, `inspect` says it.
            if there.frames.is_none() {
                return Ok(());
            }
            let display = there.monitor.rect;
            let number = 1 + self.frames.screens().iter().filter(|s| s.frames.is_some()).take_while(|s| s.monitor.rect != display).count();
            let message = if ctx.around.is_chosen || clicked {
                format!(
                    "the keyboard is not on that screen but on screen {number}; click the window you need first, or write screen {number}"
                )
            } else if ctx.around.images().any(|f| f.geometry.display == display) {
                return Ok(());
            } else {
                format!("the app with the keyboard is on screen {number}, and you have no image of it; look at the new one")
            };
            return Err(refuse("keyboard_elsewhere", &message, Rejection::FocusChanged));
        }
    }

    /// The keys were for a window that closed, or that the last one left, and the window that gets them now is on another screen. On
    /// the same one, what changed on it stops them.
    fn has_jumped(&self, ctx: &StepContext) -> bool {
        let last = self.wrote_in.as_ref().filter(|(turn, _)| *turn == ctx.turn);
        let was = last.map_or(&ctx.around.in_front, |(_, window)| window);
        let (Some(was), Some(now)) = (was, self.desktop.front_window()) else { return false };
        let screens = self.frames.screens();
        let rects: Vec<Rect> = screens.iter().map(|s| s.monitor.rect).collect();
        let at = holding(&rects, &now.bounds);
        // On one that is off limits, `inspect` says it.
        now.id != was.id && at != holding(&rects, &was.bounds) && at.is_some_and(|at| screens[at].frames.is_some())
    }

    /// A window came to the front on another screen than the one of this image, and it was not there before.
    fn came_up_elsewhere(&self, seen: &Frame, before: Option<&WindowStamp>) -> bool {
        let rects: Vec<Rect> = self.frames.screens().iter().map(|s| s.monitor.rect).collect();
        if rects.is_empty() {
            return false;
        }
        let Some(now) = self.desktop.front_window() else { return false };
        let Some(at) = holding(&rects, &now.bounds) else { return false };
        let is_the_same = |w: &WindowStamp| w.id == now.id && holding(&rects, &w.bounds) == Some(at);
        rects[at] != seen.geometry.display && !before.is_some_and(is_the_same)
    }

    /// The capture of the screen this image is from.
    fn capture(&self, of: &Frame) -> Option<Arc<dyn FrameSource>> {
        capture_of(&self.frames, of.geometry.display)
    }

    /// The newest image of the screen this one is from.
    fn latest(&self, of: &Frame) -> Option<Arc<Frame>> {
        self.capture(of)?.latest()
    }

    /// The monitor of this image is gone or has moved. With only one, just the points depend on it.
    fn has_lost_display(&self, seen: &Frame, has_points: bool, uses_keyboard: bool) -> bool {
        let screens = self.frames.screens();
        if screens.is_empty() {
            return has_points && self.desktop.display() != seen.geometry.display;
        }
        (has_points || uses_keyboard) && !screens.iter().any(|s| s.monitor.rect == seen.geometry.display)
    }

    /// With several monitors, the one that has the window in front.
    fn screen_in_front(&self) -> Option<Screen> {
        self.screen_of(|| self.desktop.front_window())
    }

    /// With several monitors, the one that has this window. With one, nobody looks for the window.
    fn screen_of(&self, window: impl FnOnce() -> Option<WindowStamp>) -> Option<Screen> {
        let mut screens = self.frames.screens();
        if screens.is_empty() {
            return None;
        }
        let rects: Vec<Rect> = screens.iter().map(|s| s.monitor.rect).collect();
        let at = holding(&rects, &window()?.bounds)?;
        Some(screens.swap_remove(at))
    }

    /// The window in front is on a monitor that the user does not let it see.
    fn is_front_hidden(&self) -> bool {
        self.screen_in_front().is_some_and(|s| s.frames.is_none())
    }

    /// The same, for a window of an app.
    fn is_hidden(&self, window: Option<u64>) -> bool {
        let Some(id) = window else { return false };
        self.screen_of(|| self.desktop.windows().into_iter().find(|w| w.id == id)).is_some_and(|s| s.frames.is_none())
    }

    /// Among these images, the one of the screen that has the window in front.
    fn image_in_front<'a>(&self, images: impl Iterator<Item = &'a Arc<Frame>>) -> Option<Arc<Frame>> {
        let mut images = images.peekable();
        images.peek()?;
        let display = self.screen_in_front()?.monitor.rect;
        images.find(|f| f.geometry.display == display).cloned()
    }

    /// The `turn` response brought another app to the front and no key has been pressed yet.
    pub fn is_opening_app(&self, turn: usize) -> bool {
        self.keyboard.as_ref().is_some_and(|k| k.turn == turn && k.opening.is_some())
    }

    /// The `turn` response brought another app to the front.
    pub fn has_switched_app(&self, turn: usize) -> bool {
        self.keyboard.as_ref().is_some_and(|k| k.turn == turn && k.opened.is_some())
    }

    /// The monitor where the last key landed, right after it.
    pub fn keyboard_on(&self) -> Option<Rect> {
        self.keyboard.as_ref().map(|k| k.frame.geometry.display)
    }

    /// A wait after `open_app` ends early on the next image. A key that follows does not need an image but a ready
    /// app, so it receives the remaining time requested by the model.
    fn finish_opening(&self, ctx: &StepContext) -> Result<(), Refusal> {
        while let Some(ready) = self.expected(ctx).opening {
            let left = ready - now_ms();
            if left <= 0.0 {
                break;
            }
            sleep_ms(left.min(20.0));
            self.user()?;
        }
        Ok(())
    }

    /// A click is verified against the pixels and the window at its point. A key has no point, so it counts what it
    /// would receive now and that the screen remains the one on which it was planned.
    fn check_keyboard(&mut self, ctx: &StepContext, focus: Option<&ElementRef>) -> Result<(), Refusal> {
        let expected = self.expected(ctx);
        if let Some(front) = expected.front {
            if self.front_pid() != front {
                return Err(refuse(
                    "front_app",
                    "another app came to the front; look at the new image",
                    Rejection::FocusChanged,
                ));
            }
        }
        // Only a focus that could be read may have changed. Not being able to read it is also a change.
        if let Some(Some(seen)) = &expected.focus {
            if focus != Some(seen) {
                return Err(refuse(
                    "focus_changed",
                    "something else has the keyboard now; look at the new image",
                    Rejection::FocusChanged,
                ));
            }
        }
        if expected.opening.is_some() {
            return Ok(());
        }
        // A small dialog may keep the key even if the same field still claims to have the keyboard.
        let seen: HashSet<u64> = expected.windows.iter().map(|w| w.id).collect();
        let front = self.front_pid();
        // The model has just asked for the app that the response opened: its window is in no image yet, and it is no news.
        let is_opened = |w: &WindowStamp| expected.opened == Some(w.pid);
        let is_new = |w: &WindowStamp| !seen.contains(&w.id) || (!is_opened(w) && self.has_come_since(&expected.frame, w, ctx));
        if self.desktop.windows().iter().any(|w| Some(w.pid) == front && !w.is_own && is_new(w)) {
            return Err(refuse("window_changed", "a new window opened; look at the new image", Rejection::WindowChanged));
        }
        match self.has_changed_much(&expected.frame) {
            Some(false) => Ok(()),
            Some(true) => {
                self.held_back += 1;
                Err(refuse("stale", "much of the screen changed; look at the new image", Rejection::StaleTarget))
            }
            None => Err(self.without_image()),
        }
    }

    /// A key that was for another screen than the one the model works on: with this code, what it sees next is that other one. With
    /// the image of the one it works on, it would be held back again for the same reason.
    fn said_of_its_screen(&self, mut refusal: Refusal, ctx: &StepContext) -> Refusal {
        let there = self.image_in_front(ctx.around.images());
        if there.is_some_and(|f| f.geometry.display != ctx.frame.geometry.display) {
            refusal.code = "keyboard_elsewhere".into();
        }
        refusal
    }

    /// What the next key in the response can wait for after `command`.
    #[allow(clippy::too_many_arguments)]
    fn note_keyboard(
        &mut self,
        command: &Command,
        ctx: &StepContext,
        focus: Option<ElementRef>,
        started: f64,
        latest: Option<Arc<Frame>>,
        windows: Arc<Vec<WindowStamp>>,
        front: Option<Pid>,
    ) {
        let mut next = self.expected(ctx);
        let stays = match command {
            Command::Wait { ms } => {
                if self.woke_early && self.is_opening_app(ctx.turn) {
                    if let Some(k) = self.keyboard.as_mut() {
                        k.opening = Some(started + *ms as f64);
                    }
                }
                return;
            }
            Command::Scroll { .. } | Command::Move { .. } => return,
            Command::Key(chord) => keeps_focus(chord),
            Command::Type(text) => !has_break(text),
            _ => false,
        };
        if command.uses_keyboard() {
            self.held_back = 0;
            next.front = Some(self.front_pid());
        } else {
            next.front = None;
        }
        // From a click on, the keyboard is on the screen that was clicked.
        if command.is_pointer() && next.frame.geometry.display != ctx.frame.geometry.display {
            next.frame = ctx.frame.clone();
        }
        let was_opening = next.opening.is_some();
        next.opening = None;
        next.before = Vec::new();
        let opened = self.front_pid();
        if matches!(command, Command::OpenApp(_)) && opened.is_some() && (opened != front || self.has_another_window()) {
            // It returns only when the app is in front, and the following keys are for it.
            next.front = Some(opened);
            next.opening = Some(started);
            next.opened = opened;
            next.before = std::mem::take(&mut self.before_launch);
        } else if command.uses_keyboard() && was_opening {
            // From here, a change is no longer the app opening.
            if let Some(latest) = latest {
                next.frame = latest;
                next.windows = windows;
            }
        }
        // What this key received, the next one receives too, even after a click: anything else has intervened.
        next.focus = if stays && focus.is_some() { Some(focus) } else { None };
        self.keyboard = Some(next);
    }

    /// Why the keyboard is not where the last click should have put it. None if it is, or if no click says otherwise.
    /// A click on something that could not be read says nothing about where the keyboard should be.
    fn focus_doubt(&self, step: &Step, focus: &Target, turn: usize) -> Option<&'static str> {
        let last = self.last_click.as_ref()?;
        if !last.target.is_known() || !focus.is_known() || focus.is_related(&last.target) {
            return None;
        }
        let types = matches!(step.command, Command::Type(_));
        let edits = edits(&step.command);
        if last.is_in_field {
            // Some fields open another one to write in. The model was told that the keyboard is there, has looked at what its click
            // did, and writes.
            let knows = |(told, had): &(usize, Option<ElementRef>)| *told != turn && *had == focus.element;
            if focus.is_text_input() && last.told.as_ref().is_some_and(knows) {
                return None;
            }
            return (last.turn == turn || edits).then_some(
                "keyboard focus is not on the field that was clicked; look at the new image and click the field again, or write \
without clicking if the keyboard is where it should be",
            );
        }
        // A button or icon can open a field. In the same turn, it only counts if the click moved the keyboard to a
        // field.
        if !(edits && last.turn == turn) {
            return None;
        }
        // One that could not be read when it clicked may have been there already.
        let has_moved = last.focus_before.is_some() && focus.element != last.focus_before;
        if (focus.is_text_input() || !types) && has_moved {
            return None;
        }
        Some(
            "the click did not put the keyboard in a text field; look at the new image, and write without clicking if the keyboard is \
where it should be",
        )
    }

    /// A double click opens something, and the key that follows in the same response is for what opened («enter the
    /// folder and paste»). Explorer takes time to show the new folder: a ctrl+v came 29 ms after the double click and
    /// pasted into the previous one. The key waits for the screen to change and settle, at most `OPEN_WAIT_MS` from
    /// the click; then the usual checks apply (if it changed a lot, it does not proceed and the model looks again).
    fn wait_for_open(&mut self, step: &Step, turn: usize) -> Result<(), Refusal> {
        if !step.command.uses_keyboard() {
            return Ok(());
        }
        let Some(click) = self.last_click.as_mut().filter(|c| c.turn == turn) else { return Ok(()) };
        let Some((before, at)) = click.opens.take() else { return Ok(()) };
        let start = now_ms();
        let deadline = at + OPEN_WAIT_MS;
        let mut changed = false;
        let mut checked = before.id;
        while now_ms() < deadline {
            if let Some(latest) = self.latest(&before).filter(|f| f.id != checked) {
                checked = latest.id;
                if latest.differs_materially(&before) && latest.differs_out_of(&before, &self.own_in(&latest)) {
                    changed = true;
                    break;
                }
            }
            sleep_ms(10.0);
            self.user()?;
        }
        if let Some(capture) = self.capture(&before).filter(|_| changed) {
            let left = (deadline - now_ms()).max(OPEN_QUIET_MS);
            still(&*capture, OPEN_QUIET_MS, left, &|| (self.check_user)().is_err());
            self.user()?;
        }
        self.open_wait = Some((changed, now_ms() - start));
        Ok(())
    }

    /// macOS closes a menu in its own time, and a click that arrives before goes with it: nobody hears of that click. One that is
    /// for another menu, which has opened from that one, has nothing to wait for.
    fn wait_for_menus(&mut self, to: Option<Point>) -> Result<(), Refusal> {
        let Some((menus, at)) = self.closing.take().filter(|(_, at)| now_ms() < at + MENU_CLOSES_MS) else { return Ok(()) };
        let is_new = |w: &WindowStamp| {
            w.layer == MENU_LAYER
                && !menus.contains(&w.id)
                && !self.staying.contains(&w.id)
                && to.is_some_and(|to| w.bounds.contains(to))
        };
        while now_ms() < at + MENU_CLOSES_MS {
            let now = self.desktop.windows();
            if now.iter().any(is_new) || !now.iter().any(|w| menus.contains(&w.id)) {
                return Ok(());
            }
            sleep_ms(10.0);
            self.user()?;
        }
        self.staying.extend(menus);
        Ok(())
    }

    /// Apps move the focus a moment after the click, so typing in the same turn waits a bit.
    fn wait_for_focus(&mut self, step: &Step, turn: usize) -> Result<(), Refusal> {
        if !step.command.uses_keyboard() {
            return Ok(());
        }
        let released = now_ms() + 300.0;
        while self.desktop.owns_keyboard() && now_ms() < released {
            sleep_ms(10.0);
            self.user()?;
        }
        let deadline = now_ms() + 300.0;
        let last = match &self.last_click {
            Some(l) if l.turn == turn => l.clone(),
            _ => {
                // An app that hides its tree builds it a moment after being asked.
                if !edits(&step.command) || self.desktop.focus().is_known() {
                    return Ok(());
                }
                let Some(front) = self.desktop.front_app() else { return Ok(()) };
                if is_blocked_app(self.os, front.name.as_deref()) || !self.desktop.wake_accessibility(front.pid) {
                    return Ok(());
                }
                while now_ms() < deadline && !self.desktop.focus().is_known() {
                    sleep_ms(10.0);
                    self.user()?;
                }
                return Ok(());
            }
        };
        if last.waited {
            return Ok(());
        }
        while now_ms() < deadline {
            let focus = self.desktop.focus();
            if !focus.is_known() {
                if let Some(pid) = self.front_pid() {
                    self.desktop.wake_accessibility(pid);
                }
            }
            // After a click on something unreadable, only a moved focus proves the click arrived.
            if focus.is_known()
                && (last.target.is_known() || focus.element != last.focus_before)
                && self.front_pid() == last.pid.or(focus.pid)
                && self.focus_doubt(step, &focus, turn).is_none()
            {
                return Ok(());
            }
            sleep_ms(10.0);
            self.user()?;
        }
        if let Some(l) = self.last_click.as_mut() {
            l.waited = true;
        }
        Ok(())
    }

    /// The capsule covers a point the model wants to reach: it moves aside, and the command proceeds when the window
    /// list no longer shows it there. If it persists after half a second, the usual checks reject the command. It returns
    /// where it was, if it had to move.
    fn clear_capsule(&self, points: &[Point]) -> Result<Option<Rect>, Refusal> {
        if points.is_empty() {
            return Ok(None);
        }
        let Some(id) = self.desktop.capsule_window() else { return Ok(None) };
        let covering = || {
            let capsule = self.desktop.windows().into_iter().find(|w| w.id == id)?.bounds;
            points.iter().any(|p| capsule.contains(*p)).then_some(capsule)
        };
        let Some(was) = covering() else { return Ok(None) };
        self.desktop.move_capsule_aside();
        let deadline = now_ms() + 500.0;
        while covering().is_some() && now_ms() < deadline {
            sleep_ms(10.0);
            self.user()?;
        }
        Ok(Some(was))
    }

    /// The quick check: the newest frame in memory against what the model saw, plus the window under the point.
    /// Returns the largest fraction changed and the points where the image changed, which decides `look_again`.
    fn guard_point(&mut self, step: &Step, ctx: &StepContext) -> Result<(f64, Vec<Changed>), Refusal> {
        let started = now_ms();
        let now = self.desktop.windows();
        // The image excludes the app's windows, so the model saw what was underneath.
        let then = self.windows_with(ctx, &ctx.frame).unwrap_or(&ctx.windows);
        let seen: Vec<WindowStamp> = then.iter().filter(|w| !w.is_own).cloned().collect();
        // Where it does not, what they cover says nothing of the page: the capsule gets bigger or smaller with what it says.
        let is_captured = self.is_captured(&ctx.frame);
        let own: Vec<Rect> = then.iter().chain(&now).filter(|w| is_captured && w.is_own).map(|w| w.bounds).collect();
        let Some(latest) = self.latest(&ctx.frame) else { return Err(self.without_image()) };
        let moving = self.moving_since(&ctx.frame);
        self.moving_cells = Some(moving.count());
        // Another page: the screen's stillness changed a lot. No video masks it.
        let other_page =
            moving.count() > 0 && latest.geometry == ctx.frame.geometry && moving.changed_much(&ctx.frame, &latest);
        let mut worst: f64 = 0.0;
        let mut changed = Vec::new();
        for (index, p) in step.coordinates().into_iter().enumerate() {
            let Some(point) = ctx.frame.geometry.point(p.x, p.y) else { continue };
            let found = hit(point, &now);
            let fail = |code: &str, message: &str, reason: Rejection| refuse(code, message, reason);
            if found.top.as_ref().map(|w| w.is_own) != Some(true) && found != hit(point, &seen) {
                self.guard_ms = Some(now_ms() - started);
                return Err(fail(
                    "window_changed",
                    "another window is now at the target; look at the new image",
                    Rejection::WindowChanged,
                ));
            }
            // If one of them was over the point itself, the model has not seen what is there.
            let is_covered = own.iter().any(|w| w.contains(point));
            let hidden: Vec<Rect> = own.iter().filter(|_| !is_covered).map(|w| place_in(&ctx.frame, w)).collect();
            let top = window_top(point, &seen);
            let verdict = quick_check(&ctx.frame, &latest, p, top, found.top.as_ref(), &moving, &hidden);
            // Where it is pressed, and where what is dragged is dropped.
            let guard = match step.command {
                _ if step.pressed_at() == Some(p) => Some(&mut self.rows),
                Command::Drag { .. } => Some(&mut self.drops),
                _ => None,
            };
            let window = found.top.map(|w| w.bounds);
            match verdict {
                Verdict::Clear(_)
                    if guard.is_some_and(|rows| rows.refuses(&ctx.frame, latest.clone(), p, window, || self.desktop.pointer())) =>
                {
                    self.guard_ms = Some(now_ms() - started);
                    return Err(fail("stale", ANOTHER_ROW, Rejection::StaleTarget));
                }
                Verdict::Clear(f) => worst = worst.max(f),
                Verdict::Moving(f) if other_page => {
                    self.guard_ms = Some(now_ms() - started);
                    let mut r =
                        fail("stale", "the screen changed at the target; look at the new image", Rejection::StaleTarget);
                    r.changed = Some(f);
                    return Err(r);
                }
                Verdict::Stale(f) | Verdict::Moving(f) => {
                    worst = worst.max(f);
                    changed.push(Changed { index, fraction: f, moving: matches!(verdict, Verdict::Moving(_)) });
                    if self.patch_split.is_none() {
                        let split = crate::core::motion::patch(&ctx.frame, &latest, p, &moving, &hidden);
                        self.patch_split = split.map(|s| (s.still_share, s.still));
                    }
                }
                Verdict::WindowChanged => {
                    self.guard_ms = Some(now_ms() - started);
                    return Err(fail(
                        "window_changed",
                        "another window is now at the target; look at the new image",
                        Rejection::WindowChanged,
                    ));
                }
                Verdict::OwnWindow => {
                    self.guard_ms = Some(now_ms() - started);
                    return Err(fail("own_window", OWN_WINDOW, Rejection::OwnWindow));
                }
            }
        }
        self.guard_ms = Some(now_ms() - started);
        Ok((worst, changed))
    }

    /// What is held goes to `to`. If another row of a list has come there since the model looked, it is not dropped on it: it goes back to
    /// where it was taken, as the end of the reply lets it go wherever it is.
    fn guard_drop(&mut self, step: &Step, to: Point, ctx: &StepContext) -> Result<(), Refusal> {
        if self.taken.is_none() {
            self.taken = self.latest(&ctx.frame).map(|now| (self.held_at, now));
        }
        let Some((from, now)) = self.taken.clone() else { return Err(self.without_image()) };
        // Not the ones that there are now: the picture of what is dragged can be one of them.
        let window = window_top(to, self.windows_with(ctx, &ctx.frame).unwrap_or(&ctx.windows)).map(|w| w.bounds);
        let there = step.coordinates().first().copied();
        if !there.is_some_and(|there| self.drops.refuses(&ctx.frame, now, there, window, || Some(from))) {
            return Ok(());
        }
        // Let go where it was pressed, it can be a click on it. To take it away first and back would be worse: if its own list is the one
        // that has moved, it would be dropped on the row that is there now.
        let has_moved = self.held_at != from;
        self.slide(self.held_at, from, ctx.run)?;
        self.post(&InputAction::DragUp(from), ctx.run)?;
        let end = if has_moved { "is back where it was" } else { "was let go where it was taken, which may have clicked it" };
        Err(refuse("stale", &format!("{ANOTHER_ROW}. What was held {end}"), Rejection::StaleTarget))
    }

    /// A click where the image changed since the model looked. If only self-moving things changed (a video), pixels
    /// say nothing: it proceeds if under the point the same window and element read there before the model looked
    /// remain, or if no element is readable there. What is readable now is kept for next time, so a video yields at
    /// most a `stale`. A new page or a menu opened on top changes the element. If the still parts changed, the model
    /// looks again: the same button can say something else now.
    fn look_again(&mut self, step: &Step, ctx: &StepContext, inspected: &Inspection, changed: &[Changed]) -> Result<(), Refusal> {
        let now = now_ms();
        let mut refusal = None;
        for (i, p) in step.coordinates().into_iter().enumerate() {
            let window = inspected.fronts.get(i).and_then(|h| h.top.as_ref()).map(|w| w.id);
            let element = inspected.targets.get(i).and_then(|t| t.element.clone());
            if let Some(c) = changed.iter().find(|c| c.index == i) {
                let is_same = |r: &Reading| r.window == window && r.element == element;
                if c.moving && self.reading_near(p, &ctx.frame).is_some_and(is_same) {
                    self.second_look = true;
                } else if refusal.is_none() {
                    let mut r =
                        refuse("stale", "the screen changed at the target; look at the new image", Rejection::StaleTarget);
                    r.changed = Some(c.fraction);
                    refusal = Some(r);
                }
            }
            self.readings.push_back(Reading { at: p, geometry: ctx.frame.geometry, window, element, read_at: now });
            while self.readings.len() > READINGS {
                self.readings.pop_front();
            }
        }
        refusal.map_or(Ok(()), Err)
    }

    /// What was read near `p` before `seen` was captured.
    fn reading_near(&self, p: Point, seen: &Frame) -> Option<&Reading> {
        let now = now_ms();
        self.readings.iter().rev().find(|r| {
            r.geometry == seen.geometry
                && r.read_at <= seen.captured_at
                && now - r.read_at <= READING_MS
                && (r.at.x - p.x).abs() <= PATCH_W / 2.0
                && (r.at.y - p.y).abs() <= PATCH_H / 2.0
        })
    }

    /// What was self-moving when `seen` was captured, and still is.
    fn moving_since(&self, seen: &Frame) -> Moving {
        self.moving_by(seen, now_ms())
    }

    /// The same, with nothing of what has happened after `time`.
    fn moving_by(&self, seen: &Frame, time: f64) -> Moving {
        let acted: Vec<f64> = self.acted.iter().copied().collect();
        let Some(capture) = self.capture(seen) else { return Moving::none() };
        capture.motion().map_or_else(Moving::none, |m| m.moving(seen, time, &acted))
    }

    fn note_action(&mut self) {
        let now = now_ms();
        self.acted.push_back(now);
        while self.acted.front().is_some_and(|t| now - t > ACTED_MS) {
            self.acted.pop_front();
        }
    }

    /// A normal window in front owns the click. Under a higher layer, accessibility says what is really there.
    fn app_at(found: &Hit, target: &Target) -> Option<Pid> {
        if let Some(front) = &found.front {
            if front.layer == 0 {
                return Some(front.pid);
            }
        }
        target.pid.or(found.top.as_ref().map(|w| w.pid)).or(found.front.as_ref().map(|w| w.pid))
    }

    /// Vetoes first, then what is known about the target. One that cannot be read is not a reason to reject.
    fn inspect(&mut self, step: &Step, points: &[Point], turn: usize) -> Result<Inspection, Refusal> {
        let own = self.desktop.own_pid();
        let own_window = || refuse("own_window", OWN_WINDOW, Rejection::OwnWindow);
        let blocked = |app: Option<String>| refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(app);
        // Opening a file with a blocked app: the model may have hit another file, and it must know that.
        let blocked_file =
            |app: String| refuse("blocked_app", OPENS_IN_BLOCKED_APP, Rejection::BlockedApp).with_app(Some(app));
        let command = &step.command;
        match command {
            Command::Click { .. }
            | Command::Drag { .. }
            | Command::Scroll { .. }
            | Command::Move { .. }
            | Command::Hold { .. }
            | Command::Release { .. } => {
                let windows = self.desktop.windows();
                for point in points {
                    let window = window_top(*point, &windows);
                    if window.is_some_and(|w| w.is_own) {
                        return Err(own_window());
                    }
                    if let Some(name) = window.and_then(|w| self.blocked_name(w.pid)) {
                        return Err(blocked(Some(name)));
                    }
                }
                // What is clicked is told by its name. `click_when` knows it already.
                let is_told = matches!(command, Command::Click { .. }) && self.aimed_at.is_none();
                let ask = |p: &Point| if is_told { self.desktop.target_with_its_name(*p) } else { self.desktop.target(*p) };
                let targets: Vec<Target> = points.iter().map(ask).collect();
                // After the accessibility queries, this catches it before sending what will be opened on top later.
                let after = self.desktop.windows();
                let fronts: Vec<Hit> = points.iter().map(|p| hit(*p, &after)).collect();
                if fronts.iter().any(|h| h.front.as_ref().is_some_and(|w| w.is_own) || h.top.as_ref().is_some_and(|w| w.is_own)) {
                    return Err(own_window());
                }
                // The floating panel of a blocked app counts too, even if accessibility does not read it.
                if let Some(name) = fronts.iter().find_map(|h| h.front.as_ref().and_then(|w| self.blocked_name(w.pid))) {
                    return Err(blocked(Some(name)));
                }
                for target in &targets {
                    if target.pid == Some(own) {
                        return Err(own_window());
                    }
                    if let Some(name) = target.pid.and_then(|pid| self.blocked_name(pid)) {
                        return Err(blocked(Some(name)));
                    }
                    if target.is_password == Some(true) && command.is_pointer() {
                        return Err(refuse(
                            "password",
                            "password entry is active; the user must do this",
                            Rejection::SecureField,
                        ));
                    }
                }
                self.unreadable = !targets.iter().all(|t| t.is_known());
                // A double click on a file opens it with its usual app, and a click on a menu entry can open the
                // selection or name the app that opens it: either of the two can be blocked.
                if let Command::Click { kind, .. } = command {
                    let how = match kind {
                        ClickKind::Left => Some(Opening::Click(points[0])),
                        ClickKind::Double => Some(Opening::DoubleClick(points[0])),
                        ClickKind::Right => None,
                    };
                    if let Some(name) = how.and_then(|how| self.blocked_opening(&how)) {
                        return Err(blocked_file(name));
                    }
                }
                if command.is_scroll() {
                    return Ok(Inspection { targets: vec![], fronts, app: None });
                }
                let app = Self::app_at(&fronts[0], &targets[0]);
                Ok(Inspection { targets, fronts, app })
            }
            Command::Type(_) | Command::Key(_) => {
                if let Command::Key(chord) = command {
                    if is_blocked_chord(chord) {
                        return Err(refuse("blocked_key", "that shortcut is off limits", Rejection::BlockedKey));
                    }
                    if can_copy_any_screen(self.os, chord) && self.frames.screens().iter().any(|s| s.frames.is_none()) {
                        return Err(refuse("hidden_screen", COPIES_HIDDEN, Rejection::HiddenScreen));
                    }
                }
                let front = self.desktop.front_app();
                let front_name = front.as_ref().and_then(|f| f.name.clone());
                if is_blocked_app(self.os, front_name.as_deref()) {
                    return Err(blocked(front_name));
                }
                if self.is_front_hidden() {
                    return Err(refuse("hidden_screen", KEYBOARD_HIDDEN, Rejection::HiddenScreen));
                }
                let mut focus = self.desktop.focus();
                if self.desktop.secure_input() {
                    focus.is_password = Some(true);
                }
                if focus.is_password == Some(true) {
                    return Err(refuse("password", "password entry is active; the user must do this", Rejection::SecureField));
                }
                if focus.pid == Some(own) || front.as_ref().is_some_and(|f| f.pid == own) || self.desktop.owns_keyboard() {
                    return Err(refuse("own_window", OWN_KEYBOARD, Rejection::OwnWindow));
                }
                let Some(front) = front else {
                    return Err(refuse("unknown_target", "no app has the keyboard", Rejection::UnknownTarget));
                };
                if focus.pid.is_some_and(|pid| pid != front.pid) {
                    return Err(refuse(
                        "focus_changed",
                        "keyboard focus is in another app; look at the new image",
                        Rejection::FocusChanged,
                    ));
                }
                self.unreadable = !focus.is_known();
                // Typing right after a click must land in what that click focused, not in another field or another
                // app.
                if let Some(click) = self.last_click.as_mut().filter(|c| c.pid.is_some_and(|pid| pid != front.pid)) {
                    if !click.told_app.is_some_and(|(told, app)| told != turn && app == front.pid) {
                        click.told_app = Some((turn, front.pid));
                        return Err(refuse(
                            "focus_changed",
                            "another app has the keyboard since the click; look at the new image, and write without clicking if \
it is for that one",
                            Rejection::FocusChanged,
                        ));
                    }
                    // It has looked since then, and insists: the keys are no longer for what was clicked.
                    self.last_click = None;
                }
                if let Some(message) = self.focus_doubt(step, &focus, turn) {
                    if let Some(click) = self.last_click.as_mut() {
                        click.told = Some((turn, focus.element.clone()));
                    }
                    return Err(refuse("focus_changed", message, Rejection::FocusChanged));
                }
                // Enter, or a name and a line break, open files in the file explorer.
                for how in openings(command) {
                    if let Some(name) = self.blocked_opening(&how) {
                        return Err(blocked_file(name));
                    }
                }
                Ok(Inspection { targets: vec![focus], fronts: vec![], app: Some(front.pid) })
            }
            _ => Ok(Inspection::default()),
        }
    }

    fn inject(
        &mut self,
        command: &Command,
        points: &[Point],
        target: &Target,
        seen: &Arc<Frame>,
        ctx: &StepContext,
    ) -> Result<(), Refusal> {
        let run = ctx.run;
        match command {
            Command::Wait { ms } => self.wait(*ms, seen, ctx),
            Command::OpenApp(name) => {
                self.open_app(name, ctx, seen.geometry.display)?;
                if !self.gate.is_current(run) {
                    return Err(Rejection::Superseded.into());
                }
                Ok(())
            }
            Command::Click { kind, .. } => match kind {
                ClickKind::Left => self.post(&InputAction::Click(points[0], 1), run),
                ClickKind::Right => self.post(&InputAction::RightClick(points[0]), run),
                ClickKind::Double => {
                    self.post(&InputAction::Click(points[0], 1), run)?;
                    self.post(&InputAction::Click(points[0], 2), run)
                }
            },
            Command::Drag { .. } => {
                let result = self.drag(points[0], points[1], run);
                // Never leave the button pressed, even when stopping.
                self.gate.release_run(run);
                result
            }
            Command::Hold { .. } => {
                self.post(&InputAction::DragDown(points[0]), run)?;
                self.held_at = points[0];
                Ok(())
            }
            Command::Move { .. } => {
                if !self.gate.is_holding() {
                    return self.post(&InputAction::Move(points[0]), run);
                }
                let from = self.held_at;
                self.slide(from, points[0], run)
            }
            Command::Release { .. } => {
                let from = self.held_at;
                self.slide(from, points[0], run)?;
                self.post(&InputAction::DragUp(points[0]), run)
            }
            Command::Scroll { direction, amount, .. } => {
                let lines = if *direction == Direction::Down { *amount } else { -*amount };
                self.post(&InputAction::Scroll(points[0], lines), run)
            }
            Command::Key(chord) => self.post(&InputAction::Key(chord.clone()), run),
            Command::Type(text) => {
                if self.wait_for_field(target)? {
                    // What was checked before the wait: a dialog that opened meanwhile has the keyboard, whatever the field says.
                    self.check_screen(ctx)?;
                    self.check_keyboard(ctx, target.element.as_ref())?;
                }
                self.type_text(text, target, run)
            }
            _ => Ok(()), // The brain's
        }
    }

    fn drag(&mut self, from: Point, to: Point, run: u64) -> Result<(), Refusal> {
        self.post(&InputAction::DragDown(from), run)?;
        self.held_at = from;
        self.slide(from, to, run)?;
        let last = self.held_at;
        self.post(&InputAction::DragUp(last), run)
    }

    /// `here` is the monitor it works on.
    fn open_app(&mut self, asked: &str, ctx: &StepContext, here: Rect) -> Result<(), Refusal> {
        let (run, at) = (ctx.run, ctx.around.open_at);
        let (name, link) = if self.desktop.takes_links() { app_and_link(asked) } else { (asked, None) };
        let short: String = name.chars().take(40).collect();
        if is_blocked_app(self.os, Some(name)) {
            return Err(refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(Some(short)));
        }
        let at = at.or_else(|| self.placing.as_ref()?.still_opening(name));
        let is_asked = at.is_some_and(|at| at.is_asked);
        let place = at.map_or(here, |at| at.display);
        let mut found = if is_asked { self.desktop.find_app_on(name, place) } else { self.desktop.find_app(name) };
        // It could do nothing in a window that it may not see, and only the user takes one out of there.
        if !is_asked && self.is_hidden(found.as_ref().and_then(|app| app.window)) {
            found = self.desktop.find_app_on(name, place);
        }
        let Some(mut app) = found else {
            return Err(refuse("no_app", &format!("no app named {short}"), Rejection::UnknownTarget));
        };
        if is_blocked_app(self.os, app.process.as_deref()) || is_blocked_app(self.os, Some(&app.name)) {
            let found = app.process.clone().unwrap_or_else(|| app.name.clone());
            return Err(refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(Some(found)));
        }
        if !is_asked && self.is_hidden(app.window) {
            return Err(out_of_sight(&short));
        }
        if let Some(link) = link {
            // Without it the app would show something else, and the model would take it for what it asked for.
            let no_link = |why| refuse("no_link", &format!("{why}; nothing was opened: open {short} without it"), Rejection::Invalid);
            app = self.desktop.with_link(app, link, &ctx.around.said, &ctx.around.tested).map_err(no_link)?;
        }
        self.before_launch = self.frames.screens().iter().filter_map(|s| s.frames.as_ref()?.latest()).collect();
        // `open_on` is for what opens now: a window that is already open stays where the user has it.
        let at = at.filter(|at| at.is_asked || app.window.is_none());
        // Apps can open where the user is, and it may not see that monitor.
        let is_user_hidden = || self.frames.listed().iter().any(|m| m.has_user && !m.is_seen);
        let place = at.map(|at| at.display).or_else(|| (app.window.is_none() && is_user_hidden()).then_some(here));
        self.placing = (!self.frames.screens().is_empty()).then(|| Placing::new(name, app.clone(), run, at, place, &*self.desktop));
        let desktop = self.desktop.clone();
        let launch = app.clone();
        let asked_at = now_ms();
        let started = self.gate.start(run, &*self.sink, || {
            let opened = place.map_or_else(|| desktop.launch(&launch), |display| desktop.launch_on(&launch, display));
            opened.map_err(|_| refuse("open_failed", &format!("could not open {short}"), Rejection::InputFailed))
        });
        if started.is_err() {
            self.placing = None;
        }
        started?;
        let which = app.launch.split(' ').next().unwrap_or_default().to_string();
        if link.is_some() {
            // Also if it does not come to the front in time: it can still be coming.
            self.led = Some(Led { app: which, turn: Some(ctx.turn), at: asked_at, is_late: false });
        } else if self.led.as_ref().is_some_and(|led| led.app != which) {
            self.led = None;
        }
        self.launched_at = Some(asked_at);
        self.note_post();
        self.note_action();
        // However this ends, the keys are no longer for what was clicked before.
        self.last_click = None;
        // The next command usually writes, and until the change ends another app still has the keyboard.
        let until = now_ms() + COMES_UP_MS;
        for _ in 0..150 {
            let is_up = self.has_come_up(&app)?;
            // It can be in front because it was already, and what is asked for is where the link leads.
            if let Some(can_come) = link.and_then(|_| self.desktop.lost_link()) {
                self.keep_led(can_come);
                let why = format!("the phone did not follow that link; look at the new image, and go on in {short} without it");
                return Err(refuse("no_link", &why, Rejection::Invalid));
            }
            if is_up {
                return Ok(());
            }
            sleep_ms(10.0);
            self.user()?;
            if self.placing.is_some() && now_ms() >= until {
                break;
            }
        }
        if self.has_come_up(&app)? {
            return Ok(());
        }
        if self.desktop.is_in_front(&app) && self.is_front_hidden() {
            return Err(out_of_sight(&short));
        }
        let elsewhere = if self.is_hidden(app.only) { ", and the window it has open is on a screen you may not see" } else { "" };
        if let Some(led) = &mut self.led {
            led.is_late = true;
        }
        Err(refuse(
            "not_in_front",
            &format!("{short} did not come to the front yet{elsewhere}; look at the new image"),
            Rejection::FocusChanged,
        ))
    }

    /// The app that was opened is in front, on a monitor that it may see and, if it had to be on a given one, there.
    fn has_come_up(&mut self, app: &AppLaunch) -> Result<bool, Refusal> {
        self.placed = self.place_opened();
        let placing = self.placing.as_ref();
        if !placing.is_some_and(Placing::has_place) {
            let is_in_front = placing.map_or_else(|| self.desktop.is_in_front(app), |placing| placing.is_in_front(&*self.desktop));
            return Ok(is_in_front && !self.is_front_hidden());
        }
        if self.placed == Some(Placed::Stuck) {
            self.user()?;
            return Err(refuse(
                "not_moved",
                "it opened on another screen, and it could not be moved to that one; look at the new image",
                Rejection::InputFailed,
            ));
        }
        Ok(self.placed.is_some() && !self.is_front_hidden())
    }

    /// Apps follow a drag only when the pointer passes through the intermediate points.
    fn slide(&mut self, start: Point, end: Point, run: u64) -> Result<(), Refusal> {
        if start == end {
            return Ok(());
        }
        for step in 1..=12 {
            sleep_ms(12.0);
            self.user()?;
            let part = step as f64 / 12.0;
            let point =
                if step == 12 { end } else { Point::new(start.x + (end.x - start.x) * part, start.y + (end.y - start.y) * part) };
            self.post(&InputAction::DragMove(point), run)?;
            self.held_at = point;
        }
        Ok(())
    }

    /// Wait for the user to release their keys: with the talk key (right Ctrl) pressed, a click or a key would be
    /// something else. No limit while they talk; it ends if they stop or something new arrives. Once the phrase is over,
    /// a key that does not come up in `KEYS_HELD_MS` is told to the model instead of leaving the task waiting for ever.
    fn wait_keys_up(&mut self, run: u64) -> Result<(), Refusal> {
        let mut quiet_since = None;
        while self.sink.keys_held() {
            self.user()?;
            if !self.gate.is_current(run) {
                return Err(Rejection::Superseded.into());
            }
            if self.gate.is_live(run) {
                quiet_since = None;
            } else if now_ms() - *quiet_since.get_or_insert_with(now_ms) > KEYS_HELD_MS {
                return Err(refuse(
                    "keys_held",
                    "a modifier key is held down, so nothing was sent; ask the user to release it",
                    Rejection::InputFailed,
                ));
            }
            sleep_ms(10.0);
        }
        Ok(())
    }

    /// What is not undone waits for the phrase that is already acting to end: its end can change everything. If it
    /// brings new words, the gate has already passed to them and this is voided.
    fn wait_speech_end(&mut self, run: u64) -> Result<(), Refusal> {
        while self.gate.is_live(run) {
            self.user()?;
            sleep_ms(10.0);
        }
        if !self.gate.is_current(run) {
            return Err(Rejection::Superseded.into());
        }
        Ok(())
    }

    fn post(&mut self, action: &InputAction, run: u64) -> Result<(), Refusal> {
        self.gate.post(action, run, &self.sink)?;
        self.note_post();
        self.note_action();
        Ok(())
    }

    fn note_post(&mut self) {
        self.posted = Some(match self.posted {
            Some((first, count)) => (first, count + 1),
            None => (now_ms(), 1),
        });
    }

    /// Wait for the screen to differ from `seen` and for what changed to be at rest, at most `ms`. A screen that never rests
    /// cannot spend all the turns: after two early ends with no other action in between, a wait runs fully. With several
    /// monitors, a window that comes to the front on another one, instead of the one that the model saw there, ends it too: what it
    /// waits for may be there. What the app says of itself or draws meanwhile does not.
    fn wait(&mut self, ms: u32, seen: &Arc<Frame>, ctx: &StepContext) -> Result<(), Refusal> {
        self.woke_early = false;
        let in_front = ctx.around.in_front.as_ref();
        let mut own: Vec<Rect> = ctx.windows.iter().filter(|w| w.is_own).map(|w| w.bounds).collect();
        own.extend(self.marks_on(seen));
        let ms = ms as f64;
        let deadline = now_ms() + ms;
        let calm = (ms * CALM_SHARE).clamp(CALM_LEAST_MS, CALM_MOST_MS);
        let restless = (ms * RESTLESS_SHARE).max(calm);
        self.moving_cells = Some(self.moving_since(seen).count());
        // The last image that brought something new; when the first one did, and since when there is nothing else.
        let (mut last, mut checked) = (seen.clone(), seen.id);
        let mut changing: Option<(f64, f64)> = None;
        let mut asked_front = 0.0;
        loop {
            self.user()?;
            let now = now_ms();
            if (self.early_wakes < 2 || self.placing.is_some()) && now - asked_front >= FRONT_EVERY_MS {
                asked_front = now;
                // Not once the user has been told that it is done: the computer can be theirs.
                if self.gate.is_working() {
                    self.placed = self.place_opened().or(self.placed);
                }
                if self.early_wakes < 2 && self.came_up_elsewhere(seen, in_front) {
                    self.early_wakes += 1;
                    self.woke_early = true;
                    return Ok(());
                }
            }
            if self.early_wakes < 2 {
                if let Some(latest) = self.latest(seen).filter(|f| f.id != checked) {
                    checked = latest.id;
                    // A video that follows is not the page that just loaded: what moves on its own is not a change.
                    if self.is_different(&last, &latest, &mut own) {
                        // What was sent last may not show yet.
                        let since = self.acted.back().map_or(latest.captured_at, |sent| sent.max(latest.captured_at));
                        changing = Some((changing.map_or(now, |(first, _)| first), since));
                        last = latest;
                    }
                }
                if let Some((first, since)) = changing {
                    let is_at_rest = self.capture(seen).is_some_and(|c| c.checked_at() >= since + calm);
                    if is_at_rest || now >= (first + restless).min(deadline) {
                        if self.is_different(seen, &last, &mut own) {
                            self.early_wakes += 1;
                            self.woke_early = true;
                            return Ok(());
                        }
                        // It is again as the model saw it.
                        changing = None;
                    }
                }
            }
            if now >= deadline {
                break;
            }
            sleep_ms((deadline - now).min(20.0));
        }
        self.early_wakes = 0;
        Ok(())
    }

    fn type_text(&mut self, text: &str, target: &Target, run: u64) -> Result<(), Refusal> {
        let total = clusters(text).len();
        let mut typed = 0;
        match self.type_pieces(text, target, run, &mut typed) {
            Ok(()) => Ok(()),
            Err(e) if typed > 0 => {
                let written = match self.sink.unwritten().map(|lost| typed.saturating_sub(lost)) {
                    Some(0) => "none of it was typed".to_string(),
                    Some(typed) => format!("only the first {typed} of {total} characters were typed"),
                    None => "it is not known how much of it was typed, maybe nothing; look at the field before you go on".to_string(),
                };
                Err(Refusal { code: e.code, message: format!("{written}: {}", e.message), reason: e.reason, changed: None, app: e.app })
            }
            Err(e) => Err(e),
        }
    }

    /// A click that is still arriving can take the keyboard out of its field for an instant, above all in a window that has just
    /// come to the front. Nothing is written until it is back. If it does not come back, the check of the first piece says so.
    /// True if it had to wait.
    fn wait_for_field(&self, target: &Target) -> Result<bool, Refusal> {
        let Some(field) = &target.element else { return Ok(false) };
        let start = now_ms();
        let mut waited = false;
        while self.desktop.focused_element().as_ref() != Some(field) && now_ms() - start < FIELD_BACK_MS {
            waited = true;
            sleep_ms(10.0);
            self.user()?;
        }
        Ok(waited)
    }

    fn type_pieces(&mut self, text: &str, target: &Target, run: u64, typed: &mut usize) -> Result<(), Refusal> {
        let app = self.front_pid();
        let pieces = pieces(text);
        let mut field = target.element.clone();
        for (index, piece) in pieces.iter().enumerate() {
            self.user()?;
            if self.front_pid() != app {
                return Err(refuse("front_app", "another app came to the front while typing", Rejection::FocusChanged));
            }
            if self.desktop.owns_keyboard() {
                return Err(refuse("own_window", OWN_KEYBOARD, Rejection::OwnWindow));
            }
            if self.desktop.secure_input() {
                return Err(refuse("password", "password entry is active; the user must do this", Rejection::SecureField));
            }
            // The rest of the text must not follow the keyboard to another field in the same app.
            if target.is_known() {
                let now = self.desktop.focused_element();
                if field.as_ref().is_some_and(|f| Some(f) != now.as_ref()) {
                    return Err(refuse(
                        "focus_changed",
                        "keyboard focus moved while typing; look at the new image",
                        Rejection::FocusChanged,
                    ));
                }
                field = now;
            }
            let action = match piece.as_str() {
                "\n" => InputAction::Key(KeyChord::parse("return").expect("return")),
                "\t" => InputAction::Key(KeyChord::parse("tab").expect("tab")),
                _ => InputAction::Text(piece.clone()),
            };
            self.post(&action, run)?;
            // Return and Tab can intentionally move to another field.
            if piece == "\n" || piece == "\t" {
                field = None;
            }
            *typed += clusters(piece).len();
            if index < pieces.len() - 1 {
                sleep_ms(4.0);
            }
        }
        Ok(())
    }
}

/// Text events carry at most 8 characters, without the spaces behind them, and 20 UTF-16 units. Never split a character; line breaks
/// and tabs go alone, like real keys.
pub fn pieces(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut count, mut units) = (0usize, 0usize);
    for cluster in clusters(text) {
        let first = cluster.chars().next().unwrap_or(' ');
        let single = if is_newline(first) {
            Some("\n")
        } else if cluster == "\t" {
            Some("\t")
        } else {
            None
        };
        let size: usize = cluster.chars().map(char::len_utf16).sum();
        // A space goes with what is before it, for the Mac: see `keys::mac_pieces`.
        if single.is_some() || (count >= 8 && cluster != " ") || units + size > 20 {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            count = 0;
            units = 0;
        }
        if let Some(s) = single {
            out.push(s.to_string());
        } else if !cluster.chars().any(char::is_control) {
            current.push_str(&cluster);
            count += 1;
            units += size;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod several;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::Modifier;
    use crate::core::desktop::{AppInfo, AppLaunch};
    use crate::core::geometry::Rect;
    use crate::core::motion::Motion;
    use crate::core::screen::{Bgra, SIGNATURE_CELLS};
    use crate::core::testkit;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn splits_text_like_ovc() {
        assert_eq!(pieces("hola mundo, qué tal"), vec!["hola mun", "do, qué ", "tal"]);
        // A space goes at the end of the piece before, even if that makes nine: the next one never begins with it.
        assert_eq!(pieces("El veloz murciélago"), vec!["El veloz ", "murciéla", "go"]);
        assert_eq!(pieces("uno dos   tres"), vec!["uno dos   ", "tres"]);
        assert_eq!(pieces("a\r\nb\tc"), vec!["a", "\n", "b", "\t", "c"]);
        assert_eq!(pieces(&"😀".repeat(11)), vec!["😀".repeat(8), "😀".repeat(3)]);
        // A thumb with a skin tone is 4 UTF-16 units and is never split.
        assert_eq!(pieces(&"👍🏽".repeat(6)), vec!["👍🏽".repeat(5), "👍🏽".to_string()]);
        assert_eq!(clusters("e\u{301}x").len(), 2);
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<InputAction>>);

    impl InputSink for Recorder {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            self.0.lock().unwrap().push(action.clone());
            Ok(())
        }
    }

    struct Frames(Mutex<Option<Arc<Frame>>>, Arc<Motion>);

    impl FrameSource for Frames {
        fn latest(&self) -> Option<Arc<Frame>> {
            self.0.lock().unwrap().clone()
        }
        fn checked_at(&self) -> f64 {
            now_ms()
        }
        fn motion(&self) -> Option<Arc<Motion>> {
            Some(self.1.clone())
        }
    }

    struct FakeDesktop {
        windows: Mutex<Vec<WindowStamp>>,
        focus: Mutex<Target>,
        /// Where the keyboard is for an instant, before it is in `focus`: one for each time it is asked.
        passing: Mutex<Vec<ElementRef>>,
        /// What accessibility says at any point.
        under: Mutex<Target>,
        /// What it says before that, one for each time it is asked.
        under_first: Mutex<Vec<Target>>,
        /// The apps that would open a file, and how it was asked.
        opens: Vec<String>,
        asked: Mutex<Vec<Opening>>,
        /// Where the capsule goes when it steps aside. None: there is no capsule.
        aside: Mutex<Option<Rect>>,
        /// How many times it was asked for its windows.
        looks: AtomicUsize,
    }

    const CAPSULE: u64 = 9;

    fn capsule(bounds: Rect) -> WindowStamp {
        WindowStamp { id: CAPSULE, pid: 1, bounds, is_own: true, layer: 1 }
    }

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 400.0, 200.0);

    impl Desktop for FakeDesktop {
        fn target(&self, _at: Point) -> Target {
            self.under_first.lock().unwrap().pop().unwrap_or_else(|| self.under.lock().unwrap().clone())
        }
        fn focus(&self) -> Target {
            self.focus.lock().unwrap().clone()
        }
        fn focused_element(&self) -> Option<ElementRef> {
            self.passing.lock().unwrap().pop().or_else(|| self.focus.lock().unwrap().element.clone())
        }
        fn display(&self) -> Rect {
            DISPLAY
        }
        fn front_app(&self) -> Option<AppInfo> {
            Some(AppInfo { pid: 7, name: Some("notepad".into()) })
        }
        fn app_name(&self, pid: Pid) -> Option<String> {
            Some(if pid == 9 { "keepassxc".into() } else { "notepad".into() })
        }
        fn windows(&self) -> Vec<WindowStamp> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            self.windows.lock().unwrap().clone()
        }
        fn owns_keyboard(&self) -> bool {
            false
        }
        fn text_of(&self, _field: &ElementRef) -> Option<String> {
            None
        }
        fn apps(&self) -> Vec<String> {
            vec!["notepad".into()]
        }
        fn find_app(&self, _name: &str) -> Option<AppLaunch> {
            None
        }
        fn launch(&self, _app: &AppLaunch) -> Result<(), String> {
            Ok(())
        }
        fn is_in_front(&self, _app: &AppLaunch) -> bool {
            true
        }
        fn opened_with(&self, how: &Opening) -> Vec<String> {
            self.asked.lock().unwrap().push(how.clone());
            self.opens.clone()
        }
        fn capsule_window(&self) -> Option<u64> {
            self.aside.lock().unwrap().map(|_| CAPSULE)
        }
        fn move_capsule_aside(&self) {
            let Some(there) = *self.aside.lock().unwrap() else { return };
            self.windows.lock().unwrap().iter_mut().filter(|w| w.id == CAPSULE).for_each(|w| w.bounds = there);
        }
    }

    fn setup(window_pid: Pid) -> (Executor, Arc<Recorder>, Arc<Frames>, StepContext) {
        let (exec, recorder, frames, ctx, _) = setup_with(window_pid, &[]);
        (exec, recorder, frames, ctx)
    }

    /// Like `setup`, with the apps that would open a file.
    fn setup_with(
        window_pid: Pid,
        opens: &[&str],
    ) -> (Executor, Arc<Recorder>, Arc<Frames>, StepContext, Arc<FakeDesktop>) {
        let frame = Arc::new(Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), DISPLAY, now_ms()));
        let frames = Arc::new(Frames(Mutex::new(Some(frame.clone())), Arc::default()));
        let window = WindowStamp { id: 1, pid: window_pid, bounds: DISPLAY, is_own: false, layer: 0 };
        let desktop = Arc::new(FakeDesktop {
            windows: Mutex::new(vec![window.clone()]),
            focus: Mutex::new(Target::default()),
            passing: Mutex::default(),
            under: Mutex::new(Target::default()),
            under_first: Mutex::default(),
            opens: opens.iter().map(|s| s.to_string()).collect(),
            asked: Mutex::new(Vec::new()),
            aside: Mutex::default(),
            looks: AtomicUsize::new(0),
        });
        let recorder = Arc::new(Recorder::default());
        let gate = Arc::new(Gate::new());
        let run = gate.advance(false, false);
        gate.accept(run);
        let exec = Executor::new(recorder.clone(), gate, desktop.clone(), frames.clone(), Os::Windows);
        let windows = Arc::new(vec![window]);
        let ctx = StepContext { run, turn: 1, frame, windows, front: Some(7), focus: None, around: Around::default() };
        (exec, recorder, frames, ctx, desktop)
    }

    /// One monitor, with the notepad (pid 7) in it, and a calculator that is not open.
    fn one_monitor() -> (Executor, Arc<Recorder>, Arc<testkit::FakeDesktop>, StepContext) {
        let (exec, recorder, desktop, ctx, _) = one_monitor_with();
        (exec, recorder, desktop, ctx)
    }

    /// Like `one_monitor`, with what it shows.
    fn one_monitor_with() -> (Executor, Arc<Recorder>, Arc<testkit::FakeDesktop>, StepContext, Arc<Frames>) {
        let (_, recorder, frames, mut ctx) = setup(7);
        let desktop = Arc::new(testkit::FakeDesktop::notepad(7));
        desktop.bring(1, 7, "notepad", DISPLAY);
        let gate = Arc::new(Gate::new());
        ctx.run = gate.advance(false, false);
        gate.accept(ctx.run);
        (Executor::new(recorder.clone(), gate, desktop.clone(), frames.clone(), Os::Windows), recorder, desktop, ctx, frames)
    }

    /// Regression test: a key went out as soon as the app said that it was writing, before the folder that it was for had opened. Where
    /// the captures do not have the app, what changes there is the folder.
    #[test]
    fn what_the_app_says_of_itself_is_not_what_a_double_click_opens() {
        for is_captured in [true, false] {
            let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
            exec.drawn = Box::new(move |_| is_captured.then(Vec::new));
            let nothing = Rect::new(0.0, 0.0, 0.0, 0.0);
            show_capsule(&frames, &desktop, CLOSED, nothing);
            ctx.frame = frames.0.lock().unwrap().clone().unwrap();
            ctx.windows = Arc::new(desktop.windows());
            assert!(exec.perform(&Step::parse("click 100 150 double").unwrap(), &ctx).ran());
            show_capsule(&frames, &desktop, OPEN, nothing);
            assert!(exec.perform(&Step::parse("key ctrl+v").unwrap(), &ctx).ran());
            let (has_opened, ms) = exec.open_wait.unwrap();
            assert_eq!((has_opened, ms < 900.0), (!is_captured, !is_captured), "{ms}");
        }
    }

    /// The model looks again: these are the windows, and the app in front, that its new image shows.
    fn looks(ctx: &mut StepContext, desktop: &testkit::FakeDesktop) {
        ctx.turn += 1;
        ctx.windows = Arc::new(desktop.windows());
        ctx.front = desktop.front_app().map(|a| a.pid);
    }

    /// A browser that starts cold: whatever was written in it was refused, once and again, until something was clicked.
    #[test]
    fn what_is_written_in_an_app_that_took_its_time_is_not_for_the_click_before() {
        let (mut exec, sent, desktop, mut ctx) = one_monitor();
        desktop.is_slow.store(true, Ordering::SeqCst);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        assert_eq!(exec.perform(&Step::parse("open_app calculator").unwrap(), &ctx).code(), Some("not_in_front"));
        desktop.bring(testkit::CALCULATOR_WINDOW, testkit::CALCULATOR, "calculatorapp", DISPLAY);
        looks(&mut ctx, &desktop);
        let typed = exec.perform(&Step::parse("type 12").unwrap(), &ctx);
        assert!(typed.ran(), "{typed:?}");
        assert!(sent.0.lock().unwrap().iter().any(|a| matches!(a, InputAction::Text(t) if t == "12")));
    }

    /// A link that opens another program. The model is told once; if it has looked and insists, the keys are for that one.
    #[test]
    fn a_click_that_brings_another_app_holds_back_the_keys_only_once() {
        let (mut exec, _, desktop, mut ctx) = one_monitor();
        let mut run = |line: &str, ctx: &StepContext| exec.perform(&Step::parse(line).unwrap(), ctx);
        assert!(run("click 100 50", &ctx).ran());
        desktop.bring(2, 8, "mail", DISPLAY);
        for _ in 0..2 {
            assert_eq!(run("type hi", &ctx).code(), Some("focus_changed"), "nobody has looked since the click");
        }
        looks(&mut ctx, &desktop);
        let typed = run("type hi", &ctx);
        assert!(typed.ran(), "{typed:?}");
        // It is told about each one that comes to the front, also when it has looked at the image that shows it.
        assert!(run("click 100 50", &ctx).ran());
        for (id, pid) in [(1, 7), (3, 12)] {
            desktop.bring(id, pid, "another", DISPLAY);
            looks(&mut ctx, &desktop);
            assert_eq!(run("type hi", &ctx).code(), Some("focus_changed"), "{pid}");
        }
        looks(&mut ctx, &desktop);
        assert!(run("type hi", &ctx).ran());
    }

    /// Esc or a click closes the menu that is open after `closes_in` ms, or never. It notes which clicks found it still there.
    struct MenuSink {
        desktop: Arc<testkit::FakeDesktop>,
        closes_in: Option<f64>,
        /// The first click opens another menu from an entry of the one that there is.
        opens: Option<WindowStamp>,
        swallowed: Mutex<Vec<bool>>,
    }

    impl InputSink for MenuSink {
        fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
            let is_menu = |w: &WindowStamp| w.layer == MENU_LAYER;
            let mut swallowed = self.swallowed.lock().unwrap();
            if matches!(action, InputAction::Click(..)) {
                swallowed.push(self.desktop.windows().iter().any(is_menu));
            }
            if let Some(menu) = self.opens.clone().filter(|_| swallowed.len() == 1) {
                self.desktop.windows.lock().unwrap().insert(0, menu);
            }
            if matches!(action, InputAction::Key(_)) || swallowed.len() == 1 {
                let (desktop, closes_in) = (self.desktop.clone(), self.closes_in);
                std::thread::spawn(move || {
                    sleep_ms(closes_in?);
                    desktop.windows.lock().unwrap().retain(|w| !is_menu(w));
                    Some(())
                });
            }
            Ok(())
        }
    }

    /// macOS takes a quarter of a second to close a menu, and the click that arrives before goes with it.
    #[test]
    fn a_click_waits_for_the_menu_before_it_to_close() {
        let menu = |id, x| WindowStamp { id, pid: 7, bounds: Rect::new(x, 0.0, 100.0, 100.0), is_own: false, layer: MENU_LAYER };
        // The lines, when the menu closes, the menu that the first click opens, which clicks find one there, and how long all of it
        // can take.
        for (lines, closes_in, opens, is_there, took) in [
            (vec!["key escape", "click 300 150"], Some(150.0), None, vec![false], 150.0..400.0),
            // It is not a menu that Esc closes, or it hangs: the click goes all the same.
            (vec!["key escape", "click 300 150"], None, None, vec![true], MENU_CLOSES_MS..MENU_CLOSES_MS + 250.0),
            // This one is for the menu, or to close it. The one after it has to wait too.
            (vec!["click 300 150"], None, None, vec![true], 0.0..100.0),
            (vec!["click 50 50", "click 300 150"], Some(150.0), None, vec![true, false], 150.0..400.0),
            (vec!["click 300 150", "click 300 150"], Some(150.0), None, vec![true, false], 150.0..400.0),
            // One menu opens another one, and that is where the next click goes.
            (vec!["click 50 50", "click 150 50"], None, Some(menu(10, 100.0)), vec![true, true], 0.0..200.0),
            // Or somewhere else, and then both have to close.
            (vec!["click 50 50", "click 300 150"], Some(150.0), Some(menu(10, 100.0)), vec![true, false], 150.0..400.0),
        ] {
            let (_, _, desktop, mut ctx) = one_monitor();
            desktop.windows.lock().unwrap().insert(0, menu(9, 0.0));
            let gate = Arc::new(Gate::new());
            ctx.run = gate.advance(false, false);
            gate.accept(ctx.run);
            let sink = Arc::new(MenuSink { desktop: desktop.clone(), closes_in, opens, swallowed: Mutex::default() });
            let frames = Arc::new(Frames(Mutex::new(Some(ctx.frame.clone())), Arc::default()));
            let mut exec = Executor::new(sink.clone(), gate, desktop.clone(), frames, Os::Mac);
            let start = now_ms();
            for line in &lines {
                // A `click_when` knows the menu that has just opened.
                ctx.windows = Arc::new(desktop.windows());
                let done = exec.perform(&Step::parse(line).unwrap(), &ctx);
                assert!(done.ran(), "{line}: {done:?}");
            }
            let ms = now_ms() - start;
            assert_eq!(*sink.swallowed.lock().unwrap(), is_there, "{lines:?} {closes_in:?}");
            assert!(took.contains(&ms), "{lines:?} {closes_in:?}: {ms:.0} ms");
        }
    }

    /// What the menu covered is not what the model saw there. The click does not go to it, nor to the menu, which is closing.
    #[test]
    fn a_click_on_what_a_menu_covered_waits_for_another_image() {
        let menu = WindowStamp { id: 9, pid: 7, bounds: Rect::new(0.0, 0.0, 100.0, 100.0), is_own: false, layer: MENU_LAYER };
        let (_, _, desktop, mut ctx) = one_monitor();
        desktop.windows.lock().unwrap().insert(0, menu);
        ctx.windows = Arc::new(desktop.windows());
        let gate = Arc::new(Gate::new());
        ctx.run = gate.advance(false, false);
        gate.accept(ctx.run);
        let sink = Arc::new(MenuSink { desktop: desktop.clone(), closes_in: Some(150.0), opens: None, swallowed: Mutex::default() });
        let frames = Arc::new(Frames(Mutex::new(Some(ctx.frame.clone())), Arc::default()));
        let mut exec = Executor::new(sink.clone(), gate, desktop, frames, Os::Mac);
        assert!(exec.perform(&Step::parse("key escape").unwrap(), &ctx).ran());
        assert_eq!(exec.perform(&Step::parse("click 50 50").unwrap(), &ctx).code(), Some("window_changed"));
        assert!(sink.swallowed.lock().unwrap().is_empty());
    }

    /// An app can have a window in the layer of the menus that is always on top. No click closes it: only the first one waits for it.
    #[test]
    fn what_no_click_closes_is_waited_for_only_once() {
        let menu = |id, x| WindowStamp { id, pid: 8, bounds: Rect::new(x, 0.0, 100.0, 100.0), is_own: false, layer: MENU_LAYER };
        // Beside it and on it.
        for place in ["300 150", "50 50"] {
            let (mut exec, _, desktop, mut ctx) = one_monitor();
            let mut clicks = |place: &str, times: usize| {
                looks(&mut ctx, &desktop);
                let start = now_ms();
                for _ in 0..times {
                    let done = exec.perform(&Step::parse(&format!("click {place}")).unwrap(), &ctx);
                    assert!(done.ran(), "{place}: {done:?}");
                }
                now_ms() - start
            };
            let opens = |id, x| desktop.windows.lock().unwrap().insert(0, menu(id, x));
            let closes = |id| {
                let its = desktop.clone();
                std::thread::spawn(move || {
                    sleep_ms(150.0);
                    its.windows.lock().unwrap().retain(|w| w.id != id);
                })
            };
            opens(9, 0.0);
            let ms = clicks(place, 3);
            assert!((MENU_CLOSES_MS..MENU_CLOSES_MS + 250.0).contains(&ms), "{place}: {ms:.0} ms");
            // A menu that opens beside it does close, and the next click waits for that one.
            opens(10, 150.0);
            let closing = closes(10);
            let ms = clicks(place, 2);
            closing.join().unwrap();
            assert!((130.0..400.0).contains(&ms), "{place}: {ms:.0} ms");
            // It goes away and it comes back, and this time a click closes it.
            closes(9).join().unwrap();
            clicks("300 150", 1);
            opens(9, 0.0);
            let closing = closes(9);
            let ms = clicks("300 150", 2);
            closing.join().unwrap();
            assert!((130.0..400.0).contains(&ms), "{place}, again: {ms:.0} ms");
        }
    }

    /// Regression test: a double click by the model in the test folder could open a PDF, which on that PC opens with
    /// a blocked browser. Now a file does not open with a blocked app: not with a double click, not with Enter, not
    /// by typing its name and a line break.
    #[test]
    fn does_not_open_files_with_a_blocked_app() {
        let (mut exec, rec, _, ctx, desktop) = setup_with(7, &["keepassxc"]);
        let outcome = exec.perform(&Step::parse("click 100 50 double").unwrap(), &ctx);
        assert!(
            matches!(&outcome, Outcome::Refused { code, app: Some(a), .. } if code == "blocked_app" && a == "keepassxc"),
            "{outcome:?}"
        );
        // The model knows it is because of the file: it may have hit another one.
        assert!(outcome.for_model().contains("open a file"), "{}", outcome.for_model());
        assert_eq!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).code(), Some("blocked_app"));
        assert_eq!(exec.perform(&Step::parse("key return").unwrap(), &ctx).code(), Some("blocked_app"));
        assert_eq!(exec.perform(&Step::parse("type factura\\n").unwrap(), &ctx).code(), Some("blocked_app"));
        assert!(rec.0.lock().unwrap().is_empty(), "nothing went out");
        let asked = desktop.asked.lock().unwrap().clone();
        assert!(matches!(asked[..2], [Opening::DoubleClick(_), Opening::Click(_)]), "{asked:?}");
        assert_eq!(asked[2..], [Opening::Enter, Opening::TypeAhead("factura".into())]);
    }

    #[test]
    fn opens_files_with_other_apps_and_only_asks_when_something_opens() {
        let (mut exec, _, _, ctx, _) = setup_with(7, &["Photos"]);
        assert!(exec.perform(&Step::parse("click 100 50 double").unwrap(), &ctx).ran());
        assert!(exec.perform(&Step::parse("key return").unwrap(), &ctx).ran());
        // A right click, another key, or typing without a line break opens nothing: it is not even asked.
        let (mut exec, _, _, ctx, desktop) = setup_with(7, &["keepassxc"]);
        assert!(exec.perform(&Step::parse("click 100 50 right").unwrap(), &ctx).ran());
        assert!(exec.perform(&Step::parse("key tab").unwrap(), &ctx).ran());
        assert!(exec.perform(&Step::parse("type factura").unwrap(), &ctx).ran());
        assert!(desktop.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn each_finished_line_is_an_opening() {
        let lines = openings(&Command::Type("a\n\nb\nc".into()));
        assert_eq!(lines, [Opening::TypeAhead("a".into()), Opening::Enter, Opening::TypeAhead("b".into())]);
        assert_eq!(openings(&Command::Key(KeyChord::parse("return").unwrap())), [Opening::Enter]);
        assert!(openings(&Command::Key(KeyChord::parse("ctrl+c").unwrap())).is_empty());
    }

    /// Regression test, in Explorer: double click in the Playa folder and ctrl+v in the same response. The key came
    /// out 29 ms later and pasted in the previous folder. Now it waits until what is opened is seen.
    #[test]
    fn a_key_after_a_double_click_waits_for_what_it_opens() {
        let (mut exec, rec, frames, ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 100 50 double").unwrap(), &ctx).ran());
        let clicked = now_ms();
        let shown = frames.clone();
        let opening = std::thread::spawn(move || {
            sleep_ms(200.0);
            let mut img = Bgra::filled(400, 200, 200, 200, 200);
            img.fill_rect(Rect::new(0.0, 60.0, 400.0, 30.0), 0, 0, 0);
            *shown.0.lock().unwrap() = Some(Arc::new(Frame::from_image(img, DISPLAY, now_ms())));
        });
        let outcome = exec.perform(&Step::parse("key ctrl+v").unwrap(), &ctx);
        opening.join().unwrap();
        assert!(outcome.ran(), "{outcome:?}");
        assert!(now_ms() - clicked >= 200.0 + OPEN_QUIET_MS, "it went out before what was opened could be seen");
        assert_eq!(exec.open_wait.map(|w| w.0), Some(true));
        assert!(matches!(rec.0.lock().unwrap().last(), Some(InputAction::Key(_))));
        // Another key from the same response does not wait again.
        assert!(exec.perform(&Step::parse("key ctrl+v").unwrap(), &ctx).ran());
        assert_eq!(exec.open_wait, None);
    }

    /// The wait was not for the name of the folder, where the double click usually goes: in Explorer it is a field.
    #[test]
    fn a_double_click_on_the_name_of_a_folder_opens_it() {
        for (roles, opens) in [
            // Explorer with its details, its list and its icons; and with its tiles, or on the icon.
            (&["Edit", "ListItem", "List", "Pane"][..], true),
            (&["ListItem", "List", "Pane"], true),
            // A site with files.
            (&["Text", "DataItem", "Table", "Document"], true),
            // Finder with its list, its columns and its icons.
            (&["AXTextField", "AXCell", "AXRow", "AXOutline"], true),
            (&["AXTextField", "AXGroup", "AXList", "AXScrollArea"], true),
            (&["AXImage", "AXGroup", "AXList", "AXList"], true),
            // A word: in a field, in a page, in a document, and in a list of an editor.
            (&["Edit", "Window"], false),
            (&["Text", "Group", "Document"], false),
            (&["Document", "Pane"], false),
            (&["AXTextArea", "AXScrollArea"], false),
            (&["Text", "ListItem", "List", "Edit"], false),
        ] {
            let (mut exec, _, _, ctx, desktop) = setup_with(7, &[]);
            *desktop.under.lock().unwrap() = thing("name", roles);
            assert!(exec.perform(&Step::parse("click 100 50 double").unwrap(), &ctx).ran());
            assert_eq!(exec.last_click.unwrap().opens.is_some(), opens, "{roles:?}");
        }
    }

    #[test]
    fn clicks_when_the_target_is_unchanged() {
        let (mut exec, rec, _, ctx) = setup(7);
        let step = Step::parse("click 100 50").unwrap();
        let outcome = exec.perform(&step, &ctx);
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(rec.0.lock().unwrap().as_slice(), &[InputAction::Click(Point::new(100.0, 50.0), 1)]);
    }

    /// A list where each row has something else written, and all of them the same button. `first`: the number of the one at the top.
    fn rows(first: u32) -> Arc<Frame> {
        let mut image = Bgra::filled(400, 200, 240, 240, 240);
        for i in 0..10 {
            let y = 20.0 * f64::from(i) + 4.0;
            let what = (first + i) * 7;
            for bit in (0..5).filter(|bit| (what >> bit) & 1 == 1) {
                image.fill_rect(Rect::new(40.0 + 14.0 * f64::from(bit), y, 8.0, 12.0), 30, 30, 30);
            }
            image.fill_rect(Rect::new(320.0, y, 40.0, 12.0), 200, 90, 60);
        }
        Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
    }

    /// Regression case: «delete this message», and another one comes in before the click. The button is still there, but it is the
    /// one of the message that was above, and that was the one that went.
    #[test]
    fn a_click_in_a_list_is_for_the_row_that_the_model_saw() {
        let (mut exec, rec, frames, ctx) = setup(7);
        let mut does = |what: &str, seen: &Arc<Frame>, now: &Arc<Frame>| {
            *frames.0.lock().unwrap() = Some(now.clone());
            exec.perform(&Step::parse(what).unwrap(), &StepContext { frame: seen.clone(), ..ctx.clone() })
        };
        let (before, after) = (rows(5), rows(4));
        // Nothing is pressed yet.
        assert!(does("move 340 90", &before, &after).ran());
        let outcome = does("click 340 90", &before, &after);
        assert_eq!(outcome.code(), Some("stale"), "{outcome:?}");
        // It looks again, and now that is the one below.
        assert!(does("click 340 110", &after, &after).ran());
        // Beside a list that does not stop, as a log, there can be a button that does not move: if the model still wants it, it is it.
        let more = [rows(9), rows(8), rows(7), rows(6)];
        assert_eq!(does("click 340 30", &more[0], &more[1]).code(), Some("stale"));
        assert!(does("click 340 30", &more[1], &more[2]).ran());
        assert!(does("click 340 30", &more[2], &more[3]).ran());
        assert_eq!(rec.0.lock().unwrap().len(), 4);
    }

    /// Two files at the left, that do not move, and a list of folders beside them, each one with its icon and its name. `first`: the number
    /// of the one at the top.
    fn folders(first: u32) -> Arc<Frame> {
        let mut image = Bgra::filled(400, 200, 240, 240, 240);
        for (x, y) in [(20.0, 12.0), (32.0, 104.0)] {
            image.fill_rect(Rect::new(x, y, 40.0, 14.0), 200, 90, 60);
        }
        for i in 3..10 {
            let y = 20.0 * f64::from(i) + 4.0;
            image.fill_rect(Rect::new(160.0, y, 16.0, 12.0), 90, 200, 240);
            for letter in 0..11 {
                let bits = ((first + i) * 977 + letter).wrapping_mul(0x9E37_79B1) >> 20;
                for part in (0..9).filter(|part| bits >> part & 1 == 1) {
                    let (across, down) = (f64::from(part % 3), f64::from(part / 3));
                    image.fill_rect(Rect::new(240.0 + 9.0 * f64::from(letter) + 2.0 * across, y + 4.0 * down, 2.0, 4.0), 40, 45, 50);
                }
            }
        }
        Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
    }

    /// «Put this file in that folder», and another folder comes in at the top while the model thinks.
    #[test]
    fn what_is_dragged_is_not_dropped_on_another_row() {
        // Each command, and the folder at the top when it comes: the model has seen the list with the second one there. How the last one
        // ends, and what is sent last.
        let does = |commands: &[(&str, u32)]| {
            let (mut exec, rec, frames, ctx) = setup(7);
            let ctx = StepContext { frame: folders(2), ..ctx };
            let mut code = None;
            for (what, first) in commands {
                *frames.0.lock().unwrap() = Some(folders(*first));
                code = exec.perform(&Step::parse(what).unwrap(), &ctx).code().map(String::from);
            }
            // Nothing is left in the air, to fall wherever the pointer is.
            assert!(!exec.gate.is_holding(), "{commands:?}");
            let last = rec.0.lock().unwrap().last().cloned();
            (code, last)
        };
        let up = |x: f64, y: f64| Some(InputAction::DragUp(Point::new(x, y)));
        let dropped = (None, up(168.0, 110.0));
        let stale = |last: Option<InputAction>| (Some("stale".to_string()), last);
        assert_eq!(does(&[("drag 40 18 168 110", 2)]), dropped);
        assert_eq!(does(&[("drag 40 18 168 110", 1)]), stale(None));
        // The model has been told, and that is still what it wants.
        assert_eq!(does(&[("drag 40 18 168 110", 1), ("drag 40 18 168 110", 1)]), dropped);
        // The same in several commands, also with both places at the same height: when it is pressed, the list has not moved yet.
        for (x, y) in [(40.0, 18.0), (40.0, 110.0)] {
            let hold = &*format!("hold {x} {y}");
            assert_eq!(does(&[(hold, 2), ("release 168 110", 2)]), dropped, "{hold}");
            assert_eq!(does(&[(hold, 2), ("release 168 110", 1)]), stale(up(x, y)), "{hold}");
            assert_eq!(does(&[(hold, 2), ("move 168 110", 1)]), stale(up(x, y)), "{hold}");
            assert_eq!(does(&[(hold, 2), ("release 168 110", 1), (hold, 2), ("release 168 110", 1)]), dropped, "{hold}");
        }
        // It has gone a part of the way.
        assert_eq!(does(&[("hold 40 18", 2), ("move 100 4", 1), ("release 168 110", 1)]), stale(up(40.0, 18.0)));
        // Once it is there, a list can make room for it.
        assert_eq!(does(&[("hold 40 18", 2), ("move 168 110", 2), ("release 168 110", 1)]), dropped);
    }

    /// With the mouse where it was pressed, to let it go is a click.
    #[test]
    fn what_is_let_go_where_it_was_taken_may_have_been_clicked() {
        let told = |lines: &[&str]| {
            let (mut exec, _, frames, ctx) = setup(7);
            let ctx = StepContext { frame: folders(2), ..ctx };
            *frames.0.lock().unwrap() = Some(folders(2));
            assert!(exec.perform(&Step::parse("hold 40 18").unwrap(), &ctx).ran());
            // The list moves.
            *frames.0.lock().unwrap() = Some(folders(1));
            let mut told = String::new();
            for line in lines {
                told = exec.perform(&Step::parse(line).unwrap(), &ctx).for_model();
            }
            told
        };
        for line in ["release 168 110", "move 168 110"] {
            assert!(told(&[line]).ends_with(". What was held was let go where it was taken, which may have clicked it"), "{line}");
        }
        assert!(told(&["move 100 4", "release 168 110"]).ends_with(". What was held is back where it was"));
    }

    #[test]
    fn refuses_a_click_on_a_changed_patch() {
        let (mut exec, rec, frames, ctx) = setup(7);
        let mut img = Bgra::filled(400, 200, 200, 200, 200);
        img.fill_rect(Rect::new(80.0, 40.0, 40.0, 20.0), 0, 0, 0);
        *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(img, DISPLAY, now_ms())));
        let outcome = exec.perform(&Step::parse("click 100 50").unwrap(), &ctx);
        assert_eq!(outcome.code(), Some("stale"));
        assert!(rec.0.lock().unwrap().is_empty());
        assert_eq!(outcome.for_model(), "not done: the screen changed at the target; look at the new image");
    }

    /// Where it comes out in the captures, the capsule gets bigger next to what is clicked, as it says something else. That is no change
    /// in the page. What the page changes is, and so is what the capsule had over it.
    #[test]
    fn the_capsule_next_to_the_target_does_not_make_it_stale() {
        const SMALL: Rect = Rect::new(140.0, 60.0, 120.0, 20.0);
        const BIG: Rect = Rect::new(140.0, 60.0, 120.0, 30.0);
        const OVER: Rect = Rect::new(140.0, 80.0, 120.0, 30.0);
        const NOWHERE: Rect = Rect::new(0.0, 0.0, 0.0, 0.0);
        const BUTTON: Rect = Rect::new(185.0, 94.0, 30.0, 12.0);
        for (then, now, page, is_captured, code) in [
            (SMALL, BIG, NOWHERE, true, None),
            (BIG, SMALL, NOWHERE, true, None),
            (SMALL, BIG, BUTTON, true, Some("stale")),
            (SMALL, BIG, NOWHERE, false, Some("stale")),
            (OVER, SMALL, NOWHERE, true, Some("stale")),
        ] {
            let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
            if is_captured {
                exec.drawn = Box::new(|_| Some(vec![]));
            }
            desktop.windows.lock().unwrap().insert(0, capsule(then));
            show(&frames, then);
            (ctx.frame, ctx.windows) = (frames.latest().unwrap(), Arc::new(desktop.windows()));
            desktop.windows.lock().unwrap()[0] = capsule(now);
            show_all(&frames, &[now, page]);
            let outcome = exec.perform(&Step::parse("click 200 100").unwrap(), &ctx);
            assert_eq!(outcome.code(), code, "{then:?} {now:?} {page:?} {is_captured}: {outcome:?}");
        }
    }

    /// The test screen with a «video» in the left half and the page on the right.
    fn screen(video: u8, page: u8, at: f64) -> Arc<Frame> {
        let mut img = Bgra::filled(400, 200, page, page, page);
        img.fill_rect(Rect::new(0.0, 0.0, 200.0, 200.0), video, video, video);
        Arc::new(Frame::from_image(img, DISPLAY, at))
    }

    /// The video changes between `from` and `to` every 100 ms, and the capture notes it.
    fn play(frames: &Frames, from: f64, to: f64) {
        let (mut t, mut n) = (from, 0);
        while t <= to {
            frames.1.observe(&screen(if n % 2 == 0 { 40 } else { 160 }, 230, t));
            (t, n) = (t + 100.0, n + 1);
        }
    }

    /// Regression case: with a video in front, three keys rejected as `stale` (838, 943, and 837 cells changed) and
    /// the task ended `stuck`. What moves on its own no longer counts; a large change in what is still does.
    #[test]
    fn a_video_does_not_hold_keys_back_but_another_page_does() {
        let (mut exec, rec, frames, ctx) = setup(7);
        let now = now_ms();
        play(&frames, now - 4000.0, now);
        let ctx = StepContext { frame: screen(40, 230, now - 1500.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        let outcome = exec.perform(&Step::parse("key k").unwrap(), &ctx);
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(exec.moving_cells, Some(SIGNATURE_CELLS / 2));
        // The page next to it changes entirely: it is another page, and the key does not fire.
        *frames.0.lock().unwrap() = Some(screen(160, 20, now_ms()));
        assert_eq!(exec.perform(&Step::parse("key k").unwrap(), &ctx).code(), Some("stale"));
        assert_eq!(rec.0.lock().unwrap().len(), 1);
        // With nothing moving before looking, the same video change is another screen: the key waits.
        let (mut exec, _, frames, ctx) = setup(7);
        let now = now_ms();
        let ctx = StepContext { frame: screen(40, 230, now - 1500.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        assert_eq!(exec.perform(&Step::parse("key k").unwrap(), &ctx).code(), Some("stale"));
    }

    /// Regression test: the capture stops after 15 s of no use, and the first key of each task saw the video as
    /// another screen (`stale` with 897 cells changed, 0.6 s after starting). What moves after waking counts.
    #[test]
    fn a_key_right_after_the_capture_wakes_is_not_held_back_by_a_video() {
        let (mut exec, rec, frames, ctx) = setup(7);
        let now = now_ms();
        play(&frames, now - 30_000.0, now - 29_000.0);
        frames.1.awake(now - 900.0);
        play(&frames, now - 900.0, now);
        let ctx = StepContext { frame: screen(40, 230, now - 900.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        let outcome = exec.perform(&Step::parse("key k").unwrap(), &ctx);
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(rec.0.lock().unwrap().len(), 1);
        // Another page is still another page.
        *frames.0.lock().unwrap() = Some(screen(160, 20, now_ms()));
        assert_eq!(exec.perform(&Step::parse("key k").unwrap(), &ctx).code(), Some("stale"));
    }

    /// The capture closes when nobody has looked at it for a while, and a model can take longer than that to answer. What there is then
    /// is an image from before.
    #[test]
    fn after_a_long_answer_a_command_goes_by_the_screen_as_it_is_now() {
        let screen = crate::core::testkit::OneScreen::new("main", DISPLAY, 1.0);
        let (mut exec, sent, _, mut ctx) = setup(7);
        exec.frames = screen.clone();
        ctx.frame = screen.frame();
        let click = Step::parse("click 200 100").unwrap();
        screen.sleep();
        assert!(exec.perform(&click, &ctx).ran(), "it is as the model saw it");
        screen.sleep_without_image();
        let clicked = exec.perform(&click, &ctx);
        assert!(clicked.ran(), "the new image is waited for: {clicked:?}");
        // It takes a moment to open.
        screen.sleep();
        screen.is_stuck.store(true, std::sync::atomic::Ordering::SeqCst);
        let slow = screen.clone();
        let opens = std::thread::spawn(move || {
            crate::core::clock::sleep_ms(150.0);
            slow.is_stuck.store(false, std::sync::atomic::Ordering::SeqCst);
            slow.wake();
        });
        let clicked = exec.perform(&click, &ctx);
        opens.join().unwrap();
        assert!(clicked.ran(), "{clicked:?}");
        screen.sleep();
        screen.paint(0.0, 1.0, 0);
        assert_eq!(exec.perform(&click, &ctx).code(), Some("stale"));
        // It does not open again: nobody knows what there is.
        screen.sleep();
        screen.is_stuck.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(exec.perform(&click, &ctx).code(), Some("streamStalled"));
        assert_eq!(sent.0.lock().unwrap().len(), 3);
    }

    /// What is given for done, and what is put right after telling it, go by the screen too: without an image of now, nobody can say
    /// that it is still as it was.
    #[test]
    fn after_a_long_answer_the_screen_is_the_same_only_if_it_is_now() {
        // Whether the capture that closes keeps its image, whether the screen changes meanwhile, and whether it opens again.
        let cases = [(true, false, true), (false, false, true), (true, true, true), (false, true, true), (true, false, false)];
        for (keeps_its_image, changes, opens) in cases {
            let screen = crate::core::testkit::OneScreen::new("main", DISPLAY, 1.0);
            let (mut exec, ..) = setup(7);
            exec.frames = screen.clone();
            let seen = screen.frame();
            let closes = || if keeps_its_image { screen.sleep() } else { screen.sleep_without_image() };
            closes();
            if changes {
                screen.paint(0.0, 1.0, 0);
            }
            screen.is_stuck.store(!opens, std::sync::atomic::Ordering::SeqCst);
            let is_the_same = !changes && opens;
            let which = format!("keeps its image: {keeps_its_image}, changes: {changes}, opens: {opens}");
            assert_eq!(exec.is_another_screen(&seen), !is_the_same, "{which}");
            closes();
            assert_eq!(exec.is_as_seen(&seen), is_the_same, "{which}");
        }
        // Its monitor is no longer there.
        let there = crate::core::testkit::Several::three();
        let (mut exec, ..) = setup(7);
        exec.frames = there.clone();
        let seen = there.one("left").frame();
        assert!(!exec.is_another_screen(&seen) && exec.is_as_seen(&seen));
        there.all.lock().unwrap().remove(0);
        assert!(exec.is_another_screen(&seen) && !exec.is_as_seen(&seen));
    }

    /// What was done last can take a while to be over, and there are captures that do not know until then that the screen stays like
    /// this. The images that come meanwhile are of now.
    #[test]
    fn an_image_of_now_is_enough_even_if_what_was_done_goes_on() {
        struct Settling(Arc<Frame>);
        impl FrameSource for Settling {
            fn latest(&self) -> Option<Arc<Frame>> {
                Some(self.0.clone())
            }
            fn checked_at(&self) -> f64 {
                now_ms() - 5_000.0
            }
        }
        let (mut exec, _, _, ctx) = setup(7);
        exec.frames = Arc::new(Settling(ctx.frame.clone()));
        let start = now_ms();
        let clicked = exec.perform(&Step::parse("click 200 100").unwrap(), &ctx);
        assert!(clicked.ran(), "{clicked:?}");
        assert!(now_ms() - start < 500.0);
    }

    /// A capture that was closing when somebody looked: its image goes after some looks, and there is none for some more. Then there
    /// is a new one, if it opens again.
    struct Closing {
        before: Arc<Frame>,
        after: Option<Arc<Frame>>,
        /// The looks that see each thing, before and while there is none.
        looks: (usize, usize),
        looked: Mutex<usize>,
        /// When there was none for the first time.
        gone_at: Mutex<Option<f64>>,
    }

    impl Closing {
        fn new(before: &Arc<Frame>, after: Option<Arc<Frame>>, looks: (usize, usize)) -> Arc<Closing> {
            Arc::new(Closing { before: before.clone(), after, looks, looked: Mutex::default(), gone_at: Mutex::default() })
        }

        /// It was gone before anything was sent, if something was.
        fn was_lost(&self, exec: &Executor) -> bool {
            let gone_at = *self.gone_at.lock().unwrap();
            gone_at.is_some_and(|gone| exec.posted.is_none_or(|(sent, _)| gone < sent))
        }
    }

    impl FrameSource for Closing {
        fn latest(&self) -> Option<Arc<Frame>> {
            let mut looked = self.looked.lock().unwrap();
            *looked += 1;
            if *looked <= self.looks.0 {
                return Some(self.before.clone());
            }
            self.gone_at.lock().unwrap().get_or_insert_with(now_ms);
            self.after.clone().filter(|_| *looked > self.looks.0 + self.looks.1)
        }

        fn checked_at(&self) -> f64 {
            let looked = *self.looked.lock().unwrap();
            let has_image = looked < self.looks.0 || self.after.is_some() && looked >= self.looks.0 + self.looks.1;
            if has_image { now_ms() } else { 0.0 }
        }
    }

    /// macOS lets an app that nobody looks at sleep. Its capture should have closed while the model thought, and it did when the answer
    /// woke the app up: in the middle of the command, that was refused at once. And one whose image went and came back between two
    /// checks was compared with nothing.
    #[test]
    fn an_image_that_is_lost_halfway_is_waited_for_and_everything_is_compared_with_the_new_one() {
        // How many times the image was lost before anything was sent.
        let try_with = |command: &str, missing: usize| {
            let step = Step::parse(command).unwrap_or_else(|e| panic!("{command}: {e:?}"));
            let perform = |looks: usize, shade: u8| {
                let (mut exec, sent, _, ctx) = setup(7);
                let after = Arc::new(Frame::from_image(Bgra::filled(400, 200, shade, shade, shade), DISPLAY, now_ms()));
                let capture = Closing::new(&ctx.frame, Some(after), (looks, missing));
                exec.frames = capture.clone();
                let outcome = exec.perform(&step, &ctx);
                (outcome, capture.was_lost(&exec), !sent.0.lock().unwrap().is_empty(), exec.started_again)
            };
            // The wheel only looks at which window is there.
            let compares = !step.command.is_scroll();
            let (mut times, mut again) = (0, 0);
            for looks in 0..8 {
                let which = format!("{command}: after {looks} looks, gone for {missing}");
                // It is as it was.
                let (outcome, _, has_sent, has_started_again) = perform(looks, 200);
                assert!(outcome.ran() && has_sent, "{which}: {outcome:?}");
                // It is another page. If its image was lost before anything was sent, nothing is.
                again += usize::from(has_started_again);
                let (outcome, was_lost, has_sent, _) = perform(looks, 20);
                let is_held_back = was_lost && compares;
                assert_eq!((outcome.code(), has_sent), (is_held_back.then_some("stale"), !is_held_back), "{which}: {outcome:?}");
                times += usize::from(was_lost);
            }
            (times, again)
        };
        std::thread::scope(|scope| {
            for command in ["click 200 100", "drag 100 50 200 100", "scroll 200 100 down 3", "key k", "type hola"] {
                // A drag takes its time.
                for missing in if command.starts_with("drag") { vec![1] } else { vec![1, 4] } {
                    scope.spawn(move || {
                        let (times, again) = try_with(command, missing);
                        assert!(times >= 2 && again >= 1, "{command}: it was only lost {times} times, and it started again {again}");
                    });
                }
            }
        });
        // It does not open again: nobody knows what there is.
        let (mut exec, sent, _, ctx) = setup(7);
        exec.frames = Closing::new(&ctx.frame, None, (2, 0));
        let (start, clicked) = (now_ms(), exec.perform(&Step::parse("click 200 100").unwrap(), &ctx));
        assert_eq!(clicked.code(), Some("streamStalled"));
        assert!((900.0..2_000.0).contains(&(now_ms() - start)), "{}", now_ms() - start);
        assert!(sent.0.lock().unwrap().is_empty());
    }

    #[test]
    fn nobody_waits_for_an_image_once_the_user_stops() {
        let (mut exec, sent, _, ctx) = setup(7);
        exec.frames = Closing::new(&ctx.frame, None, (0, 0));
        let start = now_ms();
        exec.check_user = Box::new(move || if now_ms() < start + 100.0 { Ok(()) } else { Err(Rejection::TakeoverKey.into()) });
        assert!(!exec.perform(&Step::parse("click 200 100").unwrap(), &ctx).ran());
        assert!(now_ms() - start < 700.0, "{} ms", now_ms() - start);
        assert!(sent.0.lock().unwrap().is_empty());
    }

    /// What there was to say while the app was asleep comes all together when it wakes up: first of all, that nothing had changed.
    struct CatchingUp {
        before: Arc<Frame>,
        after: Arc<Frame>,
        until: f64,
    }

    impl FrameSource for CatchingUp {
        fn latest(&self) -> Option<Arc<Frame>> {
            Some(if now_ms() < self.until { self.before.clone() } else { self.after.clone() })
        }

        fn checked_at(&self) -> f64 {
            now_ms()
        }
    }

    /// macOS, after an answer of 23 s: what had changed 1.2 s before had not reached the app, and it gave the task for done in 0 ms.
    #[test]
    fn what_an_app_that_wakes_up_sees_first_is_not_how_the_screen_is() {
        let click = Step::parse("click 200 100").unwrap();
        for shade in [200, 20] {
            let is_another = shade == 20;
            let asleep = || {
                let (mut exec, sent, _, ctx) = setup(7);
                let after = Arc::new(Frame::from_image(Bgra::filled(400, 200, shade, shade, shade), DISPLAY, now_ms()));
                exec.frames = Arc::new(CatchingUp { before: ctx.frame.clone(), after, until: now_ms() + 100.0 });
                exec.has_slept();
                (exec, sent, ctx)
            };
            let (mut exec, _, ctx) = asleep();
            assert_eq!(exec.is_another_screen(&ctx.frame), is_another, "{shade}");
            let (exec, _, ctx) = asleep();
            assert_eq!(exec.is_as_seen(&ctx.frame), !is_another, "{shade}");
            let (mut exec, sent, ctx) = asleep();
            assert_eq!(exec.perform(&click, &ctx).code(), is_another.then_some("stale"), "{shade}");
            assert_eq!(sent.0.lock().unwrap().is_empty(), is_another);
            // Once it has caught up, nothing waits.
            let start = now_ms();
            assert_eq!(exec.is_another_screen(&ctx.frame), is_another, "{shade}");
            assert!(now_ms() - start < 50.0, "{}", now_ms() - start);
        }
    }

    /// The same as with a command, for what is given for done: it is the same screen only if the image that says so is there.
    #[test]
    fn without_its_image_a_screen_is_another_one() {
        for (looks, missing) in (0..5).flat_map(|looks| [(looks, 1), (looks, 3)]) {
            for shade in [200, 20] {
                let (mut exec, _, _, ctx) = setup(7);
                let after = Arc::new(Frame::from_image(Bgra::filled(400, 200, shade, shade, shade), DISPLAY, now_ms()));
                let capture = Closing::new(&ctx.frame, Some(after), (looks, missing));
                exec.frames = capture.clone();
                let is_another = exec.is_another_screen(&ctx.frame);
                let which = format!("after {looks} looks, gone for {missing}, {shade}");
                assert_eq!(is_another, capture.was_lost(&exec) && shade == 20, "{which}");
            }
        }
        let (mut exec, _, _, ctx) = setup(7);
        exec.frames = Closing::new(&ctx.frame, None, (1, 0));
        assert!(exec.is_another_screen(&ctx.frame));
    }

    /// The first order after a while. An app that takes its time to come up changes for as long as a video does, but a video was
    /// there before the app was asked for, or it is in what the model has seen of that app.
    #[test]
    fn an_app_that_comes_up_bit_by_bit_is_another_screen_and_a_video_is_not() {
        let cases = [(3_000.0, 2_000.0, 1_300.0, true), (3_000.0, 2_000.0, 3_000.0, false), (1_000.0, 4_000.0, 3_500.0, false)];
        for (seen, asked, from, is_another) in cases {
            let (mut exec, _, frames, _) = setup(7);
            let now = now_ms();
            frames.1.awake(now - seen);
            exec.launched_at = Some(now - asked);
            play(&frames, now - from, now);
            *frames.0.lock().unwrap() = Some(screen(160, 230, now));
            let seen = screen(40, 230, now - seen);
            assert_eq!(exec.has_changed_much(&seen), Some(false), "{asked} {from}: a key goes on");
            assert_eq!(exec.is_another_screen(&seen), is_another, "{asked} {from}");
        }
        // It can begin to come up before the system has finished opening it.
        let (mut exec, _, desktop, ctx) = one_monitor();
        assert!(exec.perform(&Step::parse("open_app calculator").unwrap(), &ctx).ran());
        assert!(exec.launched_at.unwrap() <= desktop.launched_at.lock().unwrap()[0]);
    }

    /// A click on a video: pixels do not decide. The first time there is nothing to compare the element below with,
    /// so it is rejected once; the second time, with the same element, it goes. With a different element below (a
    /// menu opened on top) or the page changed, it does not.
    #[test]
    fn a_click_on_a_video_goes_the_second_time_with_the_same_element() {
        let (mut exec, rec, frames, ctx, desktop) = setup_with(7, &[]);
        let video = ElementRef { pid: 7, role: "video".into(), key: "1".into() };
        *desktop.under.lock().unwrap() = Target::with(video.clone(), vec![], false, String::new());
        let now = now_ms();
        play(&frames, now - 4000.0, now);
        let ctx = StepContext { frame: screen(40, 230, now - 1500.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        assert_eq!(exec.perform(&Step::parse("click 100 100").unwrap(), &ctx).code(), Some("stale"));
        assert!(rec.0.lock().unwrap().is_empty());
        // The model looks again and the video continues: the same element, and it fires.
        let ctx = StepContext { frame: screen(160, 230, now_ms()), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(40, 230, now_ms()));
        let second = exec.perform(&Step::parse("click 104 102").unwrap(), &ctx);
        assert!(second.ran(), "{second:?}");
        assert!(exec.second_look);
        // A menu opened on top of the video: another element below.
        let menu = ElementRef { pid: 7, role: "menu item".into(), key: "2".into() };
        *desktop.under.lock().unwrap() = Target::with(menu, vec![], false, String::new());
        let ctx = StepContext { frame: screen(40, 230, now_ms()), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now_ms()));
        assert_eq!(exec.perform(&Step::parse("click 100 100").unwrap(), &ctx).code(), Some("stale"));
        // Another page: the still part changed entirely, even if the same element remains under the point.
        *desktop.under.lock().unwrap() = Target::with(video, vec![], false, String::new());
        let ctx = StepContext { frame: screen(40, 230, now_ms()), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 20, now_ms()));
        assert_eq!(exec.perform(&Step::parse("click 100 100").unwrap(), &ctx).code(), Some("stale"));
        assert_eq!(rec.0.lock().unwrap().len(), 1, "only the second click went out");
    }

    /// Where no element is read, in a video the second time goes; in the still, never without an element.
    #[test]
    fn without_an_element_only_motion_gets_a_second_look() {
        let (mut exec, rec, frames, ctx) = setup(7);
        let now = now_ms();
        play(&frames, now - 4000.0, now);
        let seen = StepContext { frame: screen(40, 230, now - 1500.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        assert_eq!(exec.perform(&Step::parse("click 100 100").unwrap(), &seen).code(), Some("stale"));
        let again = StepContext { frame: screen(160, 230, now_ms()), ..seen };
        *frames.0.lock().unwrap() = Some(screen(40, 230, now_ms()));
        assert!(exec.perform(&Step::parse("click 100 100").unwrap(), &again).ran());
        // On the (still) page that changes under the point, without an element: a `stale` every time.
        let mut img = Bgra::filled(400, 200, 230, 230, 230);
        img.fill_rect(Rect::new(0.0, 0.0, 200.0, 200.0), 40, 40, 40);
        img.fill_rect(Rect::new(280.0, 80.0, 40.0, 40.0), 0, 0, 0);
        for _ in 0..2 {
            let look = StepContext { frame: screen(40, 230, now_ms()), ..again.clone() };
            *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(img.clone(), DISPLAY, now_ms())));
            assert_eq!(exec.perform(&Step::parse("click 300 100").unwrap(), &look).code(), Some("stale"));
        }
        assert_eq!(rec.0.lock().unwrap().len(), 1);
    }

    /// The same button says something else by the time the answer comes: «Next» is «Buy» now. That it is the same one, and that it
    /// was read before, tells nothing of that. Nor does its name, which can come late or not be there at all.
    #[test]
    fn the_same_button_with_something_else_in_it_is_looked_at_again() {
        let (mut exec, rec, frames, ctx, desktop) = setup_with(7, &[]);
        let button = ElementRef { pid: 7, role: "Button".into(), key: "1".into() };
        let shows = |shade: u8, name: &str| {
            *desktop.under.lock().unwrap() = Target::with(button.clone(), vec![], false, name.into());
            *frames.0.lock().unwrap() = Some(screen(shade, 230, now_ms()));
        };
        let mut click = |seen: u8, shade: u8, name: &str| {
            let ctx = StepContext { frame: screen(seen, 230, now_ms()), ..ctx.clone() };
            shows(shade, name);
            exec.perform(&Step::parse("click 100 100").unwrap(), &ctx)
        };
        assert!(click(40, 40, "Next").ran());
        for (seen, shade, name) in [(40, 160, "Buy"), (160, 40, "Buy"), (40, 160, "")] {
            assert_eq!(click(seen, shade, name).code(), Some("stale"), "from {seen} to {shade}, «{name}»");
        }
        // The model has looked at what there is now.
        assert!(click(160, 160, "").ran());
        assert_eq!(rec.0.lock().unwrap().len(), 2);
    }

    /// A wait ends early if the screen changes, but a continuing video is not that.
    #[test]
    fn a_video_does_not_cut_a_wait_short() {
        let (mut exec, _, frames, ctx) = setup(7);
        let now = now_ms();
        play(&frames, now - 4000.0, now);
        let ctx = StepContext { frame: screen(40, 230, now - 1500.0), ..ctx };
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        let started = now_ms();
        assert!(exec.perform(&Step::parse("wait 300").unwrap(), &ctx).ran());
        assert!(!exec.woke_early);
        assert!(now_ms() - started >= 300.0);
        *frames.0.lock().unwrap() = Some(screen(160, 20, now_ms()));
        assert!(exec.perform(&Step::parse("wait 300").unwrap(), &ctx).ran());
        assert!(exec.woke_early);
    }

    /// Paints the page with these shades, each one so many ms after now, and waits for `ms` meanwhile. How long it took.
    fn wait_while_it_paints(exec: &mut Executor, frames: &Arc<Frames>, ctx: &StepContext, ms: u32, steps: &[(f64, u8)]) -> f64 {
        let started = now_ms();
        let (shown, steps) = (frames.clone(), steps.to_vec());
        let painting = std::thread::spawn(move || {
            for (at, page) in steps {
                sleep_ms((started + at - now_ms()).max(0.0));
                *shown.0.lock().unwrap() = Some(screen(200, page, now_ms()));
            }
        });
        assert!(exec.perform(&Step::parse(&format!("wait {ms}")).unwrap(), ctx).ran());
        let took = now_ms() - started;
        painting.join().unwrap();
        took
    }

    /// Regression test: a page loads in steps, and a wait ended with the first one, which most times was what the commands
    /// before it had changed. The model got a page that was not there yet, and asked to wait again, and again.
    #[test]
    fn a_wait_ends_when_what_changed_is_at_rest() {
        let (mut exec, _, frames, ctx) = setup(7);
        *frames.0.lock().unwrap() = Some(screen(200, 100, now_ms()));
        let took = wait_while_it_paints(&mut exec, &frames, &ctx, 2000, &[(150.0, 20), (300.0, 230)]);
        assert!(exec.woke_early && (500.0..1_500.0).contains(&took), "{took:.0} ms");
        // What was at rest when it began ends it at once.
        *frames.0.lock().unwrap() = Some(screen(200, 20, now_ms() - 1_000.0));
        let took = wait_while_it_paints(&mut exec, &frames, &ctx, 2000, &[]);
        assert!(exec.woke_early && took < 100.0, "{took:.0} ms");
        // And when there is no time to see it at rest, what comes after the wait does not run either.
        exec.forget_click();
        let took = wait_while_it_paints(&mut exec, &frames, &ctx, 100, &[(50.0, 230)]);
        assert!(exec.woke_early && took < 200.0, "{took:.0} ms");
    }

    #[test]
    fn a_screen_that_never_rests_does_not_make_a_wait_last_to_its_end() {
        let (mut exec, _, frames, ctx) = setup(7);
        let steps: Vec<(f64, u8)> = (0..40u8).map(|n| (f64::from(n) * 50.0, if n % 2 == 0 { 40 } else { 160 })).collect();
        let took = wait_while_it_paints(&mut exec, &frames, &ctx, 2000, &steps);
        assert!(exec.woke_early && (700.0..1_600.0).contains(&took), "{took:.0} ms");
    }

    /// A list of suggestions that opens and closes: the screen is again the one that the model saw.
    #[test]
    fn what_changes_and_goes_back_ends_no_wait() {
        let (mut exec, _, frames, ctx) = setup(7);
        let took = wait_while_it_paints(&mut exec, &frames, &ctx, 600, &[(0.0, 100), (100.0, 200)]);
        assert!(!exec.woke_early && took >= 600.0, "{took:.0} ms");
    }

    /// The capsule where it comes out in the captures, closed and open: it is as large as a dialog.
    const CLOSED: Rect = Rect::new(185.0, 5.0, 30.0, 25.0);
    const OPEN: Rect = Rect::new(100.0, 5.0, 200.0, 35.0);

    /// It is like that from now on, over a grey page with something dark there.
    fn show_capsule(frames: &Frames, desktop: &FakeDesktop, bounds: Rect, page: Rect) {
        let mut windows = desktop.windows.lock().unwrap();
        windows.retain(|w| w.id != CAPSULE);
        windows.insert(0, capsule(bounds));
        drop(windows);
        show_all(frames, &[bounds, page]);
    }

    /// Regression test: a wait ended with the first thing that the app said of itself, and what came after it did not run.
    #[test]
    fn what_the_app_says_of_itself_ends_no_wait() {
        let (nothing, dialog) = (Rect::new(0.0, 0.0, 0.0, 0.0), Rect::new(250.0, 100.0, 100.0, 60.0));
        for (from, to) in [(CLOSED, OPEN), (OPEN, CLOSED)] {
            let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
            exec.drawn = Box::new(|_| Some(vec![]));
            show_capsule(&frames, &desktop, from, nothing);
            ctx.frame = frames.0.lock().unwrap().clone().unwrap();
            ctx.windows = Arc::new(desktop.windows());
            let wait = |exec: &mut Executor, steps: Vec<(f64, Rect, Rect)>| {
                let started = now_ms();
                let (shown, desktop) = (frames.clone(), desktop.clone());
                let painting = std::thread::spawn(move || {
                    for (at, bounds, page) in steps {
                        sleep_ms((started + at - now_ms()).max(0.0));
                        show_capsule(&shown, &desktop, bounds, page);
                    }
                });
                assert!(exec.perform(&Step::parse("wait 500").unwrap(), &ctx).ran());
                painting.join().unwrap();
                (exec.woke_early, now_ms() - started >= 500.0)
            };
            // It says something, and something else, and then it is as it was.
            assert_eq!(wait(&mut exec, vec![(50.0, to, nothing)]), (false, true), "{from:?}");
            assert_eq!(wait(&mut exec, vec![(50.0, from, nothing), (200.0, to, nothing)]), (false, true), "{from:?}");
            // What comes up in the page meanwhile does end it.
            assert_eq!(wait(&mut exec, vec![(50.0, from, dialog)]), (true, false), "{from:?}");
        }
    }

    /// Regression test: in the systems whose captures do not have the app, what the page showed under the capsule was taken for something
    /// that the app said, and the key that came after the wait went out before the model had seen it.
    #[test]
    fn what_comes_up_under_the_capsule_ends_a_wait_where_the_captures_do_not_have_it() {
        let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
        desktop.windows.lock().unwrap().insert(0, capsule(OPEN));
        ctx.windows = Arc::new(desktop.windows());
        let page = frames.clone();
        let painting = std::thread::spawn(move || {
            sleep_ms(50.0);
            show(&page, OPEN);
        });
        assert!(exec.perform(&Step::parse("wait 500").unwrap(), &ctx).ran());
        painting.join().unwrap();
        assert!(exec.woke_early);
    }

    /// The drop moves while it says something, and with each of its images the desktop was asked for all its windows.
    #[test]
    fn a_wait_asks_for_the_windows_only_when_it_does_not_know_what_has_changed() {
        let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
        exec.drawn = Box::new(|_| Some(vec![]));
        let nothing = Rect::new(0.0, 0.0, 0.0, 0.0);
        show_capsule(&frames, &desktop, CLOSED, nothing);
        ctx.frame = frames.0.lock().unwrap().clone().unwrap();
        ctx.windows = Arc::new(desktop.windows());
        let asked = desktop.looks.load(Ordering::SeqCst);
        let (page, shown) = (frames.clone(), desktop.clone());
        let painting = std::thread::spawn(move || (0..15).for_each(|_| {
            sleep_ms(20.0);
            show_capsule(&page, &shown, OPEN, nothing);
        }));
        assert!(exec.perform(&Step::parse("wait 500").unwrap(), &ctx).ran());
        painting.join().unwrap();
        let asked = desktop.looks.load(Ordering::SeqCst) - asked;
        assert!(!exec.woke_early && asked <= 3, "{asked}");
    }

    /// From now on the screen is grey, with something dark there.
    fn show(frames: &Frames, area: Rect) {
        show_all(frames, &[area]);
    }

    fn show_all(frames: &Frames, areas: &[Rect]) {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        areas.iter().for_each(|area| image.fill_rect(*area, 40, 40, 40));
        sleep_ms(2.0);
        *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }

    /// It tells the user that a task is done before the model has looked: the pointer alone lights up a button.
    #[test]
    fn a_click_is_answered_by_something_else_than_its_own_button() {
        let (mut exec, _, frames, ctx) = setup(7);
        show(&frames, Rect::new(300.0, 150.0, 60.0, 10.0));
        assert!(!exec.has_answered(), "nothing was sent");
        show(&frames, Rect::new(0.0, 0.0, 0.0, 0.0));
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        assert!(!exec.has_answered(), "nothing changed");
        show(&frames, Rect::new(85.0, 45.0, 30.0, 9.0));
        assert!(!exec.has_answered(), "only the button");
        show(&frames, Rect::new(300.0, 150.0, 60.0, 10.0));
        assert!(exec.has_answered());
        // What was asked before the next click is not its answer.
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        assert!(!exec.has_answered());
    }

    /// The same part of the screen, right under the button, is its label on a laptop, where all is drawn big, and a menu on a large
    /// monitor.
    #[test]
    fn what_is_right_under_a_button_is_an_answer_where_no_label_is_that_big() {
        for (scale, is_answer) in [(2.0, false), (1.0, true)] {
            let (mut exec, _, _, mut ctx) = setup(7);
            let mut one = Arc::into_inner(testkit::OneScreen::new("main", DISPLAY, 1.0)).unwrap();
            (one.monitor.width, one.monitor.height, one.monitor.scale) = (2560, 1440, scale);
            let screens = testkit::Several::with(vec![Arc::new(one)], "main");
            ctx.frame = screens.one("main").frame();
            exec.frames = screens.clone();
            assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            image.fill_rect(Rect::new(85.0, 55.0, 30.0, 25.0), 40, 40, 40);
            sleep_ms(2.0);
            *screens.one("main").image.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
            assert_eq!(exec.has_answered(), is_answer, "at {scale}");
        }
    }

    /// An image can take a moment to arrive. What it shows is from before.
    #[test]
    fn an_image_from_before_the_click_is_no_answer() {
        let (mut exec, _, frames, ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        let (clicked_at, _) = exec.posted.unwrap();
        let arrives = |captured_at: f64| {
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            image.fill_rect(Rect::new(300.0, 150.0, 60.0, 10.0), 40, 40, 40);
            *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, captured_at)));
        };
        arrives(clicked_at - 1.0);
        assert!(!exec.has_answered());
        arrives(clicked_at + 1.0);
        assert!(exec.has_answered());
    }

    /// The button of the reply before, which the pointer had lit up, goes back to normal when the pointer leaves it.
    #[test]
    fn the_button_that_the_pointer_leaves_is_no_answer() {
        let (mut exec, _, frames, mut ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        sleep_ms(1_050.0);
        show(&frames, Rect::new(85.0, 45.0, 30.0, 9.0));
        (ctx.turn, ctx.frame) = (2, frames.latest().unwrap());
        assert!(exec.perform(&Step::parse("click 300 150").unwrap(), &ctx).ran());
        show(&frames, Rect::new(285.0, 145.0, 30.0, 9.0));
        assert!(!exec.has_answered(), "only the two buttons");
        show(&frames, Rect::new(200.0, 20.0, 60.0, 10.0));
        assert!(exec.has_answered());
    }

    #[test]
    fn what_is_typed_is_answered_by_showing_up() {
        let (mut exec, _, frames, ctx) = setup(7);
        assert!(exec.perform(&Step::parse("type hello").unwrap(), &ctx).ran());
        assert!(!exec.has_answered());
        show(&frames, Rect::new(100.0, 50.0, 30.0, 8.0));
        assert!(exec.has_answered());
        // Also in the field that was clicked.
        let (mut exec, _, frames, ctx) = setup(7);
        for line in ["click 100 50", "type hello"] {
            assert!(exec.perform(&Step::parse(line).unwrap(), &ctx).ran(), "{line}");
        }
        show(&frames, Rect::new(90.0, 46.0, 30.0, 8.0));
        assert!(exec.has_answered());
    }

    /// `click`, `type`, `key enter`: the text shows up a moment later, and that says nothing of what the key did.
    #[test]
    fn what_was_typed_does_not_answer_to_the_key_after_it() {
        let (mut exec, _, frames, ctx) = setup(7);
        for line in ["click 100 50", "type a longer message", "key enter"] {
            assert!(exec.perform(&Step::parse(line).unwrap(), &ctx).ran(), "{line}");
        }
        show(&frames, Rect::new(90.0, 45.0, 180.0, 9.0));
        assert!(!exec.has_answered());
        show(&frames, Rect::new(10.0, 45.0, 50.0, 9.0));
        assert!(!exec.has_answered(), "the field begins far from where it was clicked");
        show(&frames, Rect::new(90.0, 150.0, 180.0, 9.0));
        assert!(exec.has_answered());
    }

    /// An app is not opened with a click, and what the one before it changed is not that app.
    #[test]
    fn an_app_that_opens_has_to_show_up() {
        let (mut exec, _, _, ctx, frames) = one_monitor_with();
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        show(&frames, Rect::new(300.0, 150.0, 60.0, 10.0));
        assert!(exec.has_answered());
        assert!(exec.perform(&Step::parse("open_app calculator").unwrap(), &ctx).ran());
        assert!(!exec.has_answered());
        show(&frames, Rect::new(0.0, 0.0, 400.0, 200.0));
        assert!(exec.has_answered());
    }

    #[test]
    fn it_knows_whether_somebody_did_something_since_an_image() {
        let (exec, _, frames, ctx) = setup(7);
        assert!(exec.is_as_seen(&ctx.frame));
        show(&frames, Rect::new(300.0, 150.0, 8.0, 5.0));
        assert!(exec.is_as_seen(&ctx.frame), "a clock");
        show(&frames, Rect::new(200.0, 100.0, 100.0, 50.0));
        assert!(!exec.is_as_seen(&ctx.frame));
    }

    /// A menu opened and closed on the left, and a notice comes up there: it is the third change of that place in some seconds, as if
    /// it moved on its own.
    #[test]
    fn what_comes_up_is_new_unless_that_place_was_already_moving() {
        let (exec, _, frames, _) = setup(7);
        let now = now_ms();
        for (shade, ago) in [(40, 5000.0), (160, 4000.0), (40, 3000.0), (160, 200.0)] {
            frames.1.observe(&screen(shade, 230, now - ago));
        }
        *frames.0.lock().unwrap() = Some(screen(160, 230, now - 200.0));
        assert!(exec.has_news(&screen(40, 230, now - 1500.0)));

        let (exec, _, frames, _) = setup(7);
        play(&frames, now - 4000.0, now);
        let seen = screen(40, 230, now - 1500.0);
        *frames.0.lock().unwrap() = Some(seen.clone());
        assert!(!exec.has_news(&seen), "nothing has been painted");
        *frames.0.lock().unwrap() = Some(screen(160, 230, now));
        assert!(!exec.has_news(&seen), "it is the video");
        *frames.0.lock().unwrap() = Some(screen(160, 20, now));
        assert!(exec.has_news(&seen));
    }

    /// What is sent next can be a key, and nobody is told that it pressed the button.
    #[test]
    fn only_a_click_has_the_name_of_what_it_clicked() {
        let (mut exec, _, _, ctx, desktop) = setup_with(7, &[]);
        desktop.under.lock().unwrap().label = "Help".into();
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        assert_eq!(exec.clicked.as_deref(), Some("Help"));
        assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
        assert_eq!(exec.clicked, None);
    }

    /// A browser answers before its page does, and then it can be what is under a dialog. What is clicked is called as the page says,
    /// also when that is nothing, and a password is not clicked, whoever says that it is one. A page that does not answer is not
    /// waited for, and any other program is only asked once: this takes time.
    #[test]
    fn what_is_clicked_is_called_as_the_page_says() {
        let is_of = |is_of_a_browser, target| Target { is_of_a_browser, ..target };
        let secret = |name: &str| Target { is_password: Some(true), ..thing(name, &["Edit"]) };
        let (news, send) = (|| thing("News", &["Hyperlink"]), || thing("Send", &["Button"]));
        let unnamed = Target { label: String::new(), ..send() };
        let mut wrong = vec![];
        for (what, is_browser, first, times, then, code, name) in [
            ("a dialog over a link", true, news(), 1, send(), None, Some("Send")),
            ("a page that takes a moment", true, news(), 3, send(), None, Some("Send")),
            ("a button without a name", true, news(), 1, unnamed, None, None),
            ("nothing over it", true, send(), 0, send(), None, Some("Send")),
            ("a page that does not answer", true, news(), 99, send(), None, Some("News")),
            ("the page can not be read any more", true, news(), 1, Target::default(), None, Some("News")),
            ("a password in a dialog", true, news(), 1, secret("Password"), Some("password"), None),
            ("a password under it", true, secret("Password"), 1, send(), Some("password"), None),
            ("another program", false, news(), 1, send(), None, Some("News")),
        ] {
            let (mut exec, sent, _, ctx, desktop) = setup_with(7, &[]);
            *desktop.under_first.lock().unwrap() = vec![is_of(is_browser, first); times];
            *desktop.under.lock().unwrap() = is_of(is_browser, then);
            let started = now_ms();
            let outcome = exec.perform(&Step::parse("click 100 50").unwrap(), &ctx);
            let took = now_ms() - started;
            if (outcome.code(), exec.clicked.as_deref()) != (code, name) || sent.0.lock().unwrap().is_empty() == code.is_none() || took > 500.0 {
                wrong.push(format!("{what}: {outcome:?} in {took:.0} ms, called {:?}", exec.clicked));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Nobody is told the name of anything else, so for that no page is waited for.
    #[test]
    fn only_what_is_clicked_is_asked_for_its_name() {
        for (line, asked) in [("scroll 100 50 down 3", 1), ("drag 100 50 200 50", 2), ("hold 100 50", 1)] {
            let (mut exec, _, _, ctx, desktop) = setup_with(7, &[]);
            let link = Target { is_of_a_browser: true, ..thing("News", &["Hyperlink"]) };
            *desktop.under_first.lock().unwrap() = vec![link; 9];
            assert!(exec.perform(&Step::parse(line).unwrap(), &ctx).ran(), "{line}");
            assert_eq!(9 - desktop.under_first.lock().unwrap().len(), asked, "{line}");
        }
    }

    /// On Linux the captures show the capsule, which says something new each time.
    #[test]
    fn the_windows_of_the_app_answer_nothing() {
        let (mut exec, _, frames, ctx, desktop) = setup_with(7, &[]);
        exec.app_in_captures = true;
        desktop.windows.lock().unwrap().push(capsule(Rect::new(150.0, 0.0, 100.0, 30.0)));
        assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
        show(&frames, Rect::new(160.0, 8.0, 80.0, 12.0));
        assert!(!exec.has_answered());
        show(&frames, Rect::new(145.0, 0.0, 110.0, 34.0));
        assert!(!exec.has_answered(), "with its shadow");
        assert!(!exec.has_news(&ctx.frame), "nor is it something that comes up");
        show(&frames, Rect::new(160.0, 100.0, 80.0, 12.0));
        assert!(exec.has_answered() && exec.has_news(&ctx.frame));
    }

    /// Where a click has to go, it steps aside, to the other end of the screen. The newest image by then is the one from before that,
    /// also for what is written right after the click.
    #[test]
    fn the_capsule_that_steps_aside_is_no_answer() {
        const TOP: Rect = Rect::new(140.0, 4.0, 120.0, 14.0);
        const BOTTOM: Rect = Rect::new(140.0, 180.0, 120.0, 14.0);
        for lines in [&["click 200 10"][..], &["click 200 10", "type hello"]] {
            let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
            exec.app_in_captures = true;
            desktop.windows.lock().unwrap().insert(0, capsule(TOP));
            *desktop.aside.lock().unwrap() = Some(BOTTOM);
            show(&frames, TOP);
            ctx.frame = frames.latest().unwrap();
            for line in lines {
                let outcome = exec.perform(&Step::parse(line).unwrap(), &ctx);
                assert!(outcome.ran(), "{line}: {outcome:?}");
            }
            assert!(!exec.has_answered(), "nothing has been painted");
            show(&frames, BOTTOM);
            assert!(!exec.has_answered(), "{lines:?}: only the capsule has moved");
            show_all(&frames, &[BOTTOM, Rect::new(150.0, 100.0, 80.0, 12.0)]);
            assert!(exec.has_answered(), "{lines:?}");
        }
    }

    /// It takes more or less room with what it says. The newest image when something is sent can be from when it said another thing.
    #[test]
    fn the_capsule_that_changes_size_is_no_answer() {
        const THINKING: Rect = Rect::new(100.0, 4.0, 200.0, 24.0);
        const WORKING: Rect = Rect::new(170.0, 4.0, 60.0, 14.0);
        const BELOW: Rect = Rect::new(100.0, 170.0, 200.0, 24.0);
        let (mut exec, _, frames, mut ctx, desktop) = setup_with(7, &[]);
        exec.app_in_captures = true;
        desktop.windows.lock().unwrap().insert(0, capsule(THINKING));
        show(&frames, THINKING);
        (ctx.frame, ctx.windows) = (frames.latest().unwrap(), Arc::new(desktop.windows()));
        desktop.windows.lock().unwrap()[0] = capsule(WORKING);
        assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
        show(&frames, WORKING);
        assert!(!exec.has_answered());
        assert!(exec.is_as_seen(&ctx.frame), "the user has done nothing either");
        // It was below by then, whatever there was in the image of the model and wherever it is now.
        let (mut exec, _, frames, ctx, desktop) = setup_with(7, &[]);
        exec.app_in_captures = true;
        desktop.windows.lock().unwrap().insert(0, capsule(BELOW));
        assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
        desktop.windows.lock().unwrap()[0] = capsule(WORKING);
        show(&frames, BELOW);
        assert!(!exec.has_answered());
    }

    /// Where the image is smaller than the screen, the edge of a window can take only a part of a pixel.
    #[test]
    fn a_window_takes_every_pixel_that_it_is_in() {
        let image = Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), Rect::new(0.0, 0.0, 800.0, 400.0), now_ms());
        let place = place_in(&image, &Rect::new(101.0, 51.0, 100.0, 50.0));
        for (x, y, is_in) in [(50.0, 25.0, true), (100.0, 50.0, true), (48.0, 25.0, false), (102.0, 50.0, false)] {
            assert_eq!(place.contains(Point::new(x, y)), is_in, "{x} {y}");
        }
    }

    /// Something that the app draws, on a system where it comes out in the captures, and something that changes in the page.
    const MARK: Rect = Rect::new(280.0, 120.0, 60.0, 40.0);
    const PAGE: Rect = Rect::new(280.0, 20.0, 60.0, 40.0);

    /// All but the hole of a spotlight.
    const DARK: [Rect; 4] = [
        Rect::new(0.0, 0.0, 400.0, 120.0),
        Rect::new(0.0, 160.0, 400.0, 40.0),
        Rect::new(0.0, 120.0, 40.0, 40.0),
        Rect::new(100.0, 120.0, 300.0, 40.0),
    ];

    /// It clicks where the app draws this. Then the page changes there.
    fn with_drawn(drawn: &[Rect], page: Rect) -> (Executor, Arc<Frames>, StepContext, Arc<Mutex<Vec<Rect>>>) {
        let (mut exec, _, frames, ctx) = setup(7);
        let board: Arc<Mutex<Vec<Rect>>> = Arc::default();
        let on_board = board.clone();
        exec.drawn = Box::new(move |_| Some(on_board.lock().unwrap().clone()));
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        board.lock().unwrap().extend(drawn);
        show(&frames, page);
        (exec, frames, ctx, board)
    }

    /// It draws something and waits: where its marks come out in the captures, they are no news of the page. Nor is that one goes away.
    #[test]
    fn what_the_app_draws_does_not_end_a_wait() {
        let nothing = Rect::new(0.0, 0.0, 0.0, 0.0);
        for (before, after, ends) in [(nothing, MARK, false), (MARK, nothing, false), (nothing, PAGE, true)] {
            let (mut exec, _, frames, mut ctx) = setup(7);
            let drawn = Arc::new(Mutex::new(if before == MARK { vec![MARK] } else { vec![] }));
            let now = drawn.clone();
            exec.drawn = Box::new(move |_| Some(now.lock().unwrap().clone()));
            show(&frames, before);
            ctx.frame = frames.0.lock().unwrap().clone().unwrap();
            let shown = frames.clone();
            let painting = std::thread::spawn(move || {
                sleep_ms(50.0);
                *drawn.lock().unwrap() = if after == MARK { vec![MARK] } else { vec![] };
                show(&shown, after);
            });
            assert!(exec.perform(&Step::parse("wait 500").unwrap(), &ctx).ran());
            painting.join().unwrap();
            assert_eq!(exec.woke_early, ends, "{before:?} {after:?}");
        }
    }

    /// Windows and the Mac leave the app out of the captures: what changes where the capsule is can only be of the page, as a notice at the
    /// top of a web.
    #[test]
    fn what_comes_up_under_the_capsule_is_news_where_the_captures_do_not_have_it() {
        for place in [CLOSED, OPEN] {
            let (mut exec, _, frames, ctx, desktop) = setup_with(7, &[]);
            desktop.windows.lock().unwrap().insert(0, capsule(OPEN));
            assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
            assert!(exec.is_as_seen(&ctx.frame) && !exec.has_news(&ctx.frame), "nothing has changed yet");
            show(&frames, place);
            assert_eq!((exec.has_news(&ctx.frame), exec.is_as_seen(&ctx.frame)), (true, false), "{place:?}");
        }
    }

    #[test]
    fn a_mark_is_no_answer() {
        let (exec, frames, _, board) = with_drawn(&[MARK], MARK);
        assert!(!exec.has_answered());
        board.lock().unwrap().clear();
        show(&frames, MARK);
        assert!(!exec.has_answered(), "it has just been erased, and there is still an image with it");
        show_all(&frames, &[MARK, PAGE]);
        assert!(exec.has_answered(), "the page, next to it");
        let (exec, ..) = with_drawn(&DARK, PAGE);
        assert!(!exec.has_answered(), "nobody knows what the page does in the dark");
    }

    /// The marks are erased before anything is sent, and the newest image can still have them then. The one of the model never does.
    #[test]
    fn a_mark_that_goes_away_is_no_answer() {
        let (mut exec, _, frames, ctx) = setup(7);
        exec.drawn = Box::new(|_| Some(vec![]));
        show(&frames, MARK);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        show(&frames, Rect::default());
        assert!(!exec.has_answered());
        show(&frames, PAGE);
        assert!(exec.has_answered());
        // A menu goes away too, and the model has not seen it either. It came after a click, and by then there were no marks.
        let (mut exec, _, frames, ctx) = setup(7);
        exec.drawn = Box::new(|_| Some(vec![]));
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        show(&frames, MARK);
        assert!(exec.has_answered());
        assert!(exec.perform(&Step::parse("key enter").unwrap(), &ctx).ran());
        show(&frames, Rect::default());
        assert!(exec.has_answered(), "the menu has closed");
        // And a notice that came up on its own, where what the app draws does not come out in the captures.
        let (mut exec, _, frames, ctx) = setup(7);
        show(&frames, MARK);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        show(&frames, Rect::default());
        assert!(exec.has_answered(), "the notice has closed");
    }

    /// There can have been marks whatever was sent before: in an earlier reply, or in this one if the newest image is from before that.
    #[test]
    fn a_mark_that_goes_away_after_another_command_is_no_answer() {
        for is_another_reply in [true, false] {
            let (mut exec, _, frames, mut ctx) = setup(7);
            exec.drawn = Box::new(|_| Some(vec![]));
            if is_another_reply {
                assert!(exec.perform(&Step::parse("click 100 150").unwrap(), &ctx).ran());
                show(&frames, Rect::default());
                (ctx.turn, ctx.frame) = (2, frames.latest().unwrap());
            }
            show(&frames, MARK);
            if !is_another_reply {
                assert!(exec.perform(&Step::parse("click 100 150").unwrap(), &ctx).ran());
            }
            assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
            show(&frames, Rect::default());
            assert!(!exec.has_reacted(), "{is_another_reply}");
        }
    }

    #[test]
    fn a_mark_is_nothing_of_the_user() {
        let (exec, frames, ctx, board) = with_drawn(&[MARK], MARK);
        assert_eq!((exec.is_as_seen(&ctx.frame), exec.has_news(&ctx.frame)), (true, false));
        board.lock().unwrap().clear();
        assert_eq!((exec.is_as_seen(&ctx.frame), exec.has_news(&ctx.frame)), (true, false), "erased, and still in the image");
        show_all(&frames, &[MARK, PAGE]);
        assert_eq!((exec.is_as_seen(&ctx.frame), exec.has_news(&ctx.frame)), (false, true), "the page, next to it");
        // In the dark, nobody can say that the user has touched nothing. Nor once it has gone, while there is an image with it.
        let (exec, _, ctx, board) = with_drawn(&DARK, PAGE);
        assert!(!exec.is_as_seen(&ctx.frame));
        board.lock().unwrap().clear();
        assert!(!exec.is_as_seen(&ctx.frame));
    }

    /// This place of a screen of 1920 × 1080, in the one of the tests.
    fn on_a_big_one(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x / 4.8, y / 5.4, w / 4.8, h / 5.4)
    }

    /// With the pointer on it, a button lights up, however wide it is, and its label comes out, above or below. When the pointer goes, so
    /// does all of it.
    #[test]
    fn what_the_pointer_brings_and_takes_away_is_no_answer() {
        let button = on_a_big_one(660.0, 521.0, 600.0, 38.0);
        let (above, below) = (on_a_big_one(860.0, 479.0, 200.0, 30.0), on_a_big_one(860.0, 571.0, 200.0, 30.0));
        // The one of the system goes from the pointer to the right. The others are where all is half as big again: one has two lines, and
        // the last one is of a button that floats over the page.
        let (of_the_system, of_two_lines) = (on_a_big_one(970.0, 555.0, 400.0, 26.0), on_a_big_one(735.0, 424.0, 450.0, 70.0));
        let of_a_tall_one = on_a_big_one(900.0, 621.0, 120.0, 35.0);
        // To scroll, the pointer goes there too.
        for line in ["click 200 100", "scroll 200 100 down"] {
            for what in [button, above, below, of_the_system, of_two_lines, of_a_tall_one] {
                let (mut exec, _, frames, ctx) = setup(7);
                assert!(exec.perform(&Step::parse(line).unwrap(), &ctx).ran());
                show(&frames, what);
                assert!(!exec.has_answered(), "{line}: {what:?}");
            }
        }
        let (mut exec, _, frames, mut ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 200 100").unwrap(), &ctx).ran());
        sleep_ms(1_050.0);
        show_all(&frames, &[button, above, below]);
        (ctx.turn, ctx.frame) = (2, frames.latest().unwrap());
        assert!(exec.perform(&Step::parse("click 40 180").unwrap(), &ctx).ran());
        show(&frames, Rect::default());
        assert!(!exec.has_answered(), "the pointer has gone");
    }

    /// The app draws around a wide button that lights up: what shows at both sides of the mark is still that button.
    #[test]
    fn a_mark_does_not_cut_what_the_pointer_brings() {
        let (button, mark) = (Rect::new(30.0, 45.0, 140.0, 10.0), Rect::new(80.0, 5.0, 40.0, 90.0));
        let (exec, frames, ..) = with_drawn(&[mark], button);
        assert!(!exec.has_answered());
        show_all(&frames, &[button, mark]);
        assert!(!exec.has_answered(), "with the mark in the image");
    }

    /// What a click brings is somewhere else, or takes more than a label.
    #[test]
    fn what_a_click_brings_next_to_it_is_an_answer() {
        let menu = on_a_big_one(870.0, 563.0, 200.0, 200.0);
        let (heading, notice) = (on_a_big_one(200.0, 150.0, 300.0, 40.0), on_a_big_one(1500.0, 980.0, 320.0, 56.0));
        // A line that the page writes at one side of the button, or some way below it.
        let (beside, below) = (on_a_big_one(1030.0, 528.0, 300.0, 24.0), on_a_big_one(860.0, 650.0, 200.0, 28.0));
        // A notice right under it that goes on to one end of the page.
        let (to_the_left, to_the_right) = (on_a_big_one(0.0, 600.0, 1000.0, 30.0), on_a_big_one(920.0, 600.0, 1000.0, 30.0));
        for what in [menu, heading, notice, beside, below, to_the_left, to_the_right] {
            let (mut exec, _, frames, ctx) = setup(7);
            assert!(exec.perform(&Step::parse("click 200 100").unwrap(), &ctx).ran());
            show(&frames, what);
            assert!(exec.has_answered(), "{what:?}");
        }
        // The button lights up too, and there is a gap between them.
        let (mut exec, _, frames, ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 200 100").unwrap(), &ctx).ran());
        show_all(&frames, &[on_a_big_one(910.0, 521.0, 100.0, 38.0), on_a_big_one(1120.0, 528.0, 250.0, 24.0)]);
        assert!(exec.has_answered());
    }

    /// Far from what the tests below click.
    const NOTICE: Rect = Rect::new(150.0, 98.0, 100.0, 12.0);

    /// The step of a line. `mod` is the key that selects all with A in this system: with another one, it is just any chord.
    fn step(line: &str) -> Step {
        Step::parse(&line.replace("mod+", &format!("{}+", Modifier::primary().name()))).unwrap()
    }

    /// Whether what comes up after these commands, which go one right after the other, answers to the last one.
    fn is_answer_to_the_last(lines: &[&str]) -> bool {
        let (mut exec, _, _, ctx, frames) = one_monitor_with();
        for line in lines {
            let outcome = exec.perform(&step(line), &ctx);
            assert!(outcome.ran(), "{lines:?}, {line}: {outcome:?}");
        }
        assert!(!exec.has_answered(), "{lines:?}");
        show(&frames, NOTICE);
        exec.has_answered()
    }

    /// `click`, `click`: what comes up can be the notice that the first one saved it, and the second one has done nothing yet.
    #[test]
    fn what_comes_up_can_be_of_an_earlier_command() {
        for lines in [
            &["click 100 50", "click 300 150"][..],
            &["click 100 50", "key enter"],
            &["key mod+s", "click 300 150"],
            &["click 100 50", "click 300 50", "type hello"],
            &["click 100 50", "click 300 50", "key mod+a", "type hello"],
            // A key that sends something is not one to write after it.
            &["type hello", "key enter", "click 300 150"],
            &["type hello", "key enter", "type bye"],
            &["type hello\\n", "click 300 150"],
            &["hold 100 50", "release 100 150", "click 300 150"],
            // It ends with one that does nothing on its own.
            &["click 100 50", "key mod+a"],
        ] {
            assert!(!is_answer_to_the_last(lines), "{lines:?}");
        }
    }

    /// What is only there to write in a place needs no answer of its own, nor does what is written.
    #[test]
    fn what_is_written_needs_no_answer_before_the_next_command() {
        for lines in [
            &["click 100 50"][..],
            &["click 100 50", "type hello"],
            &["click 100 50", "type hello", "key enter"],
            &["click 100 50", "key mod+a", "type hello", "key enter"],
            &["click 100 50", "key mod+a", "key delete", "type hello", "key enter"],
            &["click 100 50", "key mod+a", "type Budget", "click 300 50", "type hello"],
            &["click 100 50", "key mod+a", "type Budget", "key mod+s"],
            &["key mod+l", "type example.com", "key enter"],
            &["key mod+t", "type example.com"],
            &["type Ana", "key tab", "type Ruiz", "key tab", "type hello", "key mod+return"],
            &["click 100 50", "type hello", "click 300 150"],
            &["open_app calculator", "type 12"],
            // Holding the button, moving it and letting it go are one thing.
            &["hold 100 50", "move 100 150", "release 300 150"],
        ] {
            assert!(is_answer_to_the_last(lines), "{lines:?}");
        }
    }

    /// If the first one had its answer by then, or the model has looked since, what comes up is of the last one.
    #[test]
    fn what_was_answered_already_leaves_the_rest_to_the_last_command() {
        let (mut exec, _, frames, ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        show(&frames, NOTICE);
        assert!(exec.perform(&Step::parse("click 300 150").unwrap(), &ctx).ran());
        assert!(!exec.has_answered());
        show(&frames, Rect::default());
        assert!(exec.has_answered());

        // With a key between them, that came up of one of the two, and the other one has still to show something.
        let (mut exec, _, frames, ctx) = setup(7);
        for line in ["click 100 50", "key mod+a"] {
            assert!(exec.perform(&step(line), &ctx).ran(), "{line}");
        }
        show(&frames, NOTICE);
        assert!(exec.perform(&Step::parse("click 300 150").unwrap(), &ctx).ran());
        show(&frames, Rect::default());
        assert!(!exec.has_answered());

        let (mut exec, _, frames, mut ctx) = setup(7);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        ctx.turn += 1;
        assert!(exec.perform(&Step::parse("click 300 150").unwrap(), &ctx).ran());
        show(&frames, NOTICE);
        assert!(exec.has_answered());
    }

    /// `click_when` clicks what the command before it brought, so that one has its answer, also when it is no bigger than a label.
    #[test]
    fn what_click_when_finds_is_the_answer_to_the_one_before() {
        let with_a_key = &["click 100 50", "key mod+a"][..];
        for (first, is_known) in [(&["click 100 50"][..], true), (with_a_key, true), (&["click 300 150", "click 100 50"], false)] {
            let (mut exec, _, desktop, mut ctx, frames) = one_monitor_with();
            ctx.around.in_front = desktop.front_window();
            for line in first {
                assert!(exec.perform(&step(line), &ctx).ran(), "{line}");
            }
            let entry = Rect::new(80.0, 55.0, 50.0, 15.0);
            desktop.puts("MenuItem", "Rename", entry);
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            testkit::paint_control(&mut image, "Rename", entry);
            *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
            let outcome = exec.perform(&Step::parse("click_when Rename").unwrap(), &ctx);
            assert!(outcome.ran(), "{outcome:?}");
            show(&frames, NOTICE);
            assert_eq!(exec.has_answered(), is_known, "{first:?}");
        }
    }

    #[test]
    fn refuses_blocked_apps_and_points_outside() {
        let (mut exec, rec, _, ctx) = setup(9);
        let outcome = exec.perform(&Step::parse("click 100 50").unwrap(), &ctx);
        assert_eq!(outcome.code(), Some("blocked_app"));
        // The log says which app blocked it; the model only reads that it is blocked.
        assert!(matches!(&outcome, Outcome::Refused { app: Some(a), .. } if a == "keepassxc"), "{outcome:?}");
        assert_eq!(outcome.for_model(), "not done: this app is off limits");
        let (mut exec, _, _, ctx) = setup(7);
        assert_eq!(exec.perform(&Step::parse("click 400 50").unwrap(), &ctx).code(), Some("outside"));
        assert!(rec.0.lock().unwrap().is_empty());
    }

    #[test]
    fn types_in_pieces_and_reports_partial_text() {
        let (mut exec, rec, _, ctx) = setup(7);
        let outcome = exec.perform(&Step::parse("type hola mundo cruel").unwrap(), &ctx);
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(rec.0.lock().unwrap().len(), 2);
        // A mid-run stop: the model knows how much was written.
        let gate = exec.gate.clone();
        let count = Arc::new(Mutex::new(0));
        let c = count.clone();
        exec.check_user = Box::new(move || {
            let mut n = c.lock().unwrap();
            *n += 1;
            if *n > 3 {
                gate.advance(false, true);
                Err(Rejection::TakeoverKey.into())
            } else {
                Ok(())
            }
        });
        let outcome = exec.perform(&Step::parse("type hola mundo cruel").unwrap(), &ctx);
        assert_eq!(outcome.code(), Some("takeoverKey"));
        assert!(outcome.for_model().starts_with("not done: only the first 8 of 16 characters were typed"), "{}", outcome.for_model());
    }

    /// Seen on a Mac, with a click on a window of the other monitor and a text in the same response: for an instant the keyboard
    /// was on the page, and not in its field.
    #[test]
    fn a_text_waits_for_the_keyboard_to_come_back_to_its_field() {
        let (mut exec, rec, _, ctx, desktop) = setup_with(7, &[]);
        let element = |role: &str| ElementRef { pid: 7, role: role.into(), key: role.into() };
        *desktop.focus.lock().unwrap() = Target::with(element("text area"), vec![], false, "Notes".into());
        *desktop.passing.lock().unwrap() = vec![element("page"); 3];
        assert!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).ran());
        // It does not come back: not a letter goes to another place.
        *desktop.passing.lock().unwrap() = vec![element("page"); 1_000];
        assert_eq!(exec.perform(&Step::parse("type adios").unwrap(), &ctx).code(), Some("focus_changed"));
        assert_eq!(*rec.0.lock().unwrap(), [InputAction::Text("hola".into())]);
    }

    /// The user stops the app while it waits for the field.
    #[test]
    fn nothing_is_typed_after_a_stop_during_the_wait() {
        let (mut exec, rec, _, ctx, desktop) = setup_with(7, &[]);
        let element = |role: &str| ElementRef { pid: 7, role: role.into(), key: role.into() };
        *desktop.focus.lock().unwrap() = Target::with(element("text area"), vec![], false, "Notes".into());
        *desktop.passing.lock().unwrap() = vec![element("page"); 5];
        let (gate, seen) = (exec.gate.clone(), desktop.clone());
        exec.check_user = Box::new(move || {
            if seen.passing.lock().unwrap().len() < 4 {
                gate.advance(false, true);
                return Err(Rejection::TakeoverKey.into());
            }
            Ok(())
        });
        assert_eq!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).code(), Some("takeoverKey"));
        assert!(rec.0.lock().unwrap().is_empty());
    }

    /// A dialog of the same app opens during the wait.
    #[test]
    fn a_dialog_that_opens_during_the_wait_is_seen() {
        let (mut exec, rec, _, ctx, desktop) = setup_with(7, &[]);
        let element = |role: &str| ElementRef { pid: 7, role: role.into(), key: role.into() };
        *desktop.focus.lock().unwrap() = Target::with(element("text area"), vec![], false, "Notes".into());
        *desktop.passing.lock().unwrap() = vec![element("page"); 5];
        let seen = desktop.clone();
        exec.check_user = Box::new(move || {
            let mut windows = seen.windows.lock().unwrap();
            if seen.passing.lock().unwrap().len() < 4 && windows.len() == 1 {
                windows.insert(0, WindowStamp { id: 2, pid: 7, bounds: Rect::new(50.0, 50.0, 100.0, 50.0), is_own: false, layer: 0 });
            }
            Ok(())
        });
        let outcome = exec.perform(&Step::parse("type hola\\n").unwrap(), &ctx);
        assert_eq!(outcome.code(), Some("window_changed"), "sent: {:?}", rec.0.lock().unwrap());
    }

    /// What each system calls the things of a page, from the inside out.
    fn thing(name: &str, roles: &[&str]) -> Target {
        let lineage: Vec<ElementRef> =
            roles.iter().map(|role| ElementRef { pid: 7, role: role.to_string(), key: if *role == roles[0] { name.into() } else { role.to_string() } }).collect();
        Target::with(lineage[0].clone(), lineage, false, name.into())
    }

    /// Seen on Windows, in a spreadsheet of the browser: what takes the letters is a hidden field, and not the cell. The page is a
    /// document, and passed for the field that was clicked: nothing could be written after a click on a cell.
    #[test]
    fn a_page_is_not_the_field_that_was_clicked() {
        for (cell, field) in [(["Group", "Document"], ["Edit", "Document"]), (["AXCell", "AXWebArea"], ["AXTextField", "AXWebArea"])] {
            let (mut exec, rec, _, ctx, desktop) = setup_with(7, &[]);
            *desktop.under.lock().unwrap() = thing("A1", &cell);
            *desktop.focus.lock().unwrap() = thing("title", &field);
            assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
            // The click takes the keyboard to the hidden field.
            *desktop.focus.lock().unwrap() = thing("hidden", &field);
            let outcome = exec.perform(&Step::parse("type hola").unwrap(), &ctx);
            assert!(outcome.ran(), "{outcome:?}");
            assert_eq!(rec.0.lock().unwrap().len(), 2);
        }
    }

    /// What takes the letters had the keyboard already: nothing says that the click arrived. If it was on a chat of the list, the
    /// text would go to the one before, however many times it is clicked. The model looks at what its click did, and writes.
    #[test]
    fn what_did_not_move_the_keyboard_is_looked_at_before_writing() {
        let (mut exec, rec, _, mut ctx, desktop) = setup_with(7, &[]);
        *desktop.focus.lock().unwrap() = thing("message", &["Edit", "Document"]);
        for name in ["Ana", "Ana", "Eva"] {
            *desktop.under.lock().unwrap() = thing(name, &["ListItem", "Document"]);
            assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
            assert_eq!(exec.evidence, Evidence::None, "a click on a chat is not one in a field: it needs its own proof");
            for _ in 0..2 {
                assert_eq!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).code(), Some("focus_changed"), "{name}");
            }
            ctx.turn += 1;
        }
        assert!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).ran());
        assert_eq!(rec.0.lock().unwrap().iter().filter(|a| matches!(a, InputAction::Text(_))).count(), 1);
    }

    /// The model is told that the keyboard is in another field. It writes there if it does so after having looked, without another
    /// click; to click the field again is not to say that it is right.
    #[test]
    fn it_writes_in_another_field_only_when_the_model_knows() {
        let (mut exec, _, _, mut ctx, desktop) = setup_with(7, &[]);
        let no = Some("focus_changed");
        let turns = [
            ("body", true, "to", no),
            ("body", true, "to", no),
            ("body", false, "to", None),
            // The keyboard is in another one: that is new.
            ("body", false, "search", no),
            ("body", false, "search", None),
            // And what it knew of a click is not for the next one.
            ("subject", true, "search", no),
        ];
        for (n, (field, clicks, focus, code)) in turns.into_iter().enumerate() {
            *desktop.focus.lock().unwrap() = thing(focus, &["Edit", "Document"]);
            *desktop.under.lock().unwrap() = thing(field, &["Edit", "Document"]);
            if clicks {
                assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
            }
            assert_eq!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).code(), code, "{n}");
            if code.is_some() {
                assert_eq!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).code(), code, "{n}: in the same response it has not looked");
            }
            ctx.turn += 1;
        }
    }

    /// A button opens a field a moment after the click, and the model had been told of another click before: it still waits for it.
    #[test]
    fn what_was_told_of_a_click_is_not_for_the_next_one() {
        let (mut exec, rec, _, mut ctx, desktop) = setup_with(7, &[]);
        *desktop.focus.lock().unwrap() = thing("search", &["Edit", "Document"]);
        *desktop.under.lock().unwrap() = thing("a message", &["Group", "Document"]);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        assert_eq!(exec.perform(&Step::parse("type hola").unwrap(), &ctx).code(), Some("focus_changed"));
        ctx.turn += 5;
        *desktop.under.lock().unwrap() = thing("compose", &["Button", "Document"]);
        assert!(exec.perform(&Step::parse("click 200 50").unwrap(), &ctx).ran());
        let opens = desktop.clone();
        let opening = std::thread::spawn(move || {
            sleep_ms(100.0);
            *opens.focus.lock().unwrap() = thing("to", &["Edit", "Document"]);
        });
        assert!(exec.perform(&Step::parse("type ana").unwrap(), &ctx).ran());
        assert_eq!(desktop.focus.lock().unwrap().label, "to", "it did not wait");
        opening.join().unwrap();
        assert_eq!(rec.0.lock().unwrap().last(), Some(&InputAction::Text("ana".into())));
    }

    /// What had the keyboard could not be read when it clicked, with a busy app. That it can be read later is not that it moved: the
    /// text for the new chat would go to the one before.
    #[test]
    fn a_focus_that_could_not_be_read_has_not_moved() {
        let (mut exec, rec, _, ctx, desktop) = setup_with(7, &[]);
        *desktop.under.lock().unwrap() = thing("Eva", &["ListItem", "Document"]);
        assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
        *desktop.focus.lock().unwrap() = thing("message for Ana", &["Edit", "Document"]);
        let outcome = exec.perform(&Step::parse("type hola\\n").unwrap(), &ctx);
        assert_eq!(outcome.code(), Some("focus_changed"), "sent: {:?}", rec.0.lock().unwrap());
    }

    /// A form in a table or in a list of a page. The keyboard ends in a field that is not the one that was clicked.
    #[test]
    fn a_field_in_a_table_is_a_field() {
        let mut wrong = Vec::new();
        for roles in [&["Edit", "Group", "Document"][..], &["Edit", "DataItem", "Table", "Document"], &["AXTextField", "AXGroup", "AXList", "AXWebArea"]] {
            for later in [false, true] {
                let (mut exec, _, _, mut ctx, desktop) = setup_with(7, &[]);
                *desktop.focus.lock().unwrap() = thing("search", &[roles[0], "Pane"]);
                *desktop.under.lock().unwrap() = thing("body", roles);
                assert!(exec.perform(&Step::parse("click 100 50").unwrap(), &ctx).ran());
                *desktop.focus.lock().unwrap() = thing("to", &[roles[0], "Pane"]);
                ctx.turn += usize::from(later);
                if exec.perform(&Step::parse("type hola").unwrap(), &ctx).ran() {
                    wrong.push((roles, if later { "next response" } else { "same response" }));
                }
            }
        }
        assert!(wrong.is_empty(), "written in «to» without a word: {wrong:?}");
    }

    #[test]
    fn refuses_the_lock_shortcut() {
        let (mut exec, _, _, ctx) = setup(7);
        let lock = if cfg!(target_os = "macos") { "key ctrl+cmd+q" } else { "key win+l" };
        assert_eq!(exec.perform(&Step::parse(lock).unwrap(), &ctx).code(), Some("blocked_key"));
    }
}
