//! Top-level windows and processes. Based on `win/probe.rs` and `winlist.rs` from the Freefall Windows client (MIT):
//! EnumWindows front to back, visible and not hidden by DWM, and Store apps attributed to their own process via their
//! CoreWindow, never to the ApplicationFrameHost that draws them all.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsGUIThread, IsIconic, IsWindowVisible,
    SW_RESTORE, SetForegroundWindow, ShowWindow, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PWSTR};

use crate::core::geometry::Rect;
use crate::core::safety::{Pid, WindowStamp};

/// The frame in which every Store app is drawn; it belongs to ApplicationFrameHost.exe.
pub const FRAME_HOST_CLASS: &str = "ApplicationFrameWindow";
/// The Store app's own window inside that frame, belonging to its process.
pub const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";
const FRAME_HOST_IMAGE: &str = "applicationframehost.exe";
/// Pop-up menus, notifications, and shadows: on top of everything, but not the window that receives a click.
const POPUP_CLASSES: [&str; 5] = ["#32768", "tooltips_class32", "Xaml_WindowedPopupClass", "SysShadow", "DropDown"];

pub fn hwnd(raw: u64) -> HWND {
    HWND(raw as usize as *mut c_void)
}

pub fn raw(h: HWND) -> u64 {
    h.0 as usize as u64
}

pub fn pid_of(h: HWND) -> Pid {
    let mut pid = 0u32;
    // SAFETY: valid output pointer; a window that no longer exists returns 0.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: valid output buffer; a window that no longer exists returns 0 characters.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The title, only for in-memory comparison (never goes to the log).
pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: as above.
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle comes from OpenProcess and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The full path of a process's executable.
pub fn image_path(pid: Pid) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: read-only access; the handle is for `Process`.
    let p = Process(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf has len units; len returns the amount written.
    unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// The executable name without `.exe`, in lowercase: «notepad», «calculatorapp».
pub fn process_name(pid: Pid) -> Option<String> {
    let path = image_path(pid)?;
    let file = path.rsplit(['\\', '/']).next()?.to_lowercase();
    Some(file.strip_suffix(".exe").unwrap_or(&file).to_string())
}

unsafe extern "system" fn collect(h: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the &mut Vec<HWND> passed below, alive during the call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    out.push(h);
    BOOL(1)
}

/// All top-level windows, front to back.
fn all() -> Vec<HWND> {
    let mut hwnds: Vec<HWND> = Vec::new();
    // SAFETY: the function only appends to `hwnds`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut hwnds as *mut Vec<HWND> as isize)) };
    hwnds
}

/// The process of the app a window belongs to, and the window from which to read its accessibility: the CoreWindow's
/// for a Store app, the window's own for the rest. Only reattribute a frame whose class and process are truly those
/// of ApplicationFrameHost.
pub fn owner_of(h: HWND) -> (Pid, HWND) {
    let pid = pid_of(h);
    if class_name(h) != FRAME_HOST_CLASS || !image_path(pid).is_some_and(|p| p.to_lowercase().ends_with(FRAME_HOST_IMAGE)) {
        return (pid, h);
    }
    let mut children: Vec<HWND> = Vec::new();
    // SAFETY: same as `all`.
    let _ = unsafe { EnumChildWindows(Some(h), Some(collect), LPARAM(&mut children as *mut Vec<HWND> as isize)) };
    children
        .into_iter()
        .find(|c| class_name(*c) == CORE_WINDOW_CLASS && pid_of(*c) != pid)
        .map_or((pid, h), |c| (pid_of(c), c))
}

pub fn bounds(h: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: reads on a window handle; a stale one fails harmlessly.
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut RECT as *mut c_void, size_of::<RECT>() as u32)
            .is_err()
        {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}

/// Visible, not hidden by DWM (another desktop, a suspended Store app), not minimized, and has a size.
fn on_screen(h: HWND) -> Option<RECT> {
    // SAFETY: reads on a window handle.
    unsafe {
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4).is_ok() && cloaked != 0 {
            return None;
        }
    }
    let r = bounds(h);
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

/// Passes clicks through: does not count as the window under a point.
fn clicks_through(h: HWND) -> bool {
    // SAFETY: reads the style of a window.
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_LAYERED.0 != 0
}

/// All windows on screen, front to back, with their bounds; includes click-through windows, which look the same (for
/// the allow list, `win::allow`).
pub fn on_screen_all() -> Vec<(HWND, RECT)> {
    all().into_iter().filter_map(|h| on_screen(h).map(|r| (h, r))).collect()
}

/// On-screen windows, front to back, with their app process. The app's windows are marked.
pub fn stamps(own: Pid) -> Vec<WindowStamp> {
    all()
        .into_iter()
        .filter_map(|h| {
            let r = on_screen(h)?;
            if clicks_through(h) {
                return None;
            }
            let class = class_name(h);
            let (pid, _) = owner_of(h);
            let layer = if POPUP_CLASSES.contains(&class.as_str()) { 3 } else { 0 };
            Some(WindowStamp {
                id: raw(h),
                pid,
                bounds: Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64),
                is_own: pid == own,
                layer,
            })
        })
        .collect()
}

/// App windows, like Alt+Tab, front to back: visible (including minimized), not hidden by DWM, ownerless (or marked
/// as app), not tool windows, and titled. Includes the app process and title.
pub fn app_windows(own: Pid) -> Vec<(HWND, Pid, String)> {
    all()
        .into_iter()
        .filter_map(|h| {
            // SAFETY: reads on window handles; a stale one fails harmlessly.
            unsafe {
                if !IsWindowVisible(h).as_bool() {
                    return None;
                }
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
                if ex & WS_EX_TOOLWINDOW.0 != 0 {
                    return None;
                }
                let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null());
                if owned && ex & WS_EX_APPWINDOW.0 == 0 {
                    return None;
                }
                let mut cloaked = 0u32;
                if DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4).is_ok() && cloaked != 0 {
                    return None;
                }
            }
            let title = title(h);
            if title.trim().is_empty() {
                return None;
            }
            let (pid, _) = owner_of(h);
            (pid != own).then_some((h, pid, title))
        })
        .collect()
}

/// Brings a window to the front and gives it keyboard focus: restores it if minimized. Windows only lets the owner
/// change the front window, so the thread briefly joins the front thread's input.
pub fn activate(h: HWND) -> bool {
    // SAFETY: window calls on a handle that may be dead (they fail harmlessly). The input join is always undone
    // before returning.
    unsafe {
        let _ = IsGUIThread(true);
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let front = GetForegroundWindow();
        if front == h {
            return true;
        }
        let me = GetCurrentThreadId();
        let theirs = if front.0.is_null() { 0 } else { GetWindowThreadProcessId(front, None) };
        let attached = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if attached {
            let _ = AttachThreadInput(me, theirs, false);
        }
        GetForegroundWindow() == h
    }
}

/// The front window and its app process.
pub fn foreground() -> Option<(Pid, HWND)> {
    // SAFETY: side-effect-free read.
    let h = unsafe { GetForegroundWindow() };
    if h.0.is_null() {
        return None;
    }
    let (pid, _) = owner_of(h);
    Some((pid, h))
}

/// Apps with on-screen windows, front window first, by process name, no duplicates.
pub fn app_names(own: Pid) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let shell = ["explorer", "shellexperiencehost", "startmenuexperiencehost", "searchhost", "textinputhost"];
    for w in stamps(own) {
        if w.is_own || w.layer != 0 {
            continue;
        }
        if let Some(name) = process_name(w.pid) {
            if !names.contains(&name) && !shell.contains(&name.as_str()) {
                names.push(name);
            }
        }
    }
    names
}
