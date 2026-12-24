//! What is on the phone, for the core: its app in front is a window as big as the screen.

use std::sync::Arc;

use super::hands::Hands;
use super::link::{Element, Link};
use crate::core::desktop::{AppInfo, AppLaunch, Desktop};
use crate::core::geometry::{Point, Rect};
use crate::core::safety::{ElementRef, Pid, Target, WindowStamp};

pub struct PhoneDesktop {}

impl PhoneDesktop {
    pub fn new(link: Arc<Link>, hands: Arc<Hands>) -> PhoneDesktop {
        let _ = (link, hands);
        todo!()
    }

    /// What was at this point the last time it was looked at: the phone checks that it is still there before it touches it.
    pub fn seen_at(&self, p: Point) -> Option<Element> {
        let _ = p;
        todo!()
    }

    /// What had the keyboard the last time it was looked at: the phone checks it before it writes.
    pub fn seen_focus(&self) -> Option<Element> {
        todo!()
    }
}

impl Desktop for PhoneDesktop {
    fn target(&self, at: Point) -> Target {
        let _ = at;
        todo!()
    }

    fn focus(&self) -> Target {
        todo!()
    }

    fn focused_element(&self) -> Option<ElementRef> {
        todo!()
    }

    fn display(&self) -> Rect {
        todo!()
    }

    fn front_app(&self) -> Option<AppInfo> {
        todo!()
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        let _ = pid;
        todo!()
    }

    fn windows(&self) -> Vec<WindowStamp> {
        todo!()
    }

    fn owns_keyboard(&self) -> bool {
        false
    }

    fn text_of(&self, field: &ElementRef) -> Option<String> {
        let _ = field;
        todo!()
    }

    fn apps(&self) -> Vec<String> {
        todo!()
    }

    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        let _ = name;
        todo!()
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        let _ = app;
        todo!()
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        let _ = app;
        todo!()
    }

    /// The numbers of the processes of the phone are of another computer: one of them can be the one that this process has here.
    fn own_pid(&self) -> Pid {
        Pid::MAX
    }
}
