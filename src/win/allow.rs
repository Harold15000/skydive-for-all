//! The allow list for `only_new_windows` on Windows: who owns each visible window. What part is visible and what it
//! is compared against lives in `core::allow`.
//!
//! Valid: The app itself; a program from `allowed_apps` that started after the app (a browser, only with the tests
//! profile); Explorer if all its tabs are in the test folder; the desktop without icons; a menu, toast, or dialog
//! from the same thread as a valid window; and a layer from `ignored_overlays` while it passes clicks through.
//! Everything else is invalid: blocked items, pre-existing items (the user's browser, the taskbar, Start, search,
//! toasts, desktop widgets), and items that cannot be identified.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Shell::{IShellFolderViewDual, IShellWindows, IWebBrowserApp, ShellWindows};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindowVisible, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Interface, w};

use super::winlist;
use crate::core::allow::{self, Kind, NewWindows, Shown};
use crate::core::geometry::Rect;
use crate::core::os::Os;
use crate::core::safety::{Pid, is_blocked_app};

/// Browsers: valid only with the tests profile (`--user-data-dir`), never with the default one.
const BROWSERS: [&str; 5] = ["msedge", "chrome", "brave", "vivaldi", "opera"];
/// The desktop: the wallpaper and, inside it, the icon view.
const DESKTOP_CLASSES: [&str; 2] = ["Progman", "WorkerW"];
/// A folder window in Explorer.
const FOLDER_CLASS: &str = "CabinetWClass";
const LVM_GETITEMCOUNT: u32 = 0x1004;
/// How long Explorer may take to respond (its tabs, desktop icons). If it does not respond, it is invalid.
const SHELL_TIMEOUT_MS: u32 = 1500;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, class: u32, info: *mut c_void, len: u32, returned: *mut u32) -> i32;
}

/// ProcessCommandLineInformation: the command line of another process, with read-only access.
const PROCESS_COMMAND_LINE: u32 = 60;

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle comes from OpenProcess and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(pid: Pid) -> Option<Process> {
    // SAFETY: read-only access; the handle is for `Process`.
    (pid != 0).then(|| unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok().map(Process))?
}

/// When a process started, in ms since 1970.
fn started_ms(pid: Pid) -> Option<f64> {
    let p = open(pid)?;
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: four valid FILETIME outputs.
    unsafe { GetProcessTimes(p.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    // From 100 ns intervals since 1601 to ms since 1970.
    Some((ticks.checked_sub(116_444_736_000_000_000)? / 10_000) as f64)
}

/// The command line of another process.
fn command_line(pid: Pid) -> Option<String> {
    let p = open(pid)?;
    let mut needed = 0u32;
    // SAFETY: the first call only asks for the size (null buffer of length 0).
    unsafe { NtQueryInformationProcess(p.0, PROCESS_COMMAND_LINE, std::ptr::null_mut(), 0, &mut needed) };
    if !(16..=1 << 20).contains(&needed) {
        return None;
    }
    // Aligned to 8: starts with a UNICODE_STRING (length in bytes, maximum, padding, and pointer to the text, which
    // follows in the same buffer).
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: the buffer has at least `needed` bytes and lives for the duration of the call.
    let status =
        unsafe { NtQueryInformationProcess(p.0, PROCESS_COMMAND_LINE, buf.as_mut_ptr().cast(), needed, &mut needed) };
    if status != 0 {
        return None;
    }
    let bytes = (buf[0] & 0xffff) as usize;
    let text = buf[1] as *const u16;
    let start = buf.as_ptr() as usize;
    let end = start + buf.len() * 8;
    // The text must fit inside the buffer; otherwise, it is not read.
    if text.is_null() || (text as usize) < start || (text as usize) + bytes > end {
        return None;
    }
    // SAFETY: verified above that [text, text + bytes) is within `buf`, which is still alive.
    let units = unsafe { std::slice::from_raw_parts(text, bytes / 2) };
    Some(String::from_utf16_lossy(units))
}

/// The desktop is valid if it does not show icons; with icons, their file names would appear.
fn desktop_kind(h: HWND) -> Kind {
    // SAFETY: searches for child windows by class; a missing one returns an error.
    let Ok(view) = (unsafe { FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), None) }) else { return Kind::Furniture };
    let Ok(icons) = (unsafe { FindWindowExW(Some(view), None, w!("SysListView32"), None) }) else {
        return Kind::Furniture;
    };
    // SAFETY: reading from a window handle.
    if !unsafe { IsWindowVisible(icons) }.as_bool() {
        return Kind::Furniture;
    }
    let mut count = 0usize;
    // SAFETY: a message with no pointers to another window; if Explorer does not respond in time, it is dropped.
    let answered = unsafe {
        SendMessageTimeoutW(icons, LVM_GETITEMCOUNT, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, SHELL_TIMEOUT_MS, Some(&mut count))
    };
    match (answered.0 != 0, count) {
        (true, 0) => Kind::Furniture,
        (true, _) => Kind::Foreign("explorer (desktop with icons)".into()),
        (false, _) => Kind::Foreign("explorer (the desktop does not answer)".into()),
    }
}

/// Open Explorer tabs: the window of each and its address. In a separate thread, with a timeout: if Explorer does not
/// respond, there is no list (and the folder is not valid).
fn folder_tabs() -> Option<Vec<(u64, String)>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        super::ensure_com();
        let tabs = (|| -> windows::core::Result<Vec<(u64, String)>> {
            // SAFETY: COM is already running on this thread; everything requested is released when leaving the scope.
            unsafe {
                let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
                let mut out = Vec::new();
                for i in 0..shell.Count()? {
                    let Ok(item) = shell.Item(&int_variant(i)) else { continue };
                    let Ok(browser) = item.cast::<IWebBrowserApp>() else { continue };
                    let window = browser.HWND().map(|h| h.0 as u64).unwrap_or(0);
                    let url = browser.LocationURL().map(|u| u.to_string()).unwrap_or_default();
                    out.push((window, url));
                }
                Ok(out)
            }
        })();
        let _ = tx.send(tabs.ok());
    });
    rx.recv_timeout(Duration::from_millis(u64::from(SHELL_TIMEOUT_MS))).ok().flatten()
}

/// The maximum number of items inspected from a tab's list: the test folder has only a few items.
const MAX_LISTED: i32 = 200;

/// What tabs without the window address of `window` list (a finished search; also Start or This PC): the paths of
/// what each shows. `None` if one could not be read or listed more than `MAX_LISTED` items.
fn listed_items(window: u64) -> Option<Vec<Vec<String>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        super::ensure_com();
        let listed = (|| -> windows::core::Result<Option<Vec<Vec<String>>>> {
            // SAFETY: COM is already running on this thread; everything requested is released when leaving the scope.
            unsafe {
                let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
                let mut out = Vec::new();
                for i in 0..shell.Count()? {
                    let Ok(item) = shell.Item(&int_variant(i)) else { continue };
                    let Ok(browser) = item.cast::<IWebBrowserApp>() else { continue };
                    if browser.HWND().map(|h| h.0 as u64).unwrap_or(0) != window {
                        continue;
                    }
                    let url = browser.LocationURL().map(|u| u.to_string()).unwrap_or_default();
                    if allow::explorer_location_paths(&url).is_some() {
                        continue;
                    }
                    let view: IShellFolderViewDual = browser.Document()?.cast()?;
                    let items = view.Folder()?.Items()?;
                    let count = items.Count()?;
                    if count > MAX_LISTED {
                        return Ok(None);
                    }
                    let mut paths = Vec::new();
                    for j in 0..count {
                        paths.push(items.Item(&int_variant(j))?.Path()?.to_string());
                    }
                    out.push(paths);
                }
                Ok(Some(out))
            }
        })();
        let _ = tx.send(listed.ok().flatten());
    });
    rx.recv_timeout(Duration::from_millis(u64::from(SHELL_TIMEOUT_MS))).ok().flatten()
}

/// A number as VARIANT, to request item `i` of a COM collection.
pub(super) fn int_variant(i: i32) -> VARIANT {
    let mut index = VARIANT::default();
    // SAFETY: writing the type and value of a newly created VARIANT, which had nothing to release.
    unsafe {
        let inner = &mut *index.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = i;
    }
    index
}

/// An Explorer folder is valid if all tabs in its window are in the test folder.
fn folder_kind(h: HWND, gate: &NewWindows, tabs: &mut Option<Option<Vec<(u64, String)>>>) -> Kind {
    let Some(folder) = gate.folder.as_ref().map(|f| f.to_string_lossy().into_owned()) else {
        return Kind::Foreign("explorer (a folder, without test_folder)".into());
    };
    let Some(all) = tabs.get_or_insert_with(folder_tabs) else {
        return Kind::Foreign("explorer (could not read the folder)".into());
    };
    let mine = |all: &[(u64, String)]| -> Vec<String> {
        all.iter().filter(|(window, _)| *window == winlist::raw(h)).map(|(_, url)| url.clone()).collect()
    };
    let mut urls = mine(all);
    // While refreshing (after deleting something) or navigating, a window may not appear in the list or may lack an
    // address for a moment: another look.
    if urls.is_empty() || urls.iter().any(|u| allow::explorer_location_paths(u).is_none()) {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if let Some(again) = folder_tabs() {
            urls = mine(&again);
            *tabs = Some(Some(again));
        }
    }
    let inside = |url: &String| {
        allow::explorer_location_paths(url).is_some_and(|paths| paths.iter().all(|p| allow::is_inside(p, &folder)))
    };
    if !urls.is_empty() && urls.iter().all(inside) {
        return Kind::Allowed;
    }
    // A finished search has no address (arch-buscar), like Start or This PC. Then only what is listed counts, if
    // anything is listed and it is all inside: things outside, or a search that found nothing, do not reveal where it
    // is.
    let mut listed_why = String::new();
    if !urls.is_empty() && urls.iter().all(|u| inside(u) || allow::explorer_location_paths(u).is_none()) {
        let listed = listed_items(winlist::raw(h));
        let all_inside = listed.as_ref().is_some_and(|tabs| {
            !tabs.is_empty() && tabs.iter().all(|items| allow::listed_inside(Some(items), &folder))
        });
        if all_inside {
            return Kind::Allowed;
        }
        listed_why = format!("; {}", allow::describe_listed(listed.as_deref(), &folder));
    }
    // What it was, without saying where: the path of an outside folder could be the user's.
    Kind::Foreign(format!(
        "explorer outside test_folder ({}{listed_why})",
        allow::describe_tabs(&urls, &folder)
    ))
}

/// What is known about a window's process, once per look.
struct Seen {
    name: String,
    started: Option<f64>,
    profile_ok: Option<bool>,
}

fn program_kind(pid: Pid, class: &str, gate: &NewWindows, seen: &mut HashMap<Pid, Seen>) -> Kind {
    let s = seen.entry(pid).or_insert_with(|| Seen {
        name: winlist::process_name(pid).unwrap_or_else(|| "?".into()),
        started: None,
        profile_ok: None,
    });
    let name = s.name.clone();
    if is_blocked_app(Os::Windows, Some(&name)) {
        return Kind::Foreign(format!("{name} (blocked)"));
    }
    if !gate.apps.contains(&name) {
        return Kind::Foreign(format!("{name} ({class})"));
    }
    if s.started.is_none() {
        s.started = started_ms(pid);
    }
    if !s.started.is_some_and(|t| t >= gate.since_ms) {
        return Kind::Foreign(format!("{name} ({class}), older than the app"));
    }
    if BROWSERS.contains(&name.as_str()) {
        let ok = *s.profile_ok.get_or_insert_with(|| {
            let profile = gate.browser_profile.as_ref().map(|p| allow::win_path_key(&p.to_string_lossy()));
            let used = command_line(pid).and_then(|c| allow::user_data_dir(&c)).map(|d| allow::win_path_key(&d));
            profile.is_some() && profile == used
        });
        if !ok {
            return Kind::Foreign(format!("{name} with another profile"));
        }
    }
    Kind::Allowed
}

/// Ok if everything seen in `display` is from the tests.
pub fn check(own: Pid, display: Rect, gate: &NewWindows) -> Result<(), String> {
    let mut seen: HashMap<Pid, Seen> = HashMap::new();
    let mut tabs: Option<Option<Vec<(u64, String)>>> = None;
    let mut shown = Vec::new();
    for (h, r) in winlist::on_screen_all() {
        let class = winlist::class_name(h);
        let mut pid = 0u32;
        // SAFETY: reads on a window handle; one that no longer exists returns 0.
        let mut thread = unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        // A Store app: the one inside the frame, with its own thread.
        let (app, core) = winlist::owner_of(h);
        if core != h {
            // SAFETY: as above.
            thread = unsafe { GetWindowThreadProcessId(core, None) };
        }
        // SAFETY: style reads.
        let (style, ex) = unsafe { (GetWindowLongPtrW(h, GWL_STYLE) as u32, GetWindowLongPtrW(h, GWL_EXSTYLE) as u32) };
        // SAFETY: a window without an owner returns an error.
        let owned = unsafe { GetWindow(h, GW_OWNER) }.is_ok_and(|o| !o.is_invalid());
        let see_through = ex & WS_EX_LAYERED.0 != 0 && ex & WS_EX_TRANSPARENT.0 != 0;
        let kind = if app == own {
            Kind::Allowed
        } else if see_through && gate.overlays.contains(&class) {
            // A layer of `ignored_overlays`: neither counted, nor covering, nor endorsing anything.
            Kind::Furniture
        } else if DESKTOP_CLASSES.contains(&class.as_str()) && winlist::process_name(pid).as_deref() == Some("explorer") {
            desktop_kind(h)
        } else if class == FOLDER_CLASS && winlist::process_name(pid).as_deref() == Some("explorer") {
            folder_kind(h, gate, &mut tabs)
        } else {
            program_kind(app, &class, gate, &mut seen)
        };
        shown.push(Shown {
            thread,
            bounds: Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64),
            opaque: ex & WS_EX_LAYERED.0 == 0,
            popup: style & WS_POPUP.0 != 0 || owned,
            kind,
        });
    }
    allow::check(display, &shown)
}
