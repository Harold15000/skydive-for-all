//! What the core needs from each system. `LiveDesktop` from OVC (MIT, commit f343f64), with app opening split into
//! find, launch, and verify, so the logic (blocks, gate, wait) stays in the core.

use std::collections::HashSet;

use super::clock::{now_ms, sleep_ms};
use super::geometry::{Point, Rect};
use super::rejection::Rejection;
use super::safety::{ElementRef, Pid, Target, WindowStamp};

/// After a browser is asked what is at a point, this is enough for its page to say it: 2 ms and, if it is busy, 16. Measured with
/// Chromium.
pub const PAGE_MS: f64 = 20.0;
/// How often it is asked whether the page has said it already.
const PAGE_LOOK_MS: f64 = 3.0;

#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    pub pid: Pid,
    /// Process name without `.exe` (Windows) or window class (Wayland), in lowercase. For blocks.
    pub name: Option<String>,
}

/// An app that can be opened. `launch` tells the system what to run; `process`, which process brings it to the front.
#[derive(Clone, Debug, PartialEq)]
pub struct AppLaunch {
    pub name: String,
    pub launch: String,
    pub process: Option<String>,
    /// The window it already has, which is the one that comes to the front. None if it opens another one, or it is unknown.
    pub window: Option<u64>,
    /// For one that is wanted on a monitor, and opens again: the window that it surely has, if it may be the only one it can have.
    /// It can be there, on another monitor or out of view.
    pub only: Option<u64>,
}

/// A button, a menu entry, a link or anything else with a name in a window, as accessibility gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub name: String,
    pub bounds: Rect,
    pub is_enabled: bool,
    pub element: ElementRef,
}

/// A name without what surrounds it: the shortcut that a menu puts after it, the dots that say that it opens a dialog, and the
/// case.
pub fn plain_name(name: &str) -> String {
    let name = name.split('\t').next().unwrap_or_default();
    name.trim().trim_end_matches(['…', '.']).trim_end().to_lowercase()
}

/// How something with this name can be written on the screen, besides the case.
pub fn spellings(name: &str) -> [String; 3] {
    ["", "…", "..."].map(|end| format!("{}{end}", plain_name(name)))
}

/// Where to look for what the window in front shows, when each menu is a window of its own: in the ones that its app has over it
/// and, the last one, in itself. The taskbar is of the same app as the folders and is always over them, but it is not theirs.
pub fn with_menus(front: &WindowStamp, windows: &[WindowStamp], is_taskbar: impl Fn(u64) -> bool) -> Vec<u64> {
    let over = windows.iter().take_while(|w| w.id != front.id).filter(|w| w.pid == front.pid && !is_taskbar(w.id));
    over.map(|w| w.id).chain([front.id]).collect()
}

/// All that has a name in those windows, from what each one answers. If one of them does not, nothing: there can be another one with
/// that name in it.
pub fn all_named<E>(answers: impl Iterator<Item = Result<Vec<Control>, E>>) -> Vec<Control> {
    answers.collect::<Result<Vec<_>, _>>().unwrap_or_default().concat()
}

/// From here, a window looks like an app by its whole title, by its program or by how its title ends. Less than that can be a page
/// that talks about something else.
pub const SURE: u32 = 80;

/// For an app that is wanted on a monitor, the window that looks most like it, each with how much, from 0 to 100: the best one there
/// or, if that one is not sure, a better one anywhere.
pub fn likeliest<W>(there: Option<(u32, W)>, anywhere: Option<(u32, W)>) -> Option<(u32, W)> {
    let enough = there.as_ref().map_or(0, |(score, _)| if *score >= SURE { 100 } else { *score });
    anywhere.filter(|(score, _)| *score > enough).or(there)
}

pub trait Desktop: Send + Sync {
    /// A guide waits for what the user does, or may be about to: where that is not always heard (Linux), listen to it for
    /// some seconds more.
    fn expect_user(&self) {}
    /// Whether what the user does on it can be heard at all. If not, once they are told that it is done nothing else is done, nor looked
    /// at: it could be over something of theirs.
    fn feels_user(&self) -> bool {
        true
    }
    /// Whether somebody would know that the user is using the mouse or the keyboard, at least after `expect_user`.
    fn hears_user(&self) -> bool {
        true
    }
    fn target(&self, at: Point) -> Target;
    /// The same, with the name of what is really there, and whether that is a password. A browser says at once what may be there, from
    /// where each thing is and not from which one is over which, and asks its page, which answers a moment later. The rest is what it
    /// says first: it is compared with what it said first another time.
    fn target_with_its_name(&self, at: Point) -> Target {
        let mut target = self.target(at);
        let until = now_ms() + PAGE_MS;
        while target.is_of_a_browser && now_ms() < until {
            sleep_ms(PAGE_LOOK_MS);
            let said = self.target(at);
            if said.is_known() && said.element != target.element {
                target.label = said.label;
                target.is_password = Some(target.is_password == Some(true) || said.is_password == Some(true));
                break;
            }
        }
        target
    }
    /// What has this name, or may have it, in the window in front and in the ones that its app has over it: each one after those
    /// that contain it. Nothing if not all of it could be looked at. A system that cannot look for it gives nothing either, and there
    /// `click_when` is not offered.
    fn named(&self, _name: &str) -> Vec<Control> {
        Vec::new()
    }
    fn focus(&self) -> Target;
    /// Only the identity of what has focus, cheap to query between text chunks.
    fn focused_element(&self) -> Option<ElementRef>;
    /// Could not read the focus of this app: ask it to show its accessibility tree. True if asked now.
    fn wake_accessibility(&self, _pid: Pid) -> bool {
        false
    }
    /// Current bounds of the captured monitor, in virtual desktop pixels.
    fn display(&self) -> Rect;
    fn front_app(&self) -> Option<AppInfo>;
    fn app_name(&self, pid: Pid) -> Option<String>;
    /// All windows from front to back. Those that let clicks pass do not count.
    fn windows(&self) -> Vec<WindowStamp>;
    /// The window with the keyboard: the first one of the app in front.
    fn front_window(&self) -> Option<WindowStamp> {
        let front = self.front_app()?.pid;
        self.windows().into_iter().find(|w| w.pid == front && w.layer == 0 && !w.is_own && !w.bounds.is_empty())
    }
    /// Secure input active system-wide (no equivalent on Windows and Linux: false).
    fn secure_input(&self) -> bool {
        false
    }
    /// A window of the app has the keyboard.
    fn owns_keyboard(&self) -> bool;
    /// Text of this same field, to verify what was typed. None if unreadable, long, or a password.
    fn text_of(&self, field: &ElementRef) -> Option<String>;
    /// Names of open apps, front one first.
    fn apps(&self) -> Vec<String>;
    fn find_app(&self, name: &str) -> Option<AppLaunch>;
    /// Whether a link after the name of an app takes it somewhere, as on a phone. On a computer it is one more part of the name.
    fn takes_links(&self) -> bool {
        false
    }
    /// The same app, to go where this link leads. `said`: all that the user has said in this task, in their words. `tested`: the steps of the
    /// recipes that came with the app and were found with them. The model reads what is on the screen too, and that can ask for a link that
    /// they did not. Err: why it is not followed, for the model.
    fn with_link(&self, _app: AppLaunch, _link: &str, _said: &[String], _tested: &[String]) -> Result<AppLaunch, &'static str> {
        Err("this system has no links")
    }
    /// Some if the link of the app that has just been opened was not followed, once: whoever asks tells the model. With whether where it leads can
    /// come all the same.
    fn lost_link(&self) -> Option<bool> {
        None
    }
    /// Whether it has not said yet if it was.
    fn is_on_a_link(&self) -> bool {
        false
    }
    fn launch(&self, app: &AppLaunch) -> Result<(), String>;
    /// With several monitors, the app with that name to have it on the one at `display`: the window it has there or, if it has
    /// none, another one. An app that can only have one window gives that one, wherever it is.
    fn find_app_on(&self, name: &str, _display: Rect) -> Option<AppLaunch> {
        self.find_app(name)
    }
    /// `launch`, asking for the monitor at `display` where the system allows it. The window can still come up elsewhere.
    fn launch_on(&self, app: &AppLaunch, _display: Rect) -> Result<(), String> {
        self.launch(app)
    }
    /// The windows that this app already has and may not be in `windows`: minimized, hidden, or on a workspace that is not
    /// showing.
    fn out_of_view(&self, _app: &AppLaunch) -> Vec<u64> {
        Vec::new()
    }
    /// If this app, which has just been opened, has a window that is not one of `known` and it does not have the keyboard, gives
    /// it. For the systems where a new window can come up without it.
    fn bring_new(&self, _app: &AppLaunch, _known: &HashSet<u64>) {}
    /// Takes a window to the monitor at `display`, and the keyboard with it.
    fn move_window(&self, _window: u64, _display: Rect) -> Result<(), String> {
        Err("this system cannot move windows".into())
    }
    fn is_in_front(&self, app: &AppLaunch) -> bool;
    /// The capsule window while on screen.
    fn capsule_window(&self) -> Option<u64> {
        None
    }
    /// For `only_new_windows` (the tests on a PC with someone's stuff): Ok if everything visible on the monitor at
    /// `display`, whose image is going to be sent, belongs to the tests (`core::allow`). Err says what does not,
    /// without titles. A system that cannot check says no: without the check, nothing is sent.
    fn screen_is_new(&self, _gate: &super::allow::NewWindows, _display: Rect) -> Result<(), String> {
        Err("this system cannot check it".into())
    }
    /// Apps that would open what this command opens in the file explorer, by program name and by what the system
    /// gives: a double click on a file, Enter with selected files, the start of a name and a newline, or an entry in
    /// its menu. Empty if it opens no file or it is unknown.
    fn opened_with(&self, _how: &Opening) -> Vec<String> {
        Vec::new()
    }
    fn move_capsule_aside(&self) {}
    fn own_pid(&self) -> Pid {
        std::process::id()
    }
    /// Where the user last clicked. The click itself tells, if the system hears it: with a remote desktop or a tablet, the
    /// pointer can get there after it.
    fn clicked_at(&self) -> Option<Point> {
        self.pointer()
    }
    /// Where the user pointer is, in desktop pixels, for «aquí» and «allí». None if the system does not say so.
    fn pointer(&self) -> Option<Point> {
        None
    }
}

/// How a command can open files in the file explorer.
#[derive(Clone, Debug, PartialEq)]
pub enum Opening {
    /// A single click at this point: in a menu, «Open» opens the selection, and other entries name the app used to
    /// open it.
    Click(Point),
    /// A double click at this point.
    DoubleClick(Point),
    /// Enter, which opens the selection.
    Enter,
    /// Type the beginning of a name (selects the first match) and a line break.
    TypeAhead(String),
}

/// Why a command did not run. `message` goes back to the model; `code`, a fixed name, goes to the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
    pub reason: Rejection,
    pub changed: Option<f64>,
    /// The blocked app that prevented it, by process or app name: for the log, not for the model.
    pub app: Option<String>,
}

impl Refusal {
    pub fn new(code: &str, message: impl Into<String>, reason: Rejection) -> Refusal {
        Refusal { code: code.to_string(), message: message.into(), reason, changed: None, app: None }
    }

    pub fn with_app(mut self, app: Option<String>) -> Refusal {
        self.app = app;
        self
    }
}

impl From<Rejection> for Refusal {
    fn from(r: Rejection) -> Refusal {
        Refusal { code: r.code().to_string(), message: r.text().to_string(), reason: r, changed: None, app: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Executed { started_at: f64, finished_at: f64, changed: Option<f64> },
    Refused { code: String, message: String, reason: Rejection, changed: Option<f64>, app: Option<String> },
}

impl Outcome {
    pub fn for_model(&self) -> String {
        match self {
            Outcome::Executed { .. } => "sent".to_string(),
            Outcome::Refused { message, .. } => format!("not done: {message}"),
        }
    }

    pub fn ran(&self) -> bool {
        matches!(self, Outcome::Executed { .. })
    }

    pub fn changed(&self) -> Option<f64> {
        match self {
            Outcome::Executed { changed, .. } | Outcome::Refused { changed, .. } => *changed,
        }
    }

    pub fn reason(&self) -> Option<Rejection> {
        match self {
            Outcome::Refused { reason, .. } => Some(*reason),
            _ => None,
        }
    }

    pub fn code(&self) -> Option<&str> {
        match self {
            Outcome::Refused { code, .. } => Some(code),
            _ => None,
        }
    }
}

impl From<Refusal> for Outcome {
    fn from(r: Refusal) -> Outcome {
        Outcome::Refused { code: r.code, message: r.message, reason: r.reason, changed: r.changed, app: r.app }
    }
}

/// Menu entries that open the selection, with the system verb they use.
const MENU_VERBS: [(&str, &str); 6] =
    [("open", "open"), ("abrir", "open"), ("edit", "edit"), ("editar", "edit"), ("print", "print"), ("imprimir", "print")];
/// How many consecutive words of a menu entry are checked as an app name («google chrome»).
const NAME_WORDS: usize = 4;

/// What a file menu entry can open, by name: the verb used to open the selection («Open» → open), and chunks of up to
/// four consecutive words, in case one is an app («Edit in Notepad», «Google Chrome» under «Open with»). Without the
/// keyboard shortcut or ellipsis.
pub fn menu_entry(label: &str) -> (Option<&'static str>, Vec<String>) {
    let label = label.split('\t').next().unwrap_or("").replace('&', "").to_lowercase();
    let label = label.trim().trim_end_matches(['.', '…']).trim();
    let verb = MENU_VERBS.iter().find(|(name, _)| *name == label).map(|(_, verb)| *verb);
    let words: Vec<&str> = label.split_whitespace().collect();
    let mut runs = Vec::new();
    for start in 0..words.len() {
        for end in start + 1..=words.len().min(start + NAME_WORDS) {
            runs.push(words[start..end].join(" "));
        }
    }
    (verb, runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the trait does by itself is nothing, and then what the capsule covers can never be clicked.
    #[test]
    fn every_system_takes_its_capsule_out_of_the_way() {
        let systems = [
            ("Linux", include_str!("../linux/desktop.rs")),
            ("macOS", include_str!("../mac/desktop.rs")),
            ("Windows", include_str!("../win/desktop.rs")),
        ];
        for (system, source) in systems {
            assert!(source.contains("fn capsule_window(&self)") && source.contains("fn move_capsule_aside(&self)"), "{system}");
        }
    }

    /// With `capsule_in_captures`, whoever compares two captures has to know that what the capsule says is no change of the page.
    #[test]
    fn windows_says_that_its_captures_have_the_capsule() {
        let app = include_str!("../win/app.rs");
        assert!(app.contains("options.app_in_captures = config.capsule_in_captures;"));
    }

    #[test]
    fn a_word_in_a_title_there_is_worth_less_than_the_app_itself_elsewhere() {
        // «code», with «Code review - Chrome» there and code.exe on another monitor.
        assert_eq!(likeliest(Some((70, "page")), Some((90, "app"))), Some((90, "app")));
        // With nothing better anywhere, that one.
        assert_eq!(likeliest(Some((70, "page")), Some((70, "other"))), Some((70, "page")));
        // By the end of its title it is of the app too, and it is there.
        assert_eq!(likeliest(Some((80, "there")), Some((90, "elsewhere"))), Some((80, "there")));
        assert_eq!(likeliest(None, Some((50, "elsewhere"))), Some((50, "elsewhere")));
        assert_eq!(likeliest(Some((50, "there")), None), Some((50, "there")));
    }

    /// A folder of Windows, from front to back: the taskbar, its menu, a notice of another app, the folder and another folder.
    #[test]
    fn a_folder_has_its_menus_over_it_and_none_in_the_taskbar() {
        let at = |id, pid| WindowStamp { id, pid, bounds: Rect::new(0.0, 0.0, 9.0, 9.0), is_own: false, layer: 0 };
        let windows = [at(1, 7), at(2, 7), at(3, 8), at(4, 7), at(5, 7)];
        let is_taskbar = |id| id == 1;
        assert_eq!(with_menus(&windows[3], &windows, is_taskbar), [2, 4]);
        // With the keyboard in the taskbar, it is the one to look in.
        assert_eq!(with_menus(&windows[0], &windows, is_taskbar), [1]);
    }

    /// The window is busy, and the menu that it opened is not.
    #[test]
    fn a_window_that_does_not_answer_can_have_another_one_with_that_name() {
        let element = ElementRef { pid: 7, role: "MenuItem".into(), key: "1".into() };
        let entry = Control { name: "Open".into(), bounds: Rect::new(0.0, 0.0, 9.0, 9.0), is_enabled: true, element };
        assert_eq!(all_named([Ok(vec![entry.clone()]), Err("it took too long")].into_iter()), []);
        assert_eq!(all_named([Ok::<_, &str>(vec![entry.clone()]), Ok(vec![])].into_iter()), [entry]);
    }

    #[test]
    fn a_menu_entry_gives_its_verb_and_the_apps_it_may_name() {
        assert_eq!(menu_entry("&Abrir").0, Some("open"));
        assert_eq!(menu_entry("Open\tEnter").0, Some("open"));
        assert_eq!(menu_entry("Imprimir…").0, Some("print"));
        // «Open with» leads to app selection: it does not open anything by itself.
        assert_eq!(menu_entry("Abrir con...").0, None);
        let (verb, runs) = menu_entry("Edit in Notepad");
        assert_eq!(verb, None);
        assert!(runs.contains(&"notepad".to_string()), "{runs:?}");
        assert!(menu_entry("Google Chrome").1.contains(&"google chrome".to_string()));
        assert!(menu_entry("Editar en el Bloc de notas").1.contains(&"bloc de notas".to_string()));
        assert!(menu_entry("   ").1.is_empty());
    }
}
