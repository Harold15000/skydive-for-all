//! The monitors of Windows: where each one is on the desktop, in physical pixels, how big things are drawn on it, and a name that
//! is the same after restarting.

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HWND, LPARAM, LUID, POINT, RECT, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::BOOL;

use crate::core::clock::now_ms;
use crate::core::geometry::Rect;
use crate::core::screens::{Monitor, Room, id_of_interface, ids, name_of};

/// One that has just been plugged in can take a moment to have its name: how often to ask for the ones that are missing, and for
/// how long. Over remote desktop they never come. Until then, one that can be a monitor that is left out is not seen.
const NAMES_AGAIN_MS: f64 = 2_000.0;
const NAMES_GIVE_UP_MS: f64 = 10_000.0;

/// What Windows says at once about a monitor, each time.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// The `HMONITOR`. It lasts until the monitors change.
    handle: isize,
    rect: Rect,
    /// Without the taskbar.
    free: Rect,
    dpi: u32,
    /// The output of the graphics card: «\\.\DISPLAY1». It can be another one after restarting.
    output: String,
}

/// What it is slow to ask, and only changes when the monitors do.
struct Names {
    /// What people call it.
    shown: String,
    /// How the system tells it apart.
    interface: String,
    /// It is the one of a laptop.
    is_built_in: bool,
}

#[derive(Default)]
struct Known {
    places: Vec<Place>,
    monitors: Vec<Monitor>,
    /// Since when they are at these places.
    since: f64,
    /// When to ask for the names again, if some was missing.
    again_at: Option<f64>,
}

/// The monitors there are, without asking for what has not changed.
#[derive(Default)]
pub struct Monitors(Mutex<Known>);

impl Monitors {
    /// The ones plugged in now, each with the handle it has now.
    pub fn now(&self) -> Vec<(HMONITOR, Monitor)> {
        let places = places();
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (now, is_new) = (now_ms(), known.places != places);
        if is_new || known.again_at.is_some_and(|at| now > at) {
            let since = if is_new { now } else { known.since };
            let can_come = now - since < NAMES_GIVE_UP_MS;
            let (monitors, is_complete) = named(&places, can_come);
            let again_at = (!is_complete && can_come).then_some(now + NAMES_AGAIN_MS);
            *known = Known { places, monitors, since, again_at };
        }
        known.places.iter().map(|p| HMONITOR(p.handle as _)).zip(known.monitors.iter().cloned()).collect()
    }

    /// The handle that this one has now. None if it has gone or it is not as it was.
    pub fn handle(&self, monitor: &Monitor) -> Option<HMONITOR> {
        self.now().into_iter().find(|(_, m)| m.is_as(monitor)).map(|(handle, _)| handle)
    }
}

/// The monitor where the pointer is (the primary one if unknown).
pub fn under_pointer() -> HMONITOR {
    let mut at = POINT::default();
    // SAFETY: side-effect-free reads.
    unsafe {
        let _ = GetCursorPos(&mut at);
        MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY)
    }
}

/// The bounds of a monitor, in pixels of the desktop.
pub fn bounds(handle: HMONITOR) -> Option<Rect> {
    place(handle).map(|p| p.rect)
}

/// The monitor that has most of this window or, if it is minimized, of where it was.
pub fn of_window(h: HWND) -> HMONITOR {
    // SAFETY: a read on a window handle; for a stale one it gives the nearest to nothing.
    unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) }
}

/// What a monitor has for the windows.
pub fn room(handle: HMONITOR) -> Option<Room> {
    place(handle).map(|p| room_of(&p))
}

/// The same, for the one at `display`.
pub fn room_at(display: Rect) -> Option<Room> {
    places().iter().find(|p| p.rect == display).map(room_of)
}

fn room_of(place: &Place) -> Room {
    Room { monitor: place.rect, free: place.free, scale: scale(place) }
}

fn scale(place: &Place) -> f64 {
    f64::from(place.dpi) / 96.0
}

unsafe extern "system" fn collect(handle: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    // SAFETY: it is the list of `places`, alive during the call.
    let list = unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) };
    list.push(handle);
    BOOL(1)
}

/// By output, so that two equal monitors always come in the same order.
fn places() -> Vec<Place> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the function only adds to `handles`, which outlives the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut handles as *mut Vec<HMONITOR> as isize)) };
    let mut places: Vec<Place> = handles.into_iter().filter_map(place).collect();
    places.sort_by(|a, b| a.output.cmp(&b.output));
    places
}

fn place(handle: HMONITOR) -> Option<Place> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: a monitor, and a structure with its size; one that is gone fails.
    if !unsafe { GetMonitorInfoW(handle, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
        return None;
    }
    let (mut dpi, mut same) = (96u32, 96u32);
    // SAFETY: a monitor and two outputs of our own.
    let _ = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
    Some(Place {
        handle: handle.0 as isize,
        rect: rect(info.monitorInfo.rcMonitor),
        free: rect(info.monitorInfo.rcWork),
        dpi: dpi.max(48),
        output: text(&info.szDevice),
    })
}

fn rect(r: RECT) -> Rect {
    Rect::new(f64::from(r.left), f64::from(r.top), f64::from(r.right - r.left), f64::from(r.bottom - r.top))
}

/// A text of fixed size, up to its end.
fn text(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_string()
}

/// The monitors at these places, and whether the system said how to tell all of them apart. Over remote desktop it does not: they go
/// by their output. `can_come`: it can still say it, so what they are called is not known.
fn named(places: &[Place], can_come: bool) -> (Vec<Monitor>, bool) {
    let names = names();
    let of = |place: &Place| names.get(&place.output);
    let interfaces: Vec<Option<String>> = places.iter().map(|p| of(p).and_then(|n| id_of_interface(&n.interface))).collect();
    let is_complete = interfaces.iter().all(Option::is_some);
    let raw: Vec<String> = places
        .iter()
        .zip(&interfaces)
        .map(|(place, interface)| {
            interface.clone().unwrap_or_else(|| place.output.rsplit('\\').next().unwrap_or_default().to_string())
        })
        .collect();
    let monitors = places
        .iter()
        .zip(&interfaces)
        .zip(ids(&raw))
        .map(|((place, interface), id)| {
            let names = of(place);
            let told = (interface.is_some() || !can_come).then(|| names.map_or("", |n| &n.shown));
            let name = name_of(told, names.is_some_and(|n| n.is_built_in), &id);
            Monitor { id, name, rect: place.rect, width: place.rect.w as u32, height: place.rect.h as u32, scale: scale(place) }
        })
        .collect();
    (monitors, is_complete)
}

/// The names of the monitors that are on, by their output. An output that shows the same on two gives the first one.
fn names() -> HashMap<String, Names> {
    let mut all = HashMap::new();
    for path in paths() {
        let (from, to) = (&path.sourceInfo, &path.targetInfo);
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, from.adapterId, from.id),
            ..Default::default()
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, to.adapterId, to.id),
            ..Default::default()
        };
        // SAFETY: each structure says in its header what it is and how big.
        let is_known = unsafe {
            DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0 && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0
        };
        if !is_known {
            continue;
        }
        let built_in = [
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
        ];
        all.entry(text(&source.viewGdiDeviceName)).or_insert(Names {
            shown: text(&target.monitorFriendlyDeviceName),
            interface: text(&target.monitorDevicePath),
            is_built_in: built_in.contains(&target.outputTechnology),
        });
    }
    all
}

fn header<T>(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size_of::<T>() as u32, adapterId: adapter, id }
}

/// What each output that is on is connected to.
fn paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    // Between asking how many there are and asking for them, there can be one more.
    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        // SAFETY: two outputs of our own.
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) } != WIN32_ERROR(0) {
            break;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: two lists with the sizes that go with them.
        let result = unsafe {
            QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None)
        };
        if result == WIN32_ERROR(0) {
            paths.truncate(path_count as usize);
            return paths;
        }
        if result != ERROR_INSUFFICIENT_BUFFER {
            break;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With whatever this computer has, also if it is nothing.
    #[test]
    fn each_monitor_has_a_name_and_a_handle() {
        let monitors = Monitors::default();
        let first = monitors.now();
        for (handle, monitor) in &first {
            assert!(!monitor.id.is_empty() && !monitor.id.contains([',', '#']), "{monitor:?}");
            assert_eq!(bounds(*handle), Some(monitor.rect));
            assert_eq!(monitors.handle(monitor), Some(*handle));
            assert_eq!(room_at(monitor.rect).map(|r| r.scale), Some(monitor.scale));
        }
        assert_eq!(monitors.now(), first);
        assert!(named(&places(), false).0.iter().all(|m| !m.name.is_empty()));
    }

    /// Its id is not its own yet, so whoever has left it out by the one that it has would see it.
    #[test]
    fn a_monitor_that_the_system_does_not_know_yet_has_no_name() {
        let rect = Rect::new(9_000.0, 0.0, 100.0, 100.0);
        let new = Place { handle: 0, rect, free: rect, dpi: 96, output: r"\\.\DISPLAY99".into() };
        for (can_come, name) in [(true, ""), (false, "DISPLAY99")] {
            let (monitors, is_complete) = named(std::slice::from_ref(&new), can_come);
            assert_eq!((monitors[0].id.as_str(), monitors[0].name.as_str(), is_complete), ("DISPLAY99", name, false));
        }
    }
}
