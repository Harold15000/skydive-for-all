//! Open apps on Linux: `.desktop` entries from XDG `applications` folders (the same ones the launcher shows), with
//! their Spanish name if they have one. They are launched via their `Exec` line from the compositor. An app that
//! already has a window is brought to the front instead of opening another, like on Windows.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::compositor::{Compositor, Window};
use crate::core::clock::now_ms;
use crate::core::desktop::{AppLaunch, SURE, likeliest};
use crate::core::safety::Pid;

/// The list is re-read at most this often (unless the requested app is missing).
const REFRESH_MS: f64 = 60_000.0;

/// Apps requested with different names depending on the language (already lowercase and without accents).
const ALIASES: [(&str, &str); 12] = [
    ("calculator", "calculadora"),
    ("files", "archivos"),
    ("file manager", "gestor de archivos"),
    ("text editor", "editor de texto"),
    ("settings", "configuracion"),
    ("browser", "navegador"),
    ("web browser", "navegador web"),
    ("terminal", "terminal"),
    ("calendar", "calendario"),
    ("clock", "reloj"),
    ("music", "musica"),
    ("image viewer", "visor de imagenes"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The name the launcher shows (Spanish if available).
    pub name: String,
    /// Other names to search by: the generic one, the English one, and keywords.
    pub other_names: Vec<String>,
    /// The Exec line without field codes (%u, %F…).
    pub exec: String,
    pub terminal: bool,
    /// The window classes it may have: StartupWMClass, the file ID, and the program, in lowercase.
    pub classes: Vec<String>,
    /// The command that opens one more window of it, if it says which one.
    pub new_window: Option<String>,
    /// It can only have one window.
    pub is_single: bool,
}

struct Catalog {
    read_at: f64,
    entries: Vec<Entry>,
}

static CATALOG: Mutex<Catalog> = Mutex::new(Catalog { read_at: f64::NEG_INFINITY, entries: Vec::new() });

/// Lowercase and without accents, for comparison.
pub fn plain(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            other => other,
        })
        .collect()
}

/// `needle` is in `haystack` as whole words.
fn has_words(haystack: &str, needle: &str) -> bool {
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    haystack.match_indices(needle).any(|(i, _)| edge(haystack[..i].chars().next_back()) && edge(haystack[i + needle.len()..].chars().next()))
}

fn other_language(query: &str) -> Option<&'static str> {
    ALIASES.iter().find_map(|&(en, es)| if query == en { Some(es) } else if query == es { Some(en) } else { None })
}

/// XDG `applications` folders, from highest to lowest priority.
fn dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => out.push(PathBuf::from(d).join("applications")),
        None => {
            if let Some(h) = &home {
                out.push(h.join(".local/share/applications"));
            }
        }
    }
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        out.push(Path::new(d).join("applications"));
    }
    out
}

/// Strip field codes from an Exec line («firefox %u» → «firefox»).
fn clean_exec(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The program in an Exec line, without path or `env VAR=…` prefix.
fn program(exec: &str) -> Option<String> {
    let mut words = exec.split_whitespace();
    let mut first = words.next()?;
    if first == "env" {
        first = words.find(|w| !w.contains('='))?;
    }
    Some(first.trim_matches('"').rsplit('/').next()?.to_lowercase())
}

/// The languages in which the names of the apps matter.
#[derive(Clone, Debug, Default)]
pub struct Languages {
    /// The one of the system: the names that are on screen.
    pub system: Option<String>,
    /// Those the user speaks: other names for the same app.
    pub spoken: Vec<String>,
}

static LANGUAGES: Mutex<Languages> = Mutex::new(Languages { system: None, spoken: Vec::new() });

/// The header of the action that opens one more window: each app writes it its own way.
fn is_new_window(header: &str) -> bool {
    let id = header.strip_prefix("[Desktop Action ").and_then(|h| h.strip_suffix(']')).unwrap_or_default();
    let id: String = id.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    matches!(id.as_str(), "newwindow" | "newemptywindow")
}

/// Reads a `.desktop` entry. None if it is not an app that is shown.
pub fn parse(id: &str, text: &str, languages: &Languages) -> Option<Entry> {
    let (mut in_entry, mut in_new_window) = (false, false);
    let (mut name, mut name_here) = (None, None);
    let (mut exec, mut terminal, mut class, mut others) = (None, false, None, Vec::new());
    let (mut is_app, mut new_window, mut is_single) = (false, None, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            in_new_window = is_new_window(line);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        if in_new_window && key.trim() == "Exec" {
            new_window = Some(clean_exec(value));
        }
        if !in_entry {
            continue;
        }
        // `Name[es]`, `Name[es_ES]`: only in the languages that matter.
        let (key, tag) = match key.trim().trim_end_matches(']').split_once('[') {
            Some((key, tag)) => (key, tag.split(['_', '@', '.']).next()),
            None => (key.trim(), None),
        };
        let here = tag.is_some() && tag == languages.system.as_deref();
        if tag.is_some_and(|t| !here && !languages.spoken.iter().any(|s| s == t)) {
            continue;
        }
        match key {
            "Type" => is_app = value == "Application",
            "NoDisplay" | "Hidden" if value == "true" => return None,
            "Name" if tag.is_none() => name = Some(value.to_string()),
            "Name" if here => name_here = Some(value.to_string()),
            "Name" | "GenericName" => others.push(value.to_string()),
            "Exec" => exec = Some(clean_exec(value)),
            "Terminal" => terminal = value == "true",
            "SingleMainWindow" | "X-GNOME-SingleWindow" => is_single = value == "true",
            "StartupWMClass" => class = Some(value.to_lowercase()),
            "Keywords" => others.extend(value.split(';').filter(|k| !k.is_empty()).map(str::to_string)),
            _ => {}
        }
    }
    let exec = exec.filter(|e| !e.is_empty())?;
    if !is_app {
        return None;
    }
    let shown = name_here.or(name.clone())?;
    let mut other_names: Vec<String> = name.into_iter().chain(others).filter(|n| *n != shown).collect();
    other_names.dedup();
    let mut classes: Vec<String> = Vec::new();
    for c in [class, Some(id.to_lowercase()), id.rsplit('.').next().map(str::to_lowercase), program(&exec)].into_iter().flatten() {
        if !c.is_empty() && !classes.contains(&c) {
            classes.push(c);
        }
    }
    Some(Entry { name: shown, other_names, exec, terminal, classes, new_window, is_single })
}

fn read() -> Vec<Entry> {
    let languages = LANGUAGES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for dir in dirs() {
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for f in list.flatten() {
            let file = f.file_name().to_string_lossy().into_owned();
            let Some(id) = file.strip_suffix(".desktop") else { continue };
            // The first folder wins: the user folder overrides the system folder.
            if seen.iter().any(|s| s == id) {
                continue;
            }
            seen.push(id.to_string());
            if let Some(entry) = std::fs::read_to_string(f.path()).ok().and_then(|t| parse(id, &t, &languages)) {
                out.push(entry);
            }
        }
    }
    out
}

fn catalog(fresh: bool) -> Vec<Entry> {
    let mut c = CATALOG.lock().unwrap_or_else(|e| e.into_inner());
    if fresh || now_ms() - c.read_at > REFRESH_MS {
        c.entries = read();
        c.read_at = now_ms();
    }
    c.entries.clone()
}

/// Reads the list in another thread when the app starts.
pub fn warm(languages: Languages) {
    *LANGUAGES.lock().unwrap_or_else(|e| e.into_inner()) = languages;
    let _ = std::thread::Builder::new().name("apps".into()).spawn(|| {
        catalog(true);
    });
}

/// How well `query` describes the app; None if it does not.
fn score(query: &str, entry: &Entry) -> Option<u32> {
    let shown = plain(&entry.name);
    if shown == query {
        return Some(100);
    }
    if entry.classes.iter().any(|c| *c == query || c.replace(['-', '_'], " ") == query) {
        return Some(90);
    }
    if entry.other_names.iter().any(|n| plain(n) == query) {
        return Some(85);
    }
    if shown.starts_with(query) {
        return Some(70);
    }
    if has_words(&shown, query) {
        return Some(50);
    }
    None
}

/// How well `query` describes an open window, by title or by class.
fn window_score(query: &str, w: &Window) -> Option<u32> {
    let title = plain(&w.title);
    if title == query {
        return Some(100);
    }
    let class = w.class.rsplit('.').next().unwrap_or(&w.class);
    if w.class == query || class == query || class.replace(['-', '_'], " ") == query {
        return Some(90);
    }
    if title.rsplit(" - ").next().is_some_and(|tail| tail == query) {
        return Some(80);
    }
    if title.starts_with(query) {
        return Some(70);
    }
    if has_words(&title, query) {
        return Some(50);
    }
    None
}

/// The prefix for `AppLaunch::launch` on an already open window.
const WINDOW: &str = "window:";

fn owns(entry_classes: &[String], w: &Window) -> bool {
    let class = w.class.as_str();
    entry_classes.iter().any(|c| c == class || class.rsplit('.').next() == Some(c.as_str()))
}

/// The app with that name: its window if already open, otherwise the `.desktop` entry. With `is_there`, to have it on a monitor:
/// the window it has there or, if it has none, another one.
pub fn find(compositor: &Compositor, name: &str, own: Pid, is_there: Option<&dyn Fn(&Window) -> bool>) -> Option<AppLaunch> {
    let query = plain(name);
    if query.is_empty() {
        return None;
    }
    let alias = other_language(&query);
    let queries: Vec<&str> = [Some(query.as_str()), alias].into_iter().flatten().collect();
    let pick = |entries: &[Entry]| {
        entries
            .iter()
            .filter_map(|e| {
                let best = queries.iter().filter_map(|q| score(q, e)).max()?;
                Some((best, std::cmp::Reverse(e.name.chars().count()), e.clone()))
            })
            .max_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)))
            .map(|(best, _, e)| (best, e))
    };
    let installed = pick(&catalog(false)).or_else(|| pick(&catalog(true)));
    let of_apps = |windows: Vec<Window>| windows.into_iter().filter(|w| w.layer == 0 && w.pid != own).collect::<Vec<_>>();
    let every = if is_there.is_some() { of_apps(compositor.every_window()) } else { Vec::new() };
    choose(&queries, installed, &of_apps(compositor.windows()), &every, is_there)
}

/// `windows` are the ones in view and `every`, also the rest, if it is wanted on a monitor.
fn choose(
    queries: &[&str],
    installed: Option<(u32, Entry)>,
    windows: &[Window],
    every: &[Window],
    is_there: Option<&dyn Fn(&Window) -> bool>,
) -> Option<AppLaunch> {
    let is_for_a_monitor = is_there.is_some();
    let is_there = |w: &Window| is_there.is_none_or(|there| there(w));
    if let Some((_, entry)) = &installed {
        let is_own = |w: &&Window| owns(&entry.classes, w);
        let own: Vec<&Window> = windows.iter().filter(is_own).collect();
        // The one with the keyboard can have others floating over it.
        let main = own.iter().find(|w| w.focused).or(own.first()).copied();
        if let Some(w) = own.iter().copied().find(|w| is_there(w)).or(main.filter(|_| entry.is_single)) {
            return Some(window_launch(entry.name.clone(), w));
        }
        if let Some(other) = main.or_else(|| every.iter().find(is_own)) {
            let exec = entry.new_window.as_ref().unwrap_or(&entry.exec);
            // Many that only have one window do not say so: Spotify, Discord or Slack.
            let only = entry.new_window.is_none().then_some(other.id);
            return Some(AppLaunch { only, ..entry_launch(entry, exec) });
        }
    }
    let best = |only_there: bool| {
        windows
            .iter()
            .filter(|w| !only_there || is_there(w))
            .filter_map(|w| Some((queries.iter().filter_map(|q| window_score(q, w)).max()?, w)))
            .fold(None::<(u32, &Window)>, |best, w| match best {
                Some(b) if b.0 >= w.0 => Some(b),
                _ => Some(w),
            })
    };
    match (installed, likeliest(best(true), is_for_a_monitor.then(|| best(false)).flatten())) {
        (Some((by_name, _)), Some((by_window, w))) if by_window > by_name => Some(window_launch(w.title.clone(), w)),
        (Some((_, e)), likely) => {
            // Its class did not say so.
            let is_its = |score: u32| is_for_a_monitor && score >= SURE && e.new_window.is_none();
            let only = likely.filter(|(score, _)| is_its(*score)).map(|(_, w)| w.id);
            Some(AppLaunch { only, ..entry_launch(&e, &e.exec) })
        }
        (None, Some((_, w))) => Some(window_launch(w.title.clone(), w)),
        (None, None) => None,
    }
}

fn window_launch(name: String, w: &Window) -> AppLaunch {
    AppLaunch { name, launch: format!("{WINDOW}{}", w.id), process: Some(w.class.clone()), window: Some(w.id), only: None }
}

/// `exec` is one of its commands.
fn entry_launch(e: &Entry, exec: &str) -> AppLaunch {
    let launch = if e.terminal { format!("xdg-terminal-exec {exec}") } else { exec.to_string() };
    AppLaunch { name: e.name.clone(), launch, process: Some(e.classes.join(" ")), window: None, only: None }
}

/// Opens an app, or brings its window to the front. With `prefix` (`launch_prefix`), the command goes after it: in
/// Omarchy, the tests sandbox, so that what the model opens also sees nothing of the user.
pub fn launch(compositor: &Compositor, app: &AppLaunch, prefix: Option<&str>) -> Result<(), String> {
    if let Some(id) = app.launch.strip_prefix(WINDOW) {
        let id: u64 = id.parse().map_err(|_| "window without a number".to_string())?;
        return compositor.focus_window(id);
    }
    match prefix {
        Some(p) => compositor.exec(&format!("{p} {}", app.launch)),
        None => compositor.exec(&app.launch),
    }
}

/// The windows of this app on any workspace.
pub fn every_window(compositor: &Compositor, app: &AppLaunch) -> Vec<u64> {
    compositor.every_window().iter().filter(|w| is_of(app, w)).map(|w| w.id).collect()
}

/// The window that this app has just opened, one that is not among the `known`, if the keyboard is not in one of those: the one that
/// has it may be asking something before the other.
pub fn newcomer(app: &AppLaunch, windows: &[Window], known: &HashSet<u64>) -> Option<u64> {
    let mut new = windows.iter().filter(|w| w.layer == 0 && !known.contains(&w.id) && is_of(app, w));
    let first = new.next()?;
    (!first.focused && !new.any(|w| w.focused)).then_some(first.id)
}

/// The front app is this one.
pub fn is_in_front(compositor: &Compositor, app: &AppLaunch) -> bool {
    compositor.focused().is_some_and(|front| is_of(app, &front))
}

/// The window is of this app: the requested one, or by its class, or by its name in the title.
fn is_of(app: &AppLaunch, w: &Window) -> bool {
    if app.launch.strip_prefix(WINDOW).and_then(|r| r.parse::<u64>().ok()) == Some(w.id) {
        return true;
    }
    let classes: Vec<String> = app.process.as_deref().unwrap_or_default().split(' ').map(str::to_string).collect();
    if owns(&classes, w) {
        return true;
    }
    let name = plain(&app.name);
    !name.is_empty() && plain(&w.title).contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Rect;

    const CALC: &str = "[Desktop Entry]\nName=Calculator\nName[es]=Calculadora\nGenericName=Calculator\nExec=gnome-calculator %U\nType=Application\nStartupWMClass=org.gnome.Calculator\nKeywords=math;sum;\n\n[Desktop Action new]\nName=New\nExec=x\n";

    #[test]
    fn desktop_entries() {
        let (english, spanish) = (Languages::default(), Languages { system: Some("es".into()), spoken: vec![] });
        assert_eq!(parse("org.gnome.Calculator", CALC, &english).unwrap().name, "Calculator");
        assert!(!parse("org.gnome.Calculator", CALC, &english).unwrap().other_names.contains(&"Calculadora".to_string()));
        // An English system and a user who also speaks Spanish.
        let both = parse("org.gnome.Calculator", CALC, &Languages { system: Some("en".into()), spoken: vec!["es".into()] }).unwrap();
        assert_eq!(both.name, "Calculator");
        assert!(both.other_names.contains(&"Calculadora".to_string()));
        let e = parse("org.gnome.Calculator", CALC, &spanish).unwrap();
        assert_eq!(e.name, "Calculadora");
        assert_eq!(e.exec, "gnome-calculator");
        assert!(e.other_names.contains(&"Calculator".to_string()));
        assert!(e.classes.contains(&"org.gnome.calculator".to_string()));
        assert!(e.classes.contains(&"calculator".to_string()));
        assert!(e.classes.contains(&"gnome-calculator".to_string()));
        assert_eq!(parse("x", "[Desktop Entry]\nName=X\nExec=x\nType=Application\nNoDisplay=true\n", &english), None);
        assert_eq!(parse("x", "[Desktop Entry]\nName=X\nType=Link\nURL=y\n", &english), None);
        assert_eq!(clean_exec("env FOO=1 app --x %f %%"), "env FOO=1 app --x %");
        assert_eq!(program("env FOO=1 /usr/bin/App --x").as_deref(), Some("app"));
    }

    #[test]
    fn how_an_entry_opens_another_window() {
        let read = |text: &str| parse("web", &format!("[Desktop Entry]\nType=Application\nName=Web\nExec=web %U\n{text}"), &Languages::default()).unwrap();
        let web = read("Actions=new-window;private\n\n[Desktop Action private]\nName=Private\nExec=web --private %U\n\n[Desktop Action new-window]\nName=New\nExec=web --new-window %U\n");
        assert_eq!((web.exec.as_str(), web.new_window.as_deref()), ("web", Some("web --new-window")));
        assert_eq!(web.name, "Web");
        assert!(!web.is_single);
        assert_eq!(read("\n[Desktop Action new-empty-window]\nExec=web -n\n").new_window.as_deref(), Some("web -n"));
        assert_eq!(read("\n[Desktop Action NewWindow]\nExec=web -w\n").new_window.as_deref(), Some("web -w"));
        assert_eq!(read("\n[Desktop Action NewDocument]\nExec=web -d\n").new_window, None);
        assert!(read("SingleMainWindow=true\n").is_single);
        assert!(read("X-GNOME-SingleWindow=true\n").is_single);
    }

    /// Two monitors side by side, 1000 wide: the windows of the first one are at x = 0, and those of the second, at x = 1000.
    fn on_the_second(w: &Window) -> bool {
        w.rect.x >= 1000.0
    }

    fn window(id: u64, class: &str, title: &str, x: f64) -> Window {
        let rect = Rect::new(x, 0.0, 800.0, 600.0);
        Window { id, pid: 2, class: class.into(), title: title.into(), rect, focused: id == 1, layer: 0 }
    }

    fn browser() -> Entry {
        parse(
            "web",
            "[Desktop Entry]\nType=Application\nName=Web\nExec=web %U\n[Desktop Action new-window]\nExec=web --new-window\n",
            &Languages::default(),
        )
        .unwrap()
    }

    /// Sway opens without the keyboard a window that a rule sends to another monitor.
    #[test]
    fn a_new_window_without_the_keyboard_is_found() {
        let app = entry_launch(&browser(), "web");
        let editor = window(1, "editor", "Letter", 0.0);
        let new = window(3, "web", "News", 1000.0);
        let known = HashSet::from([1, 2]);
        assert_eq!(newcomer(&app, &[editor.clone(), new.clone()], &known), Some(3));
        assert_eq!(newcomer(&app, &[editor.clone(), window(2, "web", "Mail", 0.0)], &known), None, "it was already there");
        let focused = Window { focused: true, ..new.clone() };
        assert_eq!(newcomer(&app, std::slice::from_ref(&focused), &known), None, "it has the keyboard");
        let main = window(5, "web", "Mail", 1000.0);
        assert_eq!(newcomer(&app, &[main.clone(), focused], &known), None, "its dialog has the keyboard");
        let old = Window { focused: true, ..window(2, "web", "Mail", 0.0) };
        assert_eq!(newcomer(&app, &[old, main], &known), Some(5), "the one with the keyboard was already there");
        assert_eq!(newcomer(&app, &[editor, window(4, "chat", "Marta", 0.0)], &known), None, "it is of another app");
        assert_eq!(newcomer(&app, &[Window { layer: 1, ..new }], &known), None, "a notification");
    }

    #[test]
    fn an_app_is_taken_from_the_monitor_where_it_is_wanted() {
        let there: Option<&dyn Fn(&Window) -> bool> = Some(&on_the_second);
        let installed = Some((100, browser()));
        let (first, second) = (window(1, "web", "News", 0.0), window(2, "web", "Mail", 1000.0));
        let app = |windows: &[Window], there| choose(&["web"], installed.clone(), windows, windows, there).unwrap();
        // Its window there, also with another one in front on the other monitor.
        let both = [first.clone(), second.clone()];
        assert_eq!(app(&both, there).window, Some(2));
        assert_eq!(app(&both, None).window, Some(1), "nobody says where: as always");
        // It only has one on the other monitor: that one stays there, and another one opens.
        let other = app(&both[..1], there);
        assert_eq!((other.launch.as_str(), other.window, other.only), ("web --new-window", None, None));
        assert_eq!(app(&both[..1], None).window, Some(1));
        // It is not open yet.
        assert_eq!(app(&[], there).launch, "web");
        // One that does not say how to open another window: opening it again is what opens another one, if it can.
        let plain = Entry { new_window: None, ..browser() };
        let again = |windows: &[Window]| choose(&["web"], Some((100, plain.clone())), windows, windows, there).unwrap();
        let one = again(&both[..1]);
        assert_eq!((one.launch.as_str(), one.window, one.only), ("web", None, Some(1)));
        // Of two, the one with the keyboard, also with the other one floating over it.
        assert_eq!(again(&[window(4, "web", "Find", 0.0), first.clone()]).only, Some(1));
        // It can only have one window: that one, wherever it is.
        let single = Entry { is_single: true, ..plain };
        assert_eq!(choose(&["web"], Some((100, single)), &both[..1], &both[..1], there).unwrap().window, Some(1));
    }

    /// Spotify on a workspace that is not showing: opened again, it only asks for attention there.
    #[test]
    fn the_only_window_of_an_app_can_be_out_of_view() {
        let there: Option<&dyn Fn(&Window) -> bool> = Some(&on_the_second);
        let every = [window(3, "editor", "Letter", 0.0), window(1, "web", "News", 0.0)];
        let app = |entry: Entry, windows: &[Window]| choose(&["web"], Some((100, entry)), windows, &every, there).unwrap();
        let plain = Entry { new_window: None, ..browser() };
        let one = app(plain.clone(), &[]);
        assert_eq!((one.launch.as_str(), one.window, one.only), ("web", None, Some(1)));
        // Showing it there would change what the user sees on the other monitor.
        assert_eq!(app(Entry { is_single: true, ..plain.clone() }, &[]).window, None);
        // The one that shows is the one to take.
        assert_eq!(app(plain, &[window(2, "web", "Mail", 0.0)]).only, Some(2));
        // One that can open another window opens it.
        let other = app(browser(), &[]);
        assert_eq!((other.launch.as_str(), other.window, other.only), ("web --new-window", None, None));
    }

    /// Started by a script, its entry does not say of which class its windows are.
    #[test]
    fn a_window_known_by_its_title_can_be_the_only_one_of_its_app() {
        let there: Option<&dyn Fn(&Window) -> bool> = Some(&on_the_second);
        let chat = parse("run-it", "[Desktop Entry]\nType=Application\nName=Chat\nExec=run-it\n", &Languages::default()).unwrap();
        let only = |title: &str, x: f64, there| {
            let windows = [window(1, "electron", title, x)];
            let app = choose(&["chat"], Some((100, chat.clone())), &windows, &windows, there).unwrap();
            assert_eq!((app.launch.as_str(), app.window), ("run-it", None));
            app.only
        };
        assert_eq!(only("General - Chat", 1000.0, there), Some(1), "it is already where it is wanted");
        assert_eq!(only("General - Chat", 0.0, there), Some(1));
        assert_eq!(only("General - Chat", 1000.0, None), None, "nobody says where: as always");
        assert_eq!(only("Chat rooms of the world - Web", 1000.0, there), None, "it can be a page");
    }

    #[test]
    fn a_window_asked_by_its_title_is_the_one_of_that_monitor_if_there_is_one() {
        let there: Option<&dyn Fn(&Window) -> bool> = Some(&on_the_second);
        let (first, second) = (window(1, "web", "Mail - Web", 0.0), window(2, "web", "Mail - Web", 1000.0));
        let both = [first, second];
        assert_eq!(choose(&["mail"], None, &both, &both, there).unwrap().window, Some(2));
        assert_eq!(choose(&["mail"], None, &both, &[], None).unwrap().window, Some(1));
        // The only one there is, on the other monitor.
        assert_eq!(choose(&["mail"], None, &both[..1], &both[..1], there).unwrap().window, Some(1));
        // A page that starts like that is not the program with that name.
        let program = [window(3, "web", "Mail server settings - Web", 1000.0), window(1, "mail", "Inbox", 0.0)];
        assert_eq!(choose(&["mail"], None, &program, &program, there).unwrap().window, Some(1));
        assert_eq!(choose(&["photos"], None, &both, &both, there), None);
    }

    #[test]
    fn names_match_in_both_languages() {
        let e = parse("org.gnome.Calculator", CALC, &Languages { system: Some("es".into()), spoken: vec![] }).unwrap();
        assert_eq!(score("calculadora", &e), Some(100));
        assert_eq!(score("calculator", &e), Some(90));
        assert_eq!(score("calc", &e), Some(70));
        assert_eq!(score("math", &e), Some(85));
        assert_eq!(score("dora", &e), None);
        assert_eq!(other_language("calculator"), Some("calculadora"));
    }

    #[test]
    fn windows_match_by_title_or_class() {
        let w = Window {
            id: 1,
            pid: 2,
            class: "org.gnome.texteditor".into(),
            title: "Notas - Editor de texto".into(),
            rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            focused: true,
            layer: 0,
        };
        assert_eq!(window_score("texteditor", &w), Some(90));
        assert_eq!(window_score("editor de texto", &w), Some(80));
        assert_eq!(window_score("notas", &w), Some(70));
        assert!(owns(&["org.gnome.texteditor".to_string()], &w));
        assert!(owns(&["texteditor".to_string()], &w));
        assert!(!owns(&["gedit".to_string()], &w));
    }
}
