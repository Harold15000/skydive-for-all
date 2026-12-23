//! The Windows capsule: always on top, centered at the top of the captured monitor, without stealing focus and
//! excluded from capture (`WDA_EXCLUDEFROMCAPTURE`). It shows what the app is doing and displays responses. Click
//! (right or left): write task, hands-free, continue, stop, exit. «Escribir tarea» opens a box below; Enter sends it
//! and Esc closes it.
//!
//! It has its own thread with its own message loop. Other threads only store what needs to be shown and notify.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DIB_RGB_COLORS,
    DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, DeleteObject, DrawTextW, Ellipse,
    EndPaint, FillRect, GetDC, GetStockObject, HDC, HFONT, HGDIOBJ, InvalidateRect, NULL_PEN, PAINTSTRUCT, ReleaseDC,
    SelectObject, SetBkMode, SetDIBitsToDevice, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DispatchMessageW, ES_AUTOHSCROLL,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowTextLengthW, GetWindowTextW, HMENU, HWND_TOPMOST,
    IDC_ARROW, KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG,
    PostMessageW, RegisterClassExW, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CHILD,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};

use super::ensure_com_sta;
use crate::app::{Choice, Screen, TURN_CHOICES};
use crate::companion::{self, Companion, GateState, Pose};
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
const DONE_TIMER: usize = 1;
/// The companion frames while it moves.
const GATE_TIMER: usize = 2;
/// «Done» stays for a while, then goes back to «Ready».
const DONE_MS: u32 = 5_000;
const WIDTH: f64 = 460.0;
const MAX_DETAIL_LINES: i32 = 6;
const PAD: f64 = 12.0;
const TITLE_H: f64 = 20.0;
/// Where the text starts with the color dot.
const TEXT_LEFT: f64 = 32.0;
/// Between the companion's face and the text.
const GATE_GAP: f64 = 8.0;
/// The capsule background: the face blends with it.
const BACKGROUND: [u8; 3] = [30, 31, 34];

/// What the capsule displays.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub title: String,
    pub detail: Option<String>,
    pub tone: Tone,
    pub hands_free: bool,
    pub active: bool,
    pub resumable: bool,
    pub gate: GateState,
    pub companion: Companion,
    /// The custom cursor, for its menu slot.
    pub cursor: Option<bool>,
    /// `max_steps`, for its submenu.
    pub max_turns: usize,
    /// The whole app is on hold.
    pub paused: bool,
    /// The monitor where it goes.
    pub display: Rect,
}

impl View {
    /// «Done» has been on screen long enough: back to «Ready», with its face.
    fn back_to_ready(&mut self) {
        if self.tone == Tone::Success {
            self.title = locale::ui().ready().into();
            self.detail = None;
            self.tone = Tone::Neutral;
            self.gate = GateState::Idle;
        }
    }

    pub fn of(screen: Screen, display: Rect) -> View {
        View {
            title: screen.title,
            detail: screen.detail,
            tone: screen.tone,
            hands_free: screen.hands_free,
            active: screen.active,
            resumable: screen.resumable,
            gate: screen.gate,
            companion: screen.companion,
            cursor: screen.cursor,
            max_turns: screen.max_turns,
            paused: screen.paused,
            display,
        }
    }

    /// Where the text starts, in points: after the face, or after the color dot if the companion is hidden.
    fn text_left(&self) -> f64 {
        if self.companion.shown() { PAD + companion::SIZE + GATE_GAP } else { TEXT_LEFT }
    }
}

/// The face box in pixels: to the left of the title and centered on its line, in whole pixels.
fn gate_box(s: f64) -> (f64, f64, f64) {
    ((PAD * s).round(), ((PAD + TITLE_H / 2.0 - companion::SIZE / 2.0) * s).round(), companion::SIZE * s)
}

/// The companion between frames: its clock, the last thing drawn, and whether its timer is running.
#[derive(Default)]
struct GateDraw {
    clock: companion::Clock,
    pose: Option<Pose>,
    timer: bool,
}

/// Paints the face in `dc` with the current pose, blended with the background. `always`: also if it did not change
/// (when repainting the entire window).
fn draw_gate(dc: HDC, sh: &Shared, view: &View, s: f64, always: bool) {
    let mut g = sh.gate.lock().unwrap_or_else(|e| e.into_inner());
    let pose = g.clock.pose(view.gate, now_ms(), sh.still.load(Ordering::SeqCst));
    if !always && g.pose.as_ref() == Some(&pose) {
        return;
    }
    let (x, y, side) = gate_box(s);
    let m = companion::draw(&pose, x, y, side);
    let color = companion::color(view.tone);
    // 32 bits per pixel: blue in the low byte.
    let px: Vec<u32> = m
        .alpha
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            let color = m.shade(i, color);
            let mix = |k: usize| (f32::from(BACKGROUND[k]) * (1.0 - a) + f32::from(color[k]) * a).round() as u32;
            mix(2) | mix(1) << 8 | mix(0) << 16
        })
        .collect();
    let side_px = m.size as i32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side_px,
            // Negative: top to bottom.
            biHeight: -side_px,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: own pixels of the size stated in the header, in a window DC.
    unsafe {
        SetDIBitsToDevice(
            dc,
            m.left,
            m.top,
            m.size as u32,
            m.size as u32,
            0,
            0,
            0,
            m.size as u32,
            px.as_ptr() as *const core::ffi::c_void,
            &bmi,
            DIB_RGB_COLORS,
        );
    }
    g.pose = Some(pose);
    sh.frames.fetch_add(1, Ordering::Relaxed);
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

type OnChoice = Box<dyn Fn(Choice) + Send + Sync>;

struct Shared {
    view: Mutex<View>,
    /// Changes with each view: the «Done» timer only clears its own.
    seq: AtomicU64,
    bottom: AtomicBool,
    capsule: AtomicIsize,
    task_box: AtomicIsize,
    edit: AtomicIsize,
    /// The font of the box, and the scale that it is for.
    box_font: Mutex<(f64, isize)>,
    /// The window that had keyboard focus before opening the box, to restore it.
    before_box: AtomicIsize,
    thread: AtomicU32,
    on_choice: OnChoice,
    /// Appears in captures (for testing and screen recording). Off by default: the model does not see it.
    in_captures: bool,
    gate: Mutex<GateDraw>,
    /// The companion, without movement: requested by configuration or Windows has animations disabled.
    still: AtomicBool,
    /// How many times the face was drawn, to measure the companion cost.
    frames: AtomicU64,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

fn tone_color(t: Tone) -> COLORREF {
    match t {
        Tone::Neutral => rgb(142, 142, 147),
        Tone::Accent => rgb(10, 132, 255),
        Tone::Warning => rgb(255, 159, 10),
        Tone::Success => rgb(48, 209, 88),
        Tone::Danger => rgb(255, 69, 58),
    }
}

fn font(size: f64, weight: i32) -> HFONT {
    // SAFETY: creates a GDI object that is deleted after use.
    unsafe {
        CreateFontW(
            -(size.round() as i32),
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
            Default::default(),
            0,
            w!("Segoe UI"),
        )
    }
}

fn scale(h: HWND) -> f64 {
    // SAFETY: side-effect-free read.
    let dpi = unsafe { GetDpiForWindow(h) };
    if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }
}

/// Height of the detail text, in lines measured with its font.
fn detail_height(h: HWND, text: &str, width: i32, s: f64) -> i32 {
    // SAFETY: a window DC that is restored; the font is deleted.
    unsafe {
        let dc = GetDC(Some(h));
        let f = font(13.0 * s, 400);
        let old = SelectObject(dc, HGDIOBJ(f.0));
        let mut r = RECT { left: 0, top: 0, right: width, bottom: 0 };
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(dc, &mut buf, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(f.0));
        ReleaseDC(Some(h), dc);
        let line = (18.0 * s).round() as i32;
        (r.bottom - r.top).clamp(0, line * MAX_DETAIL_LINES)
    }
}

/// Size and position of the capsule for the current view.
fn layout(sh: &Shared) {
    let h = hwnd(sh.capsule.load(Ordering::SeqCst));
    if h.0.is_null() {
        return;
    }
    let view = sh.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // It may be going to a monitor with another scale.
    let s = super::monitors::room_at(view.display).map_or_else(|| scale(h), |room| room.scale);
    let width = (WIDTH * s).round() as i32;
    let pad = (12.0 * s).round() as i32;
    let text_left = (view.text_left() * s).round() as i32;
    let title = (20.0 * s).round() as i32;
    let detail = view.detail.as_deref().map_or(0, |d| detail_height(h, d, width - text_left - pad, s));
    let height = pad + title + if detail > 0 { (4.0 * s) as i32 + detail } else { 0 } + pad;
    let d = view.display;
    let x = (d.x + (d.w - width as f64) / 2.0).round() as i32;
    let y = if sh.bottom.load(Ordering::SeqCst) {
        (d.max_y() - height as f64 - 56.0 * s).round() as i32
    } else {
        (d.y + 10.0 * s).round() as i32
    };
    // SAFETY: calls on its own window, from its thread.
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        let radius = (18.0 * s).round() as i32;
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
        SetWindowRgn(h, Some(region), true);
        let _ = InvalidateRect(Some(h), None, true);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let _ = KillTimer(Some(h), DONE_TIMER);
        if view.tone == Tone::Success {
            SetTimer(Some(h), DONE_TIMER, DONE_MS, None);
        }
        // The companion moves with its timer; if it was already running, it continues without losing pace.
        let still = view.companion == Companion::Still || !animations_on();
        sh.still.store(still, Ordering::SeqCst);
        let moving = view.companion.shown() && view.gate.moves() && !still;
        let mut g = sh.gate.lock().unwrap_or_else(|e| e.into_inner());
        if moving && !g.timer {
            SetTimer(Some(h), GATE_TIMER, companion::FRAME_MS as u32, None);
        } else if !moving && g.timer {
            let _ = KillTimer(Some(h), GATE_TIMER);
        }
        g.timer = moving;
    }
    let boxed = hwnd(sh.task_box.load(Ordering::SeqCst));
    if !boxed.0.is_null() {
        let gap = (6.0 * s).round() as i32;
        let box_h = (40.0 * s).round() as i32;
        let box_y = if sh.bottom.load(Ordering::SeqCst) { y - gap - box_h } else { y + height + gap };
        // SAFETY: as above.
        unsafe {
            let _ = SetWindowPos(boxed, Some(HWND_TOPMOST), x, box_y, width, box_h, SWP_NOACTIVATE);
            let edit = hwnd(sh.edit.load(Ordering::SeqCst));
            let _ = SetWindowPos(edit, None, pad / 2, pad / 2, width - pad, box_h - pad, SWP_NOACTIVATE);
            // What is written has the size of its box, also when it goes to a monitor with another scale.
            let mut old = sh.box_font.lock().unwrap_or_else(|e| e.into_inner());
            if old.0 != s {
                let f = font(16.0 * s, 400);
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
                let _ = DeleteObject(HGDIOBJ(old.1 as *mut _));
                *old = (s, f.0 as isize);
            }
        }
    }
}

fn paint(h: HWND, sh: &Shared) {
    let view = sh.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let s = scale(h);
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: standard WM_PAINT painting; each GDI object is deleted.
    unsafe {
        let dc = BeginPaint(h, &mut ps);
        let mut client = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(h, &mut client);
        let bg = CreateSolidBrush(rgb(30, 31, 34));
        FillRect(dc, &client, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        let pad = (12.0 * s).round() as i32;
        let title_h = (20.0 * s).round() as i32;
        if view.companion.shown() {
            draw_gate(dc, sh, &view, s, true);
        } else {
            let dot = (10.0 * s).round() as i32;
            let brush = CreateSolidBrush(tone_color(view.tone));
            let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
            let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
            let dot_x = (14.0 * s).round() as i32;
            let dot_y = pad + (title_h - dot) / 2;
            let _ = Ellipse(dc, dot_x, dot_y, dot_x + dot, dot_y + dot);
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
        SetBkMode(dc, TRANSPARENT);
        let left = (view.text_left() * s).round() as i32;
        let bold = font(15.0 * s, 600);
        let old_font = SelectObject(dc, HGDIOBJ(bold.0));
        SetTextColor(dc, rgb(245, 245, 247));
        let mut r = RECT { left, top: pad, right: client.right - pad, bottom: pad + title_h };
        let mut title: Vec<u16> = view.title.encode_utf16().collect();
        DrawTextW(dc, &mut title, &mut r, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        SelectObject(dc, old_font);
        let _ = DeleteObject(HGDIOBJ(bold.0));
        if let Some(detail) = &view.detail {
            let regular = font(13.0 * s, 400);
            let old_font = SelectObject(dc, HGDIOBJ(regular.0));
            SetTextColor(dc, rgb(200, 200, 205));
            let top = pad + title_h + (4.0 * s) as i32;
            let mut r = RECT { left, top, right: client.right - pad, bottom: client.bottom - pad };
            let mut text: Vec<u16> = detail.encode_utf16().collect();
            DrawTextW(dc, &mut text, &mut r, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
            SelectObject(dc, old_font);
            let _ = DeleteObject(HGDIOBJ(regular.0));
        }
        let _ = EndPaint(h, &ps);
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
    let view = sh.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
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
    if !text.is_empty() && sh.view.lock().unwrap_or_else(|e| e.into_inner()).paused {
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
        WM_PAINT => {
            paint(h, sh);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_RBUTTONUP | WM_LBUTTONUP => {
            menu(h, sh);
            LRESULT(0)
        }
        UPDATE => {
            layout(sh);
            LRESULT(0)
        }
        OPEN_BOX => {
            open_box(sh);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GATE_TIMER => {
            let view = sh.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if view.companion.shown() {
                // SAFETY: a DC of the own window, which is returned.
                unsafe {
                    let dc = GetDC(Some(h));
                    draw_gate(dc, sh, &view, scale(h), false);
                    ReleaseDC(Some(h), dc);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DONE_TIMER => {
            // SAFETY: the timer belongs to this window.
            unsafe {
                let _ = KillTimer(Some(h), DONE_TIMER);
            }
            {
                sh.view.lock().unwrap_or_else(|e| e.into_inner()).back_to_ready();
            }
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
            view: Mutex::new(view),
            seq: AtomicU64::new(0),
            bottom: AtomicBool::new(false),
            capsule: AtomicIsize::new(0),
            task_box: AtomicIsize::new(0),
            edit: AtomicIsize::new(0),
            box_font: Mutex::new((0.0, 0)),
            before_box: AtomicIsize::new(0),
            thread: AtomicU32::new(0),
            on_choice,
            gate: Mutex::new(GateDraw::default()),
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
        {
            let mut v = self.shared.view.lock().unwrap_or_else(|e| e.into_inner());
            if *v == view {
                return;
            }
            *v = view;
        }
        self.shared.seq.fetch_add(1, Ordering::SeqCst);
        self.post(UPDATE);
    }

    /// How many times the companion's face was painted.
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
/// the process used (ms) and how many times the face was painted.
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
            let _ = SetLayeredWindowAttributes(capsule, COLORREF(0), 242, LWA_ALPHA);
            // The model does not see it: it never covers what it is looking at.
            if !sh.in_captures {
                let _ = SetWindowDisplayAffinity(capsule, WDA_EXCLUDEFROMCAPTURE);
            }
            let task_box = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(box_class.as_ptr()),
                PCWSTR(box_title.as_ptr()),
                WS_POPUP | WS_BORDER,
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
