//! UI Automation: what is under a point and what the keyboard has, if it is a password, and the text of a field to
//! check what was typed. Port of `LiveAccessibility` from OVC (MIT, commit f343f64) over UI Automation, with ideas
//! from `win/ax.rs` of the Freefall client (MIT). A password field is never read.
//!
//! Each thread has its own client (COM MTA). A hung app cannot stop the loop: calls have a short maximum time
//! (`IUIAutomation2`).

use std::cell::RefCell;
use std::collections::VecDeque;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, SAFEARRAY};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationTextPattern, IUIAutomationTreeWalker, IUIAutomationValuePattern, PropertyConditionFlags_IgnoreCase,
    TreeScope_Children, TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
    UIA_FrameworkIdPropertyId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId,
    UIA_MenuItemControlTypeId, UIA_NamePropertyId,
    UIA_ProcessIdPropertyId, UIA_SelectionItemIsSelectedPropertyId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::Interface;

use super::ensure_com;
use crate::core::desktop::{Control, all_named, plain_name, spellings};
use crate::core::geometry::{Point, Rect};
use crate::core::safety::{ElementRef, Label, Pid, Target};

/// A longer field is not read to check what was typed.
const MAX_TEXT: i32 = 20_000;
/// How many ancestors to look at: a click inside a button usually gives its text or its icon.
const LINEAGE: usize = 4;
const REMEMBERED: usize = 32;

/// Names of control types (UIA_*ControlTypeId, 50000 and up).
const CONTROL_TYPES: [&str; 41] = [
    "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem", "List", "Menu", "MenuBar",
    "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider", "Spinner", "StatusBar", "Tab", "TabItem", "Text",
    "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom", "Group", "Thumb", "DataGrid", "DataItem", "Document",
    "SplitButton", "Window", "Pane", "Header", "HeaderItem", "Table", "TitleBar", "Separator", "SemanticZoom", "AppBar",
];

/// What Chrome, Edge and the apps that are made with them say that they are (Chromium, `ax_platform_node_win.h`).
const CHROMIUM: &str = "Chrome";

/// Controls whose name describes what a click does.
const LABELLED: [&str; 12] = [
    "Button", "MenuItem", "Hyperlink", "SplitButton", "Image", "Text", "CheckBox", "RadioButton", "TabItem", "ListItem",
    "TreeItem", "ComboBox",
];

fn role(control_type: i32) -> String {
    CONTROL_TYPES.get((control_type - 50000).max(0) as usize).copied().unwrap_or("Unknown").to_string()
}

struct Client {
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    walker: IUIAutomationTreeWalker,
    /// The last elements seen, to later read the text of the same field.
    seen: VecDeque<(ElementRef, IUIAutomationElement)>,
}

impl Client {
    fn new() -> windows::core::Result<Client> {
        ensure_com();
        // SAFETY: COM is initialized on this thread.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
                let _ = uia2.SetConnectionTimeout(500);
                let _ = uia2.SetTransactionTimeout(400);
            }
            let cache = uia.CreateCacheRequest()?;
            for id in [
                UIA_ControlTypePropertyId, UIA_IsPasswordPropertyId, UIA_ProcessIdPropertyId, UIA_NamePropertyId,
                UIA_FrameworkIdPropertyId,
            ] {
                cache.AddProperty(id)?;
            }
            let walker = uia.ControlViewWalker()?;
            Ok(Client { uia, cache, walker, seen: VecDeque::new() })
        }
    }

    fn remember(&mut self, r: &ElementRef, e: &IUIAutomationElement) {
        if self.seen.iter().any(|(k, _)| k == r) {
            return;
        }
        self.seen.push_back((r.clone(), e.clone()));
        while self.seen.len() > REMEMBERED {
            self.seen.pop_front();
        }
    }

    fn reference(&mut self, e: &IUIAutomationElement) -> Option<ElementRef> {
        let r = identity(e)?;
        self.remember(&r, e);
        Some(r)
    }

    /// What has this name in a window, each one after those that contain it. A menu can write a shortcut after the name of an
    /// entry, so all of its entries are looked at.
    fn named_in(&self, window: HWND, name: &str) -> windows::core::Result<Vec<Control>> {
        let mut named = Vec::new();
        // SAFETY: queries of this client, and reads from the cache of what they give.
        unsafe {
            let cache = self.uia.CreateCacheRequest()?;
            for id in [
                UIA_ControlTypePropertyId, UIA_ProcessIdPropertyId, UIA_NamePropertyId, UIA_BoundingRectanglePropertyId,
                UIA_IsEnabledPropertyId,
            ] {
                cache.AddProperty(id)?;
            }
            let mut wanted = self.uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_MenuItemControlTypeId.0))?;
            for text in spellings(name) {
                let text = VARIANT::from(text.as_str());
                let same = self.uia.CreatePropertyConditionEx(UIA_NamePropertyId, &text, PropertyConditionFlags_IgnoreCase)?;
                wanted = self.uia.CreateOrCondition(&wanted, &same)?;
            }
            let in_sight = self.uia.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?;
            let wanted = self.uia.CreateAndCondition(&in_sight, &wanted)?;
            let found = self.uia.ElementFromHandle(window)?.FindAllBuildCache(TreeScope_Descendants, &wanted, &cache)?;
            for i in 0..found.Length()? {
                let e = found.GetElement(i)?;
                let shown = e.CachedName()?.to_string();
                if plain_name(&shown) != plain_name(name) {
                    continue;
                }
                let r = e.CachedBoundingRectangle()?;
                let bounds = Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64);
                let is_enabled = e.CachedIsEnabled()?.as_bool();
                named.extend(identity(&e).map(|element| Control { name: shown, bounds, is_enabled, element }));
            }
        }
        Ok(named)
    }

    /// The element and a few ancestors: if any is a password, the control name.
    fn describe(&mut self, start: IUIAutomationElement) -> Target {
        let Some(first) = self.reference(&start) else { return Target::default() };
        // SAFETY: a read from the cache of an element of this client.
        let is_of_a_browser = unsafe { start.CachedFrameworkId() }.is_ok_and(|id| id == CHROMIUM);
        let (mut lineage, mut label, mut is_password) = (vec![first.clone()], Label::default(), false);
        let mut current = Some(start);
        for depth in 0..LINEAGE {
            let Some(element) = current.take() else { break };
            // SAFETY: reads from the cache of an element of this client.
            unsafe {
                if element.CachedIsPassword().is_ok_and(|b| b.as_bool()) {
                    is_password = true;
                }
                let role = role(element.CachedControlType().map(|c| c.0).unwrap_or(0));
                if LABELLED.contains(&role.as_str()) {
                    label.add(&role, || element.CachedName().map(|n| n.to_string()).unwrap_or_default());
                }
            }
            if depth > 0 {
                match self.reference(&element) {
                    Some(r) => lineage.push(r),
                    None => break,
                }
            }
            // SAFETY: a walk up the control view, with the same cache.
            current = unsafe { self.walker.GetParentElementBuildCache(&element, &self.cache) }.ok();
        }
        let label: String = label.into_name().chars().take(120).collect();
        Target { is_of_a_browser, ..Target::with(first, lineage, is_password, label) }
    }

    /// The name and process of the first element of one of these types that contains this one (a file in a list, a
    /// menu entry), going up a few levels: in the details view, the point may fall in another column of the row. None
    /// if there is none, or it has no name.
    fn named_ancestor(&self, start: IUIAutomationElement, roles: &[&str]) -> Option<(String, Pid)> {
        let mut current = Some(start);
        for _ in 0..LINEAGE + 2 {
            let element = current.take()?;
            // SAFETY: reads from the cache of an element of this client, and a walk up with the same cache.
            unsafe {
                let r = role(element.CachedControlType().map(|c| c.0).unwrap_or(0));
                if roles.contains(&r.as_str()) {
                    let name = element.CachedName().map(|n| n.to_string()).unwrap_or_default();
                    let pid = element.CachedProcessId().unwrap_or(0) as Pid;
                    return (!name.is_empty()).then_some((name, pid));
                }
                current = self.walker.GetParentElementBuildCache(&element, &self.cache).ok();
            }
        }
        None
    }
}

/// The element of one of these types under a point (or containing what is under it): its name and its process.
pub fn item_at(at: Point, roles: &[&str]) -> Option<(String, Pid)> {
    with_client(None, |c| {
        let pt = POINT { x: at.x.floor() as i32, y: at.y.floor() as i32 };
        // SAFETY: a query with the cache of this client.
        let e = unsafe { c.uia.ElementFromPointBuildCache(pt, &c.cache) }.ok()?;
        c.named_ancestor(e, roles)
    })
}

/// The element of one of these types that has the keyboard, or that contains the one that does.
pub fn focused_item(roles: &[&str]) -> Option<(String, Pid)> {
    with_client(None, |c| {
        // SAFETY: as above.
        let e = unsafe { c.uia.GetFocusedElementBuildCache(&c.cache) }.ok()?;
        c.named_ancestor(e, roles)
    })
}

/// The names of the selection in a window's list (desktop icons), as shown. None if it cannot be read.
pub fn selected_names(list: HWND, most: usize) -> Option<Vec<String>> {
    with_client(None, |c| {
        // SAFETY: queries using this client's cache; the condition and list are released on exit.
        unsafe {
            let root = c.uia.ElementFromHandle(list).ok()?;
            let chosen = c.uia.CreatePropertyCondition(UIA_SelectionItemIsSelectedPropertyId, &VARIANT::from(true)).ok()?;
            let found = root.FindAllBuildCache(TreeScope_Children, &chosen, &c.cache).ok()?;
            let mut names = Vec::new();
            for i in 0..found.Length().ok()?.min(most as i32) {
                if let Ok(name) = found.GetElement(i).and_then(|e| e.CachedName()) {
                    names.push(name.to_string());
                }
            }
            Some(names)
        }
    })
}

/// What has this name in these windows. Nothing if one of them does not answer in time.
pub fn named(windows: &[HWND], name: &str) -> Vec<Control> {
    with_client(Vec::new(), |c| all_named(windows.iter().map(|window| c.named_in(*window, name))))
}

/// Who it is. It has to come with its type and its process in the cache.
fn identity(e: &IUIAutomationElement) -> Option<ElementRef> {
    // SAFETY: reads from the cache of an element.
    let (control, pid) = unsafe { (e.CachedControlType().ok()?.0, e.CachedProcessId().ok()? as u32) };
    Some(ElementRef { pid, role: role(control), key: runtime_id(e)? })
}

fn runtime_id(e: &IUIAutomationElement) -> Option<String> {
    // SAFETY: the integer SAFEARRAY returned by UIA is read and destroyed here.
    unsafe {
        let array: *mut SAFEARRAY = e.GetRuntimeId().ok()?;
        if array.is_null() {
            return None;
        }
        let mut parts = Vec::new();
        if let (Ok(low), Ok(high)) = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1)) {
            for i in low..=high {
                let mut value = 0i32;
                if SafeArrayGetElement(array, &i, &mut value as *mut i32 as *mut _).is_ok() {
                    parts.push(value.to_string());
                }
            }
        }
        let _ = SafeArrayDestroy(array);
        (!parts.is_empty()).then(|| parts.join("."))
    }
}

thread_local! {
    static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };
}

fn with_client<T>(fallback: T, work: impl FnOnce(&mut Client) -> T) -> T {
    CLIENT.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Client::new().ok();
        }
        match slot.as_mut() {
            Some(client) => work(client),
            None => fallback,
        }
    })
}

/// What is under a point on the virtual desktop.
pub fn target_at(at: Point) -> Target {
    with_client(Target::default(), |c| {
        let pt = POINT { x: at.x.floor() as i32, y: at.y.floor() as i32 };
        // SAFETY: a query with the cache of this client.
        match unsafe { c.uia.ElementFromPointBuildCache(pt, &c.cache) } {
            Ok(e) => c.describe(e),
            Err(_) => Target::default(),
        }
    })
}

/// What has the keyboard.
pub fn focus() -> Target {
    with_client(Target::default(), |c| {
        // SAFETY: as above.
        match unsafe { c.uia.GetFocusedElementBuildCache(&c.cache) } {
            Ok(e) => c.describe(e),
            Err(_) => Target::default(),
        }
    })
}

/// Only the identity of what has the keyboard.
pub fn focused_element() -> Option<ElementRef> {
    with_client(None, |c| {
        // SAFETY: as above.
        let e = unsafe { c.uia.GetFocusedElementBuildCache(&c.cache) }.ok()?;
        c.reference(&e)
    })
}

/// The text of a previously seen field. Never a password, nor if it is too long.
pub fn text_of(field: &ElementRef) -> Option<String> {
    with_client(None, |c| {
        let e = c.seen.iter().find(|(k, _)| k == field).map(|(_, e)| e.clone())?;
        // SAFETY: current reads of a live element of this client.
        unsafe {
            if e.CurrentIsPassword().map_or(true, |b| b.as_bool()) {
                return None;
            }
            if let Ok(value) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                let text = value.CurrentValue().ok()?.to_string();
                return (text.chars().count() <= MAX_TEXT as usize).then_some(text);
            }
            let pattern = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
            let text = pattern.DocumentRange().ok()?.GetText(MAX_TEXT + 1).ok()?.to_string();
            (text.chars().count() <= MAX_TEXT as usize).then_some(text)
        }
    })
}
