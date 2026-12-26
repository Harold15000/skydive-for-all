//! The Windows capsule: always on top, centered at the top of the captured monitor, without stealing focus and
//! excluded from capture (`WDA_EXCLUDEFROMCAPTURE`). It shows what the app is doing and displays responses
//! (`crate::capsule`). Click (right or left): write task, hands-free, continue, stop, exit. «Escribir tarea» opens a box below;
//! Enter sends it and Esc closes it.
//!
//! It is a picture that the system composes with its own transparency. It has its own thread with its own message loop. Other
//! threads only store what needs to be shown and notify.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DC_BRUSH, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FillRect, FrameRect, GdiFlush,
    GetStockObject, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect, SelectObject, SetBkColor, SetBkMode, SetDCBrushColor, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DispatchMessageW, ES_AUTOHSCROLL, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowTextLengthW, GetWindowTextW, HMENU, HWND_TOPMOST,
    IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG,
    PostMessageW, RegisterClassExW, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_RBUTTONUP, WM_SETFONT, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_CHILD,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};

use super::ensure_com_sta;
use crate::app::{Choice, Screen, TURN_CHOICES};
use crate::capsule::{
    Backdrop, Canvas, DETAIL_EM, DONE_MS, DOT, Ink, KEY, KEY_EM, Look, Plan, SHADE, Said, TITLE_EM, View, WIDE, dot,
};
use crate::companion::{self, Companion, Pose};
use crate::core::clock::now_ms;
use crate::core::geometry::Rect;
use crate::keys::{VK_ESCAPE, VK_RETURN};
use crate::locale;
use crate::run::hud::Tone;

/// The class of its window, by which another copy of the app finds the one that is open.
pub const CLASS: &str = concat!(tech_name!(), "-capsule");
const UPDATE: u32 = WM_APP + 1;
const OPEN_BOX: u32 = WM_APP + 2;
/// Of the edit controls of Windows: which piece of the text is selected.
const EM_SETSEL: u32 = 0xB1;
/// Of its common controls: the pointer is no longer on the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
const DONE_TIMER: usize = 1;
/// The frames of the drop while it moves.
const GATE_TIMER: usize = 2;
/// At rest, when only the drop is left.
const REST_TIMER: usize = 3;
/// From the edge of the monitor to its paper, at the top and at the bottom.
const MARGIN_TOP: f64 = 10.0;
const MARGIN_BOTTOM: f64 = 56.0;
/// The box where a task is written.
const BOX_H: f64 = 40.0;

/// What is on the screen, and what it takes to paint the next frame. Only of its own thread, which can take long to paint.
#[derive(Default)]
struct Face {
    look: Look,
    clock: companion::Clock,
    /// The last thing painted.
    pose: Option<Pose>,
    base: Option<Base>,
    /// How often its timer rings, while the drop moves.
    every: Option<u32>,
}

/// The capsule without its drop.
struct Base {
    backdrop: Backdrop,
    /// The square of the drop in it, in whole pixels.
    sign: (f64, f64, f64),
    /// Where it is on the screen.
    at: POINT,
}

/// Windows has animations enabled (Settings › Accessibility › Visual effects).
fn animations_on() -> bool {
    let mut on = BOOL(1);
    // SAFETY: reads a setting from its own BOOL.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut BOOL as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on.as_bool()
}

/// Light or dark, as the user has the apps (Settings › Personalization › Colors).
fn look() -> Look {
    let (mut light, mut size) = (1u32, size_of::<u32>() as u32);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let to = Some((&raw mut light).cast());
    // SAFETY: reads a number of 4 bytes into its own place.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, to, Some(&mut size)) };
    if read.is_ok() && light == 0 { Look::Night } else { Look::Day }
}

type OnChoice = Box<dyn Fn(Choice) + Send + Sync>;

struct Shared {
    said: Mutex<Said>,
    bottom: AtomicBool,
    capsule: AtomicIsize,
    task_box: AtomicIsize,
    edit: AtomicIsize,
    /// The font of the box, and the scale that it is for.
    box_font: Mutex<(f64, isize)>,
    /// Windows draws the round corners of the box, and its edge.
    is_round: AtomicBool,
    /// The window that had keyboard focus before opening the box, to restore it.
    before_box: AtomicIsize,
    thread: AtomicU32,
    on_choice: OnChoice,
    /// Appears in captures (for testing and screen recording). Off by default: the model does not see it.
    in_captures: bool,
    face: Mutex<Face>,
    /// The drop, without movement: requested by configuration or Windows has animations disabled.
    still: AtomicBool,
    /// How many times the drop was drawn, to measure what it costs.
    frames: AtomicU64,
}

impl Shared {
    /// Not while it paints: whoever acts on the screen has to be able to say so at once.
    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn face(&self) -> MutexGuard<'_, Face> {
        self.face.lock().unwrap_or_else(|e| e.into_inner())
    }
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn color([r, g, b]: [u8; 3]) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// The letters of Windows. The strong ones are a family of their own.
fn font(px: f64, strong: bool) -> HFONT {
    let (name, weight) = if strong { (w!("Segoe UI Semibold"), 600) } else { (w!("Segoe UI"), 400) };
    // SAFETY: creates a GDI object that is deleted after use.
    unsafe {
        CreateFontW(
            -(px.round() as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            Default::default(),
            Default::default(),
            Default::default(),
            ANTIALIASED_QUALITY,
            0,
            name,
        )
    }
}

fn scale(h: HWND) -> f64 {
    // SAFETY: side-effect-free read.
    let dpi = unsafe { GetDpiForWindow(h) };
    if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
}

/// Lends a black picture of `w` × `h` pixels to paint on, with its bytes: blue, green, red and how opaque, from top to bottom.
fn with_picture<T>(w: usize, h: usize, paint: impl FnOnce(HDC, &mut [u8]) -> T) -> Option<T> {
    if w == 0 || h == 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            // Negative: top to bottom.
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a DC and a bitmap of its own, which end here; the bytes are the ones of the bitmap, w × h × 4.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let done = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok().filter(|_| !bits.is_null()).map(|bitmap| {
            let old = SelectObject(dc, bitmap.into());
            let done = paint(dc, std::slice::from_raw_parts_mut(bits as *mut u8, w * h * 4));
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            done
        });
        let _ = DeleteDC(dc);
        done
    }
}

/// Uses the letters of the system on `dc`.
fn with_font<T>(dc: HDC, px: f64, strong: bool, paint: impl FnOnce() -> T) -> T {
    // SAFETY: the DC is alive, and it gets back the font that it had before this one is deleted.
    unsafe {
        let f = font(px, strong);
        let old = SelectObject(dc, f.into());
        let done = paint();
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        done
    }
}

/// How much room a text takes, in pixels, in lines of `width` at most.
fn measure(text: &str, px: f64, width: f64) -> (f64, f64) {
    with_picture(1, 1, |dc, _| {
        with_font(dc, px, false, || {
            let mut r = RECT { right: width as i32, ..Default::default() };
            let mut letters: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: only measures.
            unsafe { DrawTextW(dc, &mut letters, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX) };
            (f64::from(r.right - r.left), f64::from(r.bottom - r.top))
        })
    })
    .unwrap_or_default()
}

/// Writes with the letters of the system, which know nothing of transparency: white on black in a picture of their own, and how white
/// each pixel is says how much ink it takes.
fn write(c: &mut Canvas, text: &str, r: Rect, (px, strong): (f64, bool), how: DRAW_TEXT_FORMAT, ink: Ink) {
    let (left, top) = (r.x.round() as i32, r.y.round() as i32);
    let (w, h) = (r.w.ceil().max(0.0) as usize, r.h.ceil().max(0.0) as usize);
    with_picture(w, h, |dc, bytes| {
        with_font(dc, px, strong, || {
            let mut area = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            let mut letters: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: on its own picture; the system ends before its bytes are read.
            unsafe {
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, color([255; 3]));
                DrawTextW(dc, &mut letters, &mut area, how | DT_NOPREFIX);
                let _ = GdiFlush();
            }
        });
        for (i, p) in bytes.chunks_exact(4).enumerate() {
            c.blend(left + (i % w) as i32, top + (i / w) as i32, (ink.0, ink.1 * f32::from(p[1]) / 255.0));
        }
    });
}

/// Paints what `view` says, without the drop, at `s` pixels per point.
fn draw(view: &View, open: bool, hints: bool, look: Look, s: f64) -> (Canvas, Plan) {
    let detail = view.says(hints).unwrap_or_default();
    let plan = if open {
        let key = view.active.then(|| measure(KEY, KEY_EM * s, 1000.0).0 / s);
        let tall = |width: f64| if detail.is_empty() { 0.0 } else { measure(detail, DETAIL_EM * s, width * s).1 / s };
        // Its lines are as tall as its letters say, which is not the same at every scale.
        Plan::open(view.companion, key, measure(KEY, DETAIL_EM * s, 1000.0).1 / s, tall)
    } else {
        Plan::closed(view.companion)
    };
    let (side, top, bottom) = SHADE;
    let px = |v: f64| (v * s).round().max(1.0) as usize;
    let mut c = Canvas::new(px(plan.w + 2.0 * side), px(plan.h + top + bottom));
    let (left, over) = ((side * s).round(), (top * s).round());
    let at = |r: Rect| Rect::new(left + r.x * s, over + r.y * s, r.w * s, r.h * s);
    c.paper(Rect::new(left, over, (plan.w * s).round(), (plan.h * s).round()), plan.round() * s, look, s);
    if !view.companion.shown() {
        c.rounded(at(plan.sign), DOT / 2.0 * s, dot(view.tone));
    }
    if let Some(r) = plan.title {
        let how = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        write(&mut c, &view.title, at(r), (TITLE_EM * s, true), how, look.ink());
    }
    if let Some(r) = plan.detail {
        write(&mut c, detail, at(r), (DETAIL_EM * s, false), DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS, look.soft());
    }
    if let Some(r) = plan.key {
        c.rounded(at(r), 8.0 * s, look.key());
        c.edge(at(r), 8.0 * s, look, s);
        write(&mut c, KEY, at(r), (KEY_EM * s, false), DT_CENTER | DT_VCENTER | DT_SINGLELINE, look.soft());
    }
    (c, plan)
}

/// Paints the capsule for what it says now, and puts it in its place.
fn layout(sh: &Shared) {
    let h = hwnd(sh.capsule.load(Ordering::SeqCst));
    if h.0.is_null() {
        return;
    }
    let now = now_ms();
    let (view, open, hints, closes) = {
        let said = sh.said();
        (said.view.clone(), said.is_open(now), said.hints(now), said.closes_at(now))
    };
    // It may be going to a monitor with another scale.
    let s = super::monitors::room_at(view.display).map_or_else(|| scale(h), |room| room.scale);
    let is_bottom = sh.bottom.load(Ordering::SeqCst);
    sh.still.store(view.companion == Companion::Still || !animations_on(), Ordering::SeqCst);
    let (side, top, bottom) = SHADE;
    let d = view.display;
    let mut face = sh.face();
    let before = std::mem::replace(&mut face.look, look());
    let is_new_look = before != face.look;
    let (canvas, plan) = draw(&view, open, hints, face.look, s);
    let (w, high) = (canvas.w as i32, canvas.h as i32);
    let x = (d.x + (d.w - f64::from(w)) / 2.0).round() as i32;
    let y = if is_bottom {
        (d.max_y() - f64::from(high) - (MARGIN_BOTTOM - bottom) * s).round() as i32
    } else {
        (d.y + (MARGIN_TOP - top) * s).round() as i32
    };
    let sign = (((plan.sign.x + side) * s).round(), ((plan.sign.y + top) * s).round(), plan.sign.w * s);
    face.base = Some(Base { backdrop: Backdrop::new(canvas), sign, at: POINT { x, y } });
    // Whatever was painted, it is not this.
    face.pose = None;
    drop(face);
    // SAFETY: calls on its own window, from its thread.
    unsafe {
        // Its place, its size and what is in it change at once, with the frame.
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        frame(h, sh);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let timer = |id, ms: Option<f64>| match ms {
            Some(ms) => drop(SetTimer(Some(h), id, ms.max(1.0).ceil() as u32, None)),
            None => drop(KillTimer(Some(h), id)),
        };
        timer(REST_TIMER, closes.map(|at| at - now));
        timer(DONE_TIMER, (view.tone == Tone::Success).then_some(DONE_MS));
    }
    let boxed = hwnd(sh.task_box.load(Ordering::SeqCst));
    if !boxed.0.is_null() {
        let px = |v: f64| (v * s).round() as i32;
        let (box_w, box_h, gap, pad) = (px(WIDE), px(BOX_H), px(2.0), px(6.0));
        let box_x = (d.x + (d.w - f64::from(box_w)) / 2.0).round() as i32;
        let box_y = if is_bottom { y - gap - box_h } else { y + high + gap };
        // SAFETY: as above.
        unsafe {
            let _ = SetWindowPos(boxed, Some(HWND_TOPMOST), box_x, box_y, box_w, box_h, SWP_NOACTIVATE);
            let edit = hwnd(sh.edit.load(Ordering::SeqCst));
            let _ = SetWindowPos(edit, None, 2 * pad, pad + px(2.0), box_w - 4 * pad, box_h - 2 * pad - px(2.0), SWP_NOACTIVATE);
            if is_new_look {
                let _ = InvalidateRect(Some(boxed), None, true);
            }
            // What is written has the size of its box, also when it goes to a monitor with another scale.
            let mut old = sh.box_font.lock().unwrap_or_else(|e| e.into_inner());
            if old.0 != s {
                let f = font(15.0 * s, false);
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
                let _ = DeleteObject(HGDIOBJ(old.1 as *mut _));
                *old = (s, f.0 as isize);
            }
        }
    }
}

/// A frame: the drop on top of the rest, if it does not look as it did, and when the next one is due.
fn frame(h: HWND, sh: &Shared) {
    let (gate, shown) = {
        let said = sh.said();
        (said.view.gate, said.view.companion)
    };
    let (now, still) = (now_ms(), sh.still.load(Ordering::SeqCst));
    let mut face = sh.face();
    let every = face.clock.next(gate, now, if still && shown.shown() { Companion::Still } else { shown }).map(|ms| ms as u32);
    if every != face.every {
        // SAFETY: a timer of this window, on its thread; the same number replaces the previous one.
        unsafe {
            match every {
                Some(ms) => drop(SetTimer(Some(h), GATE_TIMER, ms, None)),
                None => drop(KillTimer(Some(h), GATE_TIMER)),
            }
        }
        face.every = every;
    }
    let pose = face.clock.pose(gate, now, still);
    if face.pose.as_ref() == Some(&pose) {
        return;
    }
    let Some(base) = &mut face.base else { return };
    let drop = shown.shown().then(|| {
        let (x, y, side) = base.sign;
        companion::draw(&pose, x, y, side)
    });
    let (w, high) = base.backdrop.size();
    with_picture(w, high, |dc, bytes| {
        base.backdrop.paint(drop.as_ref(), bytes);
        let size = SIZE { cx: w as i32, cy: high as i32 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let (at, origin) = (base.at, POINT::default());
        // SAFETY: the window belongs to this thread, and the picture lives until it has been sent.
        let _ = unsafe { UpdateLayeredWindow(h, None, Some(&at), Some(&size), Some(dc), Some(&origin), COLORREF(0), Some(&blend), ULW_ALPHA) };
    });
    face.pose = Some(pose);
    sh.frames.fetch_add(1, Ordering::Relaxed);
}

/// The pointer comes to the capsule, or leaves it.
fn point(h: HWND, sh: &Shared, pointed: bool) {
    if !sh.said().point(pointed, now_ms()) {
        return;
    }
    if pointed {
        let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
        // SAFETY: asks for one message, to its own window, when the pointer leaves it.
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }
    layout(sh);
}

/// The paper of the box, and what is written on it.
fn box_colors(sh: &Shared) -> (COLORREF, COLORREF, COLORREF) {
    let look = sh.face().look;
    let paper = look.paper().0;
    let (edge, seen) = look.edge();
    let over: [u8; 3] = std::array::from_fn(|i| (f32::from(paper[i]) * (1.0 - seen) + f32::from(edge[i]) * seen) as u8);
    (color(paper), color(look.ink().0), color(over))
}

/// A brush of a color, that nobody has to delete.
fn brush(dc: HDC, color: COLORREF) -> HBRUSH {
    // SAFETY: the brush of the DC itself, which is of the system.
    unsafe {
        SetDCBrushColor(dc, color);
        HBRUSH(GetStockObject(DC_BRUSH).0)
    }
}

fn choose(choice: Choice) {
    // In another thread: what the app does (for example, exit) can wait for this.
    let _ = std::thread::Builder::new().name("capsule-choice".into()).spawn(move || {
        if let Some(sh) = shared() {
            (sh.on_choice)(choice);
        }
    });
}

fn menu(h: HWND, sh: &Shared) {
    // It stays open while its menu is.
    let view = {
        let mut said = sh.said();
        said.menu = true;
        said.view.clone()
    };
    layout(sh);
    pick(h, sh, &view);
    sh.said().menu = false;
    layout(sh);
}

fn pick(h: HWND, sh: &Shared, view: &View) {
    // SAFETY: its own menu, destroyed when done.
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let lang = locale::ui();
        let menu = lang.menu();
        let append = |flags, id, label: &str| {
            let label = crate::win::wide(label);
            let _ = AppendMenuW(m, flags, id, PCWSTR(label.as_ptr()));
        };
        let works = if view.paused { MF_GRAYED } else { Default::default() };
        append(MF_STRING | works, 1, menu.write);
        append(MF_STRING | works | if view.hands_free { MF_CHECKED } else { Default::default() }, 2, menu.hands_free);
        let shown = if view.companion.shown() { MF_CHECKED } else { Default::default() };
        append(MF_STRING | shown, 6, menu.companion);
        if let Some(on) = view.cursor {
            append(MF_STRING | if on { MF_CHECKED } else { Default::default() }, 7, menu.cursor);
        }
        // Steps per task (`max_steps`): the usual options and, if the configuration says otherwise, that one too.
        let mut turns = TURN_CHOICES.to_vec();
        if !turns.contains(&view.max_turns) {
            turns.push(view.max_turns);
        }
        let steps = CreatePopupMenu().ok();
        if let Some(steps) = steps {
            for (i, t) in turns.iter().enumerate() {
                let label = crate::win::wide(&lang.turn_option(*t));
                let checked = if *t == view.max_turns { MF_CHECKED } else { Default::default() };
                let _ = AppendMenuW(steps, MF_STRING | checked, TURNS_ID + i, PCWSTR(label.as_ptr()));
            }
            append(MF_POPUP, steps.0 as usize, menu.steps);
        }
        append(MF_STRING | if view.resumable { Default::default() } else { MF_GRAYED }, 3, menu.resume);
        append(MF_STRING | if view.active { Default::default() } else { MF_GRAYED }, 4, menu.stop);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append(MF_STRING, 8, menu.settings);
        append(MF_STRING, 9, if view.paused { menu.unpause } else { menu.pause });
        append(MF_STRING, 5, menu.quit);
        let mut at = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut at);
        // When not the front window, the menu does not close on outside click.
        let _ = SetForegroundWindow(h);
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, h, None).0;
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match picked {
            1 => open_box(sh),
            2 => choose(Choice::HandsFree),
            3 => choose(Choice::Continue),
            4 => choose(Choice::Stop),
            5 => choose(Choice::Quit),
            6 => choose(Choice::Companion),
            7 => choose(Choice::Cursor),
            8 => {
                // The window of the panel belongs to another program: this one, which has the click, lets it come forward.
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                choose(Choice::Panel);
            }
            9 => choose(Choice::Pause(!view.paused)),
            n if n >= TURNS_ID as i32 => {
                if let Some(t) = turns.get(n as usize - TURNS_ID) {
                    choose(Choice::MaxTurns(*t));
                }
            }
            _ => {}
        }
    }
}

/// The «Steps per task» options start here in the menu.
const TURNS_ID: usize = 100;

fn open_box(sh: &Shared) {
    let boxed = hwnd(sh.task_box.load(Ordering::SeqCst));
    let edit = hwnd(sh.edit.load(Ordering::SeqCst));
    if boxed.0.is_null() {
        return;
    }
    // SAFETY: calls on own windows, from their thread.
    unsafe {
        let front = GetForegroundWindow();
        if front != boxed && front != hwnd(sh.capsule.load(Ordering::SeqCst)) {
            sh.before_box.store(front.0 as isize, Ordering::SeqCst);
        }
        layout(sh);
        let _ = InvalidateRect(Some(boxed), None, true);
        let _ = ShowWindow(boxed, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(boxed);
        let _ = SetFocus(Some(edit));
        // What was being written when the user went to another window is still there. Selected, typing replaces it.
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    choose(Choice::Typing);
}

/// Closes the box, with nothing left in it, and returns the keyboard to the previous window.
fn close_box(sh: &Shared) {
    let boxed = hwnd(sh.task_box.load(Ordering::SeqCst));
    let edit = hwnd(sh.edit.load(Ordering::SeqCst));
    // SAFETY: as above.
    unsafe {
        let _ = SetWindowTextW(edit, w!(""));
        let _ = ShowWindow(boxed, SW_HIDE);
        let before = hwnd(sh.before_box.swap(0, Ordering::SeqCst));
        if !before.0.is_null() {
            let _ = SetForegroundWindow(before);
        }
    }
}

fn submit(sh: &Shared) {
    let edit = hwnd(sh.edit.load(Ordering::SeqCst));
    // SAFETY: reading the text of an own control.
    let text = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got])
    };
    let text = text.trim().to_string();
    // On hold nothing starts: what is written stays here, below the capsule, which says it, until the app goes on.
    if !text.is_empty() && sh.said().view.paused {
        return;
    }
    close_box(sh);
    if !text.is_empty() {
        choose(Choice::Task(text));
    }
}

unsafe extern "system" fn capsule_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(sh) = shared() else {
        // SAFETY: normal for a window.
        return unsafe { DefWindowProcW(h, msg, wparam, lparam) };
    };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_RBUTTONUP | WM_LBUTTONUP => {
            menu(h, sh);
            LRESULT(0)
        }
        WM_MOUSEMOVE | WM_MOUSELEAVE => {
            point(h, sh, msg == WM_MOUSEMOVE);
            LRESULT(0)
        }
        // The user may have gone from light to dark, or have turned the animations off.
        UPDATE | WM_SETTINGCHANGE => {
            layout(sh);
            LRESULT(0)
        }
        OPEN_BOX => {
            open_box(sh);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GATE_TIMER => {
            frame(h, sh);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DONE_TIMER => {
            sh.said().say(View::back_to_ready, now_ms());
            layout(sh);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REST_TIMER => {
            layout(sh);
            LRESULT(0)
        }
        WM_CLOSE => LRESULT(0),
        // SAFETY: the rest, normal.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn box_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            if let Some(sh) = shared() {
                let (dc, (paper, _, edge)) = (HDC(wparam.0 as *mut _), box_colors(sh));
                let mut r = RECT::default();
                // SAFETY: its own window, on the DC that the message lends.
                unsafe {
                    let _ = GetClientRect(h, &mut r);
                    FillRect(dc, &r, brush(dc, paper));
                    if !sh.is_round.load(Ordering::SeqCst) {
                        FrameRect(dc, &r, brush(dc, edge));
                    }
                }
            }
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let Some(sh) = shared() else { return LRESULT(0) };
            let (dc, (paper, ink, _)) = (HDC(wparam.0 as *mut _), box_colors(sh));
            // SAFETY: the DC of its own control, which the message lends.
            unsafe {
                SetTextColor(dc, ink);
                SetBkColor(dc, paper);
            }
            LRESULT(brush(dc, paper).0 as isize)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            // Clicked outside: the box closes without sending anything, and keeps it. SAFETY: own window.
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
            if let Some(sh) = shared() {
                sh.before_box.store(0, Ordering::SeqCst);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if let Some(sh) = shared() {
                close_box(sh);
            }
            LRESULT(0)
        }
        // SAFETY: the rest, normal.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn register(name: PCWSTR, proc_: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) -> Result<(), String> {
    // SAFETY: a window class with static pointers.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| format!("capsule: {e}"))?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err("capsule: could not register the window class".into());
        }
    }
    Ok(())
}

pub struct Capsule {
    shared: Arc<Shared>,
}

impl Capsule {
    /// Opens the capsule in its thread. One per process.
    pub fn start(mut view: View, on_choice: OnChoice, in_captures: bool) -> Result<Arc<Capsule>, String> {
        view.title = locale::ui().message(&view.title).into();
        let sh = Arc::new(Shared {
            in_captures,
            said: Mutex::new(Said::new(view, now_ms())),
            bottom: AtomicBool::new(false),
            capsule: AtomicIsize::new(0),
            task_box: AtomicIsize::new(0),
            edit: AtomicIsize::new(0),
            box_font: Mutex::new((0.0, 0)),
            is_round: AtomicBool::new(false),
            before_box: AtomicIsize::new(0),
            thread: AtomicU32::new(0),
            on_choice,
            face: Mutex::default(),
            still: AtomicBool::new(false),
            frames: AtomicU64::new(0),
        });
        SHARED.set(sh.clone()).map_err(|_| "capsule: there is one already".to_string())?;
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("capsule".into())
            .spawn(move || ui(ready_tx))
            .map_err(|e| format!("capsule: {e}"))?;
        ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "capsule: the thread did not start".to_string())??;
        Ok(Arc::new(Capsule { shared: sh }))
    }

    pub fn show(&self, view: View) {
        if self.shared.said().say(|v| *v = view, now_ms()) {
            self.post(UPDATE);
        }
    }

    /// How many times the drop was painted.
    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    pub fn window(&self) -> Option<u64> {
        let raw = self.shared.capsule.load(Ordering::SeqCst);
        (raw != 0).then_some(raw as usize as u64)
    }

    /// Top ↔ bottom, to avoid covering where the model wants to click.
    pub fn move_aside(&self) {
        self.shared.bottom.fetch_xor(true, Ordering::SeqCst);
        self.post(UPDATE);
    }

    pub fn open_task_box(&self) {
        self.post(OPEN_BOX);
    }

    fn post(&self, msg: u32) {
        let h = hwnd(self.shared.capsule.load(Ordering::SeqCst));
        if !h.0.is_null() {
            // SAFETY: a message to our own window.
            unsafe {
                let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn close(&self) {
        let thread = self.shared.thread.load(Ordering::SeqCst);
        if thread != 0 {
            // SAFETY: ends the capsule thread's message loop.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                    thread,
                    windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// `companion …`: the capsule alone with `screen` for `seconds`, on the monitor of the pointer. Returns the CPU time
/// the process used (ms) and how many times the drop was painted.
pub fn companion_probe(screen: Screen, seconds: f64) -> Result<(f64, u64), String> {
    super::init();
    // With the screen off, the compositor does not compose: it wakes up and waits for it to return.
    super::keep_display_on(true);
    let display = super::capture::pointer_display().ok_or("no monitor")?;
    let capsule = Capsule::start(View::of(screen, display), Box::new(|_| {}), false)?;
    // The cost of opening it does not count.
    crate::core::clock::sleep_ms(3000.0);
    let (cpu, frames) = (super::process_cpu_ms()?, capsule.frames());
    crate::core::clock::sleep_ms(seconds * 1000.0);
    let measured = (super::process_cpu_ms()? - cpu, capsule.frames() - frames);
    capsule.close();
    super::keep_display_on(false);
    Ok(measured)
}

fn ui(ready: std::sync::mpsc::Sender<Result<(), String>>) {
    ensure_com_sta();
    let Some(sh) = shared() else { return };
    // Class and title names, including the app name (brand.rs).
    let capsule_class = crate::win::wide(CLASS);
    let box_class = crate::win::wide(concat!(tech_name!(), "-task"));
    let capsule_title = crate::win::wide(app_name!());
    let box_title = crate::win::wide(locale::ui().text(concat!("Task for ", app_name!()), concat!("Tarea para ", app_name!())));
    let made = (|| -> Result<(), String> {
        register(PCWSTR(capsule_class.as_ptr()), capsule_proc)?;
        register(PCWSTR(box_class.as_ptr()), box_proc)?;
        // SAFETY: our own windows created on this thread, which has its message loop; the names live for the duration
        // of the calls.
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| format!("capsule: {e}"))?;
            let capsule = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                PCWSTR(capsule_class.as_ptr()),
                PCWSTR(capsule_title.as_ptr()),
                WS_POPUP,
                0,
                0,
                460,
                44,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| format!("capsule: {e}"))?;
            // The model does not see it: it never covers what it is looking at.
            if !sh.in_captures {
                let _ = SetWindowDisplayAffinity(capsule, WDA_EXCLUDEFROMCAPTURE);
            }
            let task_box = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(box_class.as_ptr()),
                PCWSTR(box_title.as_ptr()),
                WS_POPUP,
                0,
                0,
                460,
                40,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| format!("task box: {e}"))?;
            // Windows 11 rounds it, and puts an edge and a shadow around it. The ones before do not, and it says so.
            let round = DWMWCP_ROUND;
            let is_round = DwmSetWindowAttribute(task_box, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of_val(&round) as u32);
            sh.is_round.store(is_round.is_ok(), Ordering::SeqCst);
            if !sh.in_captures {
                let _ = SetWindowDisplayAffinity(task_box, WDA_EXCLUDEFROMCAPTURE);
            }
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                6,
                6,
                448,
                28,
                Some(task_box),
                Some(HMENU(std::ptr::null_mut())),
                Some(instance.into()),
                None,
            )
            .map_err(|e| format!("task box: {e}"))?;
            sh.capsule.store(capsule.0 as isize, Ordering::SeqCst);
            sh.task_box.store(task_box.0 as isize, Ordering::SeqCst);
            sh.edit.store(edit.0 as isize, Ordering::SeqCst);
            sh.thread.store(GetCurrentThreadId(), Ordering::SeqCst);
        }
        layout(sh);
        Ok(())
    })();
    let failed = made.is_err();
    let _ = ready.send(made);
    if failed {
        return;
    }
    let edit = hwnd(sh.edit.load(Ordering::SeqCst));
    let mut msg = MSG::default();
    // SAFETY: the message loop for this thread's windows.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.hwnd == edit && msg.message == WM_KEYDOWN {
                match msg.wParam.0 as u16 {
                    VK_RETURN => {
                        submit(sh);
                        continue;
                    }
                    VK_ESCAPE => {
                        close_box(sh);
                        continue;
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
