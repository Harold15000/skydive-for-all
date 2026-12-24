//! The displays of a Mac: where each one is on the desktop, in points, how many pixels a point has, and a name that is the same
//! after restarting.

use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CFRetained, CFUUID};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode, CGDisplayModelNumber,
    CGDisplaySerialNumber, CGDisplayVendorNumber, CGError, CGEvent, CGGetActiveDisplayList, CGMainDisplayID,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::screens::{Monitor, Room, containing, ids, name_of};

/// More than a Mac can have.
const MAX_DISPLAYS: usize = 32;
/// How often to look again at what can change without any of them moving: the pixels of a point, and what they are called.
const LOOK_AGAIN_MS: f64 = 1_000.0;
/// What the menu bar takes at the top of each display, if the system does not say it in time. Where it is taller, the windows are
/// taken down by themselves.
const MENU_BAR: f64 = 25.0;
/// How long to wait for the main thread, that may be busy.
const ASK_FOR: Duration = Duration::from_millis(200);

// It is of ColorSync, which is part of this framework.
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C-unwind" {
    fn CGDisplayCreateUUIDFromDisplayID(display: CGDirectDisplayID) -> Option<NonNull<CFUUID>>;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A display as it is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// In points, from the top left corner of the main one.
    pub rect: Rect,
    /// The pixels of a point.
    pub scale: f64,
}

/// The ones that are on, from left to right.
pub fn displays() -> Vec<Display> {
    active().into_iter().map(|(id, rect)| Display { rect, scale: scale(id) }).collect()
}

/// The place of each one that is on, from left to right: two equal ones always come in the same order. The main one is always
/// there, also while they sleep.
fn active() -> Vec<(CGDirectDisplayID, Rect)> {
    let mut found = [0; MAX_DISPLAYS];
    let mut count = 0u32;
    // SAFETY: a list with room for as many as it may write, and an output of our own.
    let result = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS as u32, found.as_mut_ptr(), &mut count) };
    if result != CGError::Success || count == 0 {
        (found[0], count) = (CGMainDisplayID(), 1);
    }
    let mut list: Vec<(CGDirectDisplayID, Rect)> = found.iter().take(count as usize).map(|id| (*id, bounds(*id))).collect();
    list.sort_by(|(_, a), (_, b)| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    list
}

fn bounds(id: CGDirectDisplayID) -> Rect {
    let b = CGDisplayBounds(id);
    Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
}

pub fn main_display() -> Rect {
    bounds(CGMainDisplayID())
}

/// What macOS keeps the settings of a display by: two of the same model do not share it, wherever each one is.
fn uuid(id: CGDirectDisplayID) -> Option<String> {
    // SAFETY: it takes any number, and what it returns is an object of our own, or nothing.
    let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(id).map(|uuid| CFRetained::from_raw(uuid)) }?;
    CFUUID::new_string(None, Some(&uuid)).map(|text| text.to_string())
}

fn scale(id: CGDirectDisplayID) -> f64 {
    let mode = CGDisplayCopyDisplayMode(id);
    let (points, pixels) = (CGDisplayMode::width(mode.as_deref()), CGDisplayMode::pixel_width(mode.as_deref()));
    if points > 0 && pixels > 0 { pixels as f64 / points as f64 } else { 1.0 }
}

/// What each of these displays has for the windows, without the menu bar and the Dock. Their places are in points: a window is as
/// big on all of them.
pub fn rooms<const N: usize>(displays: [Rect; N]) -> [Room; N] {
    let (tx, rx) = channel();
    // Only the main thread may ask where the Dock is.
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let (screens, main_height) = (NSScreen::screens(mtm), main_display().h);
        let free = |display: Rect| {
            let screen = screens.iter().find(|s| s.frame() == upwards(display, main_height))?;
            Some(downwards(screen.visibleFrame(), main_height))
        };
        let _ = tx.send(displays.map(free));
    });
    let told = rx.recv_timeout(ASK_FOR).unwrap_or([None; N]);
    let below_menu_bar = |d: Rect| Rect::new(d.x, d.y + MENU_BAR, d.w, (d.h - MENU_BAR).max(0.0));
    std::array::from_fn(|i| {
        let monitor = displays[i];
        Room { monitor, free: told[i].unwrap_or_else(|| below_menu_bar(monitor)), scale: 1.0 }
    })
}

/// A place on the desktop, as AppKit counts it: upwards from the bottom left corner of the main display.
pub fn frame_of(rect: Rect) -> NSRect {
    upwards(rect, main_display().h)
}

fn upwards(rect: Rect, main_height: f64) -> NSRect {
    NSRect::new(NSPoint::new(rect.x, main_height - rect.max_y()), NSSize::new(rect.w, rect.h))
}

/// The other way round: a place of AppKit, as the rest of the system counts it.
fn downwards(frame: NSRect, main_height: f64) -> Rect {
    let NSRect { origin, size } = frame;
    Rect::new(origin.x, main_height - origin.y - size.height, size.width, size.height)
}

/// The screen of AppKit that is this display or, if it has just gone, the main one.
pub fn screen_at(display: Rect, mtm: MainThreadMarker) -> Option<Retained<NSScreen>> {
    let (screens, frame) = (NSScreen::screens(mtm), frame_of(display));
    screens.iter().find(|s| s.frame() == frame).or_else(|| screens.firstObject())
}

#[derive(Default)]
struct Known {
    found: Vec<(CGDirectDisplayID, Rect)>,
    monitors: Vec<Monitor>,
    looked_at: f64,
}

/// The displays there are, without asking for what has not changed.
#[derive(Default)]
pub struct Monitors {
    known: Mutex<Known>,
    /// What people call each one.
    names: Arc<Mutex<HashMap<CGDirectDisplayID, String>>>,
}

impl Monitors {
    /// The ones that are on now, each with the number it has for the system.
    pub fn now(&self) -> Vec<(CGDirectDisplayID, Monitor)> {
        let (found, now) = (active(), now_ms());
        let mut known = lock(&self.known);
        let is_new = known.found != found;
        if is_new {
            // Another one can have the number of one that has gone.
            lock(&self.names).retain(|number, _| found.iter().any(|one| one.0 == *number && known.found.contains(one)));
        }
        if is_new || self.has_news(&known) || now - known.looked_at > LOOK_AGAIN_MS {
            // AppKit can take a moment to know one that has just been plugged in.
            if is_new || !self.has_names(&found) {
                self.ask_for_names(&found);
            }
            *known = Known { monitors: self.named(&found), found, looked_at: now };
        }
        known.found.iter().map(|(id, _)| *id).zip(known.monitors.iter().cloned()).collect()
    }

    /// The number that this one has now. None if it has gone or it is not as it was.
    pub fn number(&self, monitor: &Monitor) -> Option<CGDirectDisplayID> {
        self.now().into_iter().find(|(_, m)| m.is_as(monitor)).map(|(id, _)| id)
    }

    /// The one with the pointer, or the main one.
    pub fn under_pointer(&self) -> Option<Monitor> {
        let at = CGEvent::location(CGEvent::new(None).as_deref());
        let mut monitors = self.now();
        let rects: Vec<Rect> = monitors.iter().map(|(_, m)| m.rect).collect();
        let main = || monitors.iter().position(|(id, _)| *id == CGMainDisplayID());
        let here = containing(&rects, Point::new(at.x, at.y)).or_else(main)?;
        Some(monitors.swap_remove(here).1)
    }

    fn has_names(&self, found: &[(CGDirectDisplayID, Rect)]) -> bool {
        let names = lock(&self.names);
        found.iter().all(|(id, _)| names.contains_key(id))
    }

    /// Whether the name of one that did not have it is there: until then, it can be one that is left out and nobody sees it.
    fn has_news(&self, known: &Known) -> bool {
        let names = lock(&self.names);
        known.found.iter().zip(&known.monitors).any(|((number, _), m)| m.name.is_empty() && names.contains_key(number))
    }

    fn named(&self, found: &[(CGDirectDisplayID, Rect)]) -> Vec<Monitor> {
        let names = lock(&self.names);
        // The vendor, the model and the serial number, that is 0 in some.
        let model = |id: CGDirectDisplayID| {
            format!("{:x}-{:x}-{:x}", CGDisplayVendorNumber(id), CGDisplayModelNumber(id), CGDisplaySerialNumber(id))
        };
        let raw: Vec<String> = found.iter().map(|(id, _)| uuid(*id).unwrap_or_else(|| model(*id))).collect();
        found
            .iter()
            .zip(ids(&raw))
            .map(|((number, rect), id)| {
                let name = name_of(names.get(number).map(String::as_str), CGDisplayIsBuiltin(*number), &id);
                let scale = scale(*number);
                let [width, height] = [rect.w, rect.h].map(|side| (side * scale).round() as u32);
                Monitor { id, name, rect: *rect, width, height, scale }
            })
            .collect()
    }

    /// Only the main thread may ask for them, and nobody waits for it: until then they have none.
    fn ask_for_names(&self, found: &[(CGDirectDisplayID, Rect)]) {
        let (names, found) = (self.names.clone(), found.to_vec());
        DispatchQueue::main().exec_async(move || {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let screens = NSScreen::screens(mtm);
            let name = |rect: Rect| {
                let frame = frame_of(rect);
                screens.iter().find(|s| s.frame() == frame).map(|s| s.localizedName().to_string())
            };
            let told: Vec<_> = found.into_iter().filter_map(|(id, rect)| Some((id, name(rect)?))).collect();
            lock(&names).extend(told);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_counts_from_the_bottom_of_the_main_display() {
        let main = Rect::new(0.0, 0.0, 1512.0, 982.0);
        let frame = |r: Rect| {
            let f = upwards(r, main.h);
            [f.origin.x, f.origin.y, f.size.width, f.size.height]
        };
        assert_eq!(frame(main), [0.0, 0.0, 1512.0, 982.0]);
        // One above it, and one on its left that goes lower.
        assert_eq!(frame(Rect::new(200.0, -1440.0, 2560.0, 1440.0)), [200.0, 982.0, 2560.0, 1440.0]);
        assert_eq!(frame(Rect::new(-1080.0, 0.0, 1080.0, 1920.0)), [-1080.0, -938.0, 1080.0, 1920.0]);
        for place in [main, Rect::new(200.0, -1440.0, 2560.0, 1440.0), Rect::new(-1080.0, 40.0, 1080.0, 1800.0)] {
            assert_eq!(downwards(upwards(place, main.h), main.h), place);
        }
    }

    /// Where the menu bar and the Dock are is not known here: at least, each one is inside its display.
    #[test]
    fn the_room_of_a_display_is_inside_it() {
        for room in rooms([main_display(), Rect::new(9_000.0, 0.0, 100.0, 100.0)]) {
            assert_eq!(room.free.intersection(&room.monitor), Some(room.free), "{room:?}");
        }
    }

    /// With whatever this Mac has.
    #[test]
    fn each_display_has_a_name_and_a_number() {
        let monitors = Monitors::default();
        assert!(monitors.named(&active()).iter().all(|m| m.name.is_empty()), "nobody has asked what they are called");
        let first = monitors.now();
        assert!(!first.is_empty());
        for (number, monitor) in &first {
            assert!(!monitor.id.contains([',', '#']), "{monitor:?}");
            assert_eq!(monitors.number(monitor), Some(*number));
        }
        // They have a name as soon as the main thread answers, also if it does not know what they are called.
        lock(&monitors.names).extend(first.iter().map(|(number, _)| (*number, String::new())));
        assert!(monitors.now().iter().all(|(_, m)| !m.name.is_empty()));
        assert!(monitors.under_pointer().is_some());
        assert!(displays().iter().any(|d| d.rect == main_display()));
    }
}
