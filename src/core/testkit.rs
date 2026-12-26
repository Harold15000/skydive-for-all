//! Fake desktop, capture, and input for core tests.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::clock::now_ms;
use super::desktop::{AppInfo, AppLaunch, Control, Desktop, spellings};
use super::gate::{InputAction, InputSink};
use super::geometry::{Point, Rect};
use super::motion::Motion;
use super::rejection::Rejection;
use super::safety::{ElementRef, Label, Pid, Target, WindowStamp};
use super::screen::{Bgra, Eye, Frame, FrameSource, Screen};
use super::screens::{Listed, Monitor, places};

pub const DISPLAY: Rect = Rect::new(0.0, 0.0, 400.0, 200.0);

/// What was sent. The second field acts as a pressed talk key, and the third one, as a watcher of the user that is lost.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<InputAction>>, pub AtomicBool, pub AtomicBool);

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

    fn check_listening(&self) -> Result<(), Rejection> {
        if self.2.load(Ordering::SeqCst) { Err(Rejection::ListeningLost) } else { Ok(()) }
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

/// One of `Several`: what is on it and what moves there on its own.
pub struct OneScreen {
    pub monitor: Monitor,
    pub image: Mutex<Option<Arc<Frame>>>,
    pub motion: Arc<Motion>,
    /// Its capture stopped: this is the last image it took, and when.
    asleep: Mutex<Option<(Option<Arc<Frame>>, f64)>>,
    /// Its capture does not start again.
    pub is_stuck: AtomicBool,
    /// It looks as time goes by, so waiting for it takes what it takes. Otherwise it is always up to date.
    pub is_timed: AtomicBool,
    /// Whoever sees each image.
    pub eye: Mutex<Option<Weak<dyn Eye>>>,
}

impl OneScreen {
    /// A grey monitor with `density` image pixels for each desktop pixel.
    pub fn new(id: &str, rect: Rect, density: f64) -> Arc<OneScreen> {
        let (width, height) = ((rect.w * density) as u32, (rect.h * density) as u32);
        let monitor = Monitor { id: id.into(), name: format!("Monitor {id}"), rect, width, height, scale: density };
        let image = Frame::from_image(Bgra::filled(width, height, 200, 200, 200), rect, now_ms());
        Arc::new(OneScreen {
            monitor,
            image: Mutex::new(Some(Arc::new(image))),
            motion: Arc::default(),
            asleep: Mutex::default(),
            is_stuck: AtomicBool::new(false),
            is_timed: AtomicBool::new(false),
            eye: Mutex::default(),
        })
    }

    /// Nobody looks at it for a while, so its capture stops. What changes from now on is not in its last image.
    pub fn sleep(&self) {
        let then = now_ms() - 20_000.0;
        let last = self.latest().map(|frame| Arc::new(Frame::from_image(frame.image.clone(), self.monitor.rect, then)));
        *self.asleep.lock().unwrap() = Some((last, then));
    }

    /// The same, where the capture that stops keeps no image (macOS).
    pub fn sleep_without_image(&self) {
        *self.asleep.lock().unwrap() = Some((None, now_ms() - 20_000.0));
    }

    pub fn frame(&self) -> Arc<Frame> {
        self.image.lock().unwrap().clone().unwrap()
    }

    /// From now on it is grey, with something dark in these places.
    pub fn shows(&self, areas: &[Rect]) {
        let mut image = Bgra::filled(self.monitor.width, self.monitor.height, 200, 200, 200);
        areas.iter().for_each(|area| image.fill_rect(*area, 40, 40, 40));
        *self.image.lock().unwrap() = Some(Arc::new(Frame::from_image(image, self.monitor.rect, now_ms())));
    }

    /// From now on this is drawn over the grey: the part that goes from `from` to `to` of its width, in this shade.
    pub fn paint(&self, from: f64, to: f64, shade: u8) {
        let (w, h) = (self.monitor.width as f64, self.monitor.height as f64);
        let mut image = Bgra::filled(self.monitor.width, self.monitor.height, 200, 200, 200);
        image.fill_rect(Rect::new(w * from, 0.0, w * (to - from), h), shade, shade, shade);
        *self.image.lock().unwrap() = Some(Arc::new(Frame::from_image(image, self.monitor.rect, now_ms())));
    }
}

impl FrameSource for OneScreen {
    fn latest(&self) -> Option<Arc<Frame>> {
        let asleep = self.asleep.lock().unwrap().clone();
        asleep.map_or_else(|| self.image.lock().unwrap().clone(), |(last, _)| last)
    }

    fn checked_at(&self) -> f64 {
        let ahead = if self.is_timed.load(Ordering::SeqCst) { 0.0 } else { 1_000_000.0 };
        self.asleep.lock().unwrap().as_ref().map_or(now_ms() + ahead, |(_, at)| *at)
    }

    fn wake(&self) {
        if !self.is_stuck.load(Ordering::SeqCst) {
            *self.asleep.lock().unwrap() = None;
        }
    }

    fn follow(&self, eye: &Arc<dyn Eye>) {
        *self.eye.lock().unwrap() = Some(Arc::downgrade(eye));
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        Some(self.motion.clone())
    }
}

/// Several monitors, each with its own capture.
pub struct Several {
    pub all: Mutex<Vec<Arc<OneScreen>>>,
    /// Those the user does not let the app see.
    pub hidden: Mutex<Vec<String>>,
    /// The one with the pointer.
    pub here: Mutex<String>,
}

impl Several {
    /// `left`, with its own scale and a negative origin; `main`, at `DISPLAY` and with the pointer; and `right`, on its side.
    pub fn three() -> Arc<Several> {
        let all = vec![
            OneScreen::new("left", Rect::new(-400.0, -40.0, 400.0, 240.0), 2.0),
            OneScreen::new("main", DISPLAY, 1.0),
            OneScreen::new("right", Rect::new(400.0, 0.0, 200.0, 300.0), 1.5),
        ];
        Several::with(all, "main")
    }

    /// These ones, in the order they are numbered, with the pointer on `here`.
    pub fn with(all: Vec<Arc<OneScreen>>, here: &str) -> Arc<Several> {
        Arc::new(Several { all: Mutex::new(all), hidden: Mutex::default(), here: Mutex::new(here.into()) })
    }

    pub fn one(&self, id: &str) -> Arc<OneScreen> {
        self.all.lock().unwrap().iter().find(|s| s.monitor.id == id).cloned().expect("a monitor that is there")
    }

    pub fn unplug(&self, id: &str) {
        self.all.lock().unwrap().retain(|s| s.monitor.id != id);
    }

    pub fn hide(&self, id: &str) {
        self.hidden.lock().unwrap().push(id.into());
    }

    fn current(&self) -> Option<Arc<OneScreen>> {
        let (all, hidden, here) = (self.all.lock().unwrap(), self.hidden.lock().unwrap(), self.here.lock().unwrap());
        let mut seen = all.iter().filter(|s| !hidden.contains(&s.monitor.id));
        seen.clone().find(|s| s.monitor.id == *here).or(seen.next()).cloned()
    }
}

impl FrameSource for Several {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.current()?.latest()
    }

    fn checked_at(&self) -> f64 {
        now_ms() + 1_000_000.0
    }

    fn screens(&self) -> Vec<Screen> {
        let (all, hidden) = (self.all.lock().unwrap(), self.hidden.lock().unwrap());
        if all.len() < 2 {
            return Vec::new();
        }
        all.iter()
            .map(|s| Screen {
                monitor: s.monitor.clone(),
                frames: (!hidden.contains(&s.monitor.id)).then(|| s.clone() as Arc<dyn FrameSource>),
            })
            .collect()
    }

    fn user_on(&self) -> Option<String> {
        Some(self.here.lock().unwrap().clone())
    }

    fn listed(&self) -> Vec<Listed> {
        let (all, hidden, here) = (self.all.lock().unwrap(), self.hidden.lock().unwrap(), self.here.lock().unwrap());
        let places = places(&all.iter().map(|s| s.monitor.rect).collect::<Vec<_>>());
        all.iter()
            .zip(places)
            .map(|(s, place)| Listed {
                has_user: s.monitor.id == *here,
                is_seen: !hidden.contains(&s.monitor.id),
                monitor: s.monitor.clone(),
                place,
            })
            .collect()
    }
}

pub struct FakeDesktop {
    pub windows: Mutex<Vec<WindowStamp>>,
    pub focus: Mutex<Target>,
    pub front: Mutex<Option<AppInfo>>,
    /// What is not from the tests and is on screen, for `only_new_windows`; None: everything is.
    pub foreign: Mutex<Option<String>>,
    /// Which monitor was looked at, each time.
    pub screen_checks: Mutex<Vec<Rect>>,
    /// Where the user's pointer is.
    pub pointer: Mutex<Option<Point>>,
    /// Where the calculator opens; None: it opens without a window.
    pub opens_at: Mutex<Option<Rect>>,
    /// The windows it already has and nobody sees.
    pub out_of_view: Mutex<Vec<u64>>,
    /// It takes its time: opening it shows nothing yet.
    pub is_slow: AtomicBool,
    /// Its new windows open without the keyboard.
    pub is_shy: AtomicBool,
    /// It does not say which windows are its own.
    pub is_secretive: AtomicBool,
    /// It has a single window: opening it again brings that one.
    pub is_single: AtomicBool,
    /// It has a single window and it says so.
    pub says_single: AtomicBool,
    /// The monitors where it was asked to open.
    pub launched_on: Mutex<Vec<Rect>>,
    /// When it was asked for each app.
    pub launched_at: Mutex<Vec<f64>>,
    /// A web page with its name in the title, the last one used on that monitor: going there to open it brings the page to the front.
    pub page_there: Mutex<Option<WindowStamp>>,
    /// Its windows stay where they are.
    pub is_fixed: AtomicBool,
    /// How many times its windows are asked to move before they do: it is still starting.
    pub deaf_for: AtomicUsize,
    /// How many times its windows are taken to a monitor before they get the keyboard: the one that has it does not answer.
    pub behind_for: AtomicUsize,
    /// The milliseconds that each look at its new windows takes: they are busy.
    pub busy_ms: AtomicUsize,
    /// The windows that were taken to a monitor, and to which.
    pub moved: Mutex<Vec<(u64, Rect)>>,
    /// What accessibility says there is, each one after those that contain it. The last one is on top.
    pub controls: Mutex<Vec<Control>>,
    /// A look for a name finds each one twice, in the same place, and the second time it seems to be another one.
    pub is_found_twice: AtomicBool,
    /// Like a browser, it answers first with a guess of what is at a point, and later with what the page says: the keys of what it
    /// guesses, one for each time it is asked.
    pub guesses: Mutex<Vec<String>>,
    /// And the system can tell that it is one.
    pub is_browser: AtomicBool,
    /// The window with the keyboard, when it is not the first one of its app: Windows says which one it is.
    pub keyboard_on: Mutex<Option<u64>>,
    /// Nobody tells what the user does with their hands, as on some Linux.
    pub is_deaf: AtomicBool,
    /// How many times it was asked to listen to the user.
    pub expected: AtomicUsize,
    /// Its apps take links, and these are the ones that it was asked for, each with what the user had said.
    pub links: Mutex<Option<Vec<(String, Vec<String>)>>>,
}

/// The process of the calculator, and the first window it opens.
pub const CALCULATOR: Pid = 11;
pub const CALCULATOR_WINDOW: u64 = 20;

/// A control as it looks, with letters that are not those of another name.
pub fn paint_control(image: &mut Bgra, name: &str, place: Rect) {
    image.fill_rect(place, 230, 230, 230);
    paint_name(image, name, Point::new(place.x + 4.0, place.y + 4.0), 30);
}

fn paint_name(image: &mut Bgra, name: &str, at: Point, ink: u8) {
    for (index, letter) in name.bytes().enumerate() {
        let x = at.x + 6.0 * index as f64;
        for bit in (0..6).filter(|bit| letter >> bit & 1 == 1) {
            image.fill_rect(Rect::new(x + f64::from(bit % 2) * 2.0, at.y + f64::from(bit / 2) * 4.0, 2.0, 3.0), ink, ink, ink);
        }
    }
}

/// How a page draws its buttons, in greys.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub fill: u8,
    pub ink: u8,
    /// How wide its edge is, and its shade.
    pub edge: (f64, u8),
    /// Its ends are half a circle, and beside them the page is seen.
    pub is_round: bool,
    /// A line inside it, all around: it has the keyboard.
    pub has_ring: bool,
    /// The same drawing before every name.
    pub has_icon: bool,
}

/// A button with its name in the middle.
pub fn paint_button(image: &mut Bgra, name: &str, place: Rect, style: Style) {
    let round = if style.is_round { place.h / 2.0 } else { 0.0 };
    for (x, y) in (0..place.h as usize).flat_map(|y| (0..place.w as usize).map(move |x| (x as f64, y as f64))) {
        // How far from the edge it is: outside of a round end, less than nothing.
        let (across, down) = ((x + 0.5).min(place.w - x - 0.5), (y + 0.5).min(place.h - y - 0.5));
        let depth = if across < round { round - (round - across).hypot(round - down) } else { across.min(down) };
        let shade = match depth {
            d if d < 0.0 => continue,
            d if d < style.edge.0 => style.edge.1,
            d if style.has_ring && (3.0..4.0).contains(&d) => style.ink,
            _ => style.fill,
        };
        image.fill_rect(Rect::new(place.x + x, place.y + y, 1.0, 1.0), shade, shade, shade);
    }
    let icon = if style.has_icon { 16.0 } else { 0.0 };
    let (left, top) = (place.x + ((place.w - icon - 6.0 * name.len() as f64) / 2.0).floor() + icon, place.y + (place.h / 2.0).floor() - 5.0);
    if style.has_icon {
        image.fill_rect(Rect::new(left - icon, top, 10.0, 10.0), style.ink, style.ink, style.ink);
    }
    paint_name(image, name, Point::new(left, top), style.ink);
}

impl FakeDesktop {
    /// A notepad (pid 7) in full screen; pid 9 is a password manager.
    pub fn notepad(window_pid: Pid) -> FakeDesktop {
        FakeDesktop {
            windows: Mutex::new(vec![WindowStamp { id: 1, pid: window_pid, bounds: DISPLAY, is_own: false, layer: 0 }]),
            focus: Mutex::new(Target::default()),
            front: Mutex::new(Some(AppInfo { pid: 7, name: Some("notepad".into()) })),
            foreign: Mutex::new(None),
            screen_checks: Mutex::default(),
            pointer: Mutex::new(None),
            opens_at: Mutex::new(None),
            out_of_view: Mutex::default(),
            is_slow: AtomicBool::new(false),
            is_shy: AtomicBool::new(false),
            is_secretive: AtomicBool::new(false),
            is_single: AtomicBool::new(false),
            says_single: AtomicBool::new(false),
            launched_on: Mutex::default(),
            launched_at: Mutex::default(),
            page_there: Mutex::new(None),
            is_fixed: AtomicBool::new(false),
            deaf_for: AtomicUsize::new(0),
            behind_for: AtomicUsize::new(0),
            busy_ms: AtomicUsize::new(0),
            moved: Mutex::default(),
            controls: Mutex::default(),
            is_found_twice: AtomicBool::new(false),
            guesses: Mutex::default(),
            is_browser: AtomicBool::new(false),
            keyboard_on: Mutex::new(None),
            is_deaf: AtomicBool::new(false),
            expected: AtomicUsize::new(0),
            links: Mutex::new(None),
        }
    }

    /// From now on there is a control like this one, on top of what was there.
    pub fn puts(&self, role: &str, name: &str, bounds: Rect) {
        let mut controls = self.controls.lock().unwrap();
        let element = ElementRef { pid: 7, role: role.into(), key: format!("{role}-{}", controls.len()) };
        controls.push(Control { name: name.into(), bounds, is_enabled: true, element });
    }

    fn calculator(&self, is_on: impl Fn(&WindowStamp) -> bool) -> Option<WindowStamp> {
        self.windows.lock().unwrap().iter().find(|w| w.pid == CALCULATOR && is_on(w)).cloned()
    }

    pub fn bounds_of(&self, id: u64) -> Rect {
        self.windows.lock().unwrap().iter().find(|w| w.id == id).expect("a window that is there").bounds
    }

    /// A window of this app at `bounds` comes to the front.
    pub fn bring(&self, id: u64, pid: Pid, name: &str, bounds: Rect) {
        let mut windows = self.windows.lock().unwrap();
        windows.retain(|w| w.id != id);
        windows.insert(0, WindowStamp { id, pid, bounds, is_own: false, layer: 0 });
        *self.front.lock().unwrap() = Some(AppInfo { pid, name: Some(name.into()) });
    }

    /// The capsule of the app is there from now on.
    pub fn capsule(&self, bounds: Rect) {
        let mut windows = self.windows.lock().unwrap();
        windows.retain(|w| !w.is_own);
        windows.insert(0, WindowStamp { id: 9, pid: 1, bounds, is_own: true, layer: 1 });
    }

    /// A window that opens without the keyboard.
    pub fn show(&self, id: u64, pid: Pid, bounds: Rect) {
        self.windows.lock().unwrap().push(WindowStamp { id, pid, bounds, is_own: false, layer: 0 });
    }
}

impl Desktop for FakeDesktop {
    fn expect_user(&self) {
        self.expected.fetch_add(1, Ordering::SeqCst);
    }

    fn hears_user(&self) -> bool {
        !self.is_deaf.load(Ordering::SeqCst)
    }

    fn capsule_window(&self) -> Option<u64> {
        self.windows.lock().unwrap().iter().find(|w| w.is_own).map(|w| w.id)
    }

    /// From one end of the screen to the other, each time.
    fn move_capsule_aside(&self) {
        let upside_down = |w: &mut WindowStamp| w.bounds.y = DISPLAY.y + DISPLAY.max_y() - w.bounds.max_y();
        self.windows.lock().unwrap().iter_mut().filter(|w| w.is_own).for_each(upside_down);
    }

    fn target(&self, at: Point) -> Target {
        let controls = self.controls.lock().unwrap();
        let mut under = controls.iter().rev().filter(|c| c.bounds.contains(at));
        let guess = self.guesses.lock().unwrap().pop();
        let Some(top) = under.find(|c| guess.as_ref().is_none_or(|guess| c.element.key == *guess)) else { return Target::default() };
        let around = under.filter(|c| c.bounds.holds(&top.bounds));
        let mut label = Label::default();
        let there = std::iter::once(top).chain(around).inspect(|c| label.add(&c.element.role, || c.name.clone()));
        let lineage = there.map(|c| c.element.clone()).collect();
        let is_of_a_browser = self.is_browser.load(Ordering::SeqCst);
        Target { is_of_a_browser, ..Target::with(top.element.clone(), lineage, false, label.into_name()) }
    }

    /// Like Windows, which does not look at the names of the rest.
    fn named(&self, name: &str) -> Vec<Control> {
        let wanted = spellings(name);
        let is_asked = |c: &&Control| c.element.role == "MenuItem" || wanted.contains(&c.name.to_lowercase());
        let mut found: Vec<Control> = self.controls.lock().unwrap().iter().filter(is_asked).cloned().collect();
        if self.is_found_twice.load(Ordering::SeqCst) {
            let mut again = found.clone();
            again.iter_mut().for_each(|c| c.element.key += " again");
            found.extend(again);
        }
        found
    }

    fn front_window(&self) -> Option<WindowStamp> {
        let (front, keyboard_on) = (self.front_app()?.pid, *self.keyboard_on.lock().unwrap());
        let is_first = |w: &WindowStamp| w.pid == front && w.layer == 0 && !w.is_own && !w.bounds.is_empty();
        self.windows().into_iter().find(|w| keyboard_on.map_or_else(|| is_first(w), |id| w.id == id))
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

    fn screen_is_new(&self, _gate: &super::allow::NewWindows, display: Rect) -> Result<(), String> {
        self.screen_checks.lock().unwrap().push(display);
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
            window: self.calculator(|_| !self.is_secretive.load(Ordering::SeqCst)).map(|w| w.id),
            only: None,
        })
    }

    fn takes_links(&self) -> bool {
        self.links.lock().unwrap().is_some()
    }

    fn with_link(&self, app: AppLaunch, link: &str, said: &[String], _tested: &[String]) -> Result<AppLaunch, &'static str> {
        self.links.lock().unwrap().iter_mut().for_each(|links| links.push((link.into(), said.into())));
        Ok(app)
    }

    fn find_app_on(&self, name: &str, display: Rect) -> Option<AppLaunch> {
        let there = self.calculator(|w| display.contains(Point::new(w.bounds.x, w.bounds.y)));
        let app = self.find_app(name)?;
        let single = app.window.filter(|_| self.says_single.load(Ordering::SeqCst));
        Some(AppLaunch { window: there.map(|w| w.id).or(single), only: app.window, ..app })
    }

    fn launch_on(&self, app: &AppLaunch, display: Rect) -> Result<(), String> {
        self.launched_on.lock().unwrap().push(display);
        if let Some(page) = self.page_there.lock().unwrap().clone().filter(|_| app.window.is_none()) {
            self.bring(page.id, page.pid, "calculatorapp", page.bounds);
        }
        self.launch(app)
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        self.launched_at.lock().unwrap().push(now_ms());
        if self.is_slow.load(Ordering::SeqCst) {
            return Ok(());
        }
        let is_single = self.is_single.load(Ordering::SeqCst);
        let known = self.calculator(|w| app.window.map_or(is_single, |id| id == w.id));
        match (known, *self.opens_at.lock().unwrap()) {
            (Some(w), _) => self.bring(w.id, CALCULATOR, "calculatorapp", w.bounds),
            (None, Some(bounds)) => {
                let open = self.windows.lock().unwrap().iter().filter(|w| w.pid == CALCULATOR).count();
                let id = CALCULATOR_WINDOW + open as u64;
                if self.is_shy.load(Ordering::SeqCst) {
                    self.show(id, CALCULATOR, bounds);
                } else {
                    self.bring(id, CALCULATOR, "calculatorapp", bounds);
                }
            }
            (None, None) => *self.front.lock().unwrap() = Some(AppInfo { pid: CALCULATOR, name: Some("calculatorapp".into()) }),
        }
        Ok(())
    }

    fn out_of_view(&self, _app: &AppLaunch) -> Vec<u64> {
        self.out_of_view.lock().unwrap().clone()
    }

    fn bring_new(&self, _app: &AppLaunch, known: &HashSet<u64>) {
        super::clock::sleep_ms(self.busy_ms.load(Ordering::SeqCst) as f64);
        let front = self.front_window().map(|w| w.id);
        if let Some(new) = self.calculator(|w| !known.contains(&w.id) && Some(w.id) != front) {
            self.bring(new.id, CALCULATOR, "calculatorapp", new.bounds);
        }
    }

    fn move_window(&self, window: u64, display: Rect) -> Result<(), String> {
        self.moved.lock().unwrap().push((window, display));
        let deaf_for = self.deaf_for.load(Ordering::SeqCst);
        self.deaf_for.store(deaf_for.saturating_sub(1), Ordering::SeqCst);
        if deaf_for > 0 || self.is_fixed.load(Ordering::SeqCst) {
            return Err("fixed".into());
        }
        let was = self.windows.lock().unwrap().iter().find(|w| w.id == window).cloned().ok_or("no such window")?;
        let there = Rect { x: display.x, y: display.y, ..was.bounds };
        let behind_for = self.behind_for.load(Ordering::SeqCst);
        self.behind_for.store(behind_for.saturating_sub(1), Ordering::SeqCst);
        if behind_for > 0 {
            self.windows.lock().unwrap().iter_mut().filter(|w| w.id == window).for_each(|w| w.bounds = there);
        } else {
            self.bring(window, was.pid, "calculatorapp", there);
        }
        Ok(())
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        self.front.lock().unwrap().as_ref().and_then(|f| f.name.clone()) == app.process
    }

    fn pointer(&self) -> Option<Point> {
        *self.pointer.lock().unwrap()
    }
}
