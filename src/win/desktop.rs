//! The Windows desktop for the core: windows, UI Automation, apps, the captured monitor and the capsule.

use std::sync::{Arc, OnceLock};

use super::capsule::Capsule;
use super::capture::WinFrames;
use super::{apps, uia, winlist};
use crate::core::desktop::{AppInfo, AppLaunch, Desktop};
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
    fn target(&self, at: Point) -> Target {
        uia::target_at(at)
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
        apps::find(name, self.own)
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        apps::launch(app)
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
