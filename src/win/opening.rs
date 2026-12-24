//! Which apps would Explorer use to open what a command opens: a double-click on a file, Enter on the selection, the
//! start of a name and a newline, or an entry in its menu («Open», «Edit», an app in «Open with»). Windows tells you
//! the app for each file (`AssocQueryString`), just as Explorer chooses it; a shortcut also says which program it
//! leads to. This prevents opening a file with a blocked app: a PDF in someone's browser, a .txt in their Notepad.
//!
//! It looks at Explorer windows, their menus, and the desktop. What cannot be read (Explorer does not respond in
//! time, an element without a name) is not blocked, like other blocks that depend on reading something.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME,
    AssocQueryStringW, FOLDERID_Desktop, FOLDERID_PublicDesktop, IShellFolderViewDual, IShellLinkW, IShellWindows,
    IWebBrowserApp, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GA_ROOT, GetAncestor, GetForegroundWindow, WindowFromPoint,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, w};

use super::{allow, ensure_com, uia, winlist};
use crate::core::desktop::{Opening, menu_entry};
use crate::core::safety::{Pid, Target};

/// The Explorer window.
const EXPLORER: &str = "CabinetWClass";
/// The desktop windows, with their icons.
const DESKTOP: [&str; 2] = ["Progman", "WorkerW"];
/// The taskbars, the main one and those on other screens.
pub const TASKBARS: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
/// The Explorer process, the desktop, and their menus.
const SHELL: &str = "explorer";
/// What is expected from Explorer via COM.
const SHELL_TIMEOUT_MS: u64 = 400;
/// The maximum number of items looked at in a folder.
const MAX_ITEMS: i32 = 2000;
/// A file in the Explorer list or on the desktop.
const ITEM_ROLES: [&str; 2] = ["ListItem", "DataItem"];
/// The file list: with the keyboard there, Enter opens the selection. In the left tree, the address bar, or the
/// search, it does not open any file; when renaming, the field is an Edit inside the file, and it does not open
/// either.
const LIST_ROLES: [&str; 3] = ["ListItem", "DataItem", "List"];
const TEXT_ROLES: [&str; 3] = ["Edit", "ComboBox", "Document"];
const MENU_ROLES: [&str; 1] = ["MenuItem"];

/// Where to open: an Explorer window or the desktop.
enum Place {
    Explorer(u64),
    Desktop,
}

fn place_of(h: HWND) -> Option<Place> {
    if h.is_invalid() {
        return None;
    }
    // SAFETY: a query on a window that may no longer exist: returns a null, which is not of any class.
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    let class = winlist::class_name(root);
    if class == EXPLORER {
        Some(Place::Explorer(winlist::raw(root)))
    } else if DESKTOP.contains(&class.as_str()) {
        Some(Place::Desktop)
    } else {
        None
    }
}

fn is_shell(pid: Pid) -> bool {
    pid != 0 && winlist::process_name(pid).as_deref() == Some(SHELL)
}

/// The window under a point is an Explorer menu: a window of its own that is not the Explorer window, the desktop, or
/// the taskbar. Inside the Explorer window there are entries with folder names (the address), which may be named like
/// an app without opening it.
fn shell_menu_at(at: POINT) -> bool {
    // SAFETY: read-only queries.
    let root = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    if root.is_invalid() || !is_shell(winlist::pid_of(root)) {
        return false;
    }
    let class = winlist::class_name(root);
    class != EXPLORER && !DESKTOP.contains(&class.as_str()) && !TASKBARS.contains(&class.as_str())
}

fn has_role(target: &Target, roles: &[&str]) -> bool {
    target.lineage.iter().any(|e| roles.contains(&e.role.as_str()))
}

/// The apps (program and name given by Windows) with which `how` would open what it opens.
pub fn apps(how: &Opening) -> Vec<String> {
    match how {
        Opening::Click(at) => {
            let pt = POINT { x: at.x.floor() as i32, y: at.y.floor() as i32 };
            if !shell_menu_at(pt) {
                return Vec::new();
            }
            match uia::item_at(*at, &MENU_ROLES) {
                Some((label, pid)) => menu_choice(&label, pid),
                None => Vec::new(),
            }
        }
        Opening::DoubleClick(at) => {
            // SAFETY: a read-only query.
            let h = unsafe { WindowFromPoint(POINT { x: at.x.floor() as i32, y: at.y.floor() as i32 }) };
            let Some(place) = place_of(h) else { return Vec::new() };
            let Some((name, _)) = uia::item_at(*at, &ITEM_ROLES) else { return Vec::new() };
            let files: Vec<PathBuf> = items(&place).into_iter().filter(|p| named(p, &name)).collect();
            names_for(&files, None)
        }
        Opening::Enter | Opening::TypeAhead(_) => {
            // SAFETY: a read-only query.
            let front = unsafe { GetForegroundWindow() };
            if front.is_invalid() || !is_shell(winlist::pid_of(front)) {
                return Vec::new();
            }
            // Select a menu item, like a click.
            if matches!(how, Opening::Enter) {
                if let Some((label, pid)) = uia::focused_item(&MENU_ROLES) {
                    return menu_choice(&label, pid);
                }
            }
            let Some(place) = place_of(front) else { return Vec::new() };
            let focus = uia::focus();
            let first = focus.lineage.first().map(|e| e.role.as_str()).unwrap_or("");
            if TEXT_ROLES.contains(&first) || !has_role(&focus, &LIST_ROLES) {
                return Vec::new();
            }
            let files = match how {
                Opening::TypeAhead(prefix) => {
                    let prefix = prefix.to_lowercase();
                    items(&place).into_iter().filter(|p| file_name(p).to_lowercase().starts_with(&prefix)).collect()
                }
                _ => selected(&place),
            };
            names_for(&files, None)
        }
    }
}

/// Select a menu item in Explorer: the apps it names and, if it is «Open» or similar, the apps for the selection.
fn menu_choice(label: &str, pid: Pid) -> Vec<String> {
    if !is_shell(pid) {
        return Vec::new();
    }
    let (verb, mut names) = menu_entry(label);
    if let Some(verb) = verb {
        // The menu belongs to the front window: the Explorer or desktop, or the first of them if the menu itself is
        // in front. SAFETY: a read-only query.
        let place = place_of(unsafe { GetForegroundWindow() })
            .or_else(|| winlist::on_screen_all().into_iter().find_map(|(h, _)| place_of(h)));
        if let Some(place) = place {
            names.extend(names_for(&selected(&place), Some(verb)));
        }
    }
    names
}

/// The apps for some files, without duplicates.
fn names_for(files: &[PathBuf], verb: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for file in files {
        for name in openers(file, verb) {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
    }
    names
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Explorer shows the name with or without the extension (shortcuts always without).
fn named(path: &Path, shown: &str) -> bool {
    let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    file_name(path).eq_ignore_ascii_case(shown) || stem.eq_ignore_ascii_case(shown)
}

/// Everything the site lists, as paths. Empty if it does not respond in time.
fn items(place: &Place) -> Vec<PathBuf> {
    match place {
        Place::Explorer(window) => explorer_items(*window, false),
        Place::Desktop => {
            let mut out = Vec::new();
            for folder in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
                let Some(dir) = known_folder(folder) else { continue };
                let Ok(entries) = std::fs::read_dir(dir) else { continue };
                out.extend(entries.flatten().take(MAX_ITEMS as usize).map(|e| e.path()));
            }
            out
        }
    }
}

/// The selection in the site. On the desktop, by the names its list shows.
fn selected(place: &Place) -> Vec<PathBuf> {
    match place {
        Place::Explorer(window) => explorer_items(*window, true),
        Place::Desktop => {
            let Some(names) = desktop_list().and_then(|list| uia::selected_names(list, MAX_ITEMS as usize)) else {
                return Vec::new();
            };
            items(place).into_iter().filter(|p| names.iter().any(|n| named(p, n))).collect()
        }
    }
}

/// The desktop icon list: inside Progman or, in older Windows versions, a WorkerW.
fn desktop_list() -> Option<HWND> {
    // SAFETY: read-only window searches by class.
    unsafe {
        let mut hosts: Vec<HWND> = FindWindowW(w!("Progman"), PCWSTR::null()).ok().into_iter().collect();
        let mut after: Option<HWND> = None;
        for _ in 0..64 {
            let Ok(worker) = FindWindowExW(None, after, w!("WorkerW"), PCWSTR::null()) else { break };
            hosts.push(worker);
            after = Some(worker);
        }
        hosts.into_iter().find_map(|host| {
            let view = FindWindowExW(Some(host), None, w!("SHELLDLL_DefView"), PCWSTR::null()).ok()?;
            FindWindowExW(Some(view), None, w!("SysListView32"), PCWSTR::null()).ok()
        })
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: Windows reserves the path and it is copied and released here.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text.map(PathBuf::from)
    }
}

/// The paths shown (or selected) by the tabs of an Explorer window. In a separate thread, with a time limit, like the
/// allow list.
fn explorer_items(window: u64, selected: bool) -> Vec<PathBuf> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        ensure_com();
        let found = (|| -> windows::core::Result<Vec<PathBuf>> {
            // SAFETY: COM is already running on this thread; everything requested is released when leaving the scope.
            unsafe {
                let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
                let mut out = Vec::new();
                for i in 0..shell.Count()? {
                    let Ok(item) = shell.Item(&allow::int_variant(i)) else { continue };
                    let Ok(browser) = item.cast::<IWebBrowserApp>() else { continue };
                    if browser.HWND().map(|h| h.0 as u64).unwrap_or(0) != window {
                        continue;
                    }
                    let Ok(view) = browser.Document().and_then(|d| d.cast::<IShellFolderViewDual>()) else { continue };
                    let list = if selected { view.SelectedItems()? } else { view.Folder()?.Items()? };
                    for j in 0..list.Count()?.min(MAX_ITEMS) {
                        if let Ok(path) = list.Item(&allow::int_variant(j)).and_then(|f| f.Path()) {
                            out.push(PathBuf::from(path.to_string()));
                        }
                    }
                }
                Ok(out)
            }
        })();
        let _ = tx.send(found.unwrap_or_default());
    });
    rx.recv_timeout(Duration::from_millis(SHELL_TIMEOUT_MS)).unwrap_or_default()
}

/// What opens a file, with the usual verb (the double-click one) or another: the program (without «.exe») and the
/// name Windows gives. A folder does not open with any app; a shortcut opens with its program, and its own name is
/// usually the app name.
fn openers(path: &Path, verb: Option<&str>) -> Vec<String> {
    if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(true) {
        return Vec::new();
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "lnk" {
        let mut names: Vec<String> = path.file_stem().map(|s| s.to_string_lossy().into_owned()).into_iter().collect();
        if let Some(target) = shortcut_target(path) {
            names.extend(program(&target.to_string_lossy()));
            names.extend(openers(&target, verb));
        }
        return names;
    }
    if ext.is_empty() {
        return Vec::new();
    }
    let ext = format!(".{ext}");
    let mut names = Vec::new();
    if let Some(exe) = assoc(&ext, ASSOCSTR_EXECUTABLE, verb) {
        names.extend(program(&exe));
    }
    names.extend(assoc(&ext, ASSOCSTR_FRIENDLYAPPNAME, verb));
    names
}

/// «C:\…\chrome.exe» → «chrome».
fn program(path: &str) -> Option<String> {
    let stem = Path::new(path).file_stem()?.to_string_lossy().into_owned();
    (!stem.is_empty()).then_some(stem)
}

/// What Windows associates with an extension, with a verb or the default one.
fn assoc(ext: &str, what: ASSOCSTR, verb: Option<&str>) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let verb = verb.map(HSTRING::from);
    let extra = verb.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    // SAFETY: an owned buffer with its size, which Windows fills and terminates; the verb lives until the end.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE | ASSOCF_INIT_IGNOREUNKNOWN,
            what,
            &HSTRING::from(ext),
            extra,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]);
    (!text.trim().is_empty()).then_some(text)
}

/// Where a shortcut points to, if it is to a file.
fn shortcut_target(path: &Path) -> Option<PathBuf> {
    ensure_com();
    // SAFETY: an owned COM object that reads the shortcut file and is released on exit.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..end]);
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_name_matches_with_or_without_extension() {
        assert!(named(Path::new(r"C:\p\factura.pdf"), "factura.pdf"));
        assert!(named(Path::new(r"C:\p\factura.pdf"), "Factura"));
        assert!(named(Path::new(r"C:\p\Google Chrome.lnk"), "Google Chrome"));
        assert!(!named(Path::new(r"C:\p\factura.pdf"), "factura.p"));
        assert_eq!(program(r"C:\Program Files\Google\Chrome\Application\chrome.exe").as_deref(), Some("chrome"));
    }
}
