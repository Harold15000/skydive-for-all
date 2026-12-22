//! The custom cursor on Windows: a layered window, click-through, always on top, excluded from captures
//! (`WDA_EXCLUDEFROMCAPTURE`). It lives on its own thread. It only draws while flying or visible; otherwise it is
//! hidden, with no timer: it costs nothing.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, KillTimer, MSG, PostMessageW,
    PostThreadMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SetTimer, SetWindowDisplayAffinity, ShowWindow,
    TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_QUIT, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

use crate::core::clock::now_ms;
use crate::core::geometry::Point;
use crate::cursor::{CursorPose, Flight, draw};

const FLY: u32 = WM_APP + 1;
const TIMER: usize = 1;

struct Shared {
    window: AtomicIsize,
    thread: AtomicU32,
    /// The requested journey and the one currently being shown.
    asked: Mutex<Option<(Point, bool)>>,
    flight: Mutex<Option<Flight>>,
    frames: AtomicU64,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub struct Cursor {
    shared: Arc<Shared>,
}

impl Cursor {
    pub fn start() -> Result<Cursor, String> {
        let shared = Arc::new(Shared {
            window: AtomicIsize::new(0),
            thread: AtomicU32::new(0),
            asked: Mutex::new(None),
            flight: Mutex::new(None),
            frames: AtomicU64::new(0),
        });
        SHARED.set(shared.clone()).map_err(|_| "cursor: there is one already".to_string())?;
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("cursor".into())
            .spawn(move || ui(ready_tx))
            .map_err(|e| format!("cursor: {e}"))?;
        ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "cursor: the thread did not start".to_string())??;
        Ok(Cursor { shared })
    }

    /// Go to `to` (screen pixels). It does not wait: it requests and returns.
    pub fn fly(&self, to: Point, press: bool) {
        *self.shared.asked.lock().unwrap_or_else(|e| e.into_inner()) = Some((to, press));
        let h = HWND(self.shared.window.load(Ordering::SeqCst) as *mut _);
        if !h.0.is_null() {
            // SAFETY: a message to our own window.
            unsafe {
                let _ = PostMessageW(Some(h), FLY, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// How many times it has drawn.
    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        let thread = self.shared.thread.load(Ordering::SeqCst);
        if thread != 0 {
            // SAFETY: Ends the cursor thread's message loop.
            unsafe {
                let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn ui(ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let Some(sh) = SHARED.get() else { return };
    let class = crate::win::wide(concat!(tech_name!(), "-cursor"));
    let made = (|| -> Result<(), String> {
        // SAFETY: A custom class and window, created on this thread, which has its own message loop.
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| format!("cursor: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err("cursor: could not register the window class".into());
            }
            // Click-through and unfocused: it never gets in the way between the click and the app.
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR(class.as_ptr()),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| format!("cursor: {e}"))?;
            // The model does not see it: it never covers what it needs to check.
            let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
            sh.window.store(window.0 as isize, Ordering::SeqCst);
            sh.thread.store(GetCurrentThreadId(), Ordering::SeqCst);
        }
        Ok(())
    })();
    let failed = made.is_err();
    let _ = ready.send(made);
    if failed {
        return;
    }
    let mut msg = MSG::default();
    // SAFETY: The message loop for this thread's window.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(sh) = SHARED.get() else {
        // SAFETY: Anything that is not ours goes to the default handler.
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    };
    match msg {
        FLY => {
            let asked = sh.asked.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((to, press)) = asked {
                let now = now_ms();
                let mut flight = sh.flight.lock().unwrap_or_else(|e| e.into_inner());
                let mut real = POINT::default();
                // SAFETY: A custom exit.
                let pointer = unsafe { GetCursorPos(&mut real) }.ok().map(|_| Point::new(f64::from(real.x), f64::from(real.y)));
                *flight = Some(Flight::next(flight.as_ref(), pointer, to, press, now));
                drop(flight);
                // Draws now and sets the timer for the next change.
                frame(h, sh);
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER => {
            frame(h, sh);
            LRESULT(0)
        }
        // SAFETY: The rest goes to the default handler.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// The window's drawing: it is only redrawn if the scale or ring changes. Moving and leaving do not affect it: the
/// former is the window position and the latter its transparency.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    side: usize,
    scale: f64,
    ring: Option<(f64, f64)>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: The DC and bitmap belong to this thread and no one else uses them.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Option<CursorPose>> = const { RefCell::new(None) };
}

/// The monitor scale of `to`: the cursor has the same point size on all of them.
fn scale_at(to: Point) -> f64 {
    let to = POINT { x: to.x.round() as i32, y: to.y.round() as i32 };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: Own outputs; the monitor leaves the system.
    unsafe {
        let monitor = MonitorFromPoint(to, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    }
    f64::from(dx.max(48)) / 96.0
}

/// A top-to-bottom bitmap of `side` × `side`, in a private DC.
fn surface(side: usize, scale: f64) -> Option<Surface> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side as i32,
            // Negative: top-to-bottom, like the drawing.
            biHeight: -(side as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: A private DC and bitmap; if something fails, what was created is released.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap.into());
        Some(Surface { dc, bitmap, old, bits: bits as *mut u8, side, scale, ring: None })
    }
}

/// A frame: the cursor where it belongs, or the hidden window with no timer if it is done. If nothing changed since
/// the last one, it does nothing; and the timer is set for when something will change.
fn frame(h: HWND, sh: &Shared) {
    let now = now_ms();
    let flight = *sh.flight.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(f), Some(pose)) = (flight, flight.and_then(|f| f.pose(now))) else {
        // SAFETY: The window and timer belong to this thread.
        unsafe {
            let _ = KillTimer(Some(h), TIMER);
            let _ = ShowWindow(h, SW_HIDE);
        }
        SHOWN.with(|s| *s.borrow_mut() = None);
        return;
    };
    if let Some(wait) = f.next_change(now) {
        // SAFETY: A timer for this window, on its thread; the same number replaces the previous one.
        unsafe {
            SetTimer(Some(h), TIMER, wait.ceil() as u32, None);
        }
    }
    if SHOWN.with(|s| *s.borrow() == Some(pose)) {
        return;
    }
    let scale = scale_at(f.to);
    SURFACE.with(|cell| {
        let mut cell = cell.borrow_mut();
        let side = (crate::cursor::BOX * scale).round().max(1.0) as usize;
        if cell.as_ref().is_none_or(|s| s.scale != scale) {
            *cell = surface(side, scale);
            // No drawing yet: let it happen below.
            if let Some(s) = cell.as_mut() {
                s.ring = Some((f64::NAN, f64::NAN));
            }
        }
        let Some(s) = cell.as_mut() else { return };
        let redraw =
            s.ring.map(|r| (r.0.to_bits(), r.1.to_bits())) != pose.ring.map(|r| (r.0.to_bits(), r.1.to_bits()));
        if redraw {
            // The whole drawing, without transparency: the window provides it.
            let (_, pixels) = draw(&CursorPose { opacity: 1.0, ..pose }, scale);
            // SAFETY: The bitmap measures side × side × 4, like the drawing.
            unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), s.bits, pixels.len().min(s.side * s.side * 4)) };
            s.ring = pose.ring;
        }
        let half = (s.side / 2) as i32;
        let at = POINT { x: pose.at.x.round() as i32 - half, y: pose.at.y.round() as i32 - half };
        let size = SIZE { cx: s.side as i32, cy: s.side as i32 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (pose.opacity * 255.0).round().clamp(0.0, 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let origin = POINT::default();
        // If the drawing did not change, it only moves or fades: without sending the drawing to the compositor again.
        let fresh = redraw || SHOWN.with(|v| v.borrow().is_none());
        // SAFETY: The window, DC, and bitmap belong to this thread.
        unsafe {
            let _ = if fresh {
                UpdateLayeredWindow(
                    h,
                    None,
                    Some(&at),
                    Some(&size),
                    Some(s.dc),
                    Some(&origin),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
            } else {
                UpdateLayeredWindow(h, None, Some(&at), None, None, None, COLORREF(0), Some(&blend), ULW_ALPHA)
            };
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        sh.frames.fetch_add(1, Ordering::Relaxed);
    });
    SHOWN.with(|s| *s.borrow_mut() = Some(pose));
}

/// `cursor SEGUNDOS VUELOS`: the cursor alone, with VUELOS trips distributed over SEGUNDOS among four spots around
/// the pointer monitor center. With 0 trips it measures the idle cursor. Returns the process CPU (ms), the frames,
/// and the longest time a trip request call took to return (µs): this is all the cursor adds to the thread that
/// performs the click.
pub fn probe(seconds: f64, flights: u32) -> Result<(f64, u64, f64), String> {
    super::init();
    // With the screen off, the compositor does not compose: it wakes up and waits for it to return.
    super::keep_display_on(true);
    let display = super::capture::pointer_display().ok_or("no monitor")?;
    let cursor = Cursor::start()?;
    crate::core::clock::sleep_ms(3000.0);
    let (cpu, frames) = (super::process_cpu_ms()?, cursor.frames());
    let (cx, cy) = (display.x + display.w / 2.0, display.y + display.h / 2.0);
    let spots = [(-240.0, -120.0), (200.0, -80.0), (160.0, 140.0), (-200.0, 100.0)];
    let gap = seconds * 1000.0 / f64::from(flights.max(1));
    let start = now_ms();
    let mut ask_us: f64 = 0.0;
    for k in 0..flights {
        let (dx, dy) = spots[k as usize % spots.len()];
        let asked = std::time::Instant::now();
        cursor.fly(Point::new(cx + dx, cy + dy), true);
        ask_us = ask_us.max(asked.elapsed().as_secs_f64() * 1e6);
        let next = start + gap * f64::from(k + 1);
        crate::core::clock::sleep_ms((next - now_ms()).max(0.0));
    }
    crate::core::clock::sleep_ms((start + seconds * 1000.0 - now_ms()).max(0.0));
    let measured = (super::process_cpu_ms()? - cpu, cursor.frames() - frames, ask_us);
    cursor.close();
    super::keep_display_on(false);
    Ok(measured)
}
