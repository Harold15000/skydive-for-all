//! Fake desktop, capture, and input for core tests.

use std::sync::{Arc, Mutex};

use super::clock::now_ms;
use super::desktop::{AppInfo, AppLaunch, Desktop};
use super::gate::{InputAction, InputSink};
use super::geometry::{Point, Rect};
use super::rejection::Rejection;
use super::safety::{ElementRef, Pid, Target, WindowStamp};
use super::screen::{Bgra, Frame, FrameSource};

pub const DISPLAY: Rect = Rect::new(0.0, 0.0, 400.0, 200.0);

/// What was sent. The second field acts as a pressed talk key.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<InputAction>>, pub std::sync::atomic::AtomicBool);

impl Recorder {
    pub fn hold_keys(&self, held: bool) {
        self.1.store(held, std::sync::atomic::Ordering::SeqCst);
    }
}

impl InputSink for Recorder {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        self.0.lock().unwrap().push(action.clone());
        Ok(())
    }

    fn keys_held(&self) -> bool {
        self.1.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Always the same image, and always up to date.
pub struct Frames(pub Mutex<Option<Arc<Frame>>>);

impl Frames {
    pub fn grey() -> Frames {
        Frames(Mutex::new(Some(Arc::new(Frame::from_image(Bgra::filled(400, 200, 200, 200, 200), DISPLAY, now_ms())))))
    }

    pub fn frame(&self) -> Arc<Frame> {
        self.0.lock().unwrap().clone().unwrap()
    }
}

impl FrameSource for Frames {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.0.lock().unwrap().clone()
    }

    fn checked_at(&self) -> f64 {
        now_ms() + 1_000_000.0
    }
}

pub struct FakeDesktop {
    pub windows: Mutex<Vec<WindowStamp>>,
    pub focus: Mutex<Target>,
    pub front: Mutex<Option<AppInfo>>,
    /// What is not from the tests and is on screen, for `only_new_windows`; None: everything is.
    pub foreign: Mutex<Option<String>>,
    /// How many times it was checked.
    pub screen_checks: Mutex<usize>,
    /// Where the user's pointer is.
    pub pointer: Mutex<Option<Point>>,
    /// The system does not say that the user presses keys.
    pub blind_to_keys: std::sync::atomic::AtomicBool,
}

impl FakeDesktop {
    /// A notepad (pid 7) in full screen; pid 9 is a password manager.
    pub fn notepad(window_pid: Pid) -> FakeDesktop {
        FakeDesktop {
            windows: Mutex::new(vec![WindowStamp { id: 1, pid: window_pid, bounds: DISPLAY, is_own: false, layer: 0 }]),
            focus: Mutex::new(Target::default()),
            front: Mutex::new(Some(AppInfo { pid: 7, name: Some("notepad".into()) })),
            foreign: Mutex::new(None),
            screen_checks: Mutex::new(0),
            pointer: Mutex::new(None),
            blind_to_keys: Default::default(),
        }
    }
}

impl Desktop for FakeDesktop {
    fn target(&self, _at: Point) -> Target {
        Target::default()
    }

    fn sees_keys(&self) -> bool {
        !self.blind_to_keys.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn focus(&self) -> Target {
        self.focus.lock().unwrap().clone()
    }

    fn focused_element(&self) -> Option<ElementRef> {
        self.focus.lock().unwrap().element.clone()
    }

    fn display(&self) -> Rect {
        DISPLAY
    }

    fn front_app(&self) -> Option<AppInfo> {
        self.front.lock().unwrap().clone()
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        Some(if pid == 9 { "keepassxc".into() } else { "notepad".into() })
    }

    fn windows(&self) -> Vec<WindowStamp> {
        self.windows.lock().unwrap().clone()
    }

    fn screen_is_new(&self, _gate: &super::allow::NewWindows) -> Result<(), String> {
        *self.screen_checks.lock().unwrap() += 1;
        self.foreign.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    fn owns_keyboard(&self) -> bool {
        false
    }

    fn text_of(&self, _field: &ElementRef) -> Option<String> {
        None
    }

    fn apps(&self) -> Vec<String> {
        vec!["Notepad".into(), "Calculator".into()]
    }

    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        (name.eq_ignore_ascii_case("calculator")).then(|| AppLaunch {
            name: "Calculator".into(),
            launch: "calc.exe".into(),
            process: Some("calculatorapp".into()),
        })
    }

    fn launch(&self, _app: &AppLaunch) -> Result<(), String> {
        *self.front.lock().unwrap() = Some(AppInfo { pid: 11, name: Some("calculatorapp".into()) });
        Ok(())
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        self.front.lock().unwrap().as_ref().and_then(|f| f.name.clone()) == app.process
    }

    fn pointer(&self) -> Option<Point> {
        *self.pointer.lock().unwrap()
    }
}
