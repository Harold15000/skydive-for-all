//! Opening apps: the «All apps» list of the Start menu (the folder `shell:AppsFolder`), which has the desktop apps
//! and the Store ones with their name in the language of the system. They are opened with `shell:AppsFolder\<parsing
//! name>`, as from the Start menu.

use std::collections::HashSet;
use std::sync::Mutex;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use super::{ensure_com, wide, winlist};
use crate::core::clock::now_ms;
use crate::core::desktop::{AppLaunch, SURE, likeliest};
use crate::core::safety::Pid;

/// The list is re-read at most this often (unless the requested app is missing).
const REFRESH_MS: f64 = 120_000.0;

/// Windows apps that have different names depending on the system language. The model usually asks for them in
/// English and the user says them in Spanish, and Windows can be in either (the test environment is in English).
const ALIASES: [(&str, &str); 15] = [
    ("calculator", "calculadora"),
    ("media player", "reproductor multimedia"),
    ("notepad", "bloc de notas"),
    ("settings", "configuracion"),
    ("file explorer", "explorador de archivos"),
    ("explorer", "explorador de archivos"),
    ("camera", "camara"),
    ("calendar", "calendario"),
    ("clock", "reloj"),
    ("photos", "fotos"),
    ("snipping tool", "recortes"),
    ("task manager", "administrador de tareas"),
    ("control panel", "panel de control"),
    ("command prompt", "simbolo del sistema"),
    ("weather", "el tiempo"),
];

struct Catalog {
    read_at: f64,
    apps: Vec<(String, String)>,
    /// A thread is re-reading it.
    refreshing: bool,
}

static CATALOG: Mutex<Catalog> =
    Mutex::new(Catalog { read_at: f64::NEG_INFINITY, apps: Vec::new(), refreshing: false });

fn lock() -> std::sync::MutexGuard<'static, Catalog> {
    CATALOG.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the Start menu in another thread at startup: reading takes half a second, so the first `open_app` does not
/// wait for it.
pub fn warm() {
    let _ = std::thread::Builder::new().name("start-menu".into()).spawn(|| {
        catalog(true);
    });
}

/// Lowercase and without accents or characters of no width (Edge has one in its name), for comparison.
fn plain(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'))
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

fn display(item: &IShellItem, kind: windows::Win32::UI::Shell::SIGDN) -> Option<String> {
    // SAFETY: the string is reserved by the Shell and released here.
    unsafe {
        let p = item.GetDisplayName(kind).ok()?;
        let text = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        text
    }
}

/// (visible name, analysis name) of each app in the Start menu.
fn read() -> Vec<(String, String)> {
    ensure_com();
    let mut out = Vec::new();
    // SAFETY: Shell calls with COM initialized in this thread.
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return out };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut slot: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut slot, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = slot[0].take() else { break };
            if let (Some(name), Some(parsing)) = (display(&item, SIGDN_NORMALDISPLAY), display(&item, SIGDN_PARENTRELATIVEPARSING)) {
                out.push((name, parsing));
            }
        }
    }
    out
}

/// Start menu apps. The first time, or if the request is missing (`fresh`), they are read now, with the lock held:
/// whoever arrives at the same time waits for that read instead of doing another. If they are only stale, the
/// existing ones are returned and re-read in another thread.
fn catalog(fresh: bool) -> Vec<(String, String)> {
    let mut c = lock();
    if fresh || c.apps.is_empty() {
        let apps = read();
        if !apps.is_empty() {
            c.apps = apps;
            c.read_at = now_ms();
        }
        return c.apps.clone();
    }
    if now_ms() - c.read_at > REFRESH_MS && !c.refreshing {
        c.refreshing = true;
        let spawned = std::thread::Builder::new().name("start-menu".into()).spawn(|| {
            let apps = read();
            let mut c = lock();
            c.refreshing = false;
            if !apps.is_empty() {
                c.apps = apps;
                c.read_at = now_ms();
            }
        });
        if spawned.is_err() {
            c.refreshing = false;
        }
    }
    c.apps.clone()
}

/// The executable of an analysis name that is a path («…\notepad.exe» → «notepad»).
fn exe_of(parsing: &str) -> Option<String> {
    let file = parsing.rsplit(['\\', '/']).next()?.to_lowercase();
    file.strip_suffix(".exe").map(str::to_string)
}

/// `needle` is in `haystack` as whole words («bloc de notas» in «sin titulo - bloc de notas»). The app name in the
/// other language, if it changes (already lowercase and without accents).
fn other_language(query: &str) -> Option<&'static str> {
    ALIASES.iter().find_map(|&(en, es)| {
        if query == en {
            Some(es)
        } else if query == es {
            Some(en)
        } else {
            None
        }
    })
}

fn has_words(haystack: &str, needle: &str) -> bool {
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    haystack.match_indices(needle).any(|(i, _)| edge(haystack[..i].chars().next_back()) && edge(haystack[i + needle.len()..].chars().next()))
}

/// How well `name` describes the app; None if it does not describe it.
fn score(query: &str, name: &str, parsing: &str) -> Option<u32> {
    let shown = plain(name);
    if shown == query {
        return Some(100);
    }
    if exe_of(parsing).is_some_and(|exe| exe == query) {
        return Some(90);
    }
    if shown.starts_with(query) {
        return Some(70);
    }
    if has_words(&shown, query) {
        return Some(50);
    }
    None
}

/// How well `query` describes an open window, by its title or its program; None if it does not describe it.
fn window_score(query: &str, title: &str, exe: &str) -> Option<u32> {
    let shown = plain(title);
    if shown == query {
        return Some(100);
    }
    if exe == query || exe.replace(['-', '_'], " ") == query {
        return Some(90);
    }
    // «Sin título - Bloc de notas»: The app name usually comes at the end.
    if shown.rsplit(" - ").next().is_some_and(|tail| tail == query) {
        return Some(80);
    }
    if shown.starts_with(query) {
        return Some(70);
    }
    if has_words(&shown, query) {
        return Some(50);
    }
    None
}

/// What to open, with an app in the Start menu and an open window that looks like what was asked for.
#[derive(Debug, PartialEq, Eq)]
enum Pick {
    Window,
    App,
    /// The app opens another window. If it can only have one, it is that one.
    AppOrWindow,
}

/// `is_here`: the window is on the monitor where it is wanted. `is_its`: it has the name of the app.
fn what_to_open(by_name: u32, by_window: u32, is_here: bool, is_its: bool) -> Pick {
    if by_window > by_name && (is_here || !is_its) {
        Pick::Window
    } else if !is_here && by_window >= SURE {
        Pick::AppOrWindow
    } else {
        Pick::App
    }
}

/// The prefix of `AppLaunch::launch` for an already open window: it is brought to the front instead of opening
/// another.
const WINDOW: &str = "window:";

/// The window belongs to that Start menu app: by its executable or its Store package (the title is not enough: a
/// browser tab titled «Mortgage Calculator» is not the Calculator).
fn owns(app: &AppLaunch, pid: Pid) -> bool {
    let path = winlist::image_path(pid).unwrap_or_default().to_lowercase();
    if let Some(exe) = &app.process {
        if path.rsplit('\\').next().is_some_and(|f| f.strip_suffix(".exe") == Some(exe.as_str())) {
            return true;
        }
    }
    // A Store app: «Name_IdEditor!App», installed in «…\WindowsApps\Name_Version_…_IdEditor\».
    if let Some((family, _)) = app.launch.split_once('!') {
        if let Some((package, publisher)) = family.rsplit_once('_') {
            let package = format!("\\windowsapps\\{}_", package.to_lowercase());
            return path.contains(&package) && path.contains(&format!("_{}\\", publisher.to_lowercase()));
        }
    }
    false
}

fn window_launch(name: String, h: HWND, pid: Pid) -> AppLaunch {
    let window = winlist::raw(h);
    let process = winlist::process_name(pid);
    AppLaunch { name, launch: format!("{WINDOW}{window}"), process, window: Some(window), elsewhere: None }
}

/// The app with that name. If it already has an open window, that window (it is brought to the front, like macOS
/// activating a running app); otherwise, the Start menu one. An open window not in the Start menu (a portable
/// program) also counts, by its title or its program. With `on`, which says if a window is on the monitor where it is wanted: the
/// one it has there or, if it has none, the Start menu one, that opens another or finds out that it can only have one.
pub fn find(name: &str, own: Pid, on: Option<&dyn Fn(HWND) -> bool>) -> Option<AppLaunch> {
    let query = plain(name);
    if query.is_empty() {
        return None;
    }
    let alias = other_language(&query);
    let queries: Vec<&str> = [Some(query.as_str()), alias].into_iter().flatten().collect();
    let pick = |apps: &[(String, String)]| {
        apps.iter()
            .filter_map(|(shown, parsing)| {
                let best = queries.iter().filter_map(|q| score(q, shown, parsing)).max()?;
                Some((best, std::cmp::Reverse(shown.chars().count()), shown.clone(), parsing.clone()))
            })
            .max()
            .map(|(best, _, shown, parsing)| {
                (best, AppLaunch { process: exe_of(&parsing), name: shown, launch: parsing, window: None, elsewhere: None })
            })
    };
    let installed = pick(&catalog(false)).or_else(|| pick(&catalog(true)));
    let windows = winlist::app_windows(own);
    let is_there = |h: HWND| on.is_none_or(|on| on(h));
    if let Some((_, app)) = &installed {
        let mut its = windows.iter().filter(|(_, pid, _)| owns(app, *pid));
        let first = its.next();
        if let Some((h, pid, _)) = first.into_iter().chain(its).find(|(h, ..)| is_there(*h)) {
            return Some(window_launch(app.name.clone(), *h, *pid));
        }
        if let Some((h, ..)) = first {
            return Some(AppLaunch { elsewhere: Some(winlist::raw(*h)), ..app.clone() });
        }
    }
    let best = |only_there: bool| {
        windows
            .iter()
            .filter(|(h, ..)| !only_there || is_there(*h))
            .filter_map(|(h, pid, title)| {
                let exe = winlist::process_name(*pid).unwrap_or_default();
                let best = queries.iter().filter_map(|q| window_score(q, title, &exe)).max()?;
                Some((best, (*h, *pid, title.clone())))
            })
            // From front to back: with the same note, the one that was more in front wins.
            .fold(None::<(u32, (HWND, Pid, String))>, |best, w| match &best {
                Some(b) if b.0 >= w.0 => best,
                _ => Some(w),
            })
    };
    match (installed, likeliest(best(true), on.and_then(|_| best(false)))) {
        (Some((by_name, app)), Some((by_window, (h, pid, title)))) => {
            let is_here = is_there(h);
            Some(match what_to_open(by_name, by_window, is_here, !is_here && is_of(&app, h, pid)) {
                Pick::Window => window_launch(title, h, pid),
                Pick::App => app,
                Pick::AppOrWindow => AppLaunch { elsewhere: Some(winlist::raw(h)), ..app },
            })
        }
        (Some((_, app)), None) => Some(app),
        // One that is only on another monitor is taken to this one.
        (None, Some((_, (h, pid, title)))) => Some(window_launch(title, h, pid)),
        (None, None) => None,
    }
}

pub fn launch(app: &AppLaunch) -> Result<(), String> {
    if let Some(raw) = app.launch.strip_prefix(WINDOW) {
        // If Windows does not let it come to the front, the executor sees which app is in front when checking and
        // tells the model.
        let raw: u64 = raw.parse().map_err(|_| "window without a number".to_string())?;
        winlist::activate(winlist::hwnd(raw));
        return Ok(());
    }
    ensure_com();
    let target = wide(&format!("shell:AppsFolder\\{}", app.launch));
    // SAFETY: null-terminated strings that live for the duration of the call.
    let result = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize > 32 { Ok(()) } else { Err(format!("ShellExecute: {}", result.0 as isize)) }
}

/// The windows of this app that are minimized.
pub fn minimized(app: &AppLaunch, own: Pid) -> Vec<u64> {
    let mut windows = winlist::app_windows(own);
    windows.retain(|(h, pid, _)| winlist::is_minimized(*h) && is_of(app, *h, *pid));
    windows.into_iter().map(|(h, ..)| winlist::raw(h)).collect()
}

/// The front app is this one.
pub fn is_in_front(app: &AppLaunch) -> bool {
    winlist::foreground().is_some_and(|(pid, front)| is_of(app, front, pid))
}

/// The window that this app has just opened, one that is not among the `known`, if the keyboard is not in one of those.
pub fn newcomer(app: &AppLaunch, own: Pid, known: &HashSet<u64>) -> Option<HWND> {
    let is_new = |h: HWND, pid: Pid| !known.contains(&winlist::raw(h)) && is_of(app, h, pid);
    if winlist::foreground().is_some_and(|(pid, front)| is_new(front, pid)) {
        return None;
    }
    winlist::app_windows(own).into_iter().find(|(h, pid, _)| !winlist::is_minimized(*h) && is_new(*h, *pid)).map(|(h, ..)| h)
}

/// The window is of this app: the requested one, or by its executable, its Store package, or its name in the title.
fn is_of(app: &AppLaunch, h: HWND, pid: Pid) -> bool {
    if app.launch.strip_prefix(WINDOW).and_then(|r| r.parse::<u64>().ok()) == Some(winlist::raw(h)) {
        return true;
    }
    if owns(app, pid) {
        return true;
    }
    let title = plain(&winlist::title(h));
    let name = plain(&app.name);
    !name.is_empty() && title.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_in_both_languages() {
        assert_eq!(score("calculadora", "Calculadora", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), Some(100));
        assert_eq!(score("notepad", "Bloc de notas", "C:\\Windows\\notepad.exe"), Some(90));
        assert_eq!(score("configuracion", "Configuración", "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"), Some(100));
        assert_eq!(score("chrome", "Google Chrome", "Chrome"), Some(50));
        assert_eq!(score("note", "Bloc de notas", "x"), None);
        assert_eq!(score("bloc de notas", "Bloc de notas (antiguo)", "x"), Some(70));
        // In both directions: an English Windows and someone saying «calculator».
        assert_eq!(other_language("calculadora"), Some("calculator"));
        assert_eq!(other_language("calculator"), Some("calculadora"));
        assert_eq!(other_language("explorador de archivos"), Some("file explorer"));
        assert_eq!(other_language("chrome"), None);
    }

    #[test]
    fn names_are_compared_without_what_nobody_sees() {
        // Edge writes its own like this.
        assert_eq!(plain("Nueva pestaña - Personal - Microsoft\u{200b} Edge"), "nueva pestaña - personal - microsoft edge");
    }

    #[test]
    fn a_window_on_another_monitor_stays_there_if_the_app_can_open_one() {
        // «chrome», with «YouTube - Google Chrome» open: it is chrome.exe, and the name in the Start menu only has that word.
        assert_eq!(what_to_open(50, 90, true, true), Pick::Window);
        assert_eq!(what_to_open(50, 90, false, true), Pick::AppOrWindow);
        // «discord»: it can be the only one it has.
        assert_eq!(what_to_open(100, 90, true, true), Pick::App);
        assert_eq!(what_to_open(100, 90, false, true), Pick::AppOrWindow);
        // «notes», with a notes.exe that is not in the Start menu and Sticky Notes, that is.
        assert_eq!(what_to_open(50, 90, false, false), Pick::Window);
        // «word», with «Word of the day - Google Chrome» open.
        assert_eq!(what_to_open(100, 70, false, true), Pick::App);
    }

    #[test]
    fn open_windows_match_by_title_or_program() {
        assert_eq!(window_score("freefall fixture", "Freefall Fixture", "freefall-fixture"), Some(100));
        assert_eq!(window_score("freefall fixture", "Otra", "freefall-fixture"), Some(90));
        assert_eq!(window_score("bloc de notas", "Sin título - Bloc de notas", "notepad"), Some(80));
        assert_eq!(window_score("notas", "Sin título - Bloc de notas", "notepad"), Some(50));
        assert_eq!(window_score("calc", "Calculadora", "calculatorapp"), Some(70));
        assert_eq!(window_score("dora", "Calculadora", "calculatorapp"), None);
        assert!(has_words("a - bloc de notas", "bloc de notas"));
        assert!(!has_words("blocs de notas", "bloc de notas"));
    }
}
