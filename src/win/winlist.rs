//! Top-level windows and processes. Based on `win/probe.rs` and `winlist.rs` from the Freefall Windows client (MIT):
//! EnumWindows front to back, visible and not hidden by DWM, and Store apps attributed to their own process via their
//! CoreWindow, never to the ApplicationFrameHost that draws them all.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsGUIThread, IsIconic,
    IsWindowVisible, IsZoomed, SMTO_ABORTIFHUNG, SW_MAXIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync, WINDOWPLACEMENT, WM_NULL,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PWSTR};

use super::monitors;
use crate::core::geometry::Rect;
use crate::core::safety::{Pid, WindowStamp};
use crate::core::screens::moved;

/// The frame in which every Store app is drawn; it belongs to ApplicationFrameHost.exe.
pub const FRAME_HOST_CLASS: &str = "ApplicationFrameWindow";
/// The Store app's own window inside that frame, belonging to its process.
pub const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";
const FRAME_HOST_IMAGE: &str = "applicationframehost.exe";
/// Pop-up menus, notifications, and shadows: on top of everything, but not the window that receives a click.
const POPUP_CLASSES: [&str; 5] = ["#32768", "tooltips_class32", "Xaml_WindowedPopupClass", "SysShadow", "DropDown"];
/// How long a window has to answer.
const ANSWER_MS: u32 = 20;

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

pub fn is_minimized(h: HWND) -> bool {
    // SAFETY: a read on a window handle.
    unsafe { IsIconic(h) }.as_bool()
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
    all().into_iter().filter_map(|h| stamp(h, own)).collect()
}

fn stamp(h: HWND, own: Pid) -> Option<WindowStamp> {
    let r = on_screen(h)?;
    if clicks_through(h) {
        return None;
    }
    let class = class_name(h);
    let (pid, _) = owner_of(h);
    let layer = if POPUP_CLASSES.contains(&class.as_str()) { 3 } else { 0 };
    Some(WindowStamp { id: raw(h), pid, bounds: rect(r), is_own: pid == own, layer })
}

fn rect(r: RECT) -> Rect {
    Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64)
}

/// The window with the keyboard, if it is of another app.
pub fn front(own: Pid) -> Option<WindowStamp> {
    stamp(foreground()?.1, own).filter(|w| !w.is_own && w.layer == 0)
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

/// It looks at its messages. One that is loading, or that has hung, does not, and `activate` would wait until it does.
fn answers(h: HWND) -> bool {
    // SAFETY: a message that means nothing and has no pointers; if the window does not look at it in time, it is dropped.
    unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, ANSWER_MS, None) }.0 != 0
}

/// Like `activate`, but it waits neither for this window nor for the one that has the keyboard: with one that does not answer, it
/// does nothing.
pub fn activate_if_it_answers(h: HWND) {
    let front = foreground().map(|(_, front)| front);
    if front != Some(h) && [Some(h), front].into_iter().flatten().all(answers) {
        activate(h);
    }
}

/// Takes a window to the monitor at `display`, and gives it the keyboard. It is told what to do without waiting for it: one that
/// does not answer does not stop the app, and it goes there when it can.
pub fn move_to(h: HWND, display: Rect) -> Result<(), String> {
    let rooms = monitors::room(monitors::of_window(h)).zip(monitors::room_at(display));
    let (from, to) = rooms.ok_or("that monitor is gone")?;
    let failed = |e: windows::core::Error| format!("the window did not move: {e}");
    // SAFETY: calls on a window handle; with one that is gone, they fail.
    unsafe {
        if IsIconic(h).as_bool() {
            // It is nowhere until it is back. Two of these in a row would take it out of being maximized.
            if answers(h) {
                let _ = ShowWindowAsync(h, SW_RESTORE);
            }
            return Err("the window was minimized".into());
        }
    }
    activate_if_it_answers(h);
    if from == to {
        // It is asked again because it did not get the keyboard. A maximized one would blink if it moved.
        return Ok(());
    }
    // SAFETY: as above, with outputs of our own.
    unsafe {
        let is_maximized = IsZoomed(h).as_bool();
        let now = if is_maximized {
            // A maximized window does not leave its monitor: it goes back to its size, moves and is maximized there.
            let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            GetWindowPlacement(h, &mut placement).map_err(failed)?;
            let _ = ShowWindowAsync(h, SW_RESTORE);
            from.on_desktop(&rect(placement.rcNormalPosition))
        } else {
            let mut now = RECT::default();
            GetWindowRect(h, &mut now).map_err(failed)?;
            rect(now)
        };
        let there = moved(&now, &from, &to);
        let [x, y, width, height] = [there.x, there.y, there.w, there.h].map(|v| v.round() as i32);
        let quietly = SWP_ASYNCWINDOWPOS | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE;
        // Twice: on a monitor with another scale, the window changes its size by itself when it arrives.
        for _ in 0..2 {
            SetWindowPos(h, None, x, y, width, height, quietly).map_err(failed)?;
        }
        if is_maximized {
            let _ = ShowWindowAsync(h, SW_MAXIMIZE);
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{TryRecvError, channel};
    use std::time::Duration;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::w;

    use super::*;
    use crate::core::clock::now_ms;

    #[test]
    fn a_window_answers_when_its_thread_looks_at_its_messages() {
        let (tell, told) = channel();
        let (free, is_free) = channel::<()>();
        let owner = std::thread::spawn(move || {
            // SAFETY: a window of this thread, that nobody sees and that is destroyed here.
            unsafe {
                let (class, name) = (w!("STATIC"), w!("busy"));
                let h = CreateWindowExW(WINDOW_EX_STYLE(0), class, name, WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap();
                tell.send(raw(h)).unwrap();
                // It does something else, as a program that is loading.
                is_free.recv().unwrap();
                let mut message = MSG::default();
                while is_free.try_recv() == Err(TryRecvError::Empty) {
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_REMOVE);
                    std::thread::sleep(Duration::from_millis(1));
                }
                DestroyWindow(h).unwrap();
            }
        });
        let h = hwnd(told.recv().unwrap());
        assert!(!answers(h));
        free.send(()).unwrap();
        let until = now_ms() + 5_000.0;
        let mut has_answered = false;
        while !has_answered && now_ms() < until {
            has_answered = answers(h);
        }
        assert!(has_answered);
        drop(free);
        owner.join().unwrap();
        assert!(!answers(h), "it is gone");
    }
}
