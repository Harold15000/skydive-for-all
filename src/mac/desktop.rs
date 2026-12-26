//! Mac desktop for the core: accessibility (AX), apps (NSWorkspace), and windows (CGWindowList). Port of
//! `SystemDesktop`, `LiveAccessibility`, and `WindowList` from OVC (MIT, commit f343f64).
//!
//! Apps are named by their package identifier (`com.apple.Safari`), like OVC blocks; the model receives their visible
//! names. An AX element cannot be stored in the core: its `key` is its CF hash, and the last ones read are kept here
//! to read their text later.

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplicationActivationPolicy, NSRunningApplication, NSScreenSaverWindowLevel, NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{CFArray, CFBoolean, CFHash, CFRetained, CFString, CFType, CGPoint, CGSize};
use objc2_core_graphics::{
    CGEvent, CGWindowLevelForKey, CGWindowLevelKey, CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSBundle, NSDictionary, NSError, NSFileManager, NSNumber, NSProcessInfo, NSString, NSURL,
};

use super::Sendable;
use super::capsule::Capsule;
use super::capture::MacFrames;
use super::monitors::rooms;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::desktop::{AppInfo, AppLaunch, Control, Desktop};
use crate::core::geometry::{Point, Rect};
use crate::core::named::{Node, Tree, Unread, is_same_place, named, with_keyboard};
use crate::core::rejection::Rejection;
use crate::core::safety::{ElementRef, Label, Pid, Target, WindowStamp};
use crate::core::screens::{holding, moved};

/// What the app expects from an AX query: a hung app cannot stop the loop (OVC).
const AX_TIMEOUT_S: f32 = 0.25;
/// The most that it looks for a control by its name. What comes after it is one more query like the ones above.
const LOOK_MS: f64 = 500.0;
/// What is asked of each element to find that control, all of it in one query: the time goes in asking, not in what is asked.
const ASKED: [&str; 7] = ["AXRole", "AXTitle", "AXDescription", "AXEnabled", "AXPosition", "AXSize", "AXChildren"];
/// Read elements kept to read their text later.
const KEPT_ELEMENTS: usize = 64;
/// The maximum length read from a field to verify what was written.
const MAX_FIELD_CHARS: i64 = 20_000;
/// Only what is of Chrome, Edge and the apps that are made with them has it (Chromium, `ax_private_attributes_mac.h`).
const OF_CHROMIUM: &str = "ChromeAXNodeId";
/// Roles whose name helps identify what was pressed (OVC).
const LABELLED_ROLES: [&str; 12] = [
    "AXButton",
    "AXMenuItem",
    "AXLink",
    "AXMenuButton",
    "AXDockItem",
    "AXImage",
    "AXStaticText",
    "AXMenuBarItem",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXTab",
];
const APP_FOLDERS: [&str; 4] =
    ["/Applications", "/System/Applications", "/System/Applications/Utilities", "/System/Library/CoreServices"];

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

pub fn secure_input() -> bool {
    // SAFETY: query only.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

fn trusted() -> bool {
    // SAFETY: query only.
    unsafe { AXIsProcessTrusted() }
}

fn system() -> CFRetained<AXUIElement> {
    // SAFETY: the system-wide element; its wait cap is that of all the elements that have none of their own.
    unsafe {
        let element = AXUIElement::new_system_wide();
        element.set_messaging_timeout(AX_TIMEOUT_S);
        element
    }
}

fn application(pid: Pid) -> CFRetained<AXUIElement> {
    // SAFETY: like `system`.
    unsafe {
        let element = AXUIElement::new_application(pid as i32);
        element.set_messaging_timeout(AX_TIMEOUT_S);
        element
    }
}

fn copy(element: &AXUIElement, name: &str) -> Result<CFRetained<CFType>, AXError> {
    let mut out: *const CFType = std::ptr::null();
    // SAFETY: the output pointer lives for the duration of the call; what it returns is ours (Copy rule).
    let error = unsafe { element.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut out)) };
    if error != AXError::Success {
        return Err(error);
    }
    // SAFETY: on success, `out` is a retained object for us.
    NonNull::new(out.cast_mut()).map(|p| unsafe { CFRetained::from_raw(p) }).ok_or(AXError::NoValue)
}

fn value(element: &AXUIElement, name: &str) -> Option<CFRetained<CFType>> {
    copy(element, name).ok()
}

fn string(element: &AXUIElement, name: &str) -> Option<String> {
    value(element, name)?.downcast::<CFString>().ok().map(|s| s.to_string())
}

fn child(element: &AXUIElement, name: &str) -> Option<CFRetained<AXUIElement>> {
    value(element, name)?.downcast::<AXUIElement>().ok()
}

fn number(element: &AXUIElement, name: &str) -> Option<i64> {
    value(element, name)?.downcast::<objc2_core_foundation::CFNumber>().ok()?.as_i64()
}

fn pid_of(element: &AXUIElement) -> Option<Pid> {
    let mut pid: i32 = 0;
    // SAFETY: valid output pointer.
    let error = unsafe { element.pid(NonNull::from(&mut pid)) };
    (error == AXError::Success && pid > 0).then_some(pid as Pid)
}

fn set_true(element: &AXUIElement, name: &str) -> AXError {
    set_flag(element, name, true)
}

fn set_flag(element: &AXUIElement, name: &str, is_on: bool) -> AXError {
    // SAFETY: a boolean attribute of the app; those that do not know it reject it outright.
    unsafe { element.set_attribute_value(&CFString::from_str(name), CFBoolean::new(is_on)) }
}

/// Does something with the windows of an app without this attribute, which it may have been given to show its elements: with it,
/// they go to where they are told little by little, and they do not always get there.
fn at_once<T>(app: &AXUIElement, act: impl FnOnce() -> T) -> T {
    let name = "AXEnhancedUserInterface";
    let was_on = value(app, name).and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|v| v.as_bool());
    if was_on {
        set_flag(app, name, false);
    }
    let done = act();
    if was_on {
        set_flag(app, name, true);
    }
    done
}

/// The kinds of `AXPosition` and `AXSize`.
const PLACE: (&str, AXValueType) = ("AXPosition", AXValueType::CGPoint);
const SIZE: (&str, AXValueType) = ("AXSize", AXValueType::CGSize);

/// Where a window is.
fn frame(window: &AXUIElement) -> Option<Rect> {
    place(value(window, PLACE.0)?, value(window, SIZE.0)?)
}

/// The place that these two values say.
fn place(at: CFRetained<CFType>, size: CFRetained<CFType>) -> Option<Rect> {
    let (mut to, mut wide) = (CGPoint::ZERO, CGSize::ZERO);
    let read = |value: CFRetained<CFType>, kind: AXValueType, out: NonNull<c_void>| {
        let value = value.downcast::<AXValue>().ok()?;
        // SAFETY: `out` is a structure of that kind; if the value is of another one, it is left as it was.
        unsafe { value.value(kind, out) }.then_some(())
    };
    read(at, PLACE.1, NonNull::from(&mut to).cast())?;
    read(size, SIZE.1, NonNull::from(&mut wide).cast())?;
    Some(Rect::new(to.x, to.y, wide.width, wide.height))
}

/// Asks a window to be there. Some have a fixed size: only its place is a must.
fn set_frame(window: &AXUIElement, to: Rect) -> Result<(), String> {
    let (mut at, mut size) = (CGPoint::new(to.x, to.y), CGSize::new(to.w, to.h));
    let set = |(name, kind): (&str, AXValueType), from: NonNull<c_void>| {
        // SAFETY: `from` is a structure of that kind, and the value keeps a copy.
        let Some(value) = (unsafe { AXValue::new(kind, from) }) else { return AXError::Failure };
        // SAFETY: an attribute of the window with a value of its kind; if it does not let itself be changed, it says so.
        unsafe { window.set_attribute_value(&CFString::from_str(name), &value) }
    };
    let (at, size) = (NonNull::from(&mut at).cast(), NonNull::from(&mut size).cast());
    // The size goes first so that it fits, and again because it may not have had room for it until it got there.
    set(SIZE, size);
    let placed = set(PLACE, at);
    set(SIZE, size);
    if placed == AXError::Success { Ok(()) } else { Err(format!("the window did not move: AXError {}", placed.0)) }
}

/// The windows of an app.
fn ax_windows(app: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    value(app, "AXWindows").map(elements).unwrap_or_default()
}

fn elements(list: CFRetained<CFType>) -> Vec<CFRetained<AXUIElement>> {
    let Ok(list) = list.downcast::<CFArray>() else { return Vec::new() };
    // SAFETY: the system gives a list of elements.
    unsafe { list.cast_unchecked::<AXUIElement>() }.to_vec()
}

/// A window of the list of the system, for accessibility, which does not know its number, only where it is. If two are in the
/// same place, the one that has the focus.
fn ax_window(pid: Pid, bounds: &Rect) -> Option<CFRetained<AXUIElement>> {
    let is_it = |w: &CFRetained<AXUIElement>| frame(w).is_some_and(|f| is_same_place(&f, bounds));
    let app = application(pid);
    child(&app, "AXFocusedWindow").filter(is_it).or_else(|| ax_windows(&app).into_iter().find(is_it))
}

/// The first of the windows of its app: the one that comes to the front with it.
fn raise(window: &AXUIElement) {
    set_true(window, "AXMain");
    // SAFETY: an action of the window; those that do not have it reject it.
    unsafe { window.perform_action(&CFString::from_str("AXRaise")) };
}

/// What is at a point: whoever gets the click.
fn element_at(at: Point) -> Result<CFRetained<AXUIElement>, AXError> {
    let mut found: *const AXUIElement = std::ptr::null();
    // SAFETY: valid output pointer.
    let error = unsafe { system().copy_element_at_position(at.x as f32, at.y as f32, NonNull::from(&mut found)) };
    if error != AXError::Success {
        return Err(error);
    }
    // SAFETY: on success, `found` is a retained object for us.
    NonNull::new(found.cast_mut()).map(|p| unsafe { CFRetained::from_raw(p) }).ok_or(AXError::NoValue)
}

/// Who an element is, to know it again: the same one has the same hash however it was reached.
fn key_of(element: &CFRetained<AXUIElement>) -> String {
    let as_type: &CFType = element;
    format!("{:x}", CFHash(Some(as_type)))
}

/// The elements, for the search by name of `core::named`.
struct Elements {
    asked: CFRetained<CFArray<CFString>>,
    /// There is a page among those that have been read.
    has_page: Cell<bool>,
}

impl Elements {
    fn new() -> Elements {
        Elements { asked: CFArray::from_retained_objects(&ASKED.map(CFString::from_str)), has_page: Cell::new(false) }
    }
}

/// What an error says of the whole search. Of an app that fails in any other way too, not everything is known.
fn unread(error: AXError) -> Unread {
    if error == AXError::InvalidUIElement { Unread::Gone } else { Unread::Silent }
}

impl Tree for Elements {
    type Element = CFRetained<AXUIElement>;

    fn read(&self, element: &CFRetained<AXUIElement>) -> Result<Node<CFRetained<AXUIElement>>, Unread> {
        let mut out: *const CFArray = std::ptr::null();
        // SAFETY: a list of names, and a valid output pointer. Without options, what an element does not have comes as an error in
        // its place.
        let error = unsafe {
            let every = AXCopyMultipleAttributeOptions::empty();
            element.copy_multiple_attribute_values(self.asked.as_ref(), every, NonNull::from(&mut out))
        };
        if error != AXError::Success {
            return Err(unread(error));
        }
        // SAFETY: on success, `out` is a retained list for us, with one object for each name.
        let values = unsafe { CFRetained::from_raw(NonNull::new(out.cast_mut()).ok_or(Unread::Silent)?).cast_unchecked::<CFType>().to_vec() };
        let Ok([role, title, description, is_enabled, at, size, children]) = <[_; ASKED.len()]>::try_from(values) else {
            return Err(Unread::Silent);
        };
        let text = |value: CFRetained<CFType>| value.downcast::<CFString>().map(|s| s.to_string()).unwrap_or_default();
        let role = text(role);
        self.has_page.set(self.has_page.get() || role == "AXWebArea");
        Ok(Node {
            role,
            names: [text(title), text(description)],
            // A row of a list does not say it.
            is_enabled: is_enabled.downcast::<CFBoolean>().map_or(true, |v| v.as_bool()),
            place: place(at, size),
            children: elements(children),
        })
    }

    fn text(&self, element: &CFRetained<AXUIElement>) -> Result<String, Unread> {
        match copy(element, "AXValue") {
            Ok(value) => Ok(value.downcast::<CFString>().map(|s| s.to_string()).unwrap_or_default()),
            Err(error @ (AXError::InvalidUIElement | AXError::CannotComplete | AXError::APIDisabled)) => Err(unread(error)),
            Err(_) => Ok(String::new()),
        }
    }

    fn parent(&self, element: &CFRetained<AXUIElement>) -> Option<CFRetained<AXUIElement>> {
        child(element, "AXParent")
    }

    fn at(&self, at: Point) -> Result<Option<CFRetained<AXUIElement>>, Unread> {
        match element_at(at) {
            Ok(element) => Ok(Some(element)),
            Err(error @ (AXError::CannotComplete | AXError::APIDisabled)) => Err(unread(error)),
            Err(_) => Ok(None),
        }
    }

    fn window(&self, window: &WindowStamp) -> Option<CFRetained<AXUIElement>> {
        ax_window(window.pid, &window.bounds)
    }

    fn refer(&self, element: &CFRetained<AXUIElement>, role: &str) -> ElementRef {
        ElementRef { pid: pid_of(element).unwrap_or(0), role: role.to_string(), key: key_of(element) }
    }
}

/// The window of what is at a point, or that thing itself if it is in none.
fn window_at(at: Point) -> Option<CFRetained<AXUIElement>> {
    let element = element_at(at).ok()?;
    child(&element, "AXWindow").or(Some(element))
}

/// On a Mac the first click on a window that is not the one in use only brings it to the front, and what is under the pointer
/// never hears of it. With two monitors there is always one like that. So the window comes to the front before the click.
/// What was checked is what was there before: if something else is at the point after it, that does not get the click.
/// `hand_over` waits for the window that is in use to have what was sent to it.
pub fn use_window_at(at: Point, hand_over: &dyn Fn()) -> Result<(), Rejection> {
    /// What an app can take to come to the front. If it does not, the click goes all the same.
    const COMES_MS: f64 = 300.0;
    let is = |element: &AXUIElement, name: &str, what: &str| string(element, name).as_deref() == Some(what);
    // The menus and the Dock have no window, and take the first click as it is. So does the capsule.
    let Some(window) = window_at(at).filter(|w| is(w, "AXRole", "AXWindow")) else { return Ok(()) };
    let Some(pid) = pid_of(&window).filter(|pid| *pid != std::process::id() as Pid) else { return Ok(()) };
    // The panels of the system and of the menu bar work over the app that is in use, and take nothing from it.
    if !running(pid).is_some_and(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular) {
        return Ok(());
    }
    let app = application(pid);
    let is_front = || value(&app, "AXFrontmost").and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|v| v.as_bool());
    // A sheet has the focus instead of the window that it belongs to.
    let is_in_use = || child(&app, "AXFocusedWindow").is_some_and(|w| w == window || is(&w, "AXRole", "AXSheet"));
    let was_front = is_front();
    // In the app that is in front, only another of its windows: a list that opens over one of them would close.
    if was_front && (is_in_use() || !is(&window, "AXSubrole", "AXStandardWindow")) {
        return Ok(());
    }
    hand_over();
    raise(&window);
    if !was_front {
        set_true(&app, "AXFrontmost");
    }
    let until = now_ms() + COMES_MS;
    while !(is_front() && is_in_use()) && now_ms() < until {
        sleep_ms(5.0);
    }
    // A panel that hides with its app comes back with it, and can be over the window. If nothing answers, the click goes.
    let is_other = window_at(at).is_some_and(|now| now != window && is(&now, "AXRole", "AXWindow"));
    if is_other { Err(Rejection::WindowChanged) } else { Ok(()) }
}

/// macOS puts an app to sleep when nobody sees it do anything (App Nap): its waits of milliseconds take seconds, and all of them end
/// at once when something comes in. This one can look like that while it waits for the model, above all if it does not draw its face.
/// From here on it stays awake until it ends. The Mac can go to sleep all the same.
pub fn stay_awake() {
    let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &ns("It listens to the user and works for them"));
    // It would end with it.
    std::mem::forget(activity);
}

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

/// The app ships the Chromium Embedded Framework, like Spotify (OVC).
fn is_chromium_embedded(bundle: &str) -> bool {
    std::path::Path::new(bundle).join("Contents/Frameworks/Chromium Embedded Framework.framework").exists()
}

/// A browser made with Chromium, such as Chrome or Edge: its framework, which has its own name in each one, has the program that
/// draws the pages.
fn is_chromium(bundle: &str) -> bool {
    let entries = |folder: std::path::PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let is_renderer = |path: std::path::PathBuf| path.to_string_lossy().ends_with(" Helper (Renderer).app");
    let frameworks = entries(std::path::Path::new(bundle).join("Contents/Frameworks"));
    frameworks.flat_map(|framework| entries(framework.join("Versions/Current/Helpers"))).any(is_renderer)
}

fn running(pid: Pid) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
}

fn bundle_path(app: &NSRunningApplication) -> Option<String> {
    app.bundleURL().and_then(|u| u.path()).map(|p| p.to_string())
}

fn bundle_id(app: &NSRunningApplication) -> Option<String> {
    app.bundleIdentifier().map(|b| b.to_string())
}

/// Windowed apps (not menu bar apps or background processes).
fn regular_apps() -> Vec<Retained<NSRunningApplication>> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .collect()
}

/// The running app is this one.
fn is_app(running: &NSRunningApplication, app: &AppLaunch) -> bool {
    bundle_path(running).is_some_and(|p| p == app.launch) || (app.process.is_some() && bundle_id(running) == app.process)
}

/// Its processes, if it is running.
fn pids(app: &AppLaunch) -> Vec<Pid> {
    regular_apps().iter().filter(|a| is_app(a, app)).map(|a| a.processIdentifier() as Pid).collect()
}

pub struct MacDesktop {
    own: Pid,
    frames: Arc<MacFrames>,
    /// The most recently read elements, by their `key`.
    elements: Mutex<VecDeque<(String, Sendable<CFRetained<AXUIElement>>)>>,
    /// Apps that have already been asked for their accessibility tree (OVC, AccessibilityTreeSwitch), with each
    /// attribute.
    asked_manual: Mutex<HashSet<Pid>>,
    asked_voice_over: Mutex<HashSet<Pid>>,
    /// The capsule arrives later: it is created with the desktop already running.
    capsule: OnceLock<Arc<Capsule>>,
}

impl MacDesktop {
    pub fn new(frames: Arc<MacFrames>) -> MacDesktop {
        MacDesktop {
            own: std::process::id(),
            frames,
            elements: Mutex::new(VecDeque::new()),
            asked_manual: Mutex::new(HashSet::new()),
            asked_voice_over: Mutex::new(HashSet::new()),
            capsule: OnceLock::new(),
        }
    }

    pub fn set_capsule(&self, capsule: Arc<Capsule>) {
        let _ = self.capsule.set(capsule);
    }

    fn element_ref(&self, element: &CFRetained<AXUIElement>) -> ElementRef {
        let pid = pid_of(element).unwrap_or(0);
        let role = string(element, "AXRole").unwrap_or_default();
        let key = key_of(element);
        let mut kept = self.elements.lock().unwrap_or_else(|e| e.into_inner());
        if !kept.iter().any(|(k, _)| *k == key) {
            kept.push_back((key.clone(), Sendable(element.clone())));
            while kept.len() > KEPT_ELEMENTS {
                kept.pop_front();
            }
        }
        ElementRef { pid, role, key }
    }

    fn kept(&self, field: &ElementRef) -> Option<CFRetained<AXUIElement>> {
        let kept = self.elements.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|(k, _)| *k == field.key).map(|(_, e)| e.0.clone())
    }

    /// The element, and a bit above it: a click inside a button usually returns its text or icon (OVC).
    fn describe(&self, start: &CFRetained<AXUIElement>) -> Target {
        let first = self.element_ref(start);
        let mut lineage = Vec::new();
        let mut label = Label::default();
        let mut is_password = false;
        let mut current = Some(start.clone());
        for depth in 0..4 {
            let Some(element) = current else { break };
            let role = string(&element, "AXRole").unwrap_or_default();
            lineage.push(if depth == 0 { first.clone() } else { self.element_ref(&element) });
            if string(&element, "AXSubrole").as_deref() == Some("AXSecureTextField") {
                is_password = true;
            }
            if LABELLED_ROLES.contains(&role.as_str()) {
                let last = if role == "AXStaticText" { "AXValue" } else { "AXTitle" };
                let names = ["AXTitle", "AXDescription", "AXHelp", last];
                label.add(&role, || names.iter().filter_map(|n| string(&element, n)).find(|s| !s.is_empty()).unwrap_or_default());
            }
            current = child(&element, "AXParent");
        }
        Target::with(first, lineage, is_password, label.into_name())
    }

    /// Electron and Chromium Embedded apps have their tree off until someone asks for it: ask each app once. One that
    /// starts, or lacks permission yet, may respond later: ask again (OVC).
    fn expose_tree(&self, pid: Pid) -> bool {
        if pid == 0 || pid == self.own || !self.asked_manual.lock().unwrap_or_else(|e| e.into_inner()).insert(pid) {
            return false;
        }
        let app = application(pid);
        let manual = set_true(&app, "AXManualAccessibility");
        // Chromium Embedded ones, like Spotify, only respond to VoiceOver, which changes how the others behave.
        let result = match running(pid).and_then(|a| bundle_path(&a)) {
            Some(path) if is_chromium_embedded(&path) => {
                let enhanced = set_true(&app, "AXEnhancedUserInterface");
                if [AXError::CannotComplete, AXError::APIDisabled].contains(&enhanced) { enhanced } else { manual }
            }
            _ => manual,
        };
        if [AXError::CannotComplete, AXError::APIDisabled].contains(&result) {
            self.asked_manual.lock().unwrap_or_else(|e| e.into_inner()).remove(&pid);
            return false;
        }
        true
    }

    fn front(&self) -> Option<Retained<NSRunningApplication>> {
        NSWorkspace::sharedWorkspace().frontmostApplication()
    }

    /// Each window from front to back, across all layers except the pointer, including the own ones (OVC,
    /// `WindowList`). The marks do not count: what is clicked is below them.
    fn window_list(&self) -> Vec<WindowStamp> {
        let pointer = i64::from(CGWindowLevelForKey(CGWindowLevelKey::CursorWindowLevelKey));
        let is_marks = |w: &WindowInfo| w.pid == self.own && w.layer == NSScreenSaverWindowLevel as i64;
        window_infos()
            .into_iter()
            .filter(|w| w.layer < pointer && w.alpha > 0.0 && !is_marks(w))
            .map(|w| WindowStamp { id: w.id, pid: w.pid, bounds: w.bounds, is_own: w.pid == self.own, layer: w.layer as i32 })
            .collect()
    }
}

/// A window on screen, as reported by the system. The title only arrives with Screen Recording permission.
pub struct WindowInfo {
    pub id: u64,
    pub pid: Pid,
    pub layer: i64,
    pub alpha: f64,
    pub bounds: Rect,
    pub owner: String,
    pub title: String,
}

/// The windows on screen, from front to back, excluding the desktop ones.
pub fn window_infos() -> Vec<WindowInfo> {
    window_infos_with(CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements)
}

fn window_infos_with(options: CGWindowListOption) -> Vec<WindowInfo> {
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else { return vec![] };
    // SAFETY: CFArray and NSArray are the same object (zero-cost bridge); it lives as long as `list`.
    let array: &NSArray<AnyObject> = unsafe { &*(&*list as *const CFArray).cast::<NSArray<AnyObject>>() };
    let number = |info: &NSDictionary<AnyObject, AnyObject>, key: &str| -> Option<Retained<NSNumber>> {
        info.objectForKey(&ns(key))?.downcast::<NSNumber>().ok()
    };
    let text = |info: &NSDictionary<AnyObject, AnyObject>, key: &str| -> String {
        info.objectForKey(&ns(key)).and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string()).unwrap_or_default()
    };
    let mut out = Vec::new();
    for item in array.iter() {
        let Ok(info) = item.downcast::<NSDictionary<AnyObject, AnyObject>>() else { continue };
        let (Some(id), Some(pid)) = (number(&info, "kCGWindowNumber"), number(&info, "kCGWindowOwnerPID")) else { continue };
        let Some(bounds) =
            info.objectForKey(&ns("kCGWindowBounds")).and_then(|b| b.downcast::<NSDictionary<AnyObject, AnyObject>>().ok())
        else {
            continue;
        };
        let side = |k: &str| number(&bounds, k).map(|n| n.doubleValue());
        let (Some(x), Some(y), Some(w), Some(h)) = (side("X"), side("Y"), side("Width"), side("Height")) else { continue };
        out.push(WindowInfo {
            id: id.integerValue() as u64,
            pid: pid.integerValue() as Pid,
            layer: number(&info, "kCGWindowLayer").map_or(0, |n| n.integerValue() as i64),
            alpha: number(&info, "kCGWindowAlpha").map_or(1.0, |n| n.doubleValue()),
            bounds: Rect::new(x, y, w, h),
            owner: text(&info, "kCGWindowOwnerName"),
            title: text(&info, "kCGWindowName"),
        });
    }
    out
}

/// The process of a window, for the allowlist: its app identifier (or its executable, if not an app), when it
/// started, and its arguments.
fn process_info(pid: Pid) -> Option<super::allow::Proc> {
    let name = running(pid).and_then(|a| bundle_id(&a)).map(|b| b.to_lowercase()).or_else(|| executable_name(pid))?;
    Some(super::allow::Proc { name, started_ms: started_ms(pid), args: process_args(pid) })
}

fn executable_name(pid: Pid) -> Option<String> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is ours and of the stated size.
    let n = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    let path = String::from_utf8_lossy(&buf).into_owned();
    std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().to_lowercase())
}

/// When it started, in ms since 1970.
fn started_ms(pid: Pid) -> Option<f64> {
    // SAFETY: a C struct of integers, for which zeros are valid.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the struct is ours and of the stated size.
    let got = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then(|| info.pbi_start_tvsec as f64 * 1000.0 + info.pbi_start_tvusec as f64 / 1000.0)
}

/// Its arguments. Only those from same-user processes are read; none from others.
fn process_args(pid: Pid) -> Vec<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    // SAFETY: with a null buffer, it only reports the size.
    let asked = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &raw mut size, std::ptr::null_mut(), 0) };
    if asked != 0 || size == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; size];
    // SAFETY: the buffer is ours and of the stated size; the system writes what it wrote into `size`.
    let read = unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0)
    };
    if read != 0 {
        return Vec::new();
    }
    buf.truncate(size);
    super::allow::parse_procargs(&buf)
}

/// An app by its visible name, package name, or identifier (OVC, `findApp`).
fn find_bundle(name: &str) -> Option<String> {
    let wanted = name.to_lowercase().replace(".app", "");
    if let Some(path) = regular_apps()
        .iter()
        .find(|a| a.localizedName().is_some_and(|n| n.to_string().to_lowercase() == wanted))
        .and_then(|a| bundle_path(a))
    {
        return Some(path);
    }
    let files = NSFileManager::defaultManager();
    let home = std::env::var("HOME").map(|h| format!("{h}/Applications")).unwrap_or_default();
    for folder in APP_FOLDERS.iter().copied().chain(std::iter::once(home.as_str())) {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().to_string();
            if !file.ends_with(".app") {
                continue;
            }
            let path = format!("{folder}/{file}");
            let shown = files.displayNameAtPath(&ns(&path)).to_string();
            let names = [file.trim_end_matches(".app").to_string(), shown];
            if names.iter().any(|n| n.to_lowercase().replace(".app", "") == wanted) {
                return Some(path);
            }
        }
    }
    NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&ns(name)).and_then(|u| u.path()).map(|p| p.to_string())
}

impl Desktop for MacDesktop {
    fn target(&self, at: Point) -> Target {
        if !trusted() || !at.x.is_finite() || !at.y.is_finite() {
            return Target::default();
        }
        let Ok(element) = element_at(at) else { return Target::default() };
        let is_of_a_browser = string(&element, OF_CHROMIUM).is_some();
        let target = Target { is_of_a_browser, ..self.describe(&element) };
        // A click usually precedes typing: the tree starts building before the field is read.
        if let Some(pid) = target.pid {
            self.expose_tree(pid);
        }
        target
    }

    fn named(&self, name: &str) -> Vec<Control> {
        let Some(front) = self.front_window().filter(|_| trusted()) else { return Vec::new() };
        self.expose_tree(front.pid);
        // This sets how long each element can take to answer.
        system();
        let elements = Elements::new();
        let found = named(&elements, &front, &self.window_list(), name, LOOK_MS);
        // A browser gives its page only to who asks for it. Looking for what is under the pointer should do, as before each click.
        // If it did not, this does, but it takes some seconds: for the next time.
        let has_chromium = || running(front.pid).and_then(|app| bundle_path(&app)).is_some_and(|path| is_chromium(&path));
        if found.is_empty() && !elements.has_page.get() && has_chromium() {
            self.wake_accessibility(front.pid);
        }
        found
    }

    fn focus(&self) -> Target {
        if !trusted() {
            return Target::default();
        }
        if let Some(front) = self.front() {
            self.expose_tree(front.processIdentifier() as Pid);
        }
        let mut target = child(&system(), "AXFocusedUIElement").map(|e| self.describe(&e)).unwrap_or_default();
        if secure_input() {
            target.is_password = Some(true);
        }
        // Enter presses the window's default button: another button in its place is a different target (OVC).
        if target.label.is_empty() {
            if let Some(button) = self
                .front()
                .and_then(|f| child(&application(f.processIdentifier() as Pid), "AXFocusedWindow"))
                .and_then(|w| child(&w, "AXDefaultButton"))
            {
                target.label = self.describe(&button).label;
            }
        }
        target
    }

    fn focused_element(&self) -> Option<ElementRef> {
        if !trusted() {
            return None;
        }
        child(&system(), "AXFocusedUIElement").map(|e| self.element_ref(&e))
    }

    /// The VoiceOver attribute wakes the hidden tree of almost all web apps: only for those that need it, once each
    /// (OVC).
    fn wake_accessibility(&self, pid: Pid) -> bool {
        if pid == 0 || pid == self.own || !self.asked_voice_over.lock().unwrap_or_else(|e| e.into_inner()).insert(pid) {
            return false;
        }
        let result = set_true(&application(pid), "AXEnhancedUserInterface");
        if [AXError::CannotComplete, AXError::APIDisabled].contains(&result) {
            self.asked_voice_over.lock().unwrap_or_else(|e| e.into_inner()).remove(&pid);
            return false;
        }
        true
    }

    fn display(&self) -> Rect {
        self.frames.display()
    }

    fn front_app(&self) -> Option<AppInfo> {
        self.front().map(|a| AppInfo { pid: a.processIdentifier() as Pid, name: bundle_id(&a) })
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        running(pid).and_then(|a| bundle_id(&a))
    }

    fn windows(&self) -> Vec<WindowStamp> {
        self.window_list()
    }

    /// The one with the keyboard is asked for only if there are several: the app can take its time to answer.
    fn front_window(&self) -> Option<WindowStamp> {
        let front = self.front()?.processIdentifier() as Pid;
        let is_its = |w: &WindowStamp| w.pid == front && w.layer == 0 && !w.is_own && !w.bounds.is_empty();
        let its: Vec<WindowStamp> = self.window_list().into_iter().filter(is_its).collect();
        let is_known = its.len() < 2 || !trusted();
        with_keyboard(&its, if is_known { None } else { child(&application(front), "AXFocusedWindow").and_then(|w| frame(&w)) })
    }

    fn secure_input(&self) -> bool {
        secure_input()
    }

    /// The app is in front only when the user types in it (the capsule does not come to the front on its own).
    fn owns_keyboard(&self) -> bool {
        self.front().is_some_and(|a| a.processIdentifier() as Pid == self.own)
    }

    /// Never from a password field, even with secure input enabled.
    fn text_of(&self, field: &ElementRef) -> Option<String> {
        if !trusted() || secure_input() {
            return None;
        }
        let element = self.kept(field)?;
        if string(&element, "AXSubrole").as_deref() == Some("AXSecureTextField") {
            return None;
        }
        let length = number(&element, "AXNumberOfCharacters")?;
        if length > MAX_FIELD_CHARS {
            return None;
        }
        string(&element, "AXValue")
    }

    fn apps(&self) -> Vec<String> {
        let front = self.front().map(|f| f.processIdentifier());
        let mut names: Vec<String> = Vec::new();
        if let Some(name) = self.front().and_then(|f| f.localizedName()) {
            names.push(name.to_string());
        }
        for app in regular_apps() {
            if Some(app.processIdentifier()) == front {
                continue;
            }
            if let Some(name) = app.localizedName() {
                names.push(name.to_string());
            }
        }
        names
    }

    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        let path = find_bundle(name)?;
        let bundle = NSBundle::bundleWithPath(&ns(&path));
        let process = bundle.as_ref().and_then(|b| b.bundleIdentifier()).map(|b| b.to_string());
        let shown = NSFileManager::defaultManager().displayNameAtPath(&ns(&path)).to_string();
        let name = shown.trim_end_matches(".app").to_string();
        Some(AppLaunch { name, launch: path, process, window: None, only: None })
    }

    /// An app is open once, and opening it again only brings it to the front: the window it has there or, if it has none, the one
    /// that is more in front, that is taken there.
    fn find_app_on(&self, name: &str, display: Rect) -> Option<AppLaunch> {
        let app = self.find_app(name)?;
        let (displays, pids) = (self.frames.places(), pids(&app));
        let its: Vec<WindowInfo> = window_infos()
            .into_iter()
            .filter(|w| pids.contains(&w.pid) && w.layer == 0 && w.alpha > 0.0 && !w.bounds.is_empty())
            .collect();
        let is_there = |w: &&WindowInfo| holding(&displays, &w.bounds).is_some_and(|at| displays[at] == display);
        let window = its.iter().find(is_there).or(its.first()).map(|w| w.id);
        Some(AppLaunch { window, ..app })
    }

    /// Together with the windows that are minimized or hidden, the system lists some that were closed and are kept.
    /// Accessibility only knows the first ones.
    fn out_of_view(&self, app: &AppLaunch) -> Vec<u64> {
        let all = window_infos_with(CGWindowListOption::OptionAll);
        let mut found = Vec::new();
        for pid in pids(app) {
            let open: Vec<Rect> = ax_windows(&application(pid)).iter().filter_map(|w| frame(w)).collect();
            let its = all.iter().filter(|w| w.pid == pid && w.layer == 0);
            found.extend(its.filter(|w| open.iter().any(|place| is_same_place(place, &w.bounds))).map(|w| w.id));
        }
        found
    }

    fn move_window(&self, window: u64, display: Rect) -> Result<(), String> {
        let info = window_infos().into_iter().find(|w| w.id == window).ok_or("the window is gone")?;
        let element = ax_window(info.pid, &info.bounds).ok_or("accessibility does not know the window")?;
        let displays = self.frames.places();
        let from = holding(&displays, &info.bounds).map_or(display, |at| displays[at]);
        let [from, to] = rooms([from, display]);
        at_once(&application(info.pid), || set_frame(&element, moved(&info.bounds, &from, &to)))?;
        raise(&element);
        Ok(())
    }

    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        let window = app.window.and_then(|id| window_infos().into_iter().find(|w| w.id == id));
        if let Some(element) = window.as_ref().and_then(|w| ax_window(w.pid, &w.bounds)) {
            raise(&element);
        }
        let url = NSURL::fileURLWithPath(&ns(&app.launch));
        let (tx, rx) = mpsc::channel::<bool>();
        let tx = Mutex::new(Some(tx));
        let done = RcBlock::new(move |_app: *mut NSRunningApplication, error: *mut NSError| {
            if let Some(tx) = tx.lock().ok().and_then(|mut t| t.take()) {
                let _ = tx.send(error.is_null());
            }
        });
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(&url, &configuration, Some(&done));
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("could not open {}", app.name)),
            Err(_) => Err(format!("{} did not answer when it was opened", app.name)),
        }
    }

    fn is_in_front(&self, app: &AppLaunch) -> bool {
        self.front().is_some_and(|front| is_app(&front, app))
    }

    fn capsule_window(&self) -> Option<u64> {
        self.capsule.get().and_then(|c| c.window())
    }

    fn move_capsule_aside(&self) {
        if let Some(c) = self.capsule.get() {
            c.move_aside();
        }
    }

    /// With `only_new_windows`: everything visible, front to back, including the desktop background and icons, must
    /// belong to the tests (`mac::allow`). The pointer does not count.
    fn screen_is_new(&self, gate: &crate::core::allow::NewWindows, display: Rect) -> Result<(), String> {
        let pointer = i64::from(CGWindowLevelForKey(CGWindowLevelKey::CursorWindowLevelKey));
        let windows: Vec<super::allow::MacWindow> = window_infos_with(CGWindowListOption::OptionOnScreenOnly)
            .into_iter()
            .filter(|w| w.layer < pointer && w.alpha > 0.0)
            .map(|w| super::allow::MacWindow { pid: w.pid, layer: w.layer, alpha: w.alpha, bounds: w.bounds, owner: w.owner })
            .collect();
        if windows.is_empty() {
            return Err("the system listed no windows".into());
        }
        super::allow::check_with(self.own, display, gate, &windows, &process_info)
    }

    fn own_pid(&self) -> Pid {
        self.own
    }

    fn clicked_at(&self) -> Option<Point> {
        super::hooks::last_click().or_else(|| self.pointer())
    }

    fn pointer(&self) -> Option<Point> {
        let at = CGEvent::location(CGEvent::new(None).as_deref());
        Some(Point::new(at.x, at.y))
    }
}
