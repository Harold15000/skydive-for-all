//! The Windows desktop for the core: windows, UI Automation, apps, the captured monitor and the capsule.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::HWND;

use super::capsule::Capsule;
use super::capture::WinFrames;
use super::opening::TASKBARS;
use super::{apps, monitors, uia, winlist};
use crate::core::desktop::{AppInfo, AppLaunch, Control, Desktop, with_menus};
use crate::core::geometry::{Point, Rect};
use crate::core::safety::{ElementRef, Pid, Target, WindowStamp};

pub struct WinDesktop {
    frames: Arc<WinFrames>,
    /// The capsule arrives later: it is created with the desktop already running.
    capsule: OnceLock<Arc<Capsule>>,
    own: Pid,
}

impl WinDesktop {
    pub fn new(frames: Arc<WinFrames>) -> WinDesktop {
        WinDesktop { frames, capsule: OnceLock::new(), own: std::process::id() }
    }

    pub fn set_capsule(&self, capsule: Arc<Capsule>) {
        let _ = self.capsule.set(capsule);
    }
}

impl Desktop for WinDesktop {
    fn hears_user(&self) -> bool {
        super::hooks::hears_user()
    }

    fn target(&self, at: Point) -> Target {
        uia::target_at(at)
    }

    fn named(&self, name: &str) -> Vec<Control> {
        let Some(front) = self.front_window() else { return Vec::new() };
        let is_taskbar = |id| TASKBARS.contains(&winlist::class_name(winlist::hwnd(id)).as_str());
        let windows: Vec<HWND> = with_menus(&front, &self.windows(), is_taskbar).into_iter().map(winlist::hwnd).collect();
        uia::named(&windows, name)
    }

    fn focus(&self) -> Target {
        uia::focus()
    }

    fn focused_element(&self) -> Option<ElementRef> {
        uia::focused_element()
    }

    fn display(&self) -> Rect {
        self.frames.display()
    }

    fn front_app(&self) -> Option<AppInfo> {
        let (pid, _) = winlist::foreground()?;
        Some(AppInfo { pid, name: winlist::process_name(pid) })
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        winlist::process_name(pid)
    }

    fn windows(&self) -> Vec<WindowStamp> {
        winlist::stamps(self.own)
    }

    /// Windows says which one it is: an app can have a window on each monitor.
    fn front_window(&self) -> Option<WindowStamp> {
        winlist::front(self.own)
    }

    fn screen_is_new(&self, gate: &crate::core::allow::NewWindows, display: Rect) -> Result<(), String> {
        super::allow::check(self.own, display, gate)
    }

    fn opened_with(&self, how: &crate::core::desktop::Opening) -> Vec<String> {
        super::opening::apps(how)
    }

    fn owns_keyboard(&self) -> bool {
        winlist::foreground().is_some_and(|(pid, _)| pid == self.own)
    }

    fn text_of(&self, field: &ElementRef) -> Option<String> {
        uia::text_of(field)
    }

    fn apps(&self) -> Vec<String> {
        winlist::app_names(self.own)
    }

    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        apps::find(name, self.own, None)
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        apps::launch(app)
    }

    fn find_app_on(&self, name: &str, display: Rect) -> Option<AppLaunch> {
        let is_there = |h: HWND| monitors::bounds(monitors::of_window(h)) == Some(display);
        apps::find(name, self.own, Some(&is_there))
    }

    fn out_of_view(&self, app: &AppLaunch) -> Vec<u64> {
        apps::minimized(app, self.own)
    }

    /// Windows does not always give the keyboard to what another program opens: its button only blinks on the taskbar. One that is
    /// still loading gets it when it answers.
    fn bring_new(&self, app: &AppLaunch, known: &HashSet<u64>) {
        if let Some(h) = apps::newcomer(app, self.own, known) {
            winlist::activate_if_it_answers(h);
        }
    }

    fn move_window(&self, window: u64, display: Rect) -> Result<(), String> {
        winlist::move_to(winlist::hwnd(window), display)
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        apps::is_in_front(app)
    }

    fn capsule_window(&self) -> Option<u64> {
        self.capsule.get().and_then(|c| c.window())
    }

    fn move_capsule_aside(&self) {
        if let Some(c) = self.capsule.get() {
            c.move_aside();
        }
    }

    fn own_pid(&self) -> Pid {
        self.own
    }

    fn clicked_at(&self) -> Option<Point> {
        super::hooks::last_click().or_else(|| self.pointer())
    }

    fn pointer(&self) -> Option<Point> {
        let mut at = windows::Win32::Foundation::POINT::default();
        // SAFETY: an output of our own.
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.ok()?;
        Some(Point::new(f64::from(at.x), f64::from(at.y)))
    }
}
