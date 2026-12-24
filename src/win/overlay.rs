//! On-screen marks on Windows: a layered window, click-through, always on top, and excluded from captures
//! (`WDA_EXCLUDEFROMCAPTURE`), like the system cursor. It measures the area occupied by the marks, not the whole
//! screen. It runs on its own thread and only works when the marks change or while they appear or fade.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer, MSG, PostMessageW,
    PostThreadMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_HIDE, SW_SHOWNOACTIVATE, SetTimer, SetWindowDisplayAffinity, ShowWindow, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP, WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{MarksView, Shown, out_of_date};
use crate::overlay::{Canvas, Fonts, Where, pace, plan};

const CHANGED: u32 = WM_APP + 1;
/// Toggles whether the window appears in captures (wparam 1: excluded), for the test.
const AFFINITY: u32 = WM_APP + 2;
const TIMER: usize = 1;

struct Shared {
    window: AtomicIsize,
    thread: AtomicU32,
    marks: Mutex<Vec<Shown>>,
    /// The window has been told that they have changed, and it has not looked yet: they can change faster than they are painted.
    is_told: AtomicBool,
    frames: AtomicU64,
    /// How long the last frame took to render and reach the window, in µs.
    last_us: AtomicU64,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub struct Overlay {
    shared: Arc<Shared>,
}

impl Overlay {
    /// The marks window. `hidden_from_captures` is false only for the test that checks if the capture sees it.
    pub fn start(hidden_from_captures: bool) -> Result<Arc<Overlay>, String> {
        let shared = Arc::new(Shared {
            window: AtomicIsize::new(0),
            thread: AtomicU32::new(0),
            marks: Mutex::new(Vec::new()),
            is_told: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            last_us: AtomicU64::new(0),
        });
        SHARED.set(shared.clone()).map_err(|_| "marks: there is already a layer".to_string())?;
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("marks".into())
            .spawn(move || ui(ready_tx, hidden_from_captures))
            .map_err(|e| format!("marks: {e}"))?;
        ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "marks: the thread did not start".to_string())??;
        Ok(Arc::new(Overlay { shared }))
    }

    /// False if it could not be left there.
    fn post(&self, msg: u32, wp: usize) -> bool {
        let h = HWND(self.shared.window.load(Ordering::SeqCst) as *mut _);
        // SAFETY: a message to our own window.
        !h.0.is_null() && unsafe { PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(0)) }.is_ok()
    }

    /// For the test: whether the window appears in captures from now on.
    pub fn set_hidden_from_captures(&self, hidden: bool) {
        self.post(AFFINITY, usize::from(hidden));
    }

    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    pub fn last_frame_us(&self) -> u64 {
        self.shared.last_us.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        let thread = self.shared.thread.load(Ordering::SeqCst);
        if thread != 0 {
            // SAFETY: ends the message loop of the marks thread.
            unsafe {
                let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl MarksView for Overlay {
    fn show(&self, marks: Vec<Shown>) {
        *self.shared.marks.lock().unwrap_or_else(|e| e.into_inner()) = marks;
        if !self.shared.is_told.swap(true, Ordering::SeqCst) && !self.post(CHANGED, 0) {
            self.shared.is_told.store(false, Ordering::SeqCst);
        }
    }
}

thread_local! {
    static FONTS: RefCell<Option<Fonts>> = const { RefCell::new(None) };
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
}

fn ui(ready: std::sync::mpsc::Sender<Result<(), String>>, hidden_from_captures: bool) {
    let Some(sh) = SHARED.get() else { return };
    let class = crate::win::wide(concat!(tech_name!(), "-marks"));
    let made = (|| -> Result<(), String> {
        let fonts = Fonts::load()?;
        FONTS.with(|f| *f.borrow_mut() = Some(fonts));
        // SAFETY: A custom class and window, created on this thread, which has its own message loop.
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| format!("marks: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err("marks: could not register the window class".into());
            }
            // Click-through and unfocused: the user keeps using what is underneath.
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
            .map_err(|e| format!("marks: {e}"))?;
            // The model does not see them: they arrive as a list with each request.
            let _ = SetWindowDisplayAffinity(window, if hidden_from_captures { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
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
    SURFACE.with(|s| *s.borrow_mut() = None);
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(sh) = SHARED.get() else {
        // SAFETY: Anything that is not ours goes to the default handler.
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    };
    match msg {
        CHANGED => {
            // Before looking: what changes from here on is told again.
            sh.is_told.store(false, Ordering::SeqCst);
            frame(h, sh);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER => {
            frame(h, sh);
            LRESULT(0)
        }
        AFFINITY => {
            // SAFETY: the window belongs to this thread.
            unsafe {
                let _ = SetWindowDisplayAffinity(h, if wp.0 == 1 { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
            }
            LRESULT(0)
        }
        // SAFETY: The rest goes to the default handler.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// `marks TIMES`: a red circle in the center of the pointer monitor, observed via the app capture (WGC) with the
/// window included in captures and excluded. Returns the measurement line; it only counts pixels.
pub fn probe(times: u32) -> Result<String, String> {
    use crate::core::clock::sleep_ms;
    use crate::core::screen::settled;
    use crate::overlay::{offsets, probe_mark, probe_offset, red_center, red_pixels};
    super::init();
    // With the screen off, the compositor does not compose: it turns on and off when done.
    super::keep_display_on(true);
    let measured = (|| -> Result<String, String> {
        let display = super::capture::pointer_display().ok_or("no monitor")?;
        let frames = super::capture::WinFrames::start()?;
        let overlay = Overlay::start(false)?;
        let stop = || false;
        let first = settled(&*frames, now_ms() + 200.0, None, 3000.0, &stop).ok_or("the capture gave no images")?;
        let (mark, center) = probe_mark(display);
        let expected = first.geometry.to_image(center);
        let (mut seen, mut excluded, mut off) = (Vec::new(), Vec::new(), Vec::new());
        let mut paint_us = 0;
        for _ in 0..times {
            overlay.set_hidden_from_captures(false);
            overlay.show(mark.clone());
            sleep_ms(300.0);
            let with = settled(&*frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
            seen.push(red_pixels(&with.image, &first.image));
            off.push(probe_offset(red_center(&with.image, &first.image), expected));
            paint_us = paint_us.max(overlay.last_frame_us());
            overlay.set_hidden_from_captures(true);
            sleep_ms(300.0);
            let without = settled(&*frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
            excluded.push(red_pixels(&without.image, &first.image));
            overlay.show(Vec::new());
            sleep_ms(200.0);
        }
        overlay.close();
        Ok(format!(
            "marks times={times} red_in_captures={seen:?} red_excluded={excluded:?} paint_us_max={paint_us} \
frames={} image={}x{} expected_center=[{:.1}, {:.1}] {}\n",
            overlay.frames(),
            first.image.width,
            first.image.height,
            expected.x,
            expected.y,
            offsets(&off)
        ))
    })();
    super::keep_display_on(false);
    measured
}

/// The monitor of a desktop location and its scale: the marks measure the same in points on all of them.
fn place(p: Point) -> Where {
    let at = POINT { x: p.x.round() as i32, y: p.y.round() as i32 };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: our own outputs; the system gives the monitor.
    let monitor = unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        GetMonitorInfoW(monitor, &mut info).as_bool().then_some(info.rcMonitor)
    };
    let monitor = monitor.map_or(Rect::new(0.0, 0.0, 1920.0, 1080.0), |r| {
        Rect::new(f64::from(r.left), f64::from(r.top), f64::from(r.right - r.left), f64::from(r.bottom - r.top))
    });
    Where { monitor, pt: f64::from(dx.max(48)) / 96.0 }
}

/// The entire desktop, to avoid requesting a window larger than it.
fn virtual_screen() -> Rect {
    // SAFETY: side-effect-free reads.
    unsafe {
        Rect::new(
            f64::from(GetSystemMetrics(SM_XVIRTUALSCREEN)),
            f64::from(GetSystemMetrics(SM_YVIRTUALSCREEN)),
            f64::from(GetSystemMetrics(SM_CXVIRTUALSCREEN)),
            f64::from(GetSystemMetrics(SM_CYVIRTUALSCREEN)),
        )
    }
}

/// A top-to-bottom bitmap, in its own DC.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: usize,
    h: usize,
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

fn surface(w: usize, h: usize) -> Option<Surface> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            // Negative: top to bottom, like the canvas.
            biHeight: -(h as i32),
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
        Some(Surface { dc, bitmap, old, bits: bits as *mut u8, w, h })
    }
}

/// Timer for the next visual change: none while the marks stay still.
fn schedule(h: HWND, marks: &[Shown], now: f64, took: f64) {
    let next = out_of_date(marks, now);
    // SAFETY: A timer for this window, on its thread; the same number replaces the previous one.
    unsafe {
        if next.is_finite() {
            SetTimer(Some(h), TIMER, (next - now).max(pace(took)).ceil() as u32, None);
        } else {
            let _ = KillTimer(Some(h), TIMER);
        }
    }
}

/// A frame: the current marks, in a window sized to their footprint, or the hidden window if none are visible (one
/// that just arrived is not yet visible: it appears in subsequent frames).
fn frame(h: HWND, sh: &Shared) {
    let started = std::time::Instant::now();
    let now = now_ms();
    let marks = sh.marks.lock().unwrap_or_else(|e| e.into_inner()).clone();
    schedule(h, &marks, now, sh.last_us.load(Ordering::Relaxed) as f64 / 1000.0);
    let painted = FONTS.with(|fonts| {
        let fonts = fonts.borrow();
        let fonts = fonts.as_ref()?;
        let drawing = plan(&marks, fonts, now, place);
        let b = drawing.bounds?.intersection(&virtual_screen())?;
        let (x0, y0) = (b.x.floor(), b.y.floor());
        let (w, hgt) = ((b.max_x().ceil() - x0) as usize, (b.max_y().ceil() - y0) as usize);
        if w == 0 || hgt == 0 {
            return None;
        }
        let mut canvas = Canvas::new(w, hgt);
        drawing.paint(&mut canvas, fonts, Point::new(x0, y0), 1.0);
        Some((canvas, POINT { x: x0 as i32, y: y0 as i32 }))
    });
    let Some((canvas, at)) = painted else {
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
        SURFACE.with(|s| *s.borrow_mut() = None);
        return;
    };
    SURFACE.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.as_ref().is_none_or(|s| s.w != canvas.w || s.h != canvas.h) {
            *cell = surface(canvas.w, canvas.h);
        }
        let Some(s) = cell.as_ref() else { return };
        // SAFETY: the bitmap is w × h × 4, like the canvas.
        unsafe { std::ptr::copy_nonoverlapping(canvas.px.as_ptr(), s.bits, canvas.px.len().min(s.w * s.h * 4)) };
        let size = SIZE { cx: s.w as i32, cy: s.h as i32 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let origin = POINT::default();
        // SAFETY: The window, DC, and bitmap belong to this thread.
        unsafe {
            let _ = UpdateLayeredWindow(
                h,
                None,
                Some(&at),
                Some(&size),
                Some(s.dc),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        sh.frames.fetch_add(1, Ordering::Relaxed);
    });
    sh.last_us.store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
}
