//! The allowlist for `only_new_windows`: on a shared PC, a capture only goes to the model if everything visible in it
//! belongs to the tests. This is what does not depend on the OS: which part of each window is visible, front to back,
//! and how paths and command lines are compared. The desktop of each OS says who owns each window (on Windows,
//! `win::allow`).

use std::collections::HashSet;
use std::path::PathBuf;

use super::geometry::Rect;

/// What is allowed to be shown, read from the configuration at app startup.
#[derive(Clone, Debug, PartialEq)]
pub struct NewWindows {
    /// The wall-clock time (ms since 1970) when the app started: anything that started before is not part of the
    /// tests.
    pub since_ms: f64,
    /// Programs whose windows are valid if they started later: executable name, lowercase and without «.exe».
    pub apps: Vec<String>,
    /// The test folder: the Explorer is valid if it shows this folder or something inside it.
    pub folder: Option<PathBuf>,
    /// The browser profile of the tests: a browser is only valid if it was opened with this `--user-data-dir`.
    pub browser_profile: Option<PathBuf>,
    /// Classes of transparent layers from other programs that do not count, only while they let clicks pass through:
    /// the cursor of another agent, which shows nothing of anyone. One by one, by their exact name.
    pub overlays: Vec<String>,
    /// Linux only: the file that is only visible inside the sandbox (`bwrap`) where the tests opens its apps. With
    /// it, a window is only valid if its process can see it; if the app can also see it, it is not valid (the sandbox
    /// does not isolate).
    pub sandbox_marker: Option<PathBuf>,
}

/// Who owns a window.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// From the tests: The app, an allowed program that started later, the Explorer in the test folder.
    Allowed,
    /// The empty desktop (no icons): valid, but it does not vouch for what comes from its thread.
    Furniture,
    /// Anything else, with the reason: program and window class, never the title.
    Foreign(String),
}

/// A window on screen, front to back.
#[derive(Clone, Debug)]
pub struct Shown {
    /// The thread that created it: a menu or a dialog from the same thread as an allowed window belongs to that
    /// window.
    pub thread: u32,
    pub bounds: Rect,
    /// Covers what is behind it. A translucent one does not: what is behind can be seen through it.
    pub opaque: bool,
    /// A menu, a notification, or a dialog with an owner: the only thing a permitted window from its thread can vouch
    /// for.
    pub popup: bool,
    pub kind: Kind,
}

/// The cell side in which the screen is divided (px): from a window, you see what covers the center of a cell that
/// nothing in front covered. A strip thinner than half a cell (the hidden taskbar, 2 px) does not count.
const CELL: f64 = 16.0;

/// Ok if everything visible is from the tests; otherwise, what is not (up to three, no repeats).
pub fn check(display: Rect, shown: &[Shown]) -> Result<(), String> {
    if display.w <= 0.0 || display.h <= 0.0 {
        return Err("unknown screen".into());
    }
    let cols = (display.w / CELL).ceil() as usize;
    let rows = (display.h / CELL).ceil() as usize;
    let mut covered = vec![false; cols * rows];
    let vouching: HashSet<u32> =
        shown.iter().filter(|s| s.kind == Kind::Allowed && s.thread != 0).map(|s| s.thread).collect();
    let mut foreign: Vec<&str> = Vec::new();
    for s in shown {
        let (c0, c1) = span(s.bounds.x - display.x, s.bounds.w, cols);
        let (r0, r1) = span(s.bounds.y - display.y, s.bounds.h, rows);
        let mut seen = false;
        for r in r0..r1 {
            for c in c0..c1 {
                let i = r * cols + c;
                if !covered[i] {
                    seen = true;
                    if s.opaque {
                        covered[i] = true;
                    }
                }
            }
        }
        if !seen {
            continue;
        }
        if let Kind::Foreign(why) = &s.kind {
            let vouched = s.popup && vouching.contains(&s.thread);
            if !vouched && !foreign.contains(&why.as_str()) {
                foreign.push(why);
            }
        }
    }
    if foreign.is_empty() { Ok(()) } else { Err(foreign.iter().take(3).copied().collect::<Vec<_>>().join("; ")) }
}

/// The cells whose center falls in [start, start + len), as (first, next after the last), within 0..n.
fn span(start: f64, len: f64, n: usize) -> (usize, usize) {
    let first = ((start - CELL / 2.0) / CELL).ceil().max(0.0) as usize;
    let end = ((start + len - CELL / 2.0) / CELL).ceil().max(0.0) as usize;
    let (first, end) = (first.min(n), end.min(n));
    (first, end.max(first))
}

/// A Windows path for comparison: backslashes, without the «\\?\» prefix, without «.» or «..», in lowercase and
/// without a trailing slash. It does not look at the disk: «..» is resolved in the text.
pub fn win_path_key(path: &str) -> String {
    let path = path.replace('/', "\\");
    let path = path.strip_prefix("\\\\?\\").unwrap_or(&path);
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('\\') {
        match part {
            "" | "." if !parts.is_empty() => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            p => parts.push(p),
        }
    }
    parts.join("\\").to_lowercase()
}

/// The disk path of a `file:///C:/…` address from Explorer; None if it is something else (Home, This PC, the
/// network).
pub fn file_url_path(url: &str) -> Option<String> {
    let path = percent_decoded(url.strip_prefix("file:///")?)?.replace('/', "\\");
    is_drive_path(&path).then_some(path)
}

/// The folders shown by an Explorer tab, by its address: the folder of `file:///…`, or in a search (`search-ms:…`)
/// each folder where it searches (`crumb=location:…`). None if unknown (empty, `shell:…`, something else).
pub fn explorer_location_paths(url: &str) -> Option<Vec<String>> {
    if url.starts_with("file:///") {
        return file_url_path(url).map(|p| vec![p]);
    }
    let query = url.strip_prefix("search-ms:")?;
    let mut paths = Vec::new();
    for part in query.split('&') {
        let Some(value) = part.strip_prefix("crumb=") else { continue };
        let value = percent_decoded(value)?;
        if let Some(path) = value.strip_prefix("location:") {
            // A location that is not a disk folder (a library, «This PC») cannot be checked.
            let path = percent_decoded(path)?;
            if !is_drive_path(&path) {
                return None;
            }
            paths.push(path);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

/// What comes before the colon in an address («file», «search-ms», «shell»), to say what it was without saying where;
/// «no address» if there is none.
pub fn url_scheme(url: &str) -> String {
    match url.split_once(':') {
        Some((scheme, _)) if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => {
            scheme.to_ascii_lowercase()
        }
        _ if url.trim().is_empty() => "no address".into(),
        _ => "other".into(),
    }
}

/// For the reason of a cut: what each tab of an Explorer window shows, without saying where. «inside» or «another
/// folder» for a disk one; for the others, what type of address they have.
pub fn describe_tabs(urls: &[String], folder: &str) -> String {
    if urls.is_empty() {
        return "a window that Explorer does not list".into();
    }
    let each: Vec<String> = urls
        .iter()
        .map(|url| match explorer_location_paths(url) {
            Some(paths) if paths.iter().all(|p| is_inside(p, folder)) => "inside".into(),
            Some(_) => "another folder".into(),
            None => url_scheme(url),
        })
        .collect();
    each.join(", ")
}

/// What an Explorer tab without an address lists (a finished search; also Home or This PC): valid if it lists
/// something and everything is in the test folder. `None`: could not be read, or it was too much.
pub fn listed_inside(items: Option<&[String]>, folder: &str) -> bool {
    items.is_some_and(|items| !items.is_empty() && items.iter().all(|p| is_inside(p, folder)))
}

/// Why what the tabs without an address list was not valid, without saying what: one per tab.
pub fn describe_listed(tabs: Option<&[Vec<String>]>, folder: &str) -> String {
    let Some(tabs) = tabs else { return "could not read what it lists".into() };
    if tabs.is_empty() {
        return "tab not found".into();
    }
    let each: Vec<&str> = tabs
        .iter()
        .map(|items| {
            if items.is_empty() {
                "it lists nothing"
            } else if listed_inside(Some(items), folder) {
                "it lists what is inside"
            } else {
                "it lists things from outside"
            }
        })
        .collect();
    each.join(", ")
}

fn is_drive_path(path: &str) -> bool {
    let drive = path.as_bytes();
    drive.len() >= 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':'
}

/// `%xx` to bytes, and the result as UTF-8. A truncated escape or one with non-hex letters is not guessed.
fn percent_decoded(text: &str) -> Option<String> {
    let raw = text.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let hex = std::str::from_utf8(raw.get(i + 1..i + 3)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).ok()
}

/// If `path` is `folder` or something inside it.
pub fn is_inside(path: &str, folder: &str) -> bool {
    let (path, folder) = (win_path_key(path), win_path_key(folder));
    !folder.is_empty() && (path == folder || path.starts_with(&format!("{folder}\\")))
}

/// The `--user-data-dir` folder in a Chromium browser's command line, unquoted.
pub fn user_data_dir(cmdline: &str) -> Option<String> {
    const FLAG: &str = "--user-data-dir=";
    let at = cmdline.find(FLAG)?;
    let rest = &cmdline[at + FLAG.len()..];
    let quoted_whole = cmdline[..at].ends_with('"');
    let value = if let Some(inner) = rest.strip_prefix('"') {
        inner.split('"').next()
    } else if quoted_whole {
        rest.split('"').next()
    } else {
        rest.split(char::is_whitespace).next()
    }?;
    (!value.is_empty()).then(|| value.to_string())
}

/// On Linux and macOS: a browser's profile folder, by its arguments: `--user-data-dir` (Chromium and derivatives) or
/// `--profile` (Epiphany), with `=` or in the next argument.
pub fn browser_profile(args: &[String]) -> Option<String> {
    for (i, a) in args.iter().enumerate() {
        for flag in ["--user-data-dir", "--profile"] {
            if let Some(v) = a.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
                return (!v.is_empty()).then(|| v.to_string());
            }
            if a == flag {
                return args.get(i + 1).filter(|v| !v.is_empty() && !v.starts_with('-')).cloned();
            }
        }
    }
    // Chrome (and derivatives) changes the process title on Linux, including the main one: its arguments become a
    // single string, space-separated (verified on Omarchy). A path with spaces is not recognized.
    if let [whole] = args
        && whole.contains(" -")
    {
        let words: Vec<String> = whole.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
        return browser_profile(&words);
    }
    None
}

/// A Linux or Mac path to compare it: without `.` or `..` (the profile in the settings is relative to the data
/// folder, which leaves `…/data/skydive-for-all/../../profile`) and without extra slashes. It does not look at the
/// disk.
pub fn unix_path_key(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    if path.starts_with('/') { format!("/{joined}") } else { joined }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 3840.0, 2160.0);

    #[test]
    fn unix_profiles_are_read_from_the_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(browser_profile(&a(&["chromium", "--user-data-dir=/b/edge", "about:blank"])).as_deref(), Some("/b/edge"));
        assert_eq!(browser_profile(&a(&["epiphany", "--profile", "/b/ep", "http://x"])).as_deref(), Some("/b/ep"));
        assert_eq!(browser_profile(&a(&["epiphany", "http://x"])), None);
        // This is how Chrome appears in /proc/PID/cmdline: a single argument.
        let titled = "/opt/google/chrome/chrome --user-data-dir=/b/perfil --remote-debugging-port=9333 about:blank";
        assert_eq!(browser_profile(&a(&[titled])).as_deref(), Some("/b/perfil"));
        assert_eq!(browser_profile(&a(&["/opt/google/chrome/chrome --type=renderer --lang=es"])), None);
        assert_eq!(browser_profile(&a(&["/b/una carpeta/app"])), None);
        assert_eq!(browser_profile(&a(&["chromium", "--profile-directory=Default"])), None);
        assert_eq!(unix_path_key("/a/b/../c/./d/"), "/a/c/d");
        assert_eq!(unix_path_key("/"), "/");
        assert_eq!(unix_path_key("a//b/.."), "a");
    }

    fn win(thread: u32, x: f64, y: f64, w: f64, h: f64, kind: Kind) -> Shown {
        Shown { thread, bounds: Rect::new(x, y, w, h), opaque: true, popup: false, kind }
    }

    fn foreign(why: &str) -> Kind {
        Kind::Foreign(why.to_string())
    }

    #[test]
    fn what_is_hidden_behind_the_battery_does_not_count() {
        let desktop = win(1, 0.0, 0.0, 3840.0, 2160.0, Kind::Furniture);
        // The Edge tests, full screen with a GlazeWM gap; behind it, another window.
        let edge = win(2, 8.0, 8.0, 3824.0, 2144.0, Kind::Allowed);
        let behind = win(3, 100.0, 100.0, 800.0, 600.0, foreign("chrome (Chrome_WidgetWin_1)"));
        assert_eq!(check(SCREEN, &[edge.clone(), behind.clone(), desktop.clone()]), Ok(()));
        // An empty desktop alone, too.
        assert_eq!(check(SCREEN, std::slice::from_ref(&desktop)), Ok(()));
        // Another window in front, even if partial, no.
        let corner = win(3, 3700.0, 2000.0, 400.0, 400.0, foreign("chrome (Chrome_WidgetWin_1)"));
        assert_eq!(check(SCREEN, &[corner, edge.clone(), desktop.clone()]), Err("chrome (Chrome_WidgetWin_1)".into()));
        // Nor behind a transparent window.
        let see_through = Shown { opaque: false, ..edge.clone() };
        assert_eq!(check(SCREEN, &[see_through, behind, desktop]), Err("chrome (Chrome_WidgetWin_1)".into()));
    }

    #[test]
    fn an_ignored_layer_neither_counts_nor_hides() {
        // Another agent's cursor (`ignored_overlays`): a transparent layer in front of everything, full screen.
        let layer = Shown { opaque: false, ..win(8, 0.0, 0.0, 3840.0, 2160.0, Kind::Furniture) };
        let edge = win(2, 8.0, 8.0, 3824.0, 2144.0, Kind::Allowed);
        let desktop = win(1, 0.0, 0.0, 3840.0, 2160.0, Kind::Furniture);
        assert_eq!(check(SCREEN, &[layer.clone(), edge, desktop.clone()]), Ok(()));
        // Another window behind it remains visible and clips.
        let behind = win(3, 100.0, 100.0, 800.0, 600.0, foreign("rainmeter (blocked)"));
        assert_eq!(check(SCREEN, &[layer.clone(), behind, desktop]), Err("rainmeter (blocked)".into()));
        // Nor does it validate a menu from its thread.
        let menu = Shown { popup: true, ..win(8, 500.0, 500.0, 300.0, 400.0, foreign("cua-driver (#32768)")) };
        assert_eq!(check(SCREEN, &[menu, layer]), Err("cua-driver (#32768)".into()));
    }

    #[test]
    fn a_hidden_taskbar_is_a_strip_too_thin_to_read() {
        let edge = win(2, 0.0, 0.0, 3840.0, 2158.0, Kind::Allowed);
        // Hidden, it shows 2 px (and the rest falls off-screen); visible, 72 px.
        let hidden = win(4, 0.0, 2158.0, 3840.0, 72.0, foreign("explorer (Shell_TrayWnd)"));
        let shown = win(4, 0.0, 2088.0, 3840.0, 72.0, foreign("explorer (Shell_TrayWnd)"));
        assert_eq!(check(SCREEN, &[hidden, edge.clone()]), Ok(()));
        assert_eq!(check(SCREEN, &[shown, edge.clone()]), Err("explorer (Shell_TrayWnd)".into()));
        // What falls entirely outside the captured screen (another monitor) is not visible.
        let elsewhere = win(5, -2560.0, 0.0, 2560.0, 1440.0, foreign("chrome (Chrome_WidgetWin_1)"));
        assert_eq!(check(SCREEN, &[elsewhere, edge]), Ok(()));
    }

    #[test]
    fn a_menu_counts_as_its_window_only_on_the_same_thread() {
        let folder = win(7, 0.0, 0.0, 3840.0, 2160.0, Kind::Allowed);
        let menu = |thread| Shown { popup: true, ..win(thread, 500.0, 500.0, 300.0, 400.0, foreign("explorer (#32768)")) };
        assert_eq!(check(SCREEN, &[menu(7), folder.clone()]), Ok(()));
        assert_eq!(check(SCREEN, &[menu(9), folder.clone()]), Err("explorer (#32768)".into()));
        // The desktop does not endorse anything; and a main window from another does not pass through shared thread.
        let desktop = win(1, 0.0, 0.0, 3840.0, 2160.0, Kind::Furniture);
        assert_eq!(check(SCREEN, &[menu(1), desktop]), Err("explorer (#32768)".into()));
        let other = win(7, 0.0, 0.0, 600.0, 400.0, foreign("explorer outside test_folder"));
        assert_eq!(check(SCREEN, &[other, folder]), Err("explorer outside test_folder".into()));
    }

    #[test]
    fn it_says_up_to_three_reasons_once() {
        let a = win(1, 0.0, 0.0, 100.0, 100.0, foreign("a"));
        let b = win(2, 200.0, 0.0, 100.0, 100.0, foreign("b"));
        let a2 = win(3, 400.0, 0.0, 100.0, 100.0, foreign("a"));
        let c = win(4, 600.0, 0.0, 100.0, 100.0, foreign("c"));
        let d = win(5, 800.0, 0.0, 100.0, 100.0, foreign("d"));
        assert_eq!(check(SCREEN, &[a, b, a2, c, d]), Err("a; b; c".into()));
        assert!(check(Rect::new(0.0, 0.0, 0.0, 0.0), &[]).is_err(), "without a screen nothing is taken as good");
    }

    #[test]
    fn paths_are_compared_as_windows_does() {
        let folder = r"D:\u\Temp\lab\app\data\..\..\Files";
        assert_eq!(win_path_key(folder), r"d:\u\temp\lab\files");
        assert!(is_inside(r"D:\U\Temp\lab\Files", folder));
        assert!(is_inside(r"d:\u\temp\lab\files\Fotos\2024\", folder));
        assert!(!is_inside(r"D:\u\Temp\lab", folder));
        assert!(!is_inside(r"D:\u\Temp\lab\Files2", folder));
        assert!(!is_inside(r"D:\u\Temp\lab\Files\..\edge", folder));
        assert!(!is_inside(r"D:\u\Documents", ""));
        assert_eq!(win_path_key(r"\\?\C:\x\.\y\"), r"c:\x\y");
        assert_eq!(win_path_key(r"C:\..\..\x"), r"c:\x", "it does not leave the drive");
    }

    #[test]
    fn explorer_addresses_become_paths() {
        let url = "file:///D:/u/Temp/lab/Files/Fotos%20viejas/a%C3%B1o";
        assert_eq!(
            file_url_path(url).as_deref(),
            Some(r"D:\u\Temp\lab\Files\Fotos viejas\año")
        );
        assert_eq!(file_url_path(""), None, "Home has no address on the disk");
        assert_eq!(file_url_path("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), None);
        assert_eq!(file_url_path("file://servidor/compartida/x"), None);
        assert_eq!(file_url_path("file:///C:/x%2"), None, "a broken escape is not guessed");
        assert_eq!(file_url_path("file:///C:/x%zz"), None);
    }

    #[test]
    fn a_search_in_the_folder_is_inside_it() {
        // The model searched in the Explorer box, and the tab became a search.
        let files = r"D:\u\Temp\lab\Files";
        let search = "search-ms:displayname=Resultados%20de%20la%20b%C3%BAsqueda%20en%20Files&crumb=System.Generic.String%3Acontrato&crumb=location:D%3A%5Cu%5CTemp%5Clab%5CFiles";
        let paths = explorer_location_paths(search).expect("a search with a folder");
        assert_eq!(paths, [files]);
        assert!(paths.iter().all(|p| is_inside(p, files)));
        // The disk folder, as before.
        let folder = "file:///D:/u/Temp/lab/Files/Informes";
        assert!(explorer_location_paths(folder).unwrap().iter().all(|p| is_inside(p, files)));
        // In the whole machine or in a library, the location is unknown: it does not count.
        let everywhere = "search-ms:displayname=x&crumb=System.Generic.String%3Acontrato&crumb=location:shell%3A%3A%3A%7B20D04FE0-3AEA-1069-A2D8-08002B30309D%7D";
        assert_eq!(explorer_location_paths(everywhere), None);
        assert_eq!(explorer_location_paths("search-ms:displayname=x&crumb=System.Generic.String%3Acontrato"), None);
        // One that searches in two places gives both, and one from outside removes it.
        let two = "search-ms:crumb=location:C%3A%5Ca&crumb=location:C%3A%5Cb";
        assert_eq!(explorer_location_paths(two).unwrap(), [r"C:\a", r"C:\b"]);
        assert_eq!(explorer_location_paths(""), None);
        assert_eq!(explorer_location_paths("shell:::{645FF040-5081-101B-9F08-00AA002F954E}"), None);
        // What it was, without saying where.
        assert_eq!(url_scheme(search), "search-ms");
        assert_eq!(url_scheme(""), "no address");
        assert_eq!(url_scheme("shell:::{645FF040-5081-101B-9F08-00AA002F954E}"), "shell");
        assert_eq!(url_scheme("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), "other");
        // The reason for a cut: what was in each tab, without the path.
        let outside = "file:///D:/u/Documents".to_string();
        let tabs = [folder.to_string(), outside, String::new(), search.to_string()];
        assert_eq!(describe_tabs(&tabs, files), "inside, another folder, no address, inside");
        assert_eq!(describe_tabs(&[], files), "a window that Explorer does not list");
        assert!(!describe_tabs(&tabs, files).contains("Documents"));
    }

    #[test]
    fn a_finished_search_is_judged_by_what_it_lists() {
        // After the search ends, the tab remains without an address. It is valid if what it lists is from inside.
        let files = r"D:\u\Temp\lab\Files";
        let found = vec![format!(r"{files}\contrato.txt"), format!(r"{files}\Informes\contrato-2.txt")];
        assert!(listed_inside(Some(&found), files));
        // Start or This PC list things from outside; an empty search does not show where it searched; the unreadable,
        // neither.
        let home = vec![format!(r"{files}\contrato.txt"), r"D:\u\Documents\banco.pdf".to_string()];
        assert!(!listed_inside(Some(&home), files));
        assert!(!listed_inside(Some(&[]), files));
        assert!(!listed_inside(Some(&[r"C:\".to_string()]), files));
        assert!(!listed_inside(None, files));
        // The reason, without names or paths.
        let why = describe_listed(Some(&[found.clone(), home, vec![]]), files);
        assert_eq!(why, "it lists what is inside, it lists things from outside, it lists nothing");
        assert!(!why.contains("banco"));
        assert_eq!(describe_listed(None, files), "could not read what it lists");
        assert_eq!(describe_listed(Some(&[]), files), "tab not found");
    }

    #[test]
    fn the_browser_profile_is_read_from_its_command_line() {
        let ours = r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --user-data-dir="D:\u\b\edge" --remote-debugging-port=9333 about:blank"#;
        assert_eq!(user_data_dir(ours).as_deref(), Some(r"D:\u\b\edge"));
        let whole = r#"msedge.exe "--user-data-dir=D:\u y\b\edge" --no-first-run"#;
        assert_eq!(user_data_dir(whole).as_deref(), Some(r"D:\u y\b\edge"));
        let bare = r"msedge.exe --user-data-dir=C:\b\edge --no-first-run";
        assert_eq!(user_data_dir(bare).as_deref(), Some(r"C:\b\edge"));
        assert_eq!(user_data_dir(r#""C:\…\msedge.exe" --profile-directory=Default"#), None, "the usual profile");
        assert_eq!(user_data_dir("msedge.exe --user-data-dir= x"), None);
    }
}
