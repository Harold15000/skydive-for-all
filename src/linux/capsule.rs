//! The Linux capsule: a Wayland layer (wlr-layer-shell) above everything, centered at the top of the monitor and
//! below reserved bars, that does not grab the keyboard. It shows what the app is doing and displays responses, like
//! the Windows version. A click opens its menu within the same layer: write task, hands-free, continue, stop, exit.
//! If the pointer leaves the menu, it closes shortly.
//!
//! Unlike Windows, it appears in captures: the model sees it (the prompt tells it to) and, if it covers where a click
//! is intended, the core moves it down.
//!
//! It has its own thread and its own connection to the compositor. Other threads store what needs to be shown and
//! wake it with an eventfd.

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use super::outputs::{Output, Outputs};
use super::shm::Shm;
use crate::app::{Choice, Screen, next_turns};
use crate::companion::{self, Companion, GateState, Pose};
use crate::core::clock::now_ms;
use crate::core::geometry::Rect;
use crate::core::screens::{Monitor, holding, in_order};
use crate::locale::ui;
use crate::run::hud::Tone;

/// The layer name: how it is identified in the compositor's layer list.
pub const NAMESPACE: &str = tech_name!();
/// «Done» stays for a while, then goes back to «Ready».
const DONE_MS: f64 = 5_000.0;
/// The menu closes after this delay once the pointer leaves the capsule.
const MENU_LEAVE_MS: f64 = 1_500.0;
/// If the compositor closes it, it opens again when at least this long has gone by since the last time.
const REOPEN_MS: f64 = 1_000.0;
const WIDTH: f64 = 460.0;
const PAD: f64 = 12.0;
const TEXT_LEFT: f64 = 32.0;
/// Between the companion's face and the text.
const GATE_GAP: f64 = 8.0;
const TITLE_H: f64 = 20.0;
const DETAIL_LINE: f64 = 18.0;
const MAX_DETAIL_LINES: usize = 6;
const ITEM_H: f64 = 28.0;
const SEPARATOR_H: f64 = 9.0;
const RADIUS: f64 = 18.0;
const MARGIN_TOP: i32 = 10;
const MARGIN_BOTTOM: i32 = 24;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// What the capsule displays (like on Windows).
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
    /// `max_steps`, for its menu option.
    pub max_turns: usize,
    /// The whole app is on hold.
    pub paused: bool,
    /// The captured monitor.
    pub display: Rect,
}

impl View {
    /// «Done» has been on screen long enough: back to «Ready», with its face.
    fn back_to_ready(&mut self) {
        if self.tone == Tone::Success {
            self.title = ui().ready().into();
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
            max_turns: screen.max_turns,
            paused: screen.paused,
            display,
        }
    }

    /// Where the text starts: after the face, or after the color dot if the companion is hidden.
    fn text_left(&self) -> f64 {
        if self.companion.shown() { PAD + companion::SIZE + GATE_GAP } else { TEXT_LEFT }
    }
}

/// The face box in buffer pixels: left of the title and centered on its line, in whole pixels.
fn gate_box(s: f64) -> (f64, f64, f64) {
    ((PAD * s).round(), ((PAD + TITLE_H / 2.0 - companion::SIZE / 2.0) * s).round(), companion::SIZE * s)
}

type OnChoice = Box<dyn Fn(Choice) + Send + Sync>;

fn tone_color(t: Tone) -> [u8; 3] {
    match t {
        Tone::Neutral => [142, 142, 147],
        Tone::Accent => [10, 132, 255],
        Tone::Warning => [255, 159, 10],
        Tone::Success => [48, 209, 88],
        Tone::Danger => [255, 69, 58],
    }
}

const BACKGROUND: [u8; 3] = [30, 31, 34];
const BACKGROUND_ALPHA: f32 = 242.0 / 255.0;
const TITLE_COLOR: [u8; 3] = [245, 245, 247];
const DETAIL_COLOR: [u8; 3] = [200, 200, 205];
const DISABLED_COLOR: [u8; 3] = [110, 110, 116];
const HOVER: [u8; 3] = [10, 132, 255];

// --- Letters ------------------------------------------------------------------------------------------------------

struct Fonts {
    regular: FontVec,
    bold: FontVec,
}

/// A system font from fontconfig, or the first known one that exists. Also for the marks.
pub(crate) fn find_font(pattern: &str, fallbacks: &[&str]) -> Option<FontVec> {
    let matched = std::process::Command::new("fc-match")
        .args(["-f", "%{file}|%{index}", pattern])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|line| {
            let (file, index) = line.trim().split_once('|')?;
            Some((PathBuf::from(file), index.parse::<u32>().unwrap_or(0)))
        });
    let candidates = matched.into_iter().chain(fallbacks.iter().map(|f| (PathBuf::from(f), 0)));
    for (file, index) in candidates {
        if let Some(font) = std::fs::read(&file).ok().and_then(|bytes| FontVec::try_from_vec_and_index(bytes, index).ok()) {
            return Some(font);
        }
    }
    None
}

impl Fonts {
    fn load() -> Result<Fonts, String> {
        const REGULAR: [&str; 4] = [
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        ];
        const BOLD: [&str; 4] = [
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        ];
        let regular = find_font("sans-serif", &REGULAR).ok_or("capsule: no font found")?;
        let bold = match find_font("sans-serif:bold", &BOLD) {
            Some(f) => f,
            None => find_font("sans-serif", &REGULAR).ok_or("capsule: no font found")?,
        };
        Ok(Fonts { regular, bold })
    }
}

/// The ab_glyph size so the letter measures `em` pixels of body, like a Windows font.
fn px_scale(font: &FontVec, em: f32) -> PxScale {
    let units = font.units_per_em().unwrap_or(1000.0);
    PxScale::from(em * font.height_unscaled() / units)
}

fn measure(font: &FontVec, em: f32, text: &str) -> f32 {
    let scaled = font.as_scaled(px_scale(font, em));
    let mut width = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = scaled.glyph_id(c);
        if let Some(p) = prev {
            width += scaled.kern(p, id);
        }
        width += scaled.h_advance(id);
        prev = Some(id);
    }
    width
}

/// What fits of `text` in `width`, with «…» if truncated.
fn ellipsize(font: &FontVec, em: f32, text: &str, width: f32) -> String {
    if measure(font, em, text) <= width {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() {
        out.pop();
        let candidate = format!("{}…", out.trim_end());
        if measure(font, em, &candidate) <= width {
            return candidate;
        }
    }
    "…".into()
}

/// Splits the text into lines that fit in `width`, up to `max`; the last one has «…» if there is overflow.
fn wrap(font: &FontVec, em: f32, text: &str, width: f32, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if measure(font, em, &candidate) <= width || line.is_empty() {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    while lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.len() > max {
        lines.truncate(max);
        let last = lines.pop().unwrap_or_default();
        lines.push(ellipsize(font, em, &format!("{last}…"), width));
    }
    lines.into_iter().map(|l| ellipsize(font, em, &l, width)).collect()
}

// --- Drawing ------------------------------------------------------------------------------------------------------

/// Premultiplied ARGB pixels.
#[derive(Clone)]
struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

/// A pixel rectangle on the canvas: x, y, width, and height.
type PixelRect = (usize, usize, usize, usize);

impl Canvas {
    fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], alpha: f32) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let p = &mut self.px[y as usize * self.w + x as usize];
        for (i, c) in color.iter().enumerate() {
            p[i] = f32::from(*c) / 255.0 * a + p[i] * (1.0 - a);
        }
        p[3] = a + p[3] * (1.0 - a);
    }

    /// A rounded rectangle with smoothed edges.
    fn rounded(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: [u8; 3], alpha: f32) {
        let (x0, y0, x1, y1) = (x.floor() as i32, y.floor() as i32, (x + w).ceil() as i32, (y + h).ceil() as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                // Distance to the inner rectangle (excluding corners).
                let dx = (x + r - cx).max(cx - (x + w - r)).max(0.0);
                let dy = (y + r - cy).max(cy - (y + h - r)).max(0.0);
                let outside = (dx * dx + dy * dy).sqrt() - r;
                let edge_x = (cx - x).min(x + w - cx);
                let edge_y = (cy - y).min(y + h - cy);
                let coverage = (0.5 - outside).clamp(0.0, 1.0) * (edge_x + 0.5).clamp(0.0, 1.0) * (edge_y + 0.5).clamp(0.0, 1.0);
                self.blend(px, py, color, alpha * coverage);
            }
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, color: [u8; 3]) {
        self.rounded(cx - r, cy - r, 2.0 * r, 2.0 * r, r, color, 1.0);
    }

    /// Writes a line with the baseline at `baseline`.
    fn text(&mut self, font: &FontVec, em: f32, x: f32, baseline: f32, text: &str, color: [u8; 3]) {
        let scale = px_scale(font, em);
        let scaled = font.as_scaled(scale);
        let mut pen = x;
        let mut prev = None;
        for c in text.chars() {
            let id = scaled.glyph_id(c);
            if let Some(p) = prev {
                pen += scaled.kern(p, id);
            }
            let glyph = id.with_scale_and_position(scale, point(pen, baseline));
            pen += scaled.h_advance(id);
            prev = Some(id);
            if let Some(outlined) = font.outline_glyph(glyph) {
                let b = outlined.px_bounds();
                outlined.draw(|gx, gy, coverage| {
                    self.blend(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, color, coverage);
                });
            }
        }
    }

    /// The bytes of wl_shm ARGB8888: in memory B, G, R, A.
    fn write_to(&self, out: &mut [u8]) {
        self.write_rect_to(out, (0, 0, self.w, self.h));
    }

    /// Like `write_to`, but only within a rectangle (the rest of `out` is untouched).
    fn write_rect_to(&self, out: &mut [u8], (x0, y0, w, h): PixelRect) {
        let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = y * self.w + x;
                let p = self.px[i];
                out[i * 4..i * 4 + 4].copy_from_slice(&[to(p[2]), to(p[1]), to(p[0]), to(p[3])]);
            }
        }
    }

    /// The square of the mask within the canvas.
    fn clip(&self, m: &companion::Mask) -> PixelRect {
        let x0 = m.left.clamp(0, self.w as i32) as usize;
        let y0 = m.top.clamp(0, self.h as i32) as usize;
        let x1 = (m.left + m.size as i32).clamp(0, self.w as i32) as usize;
        let y1 = (m.top + m.size as i32).clamp(0, self.h as i32) as usize;
        (x0, y0, x1 - x0, y1 - y0)
    }

    /// Copies the contents of `base` back into `rect`, which is the same size.
    fn restore(&mut self, base: &Canvas, (x0, y0, w, h): PixelRect) {
        for y in y0..y0 + h {
            let row = y * self.w;
            self.px[row + x0..row + x0 + w].copy_from_slice(&base.px[row + x0..row + x0 + w]);
        }
    }

    /// The companion's face, with its color.
    fn paint(&mut self, m: &companion::Mask, color: [u8; 3]) {
        for j in 0..m.size {
            for i in 0..m.size {
                let a = m.alpha[j * m.size + i];
                if a > 0.0 {
                    self.blend(m.left + i as i32, m.top + j as i32, m.shade(j * m.size + i, color), a);
                }
            }
        }
    }
}

// --- Contents ---------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Write,
    HandsFree,
    Companion,
    /// `max_steps`: each click moves to the next option.
    Steps,
    Continue,
    Stop,
    Settings,
    /// The whole app on hold, or back to work.
    Pause,
    Quit,
}

const ITEMS: [Item; 9] = [
    Item::Write,
    Item::HandsFree,
    Item::Companion,
    Item::Steps,
    Item::Continue,
    Item::Stop,
    Item::Settings,
    Item::Pause,
    Item::Quit,
];
/// What comes after the line is about the app, and before it, about the tasks.
const AFTER_LINE: Item = Item::Settings;

impl Item {
    fn label(self, v: &View) -> String {
        let menu = ui().menu();
        match self {
            Item::Write => menu.write.into(),
            Item::HandsFree => menu.hands_free.into(),
            Item::Companion => menu.companion.into(),
            Item::Steps => ui().turns_label(v.max_turns),
            Item::Continue => menu.resume.into(),
            Item::Stop => menu.stop.into(),
            Item::Settings => menu.settings.into(),
            Item::Pause => if v.paused { menu.unpause } else { menu.pause }.into(),
            Item::Quit => menu.quit.into(),
        }
    }

    /// It has a ✓ in front.
    fn checked(self, v: &View) -> bool {
        match self {
            Item::HandsFree => v.hands_free,
            Item::Companion => v.companion.shown(),
            _ => false,
        }
    }

    fn enabled(self, v: &View) -> bool {
        match self {
            Item::Write | Item::HandsFree => !v.paused,
            Item::Continue => v.resumable,
            Item::Stop => v.active,
            _ => true,
        }
    }

    fn choice(self, v: &View) -> Choice {
        match self {
            Item::Write => Choice::Typing,
            Item::HandsFree => Choice::HandsFree,
            Item::Companion => Choice::Companion,
            Item::Steps => Choice::MaxTurns(next_turns(v.max_turns)),
            Item::Continue => Choice::Continue,
            Item::Stop => Choice::Stop,
            Item::Settings => Choice::Panel,
            Item::Pause => Choice::Pause(!v.paused),
            Item::Quit => Choice::Quit,
        }
    }
}

/// Where each item goes, in logical units.
struct Layout {
    detail: Vec<String>,
    /// Height of the top section (title and detail).
    head: f64,
    /// Above each menu option, if open.
    items: Vec<(Item, f64)>,
    height: f64,
}

fn layout(fonts: &Fonts, view: &View, menu: bool) -> Layout {
    let detail = view
        .detail
        .as_deref()
        .map(|d| wrap(&fonts.regular, 13.0, d, (WIDTH - view.text_left() - PAD) as f32, MAX_DETAIL_LINES))
        .unwrap_or_default();
    let head = PAD + TITLE_H + if detail.is_empty() { 0.0 } else { 4.0 + DETAIL_LINE * detail.len() as f64 } + PAD;
    let mut items = Vec::new();
    let mut y = head;
    if menu {
        y += SEPARATOR_H;
        for item in ITEMS {
            if item == AFTER_LINE {
                y += SEPARATOR_H;
            }
            items.push((item, y));
            y += ITEM_H;
        }
        y += 6.0;
    }
    Layout { detail, head, items, height: y }
}

/// Draws the capsule at scale `s` (buffer pixels per logical unit), without the companion face: that is painted on
/// top in each frame (`Ui::render`).
fn draw(fonts: &Fonts, view: &View, menu: bool, hover: Option<Item>, s: f64) -> (Canvas, Layout) {
    let l = layout(fonts, view, menu);
    let (w, h) = ((WIDTH * s).round() as usize, (l.height * s).round() as usize);
    let mut c = Canvas::new(w.max(1), h.max(1));
    let f = |v: f64| (v * s) as f32;
    c.rounded(0.0, 0.0, w as f32, h as f32, f(RADIUS), BACKGROUND, BACKGROUND_ALPHA);
    if !view.companion.shown() {
        c.circle(f(19.0), f(PAD + TITLE_H / 2.0), f(5.0), tone_color(view.tone));
    }
    let left = view.text_left();
    let title = ellipsize(&fonts.bold, f(15.0), &view.title, f(WIDTH - left - PAD));
    c.text(&fonts.bold, f(15.0), f(left), f(PAD + 15.0), &title, TITLE_COLOR);
    for (i, line) in l.detail.iter().enumerate() {
        let baseline = PAD + TITLE_H + 4.0 + DETAIL_LINE * i as f64 + 13.0;
        c.text(&fonts.regular, f(13.0), f(left), f(baseline), line, DETAIL_COLOR);
    }
    if menu {
        let line_y = l.head + SEPARATOR_H / 2.0;
        c.rounded(f(PAD), f(line_y), f(WIDTH - 2.0 * PAD), f(1.0).max(1.0), 0.0, [70, 70, 76], 1.0);
        for &(item, top) in &l.items {
            let enabled = item.enabled(view);
            if item == AFTER_LINE {
                let y = top - SEPARATOR_H / 2.0;
                c.rounded(f(PAD), f(y), f(WIDTH - 2.0 * PAD), f(1.0).max(1.0), 0.0, [70, 70, 76], 1.0);
            }
            if enabled && hover == Some(item) {
                c.rounded(f(6.0), f(top), f(WIDTH - 12.0), f(ITEM_H), f(8.0), HOVER, 0.85);
            }
            let color = if enabled { TITLE_COLOR } else { DISABLED_COLOR };
            c.text(&fonts.regular, f(14.0), f(TEXT_LEFT), f(top + 19.0), &item.label(view), color);
            if item.checked(view) {
                c.text(&fonts.bold, f(14.0), f(13.0), f(top + 19.0), "✓", color);
            }
        }
    }
    (c, l)
}

// --- Wayland ------------------------------------------------------------------------------------------------------

struct Wanted {
    view: View,
    bottom: bool,
    quit: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    wake: OwnedFd,
    visible: AtomicBool,
    /// The last thing sent to the compositor, for `rect`: the core waits for the capsule to have actually moved away
    /// before clicking where it was.
    shown: Mutex<Drawn>,
    on_choice: OnChoice,
    /// How many times it was drawn, to measure the companion cost.
    frames: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn poke(&self) {
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
    }
}

/// What it is like on the screen.
#[derive(Clone, Copy)]
struct Drawn {
    height: f64,
    is_bottom: bool,
    /// The monitor it is on.
    display: Rect,
}

impl Drawn {
    /// Where it is, in logical coordinates, if the compositor placed it where requested (no bars reserving space).
    fn rect(&self) -> Rect {
        let (d, h) = (self.display, self.height);
        let y = if self.is_bottom { d.max_y() - h - f64::from(MARGIN_BOTTOM) } else { d.y + f64::from(MARGIN_TOP) };
        Rect::new(d.x + (d.w - WIDTH) / 2.0, y, WIDTH, h)
    }
}

/// The monitor where it goes: the one at `display`, where the user is; if it is not known, where it already was.
fn home(monitors: &[Monitor], now: Option<&str>, display: Rect) -> Option<String> {
    let monitors = in_order(monitors.to_vec());
    let places: Vec<Rect> = monitors.iter().map(|m| m.rect).collect();
    let user = holding(&places, &display).map(|i| &monitors[i]);
    let same = monitors.iter().find(|m| Some(m.id.as_str()) == now);
    user.or(same).or(monitors.first()).map(|m| m.id.clone())
}

/// The capsule drawn without the face: the canvas, its bytes, and the height; and the canvas of the last frame.
struct Base {
    canvas: Canvas,
    bytes: Vec<u8>,
    height: f64,
    frame: Canvas,
    scale: f64,
}

struct State {
    shared: Arc<Shared>,
    fonts: Fonts,
    outputs: Outputs,
    /// The number of the layer that is open: what still arrives for the previous ones does not count.
    layer: u32,
    /// Integer scale of the monitors where the capsule is (no fractional scale).
    entered: Vec<wl_output::WlOutput>,
    fractional: Option<f64>,
    configured: Option<u32>,
    closed: bool,
    /// Needs to be redrawn.
    dirty: bool,
    view: View,
    bottom: bool,
    menu: bool,
    hover: Option<Item>,
    pointer_at: Option<(f64, f64)>,
    pointer_inside: bool,
    menu_close_at: Option<f64>,
    done_at: Option<f64>,
    items: Vec<(Item, f64)>,
    /// What was just drawn, until sent.
    drawn: Option<Drawn>,
    /// The capsule without the face, to paint only the face in each frame.
    base: Option<Base>,
    /// The companion: its clock, the last thing drawn, when the next frame is due, and whether it needs to be drawn.
    clock: companion::Clock,
    pose: Option<Pose>,
    next_frame: Option<f64>,
    gate_dirty: bool,
    buffers: Vec<(wl_buffer::WlBuffer, Shm, Arc<AtomicBool>)>,
    cursor_shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    pointer: Option<wl_pointer::WlPointer>,
}

impl State {
    fn scale(&self) -> f64 {
        if let Some(s) = self.fractional {
            return s;
        }
        let entered = self.outputs.all.iter().filter(|o| self.entered.contains(&o.output)).map(|o| o.facts.scale).max();
        f64::from(entered.unwrap_or(1).max(1))
    }

    fn choose(&self, choice: Choice) {
        // In another thread: what the app does (for example, exit) can wait for this.
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new().name("capsule-choice".into()).spawn(move || (shared.on_choice)(choice));
    }

    fn click(&mut self) {
        let Some((_, y)) = self.pointer_at else { return };
        if !self.menu {
            self.menu = true;
            self.dirty = true;
            return;
        }
        let picked = self.items.iter().find(|(_, top)| y >= *top && y < top + ITEM_H).map(|(item, _)| *item);
        match picked {
            Some(item) if item.enabled(&self.view) => {
                self.menu = false;
                self.hover = None;
                self.dirty = true;
                let choice = item.choice(&self.view);
                self.choose(choice);
            }
            Some(_) => {}
            None => {
                self.menu = false;
                self.dirty = true;
            }
        }
    }

    fn hover_at(&mut self) {
        let hover = match (self.menu, self.pointer_at) {
            (true, Some((_, y))) => self.items.iter().find(|(_, top)| y >= *top && y < top + ITEM_H).map(|(i, _)| *i),
            _ => None,
        };
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
    }
}

impl AsMut<Outputs> for State {
    fn as_mut(&mut self) -> &mut Outputs {
        &mut self.outputs
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &GlobalListContents, _: &Connection, qh: &QueueHandle<Self>) {
        state.outputs.registry_event(registry, &event, qh);
    }
}

delegate_dispatch!(State: [wl_output::WlOutput: u32] => Outputs);
delegate_dispatch!(State: [zxdg_output_v1::ZxdgOutputV1: u32] => Outputs);
delegate_noop!(State: zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, released: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            released.store(true, Ordering::SeqCst);
        }
    }
}

impl Dispatch<wl_surface::WlSurface, u32> for State {
    fn event(state: &mut Self, _: &wl_surface::WlSurface, event: wl_surface::Event, layer: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if *layer != state.layer {
            return;
        }
        match event {
            wl_surface::Event::Enter { output } => {
                state.entered.push(output);
                state.dirty = true;
            }
            wl_surface::Event::Leave { output } => {
                state.entered.retain(|o| *o != output);
                state.dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        layer: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && *layer == state.layer
        {
            state.fractional = Some(f64::from(scale) / 120.0);
            state.dirty = true;
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        state: &mut Self,
        surface: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        layer: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if *layer != state.layer {
            return;
        }
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                surface.ack_configure(serial);
                state.configured = Some(serial);
                state.dirty = true;
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.closed = true;
                state.shared.visible.store(false, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut Self, pointer: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                if let Some(shapes) = &state.cursor_shapes {
                    let device = shapes.get_pointer(pointer, qh, ());
                    device.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                    device.destroy();
                }
                state.pointer_inside = true;
                state.menu_close_at = None;
                state.pointer_at = Some((surface_x, surface_y));
                state.hover_at();
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.pointer_at = Some((surface_x, surface_y));
                state.hover_at();
            }
            wl_pointer::Event::Leave { .. } => {
                state.pointer_inside = false;
                state.pointer_at = None;
                state.hover_at();
                if state.menu {
                    state.menu_close_at = Some(now_ms() + MENU_LEAVE_MS);
                }
            }
            wl_pointer::Event::Button { button, state: WEnum::Value(wl_pointer::ButtonState::Released), .. }
                if button == BTN_LEFT || button == BTN_RIGHT =>
            {
                state.click();
            }
            _ => {}
        }
    }
}

/// Its layer, on a monitor.
struct Layer {
    monitor: Monitor,
    opened_at: f64,
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    /// The last request to the compositor: logical size and whether it is at the bottom.
    asked: Option<(u32, u32, bool)>,
}

impl Layer {
    fn close(self) {
        if let Some(v) = &self.viewport {
            v.destroy();
        }
        if let Some(f) = &self.fractional {
            f.destroy();
        }
        self.layer.destroy();
        self.surface.destroy();
    }
}

struct Ui {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    /// None while there is no monitor to be on.
    layer: Option<Layer>,
}

fn open(shared: Arc<Shared>, view: View, pick: Option<String>) -> Result<Ui, String> {
    let fonts = Fonts::load()?;
    let conn = super::connect()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("capsule: {e}"))?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor =
        globals.bind(&qh, 1..=4, ()).map_err(|_| "capsule: the compositor has no wl_compositor".to_string())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| "capsule: no wl_shm".to_string())?;
    let layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals
        .bind(&qh, 1..=4, ())
        .map_err(|_| "capsule: the compositor has no layers (wlr-layer-shell)".to_string())?;
    let fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let cursor_shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let mut state = State {
        shared: shared.clone(),
        fonts,
        outputs: Outputs::bind(&globals, &qh),
        layer: 0,
        entered: Vec::new(),
        fractional: None,
        configured: None,
        closed: false,
        dirty: true,
        view,
        bottom: false,
        menu: false,
        hover: None,
        pointer_at: None,
        pointer_inside: false,
        menu_close_at: None,
        done_at: None,
        items: Vec::new(),
        drawn: None,
        base: None,
        clock: companion::Clock::default(),
        pose: None,
        next_frame: None,
        gate_dirty: false,
        buffers: Vec::new(),
        cursor_shapes,
        pointer: None,
    };
    // Without a seat there is no pointer: the capsule is visible, but its menu does not open.
    let _seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
    // Two round trips: the monitors and, after them, their xdg-output data.
    queue.roundtrip(&mut state).map_err(|e| format!("capsule: {e}"))?;
    queue.roundtrip(&mut state).map_err(|e| format!("capsule: {e}"))?;
    let mut ui = Ui { conn, queue, state, compositor, shm, layer_shell, fractional, viewporter, layer: None };
    let monitors = ui.monitors();
    if let Some(id) = home(&monitors, pick.as_deref(), ui.state.view.display) {
        ui.go_to(&id);
        ui.queue.roundtrip(&mut ui.state).map_err(|e| format!("capsule: {e}"))?;
    }
    Ok(ui)
}

impl Ui {
    fn monitors(&self) -> Vec<Monitor> {
        self.state.outputs.all.iter().filter_map(Output::monitor).collect()
    }

    /// Opens its layer on another monitor.
    fn go_to(&mut self, id: &str) {
        if let Some(old) = self.layer.take() {
            old.close();
        }
        let Some(output) = self.state.outputs.named(id) else { return };
        let Some(monitor) = output.monitor() else { return };
        let qh = self.queue.handle();
        let number = self.state.layer + 1;
        let surface = self.compositor.create_surface(&qh, number);
        let kind = zwlr_layer_shell_v1::Layer::Overlay;
        let layer = self.layer_shell.get_layer_surface(&surface, Some(&output.output), kind, NAMESPACE.into(), &qh, number);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        layer.set_exclusive_zone(0);
        let fractional = self.fractional.as_ref().map(|f| f.get_fractional_scale(&surface, &qh, number));
        let viewport = self.viewporter.as_ref().filter(|_| fractional.is_some()).map(|v| v.get_viewport(&surface, &qh, ()));
        let s = &mut self.state;
        (s.layer, s.fractional, s.configured, s.closed, s.dirty) = (number, None, None, false, true);
        s.drawn = None;
        s.entered.clear();
        (s.menu, s.hover, s.pointer_at, s.pointer_inside) = (false, None, None, false);
        s.shared.visible.store(false, Ordering::SeqCst);
        self.layer = Some(Layer { monitor, opened_at: now_ms(), surface, layer, fractional, viewport, asked: None });
        self.ask_size();
        if let Some(l) = &self.layer {
            l.surface.commit();
        }
    }

    /// Stays on the monitor where the user is, and goes to another one if that one is unplugged.
    fn follow(&mut self) {
        let monitors = self.monitors();
        let now = self.layer.as_ref().filter(|l| monitors.contains(&l.monitor)).map(|l| l.monitor.id.clone());
        let home = home(&monitors, now.as_deref(), self.state.view.display);
        if home.is_none() {
            // There is none left: it waits for one.
            if let Some(old) = self.layer.take() {
                old.close();
            }
            self.state.shared.visible.store(false, Ordering::SeqCst);
        }
        // While the user has the pointer on it, it does not move.
        let is_held = now.is_some() && !self.state.closed && (self.state.menu || self.state.pointer_inside);
        let is_there = now.is_some() && now == home && !self.state.closed;
        let is_too_soon = self.state.closed && self.reopen_at().is_some_and(|at| now_ms() < at);
        if let Some(id) = home.filter(|_| !is_held && !is_there && !is_too_soon) {
            self.go_to(&id);
        }
    }

    /// When it can be opened again, if the compositor closed it: it could close it once and again.
    fn reopen_at(&self) -> Option<f64> {
        self.layer.as_ref().filter(|_| self.state.closed).map(|l| l.opened_at + REOPEN_MS)
    }

    /// Asks the compositor for the current size and position, if they changed.
    fn ask_size(&mut self) -> bool {
        let l = layout(&self.state.fonts, &self.state.view, self.state.menu);
        self.state.items = l.items.clone();
        let want = (WIDTH.round() as u32, l.height.round() as u32, self.state.bottom);
        let Some(open) = self.layer.as_mut().filter(|open| open.asked != Some(want)) else { return false };
        open.layer.set_size(want.0, want.1);
        if want.2 {
            open.layer.set_anchor(zwlr_layer_surface_v1::Anchor::Bottom);
            open.layer.set_margin(0, 0, MARGIN_BOTTOM, 0);
        } else {
            open.layer.set_anchor(zwlr_layer_surface_v1::Anchor::Top);
            open.layer.set_margin(MARGIN_TOP, 0, 0, 0);
        }
        open.asked = Some(want);
        true
    }

    /// Draws and sends the capsule. With `gate_only`, only the companion face changes: the rest comes from what is
    /// already drawn, and the compositor is told that only its square changed.
    fn render(&mut self, gate_only: bool) -> Result<(), String> {
        let Some(open) = &self.layer else { return Ok(()) };
        let qh = self.queue.handle();
        let s = self.state.scale();
        if !gate_only || self.state.base.is_none() {
            let (canvas, l) = draw(&self.state.fonts, &self.state.view, self.state.menu, self.state.hover, s);
            self.state.items = l.items;
            let mut bytes = vec![0u8; canvas.w * canvas.h * 4];
            canvas.write_to(&mut bytes);
            self.state.base = Some(Base { frame: canvas.clone(), canvas, bytes, height: l.height, scale: s });
        }
        let base = self.state.base.as_mut().expect("just drawn");
        let (w, h, height) = (base.canvas.w, base.canvas.h, base.height);
        let stride = w * 4;
        let mut shm = Shm::new(stride * h)?;
        shm.bytes_mut().copy_from_slice(&base.bytes);
        let mut gate_rect = None;
        let view = &self.state.view;
        if view.companion.shown() {
            let pose = self.state.clock.pose(view.gate, now_ms(), view.companion == Companion::Still);
            let (x, y, side) = gate_box(s);
            let mask = companion::draw(&pose, x, y, side);
            let rect = base.frame.clip(&mask);
            base.frame.restore(&base.canvas, rect);
            base.frame.paint(&mask, companion::color(view.tone));
            base.frame.write_rect_to(shm.bytes_mut(), rect);
            gate_rect = Some(rect);
            self.state.pose = Some(pose);
        }
        let pool = self.shm.create_pool(shm.fd(), shm.len() as i32, &qh, ());
        let released = Arc::new(AtomicBool::new(false));
        let buffer =
            pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, &qh, released.clone());
        pool.destroy();
        open.surface.attach(Some(&buffer), 0, 0);
        match &open.viewport {
            Some(v) => {
                open.surface.set_buffer_scale(1);
                v.set_destination(WIDTH.round() as i32, height.round() as i32);
            }
            None => open.surface.set_buffer_scale(s.round().max(1.0) as i32),
        }
        match gate_rect {
            Some((x, y, rw, rh)) if gate_only && open.surface.version() >= 4 => {
                open.surface.damage_buffer(x as i32, y as i32, rw as i32, rh as i32)
            }
            _ if open.surface.version() >= 4 => open.surface.damage_buffer(0, 0, i32::MAX, i32::MAX),
            _ => open.surface.damage(0, 0, i32::MAX, i32::MAX),
        }
        open.surface.commit();
        self.state.buffers.push((buffer, shm, released));
        self.state.drawn = Some(Drawn { height, is_bottom: self.state.bottom, display: open.monitor.rect });
        self.state.gate_dirty = false;
        self.state.shared.frames.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// The companion, while moving: one frame every `FRAME_MS`, drawn only if it looks different (without voice, the
    /// waves are invisible and there is nothing to draw).
    fn gate_frame(&mut self) {
        let view = &self.state.view;
        if view.companion != Companion::Moving || !view.gate.moves() {
            self.state.next_frame = None;
            return;
        }
        let now = now_ms();
        if self.state.next_frame.is_some_and(|t| now < t) {
            return;
        }
        self.state.next_frame = Some(now + companion::FRAME_MS);
        let pose = self.state.clock.pose(view.gate, now, false);
        if self.state.pose.as_ref() != Some(&pose) {
            self.state.gate_dirty = true;
        }
    }

    /// What the other threads requested.
    fn take_wanted(&mut self) -> bool {
        let w = self.state.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
        if w.quit {
            return false;
        }
        if w.view != self.state.view {
            self.state.view = w.view.clone();
            self.state.done_at = (w.view.tone == Tone::Success).then(|| now_ms() + DONE_MS);
            self.state.dirty = true;
        }
        if w.bottom != self.state.bottom {
            self.state.bottom = w.bottom;
            self.state.dirty = true;
        }
        true
    }

    fn timers(&mut self) {
        let now = now_ms();
        if self.state.done_at.is_some_and(|t| now >= t) {
            self.state.done_at = None;
            let mut w = self.state.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
            w.view.back_to_ready();
        }
        if self.state.menu_close_at.is_some_and(|t| now >= t) {
            self.state.menu_close_at = None;
            if !self.state.pointer_inside {
                self.state.menu = false;
                self.state.hover = None;
                self.state.dirty = true;
            }
        }
    }

    fn next_timeout_ms(&self) -> Option<i32> {
        let timers = [self.state.done_at, self.state.menu_close_at, self.state.next_frame, self.reopen_at()];
        let next = timers.into_iter().flatten().fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.min(t))))?;
        Some(((next - now_ms()).max(0.0).ceil() as i32).min(60_000))
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(|e| format!("capsule: {e}"))?;
            self.timers();
            if !self.take_wanted() {
                return Ok(());
            }
            self.follow();
            // The buffers the compositor has released.
            self.state.buffers.retain(|(b, _, released)| {
                let gone = released.load(Ordering::SeqCst);
                if gone {
                    b.destroy();
                }
                !gone
            });
            self.gate_frame();
            let scale = self.state.scale();
            self.state.dirty |= self.state.base.as_ref().is_some_and(|b| b.scale != scale);
            if self.state.dirty {
                let resized = self.ask_size();
                if let Some(open) = self.layer.as_ref().filter(|_| resized) {
                    // With a different size, wait for the compositor's configure before drawing.
                    self.state.configured = None;
                    open.surface.commit();
                } else if self.state.configured.is_some() {
                    self.state.dirty = false;
                    self.render(false)?;
                }
            } else if self.state.gate_dirty && self.state.configured.is_some() {
                self.render(true)?;
            }
            let sent = super::shm::flush(self.conn.flush()).map_err(|e| format!("capsule: {e}"))?;
            // Already in the compositor: from now on, it counts as its location.
            if sent && let Some(drawn) = self.state.drawn.take() {
                *self.state.shared.shown.lock().unwrap_or_else(|e| e.into_inner()) = drawn;
                self.state.shared.visible.store(true, Ordering::SeqCst);
            }
            let Some(guard) = self.queue.prepare_read() else { continue };
            let timeout = if sent { self.next_timeout_ms() } else { Some(10) };
            let (wayland_ready, wake_ready) = {
                let fd = guard.connection_fd();
                // With the socket full, also wait to be able to write to send the rest.
                let flags = if sent { PollFlags::IN } else { PollFlags::IN | PollFlags::OUT };
                let mut fds = [PollFd::new(&fd, flags), PollFd::new(&self.state.shared.wake, PollFlags::IN)];
                let timeout = timeout.map(|ms| Timespec { tv_sec: i64::from(ms / 1000), tv_nsec: i64::from(ms % 1000) * 1_000_000 });
                match poll(&mut fds, timeout.as_ref()) {
                    Ok(_) => (!fds[0].revents().is_empty(), !fds[1].revents().is_empty()),
                    Err(rustix::io::Errno::INTR) => (false, false),
                    Err(e) => return Err(format!("capsule: {e}")),
                }
            };
            if wayland_ready {
                super::shm::read_events(guard).map_err(|e| format!("capsule: {e}"))?;
            } else {
                drop(guard);
            }
            if wake_ready {
                let mut buf = [0u8; 8];
                let _ = rustix::io::read(&self.state.shared.wake, &mut buf);
            }
        }
    }
}

pub struct LinCapsule {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl LinCapsule {
    /// Opens the capsule on its thread, on the monitor named `output` (or where the compositor says).
    pub fn start(mut view: View, on_choice: OnChoice, output: Option<String>) -> Result<Arc<LinCapsule>, String> {
        view.title = ui().message(&view.title).into();
        let wake = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| format!("capsule: {e}"))?;
        let shared = Arc::new(Shared {
            wanted: Mutex::new(Wanted { view: view.clone(), bottom: false, quit: false }),
            wake,
            visible: AtomicBool::new(false),
            shown: Mutex::new(Drawn { height: PAD * 2.0 + TITLE_H, is_bottom: false, display: view.display }),
            on_choice,
            frames: std::sync::atomic::AtomicU64::new(0),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("capsule".into())
            .spawn(move || {
                let mut ui = match open(sh.clone(), view, output) {
                    Ok(ui) => {
                        let _ = ready_tx.send(Ok(()));
                        ui
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                if let Err(e) = ui.run() {
                    eprintln!("{}: {e}", crate::brand::TECH);
                }
                sh.visible.store(false, Ordering::SeqCst);
                if let Some(layer) = ui.layer.take() {
                    layer.close();
                }
                let _ = ui.conn.flush();
            })
            .map_err(|e| format!("capsule: {e}"))?;
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "capsule: the thread did not start".to_string())??;
        Ok(Arc::new(LinCapsule { shared, thread: Mutex::new(Some(thread)) }))
    }

    pub fn show(&self, view: View) {
        {
            let mut w = self.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
            if w.view == view {
                return;
            }
            w.view = view;
        }
        self.shared.poke();
    }

    pub fn visible(&self) -> bool {
        self.shared.visible.load(Ordering::SeqCst)
    }

    /// How many times it was drawn and sent to the compositor.
    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    /// Where it is, in logical coordinates.
    pub fn rect(&self) -> Rect {
        self.shared.shown.lock().unwrap_or_else(|e| e.into_inner()).rect()
    }

    /// Top ↔ bottom, to avoid covering where the model wants to click.
    pub fn move_aside(&self) {
        {
            let mut w = self.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
            w.bottom = !w.bottom;
        }
        self.shared.poke();
    }

    pub fn close(&self) {
        self.shared.wanted.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        self.shared.poke();
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

/// `companion …`: the capsule alone with `screen` for `seconds`. Returns the CPU time the process used (ms) and how
/// many times it was drawn.
pub fn companion_probe(screen: Screen, seconds: f64) -> Result<(f64, u64), String> {
    let capsule = LinCapsule::start(View::of(screen, Rect::new(0.0, 0.0, 1920.0, 1080.0)), Box::new(|_| {}), None)?;
    // The cost of opening it does not count.
    crate::core::clock::sleep_ms(500.0);
    let (cpu, frames) = (super::process_cpu_ms()?, capsule.frames());
    crate::core::clock::sleep_ms(seconds * 1000.0);
    let measured = (super::process_cpu_ms()? - cpu, capsule.frames() - frames);
    capsule.close();
    Ok(measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(detail: Option<&str>) -> View {
        View {
            title: "Pensando".into(),
            detail: detail.map(str::to_string),
            tone: Tone::Accent,
            hands_free: true,
            active: true,
            resumable: false,
            gate: GateState::Thinking,
            companion: Companion::Hidden,
            max_turns: 0,
            paused: false,
            display: Rect::new(0.0, 0.0, 1600.0, 900.0),
        }
    }

    /// The capsule over a grey desktop, drawn exactly as on screen: RGB bytes, width and height.
    fn shot(fonts: &Fonts, case: &Case, still: bool, s: f64) -> Canvas {
        let (title, detail, tone, gate, t, level, shown) = *case;
        let mut v = view(if detail.is_empty() { None } else { Some(detail) });
        (v.title, v.tone, v.gate, v.companion) = (title.into(), tone, gate, shown);
        let (mut c, _) = draw(fonts, &v, false, None, s);
        if shown.shown() {
            let (x, y, side) = gate_box(s);
            c.paint(&companion::draw(&companion::pose(gate, t, level, still), x, y, side), companion::color(tone));
        }
        c
    }

    /// Title, detail, tone, face, milliseconds in that state, voice level and companion mode.
    type Case<'a> = (&'a str, &'a str, Tone, GateState, f64, f64, Companion);

    /// To look at it: the capsule with every face, one below another, in the JPEG named by `CAPSULE_SHEET`.
    #[test]
    #[ignore]
    fn sample_sheet() {
        let Ok(path) = std::env::var("CAPSULE_SHEET") else { return };
        let fonts = Fonts::load().unwrap();
        let still = std::env::var("CAPSULE_STILL").is_ok();
        use Companion::{Hidden, Moving};
        let cases: [Case; 9] = [
            ("Ready", "Hold Right Ctrl to talk · Double-tap: hands-free · Click: menu", Tone::Neutral, GateState::Idle, 0.0, 0.0, Moving),
            ("Listening", "“add 125 and”", Tone::Warning, GateState::Voice, 0.0, 0.8, Moving),
            ("Thinking", "“add 125 and 375 in the calculator and tell me the result”", Tone::Accent, GateState::Thinking, 300.0, 0.0, Moving),
            ("Checking", "Checking the screen before opening the app", Tone::Accent, GateState::Working, 180.0, 0.0, Moving),
            ("Answer", "500", Tone::Accent, GateState::Happy, 0.0, 0.0, Moving),
            ("Done", "", Tone::Success, GateState::Happy, 0.0, 0.0, Moving),
            ("Failed", "Connection lost. Check your network and try again.", Tone::Danger, GateState::Worried, 0.0, 0.0, Moving),
            ("Paused", "You moved the mouse.", Tone::Neutral, GateState::Resting, 0.0, 0.0, Moving),
            ("Thinking", "Companion hidden: a plain dot", Tone::Accent, GateState::Thinking, 0.0, 0.0, Hidden),
        ];
        let rows: Vec<Canvas> = cases.iter().map(|c| shot(&fonts, c, still, 2.0)).collect();
        let gap = 12;
        let w = rows[0].w + 2 * gap;
        let h: usize = rows.iter().map(|c| c.h + gap).sum::<usize>() + gap;
        let mut rgb = vec![96u8; w * h * 3];
        let mut top = gap;
        for c in &rows {
            for y in 0..c.h {
                for x in 0..c.w {
                    let p = c.px[y * c.w + x];
                    let o = ((top + y) * w + gap + x) * 3;
                    for k in 0..3 {
                        let bg = 96.0 / 255.0;
                        rgb[o + k] = ((p[k] + bg * (1.0 - p[3])).clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
            top += c.h + gap;
        }
        jpeg_encoder::Encoder::new_file(&path, 95)
            .unwrap()
            .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
            .unwrap();
    }

    /// The animation of the README, from the real drawing code: `CAPSULE_DEMO` names a folder that gets one raw
    /// premultiplied RGBA file per frame (`0000-WIDTHxHEIGHT.rgba`), 24 per second.
    #[test]
    #[ignore]
    fn demo_frames() {
        let Ok(dir) = std::env::var("CAPSULE_DEMO") else { return };
        let fonts = Fonts::load().unwrap();
        let words = "add 125 and 375 in the calculator and tell me the result";
        let ends: Vec<usize> = words.match_indices(' ').map(|(i, _)| i).chain([words.len()]).collect();
        // What has been heard after talking for `t` milliseconds.
        let heard = |t: f64| {
            let n = ((t - 250.0) / 205.0).max(0.0) as usize;
            (n > 0).then(|| ui().quote(&words[..ends[(n - 1).min(ends.len() - 1)]]))
        };
        let voice = |t: f64| (0.35 + 0.5 * (t / 260.0 * std::f64::consts::PI).sin().abs() + 0.15 * (t / 90.0).sin()).clamp(0.0, 1.0);
        let step = 1000.0 / 24.0;
        let mut index = 0;
        let mut put = |c: Canvas| {
            let bytes: Vec<u8> = c.px.iter().flat_map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
            std::fs::write(format!("{dir}/{index:04}-{}x{}.rgba", c.w, c.h), bytes).unwrap();
            index += 1;
        };
        let mut hold = |ms: f64, title: &str, tone: Tone, gate: GateState, detail: &dyn Fn(f64) -> String| {
            let mut t = 0.0;
            while t < ms {
                let detail = detail(t);
                let level = if gate == GateState::Voice { voice(t) } else { 0.0 };
                put(shot(&fonts, &(title, &detail, tone, gate, t, level, Companion::Moving), false, 2.0));
                t += step;
            }
        };
        // The times are those of a real task: the words appear while they are said, and it acts before the last one.
        use GateState::{Happy, Idle, Thinking, Voice, Working};
        let waiting = format!("While you hold {}", ui().talk_key("Right Ctrl"));
        hold(1100.0, "Ready", Tone::Neutral, Idle, &|_| ui().talk_hint("Right Ctrl"));
        hold(1350.0, "Listening", Tone::Warning, Voice, &|t| heard(t).unwrap_or_else(|| waiting.clone()));
        hold(500.0, "Thinking", Tone::Accent, Thinking, &|t| heard(t + 1350.0).unwrap());
        hold(350.0, "Checking", Tone::Accent, Working, &|t| heard(t + 1850.0).unwrap());
        hold(900.0, "Thinking", Tone::Accent, Thinking, &|t| heard(t + 2200.0).unwrap());
        hold(400.0, "Checking", Tone::Accent, Working, &|_| ui().checking("type"));
        hold(900.0, "Thinking", Tone::Accent, Thinking, &|_| ui().posted("type"));
        hold(2200.0, "Answer", Tone::Accent, Happy, &|_| "500".into());
    }

    #[test]
    fn it_goes_to_the_monitor_where_the_user_is() {
        let monitor = |id: &str, x: f64| {
            let rect = Rect::new(x, 0.0, 1920.0, 1080.0);
            Monitor { id: id.into(), name: id.into(), rect, width: 1920, height: 1080, scale: 1.0 }
        };
        let both = [monitor("A", 0.0), monitor("B", 1920.0)];
        assert_eq!(home(&both, Some("A"), both[1].rect).unwrap(), "B");
        assert_eq!(home(&both, None, both[1].rect).unwrap(), "B");
        // It is not known where: it stays, or it starts on the first one.
        let nowhere = Rect::default();
        assert_eq!(home(&both, Some("B"), nowhere).unwrap(), "B");
        assert_eq!(home(&both, None, nowhere).unwrap(), "A");
        // Its monitor was unplugged.
        assert_eq!(home(&both[..1], Some("B"), both[1].rect).unwrap(), "A");
        assert_eq!(home(&[], Some("A"), both[0].rect), None);
        // Another one shows what that one shows.
        let copied = [monitor("A", 0.0), monitor("B", 1920.0), monitor("projector", 1920.0)];
        assert_eq!(home(&copied, Some("A"), both[1].rect).unwrap(), "B");
    }

    #[test]
    fn it_is_in_the_middle_of_its_monitor_at_the_top_or_at_the_bottom() {
        let display = Rect::new(-1280.0, 180.0, 1280.0, 720.0);
        let top = Drawn { height: 100.0, is_bottom: false, display };
        assert_eq!(top.rect(), Rect::new(-1280.0 + 410.0, 190.0, WIDTH, 100.0));
        assert_eq!(Drawn { is_bottom: true, ..top }.rect(), Rect::new(-1280.0 + 410.0, 900.0 - 100.0 - 24.0, WIDTH, 100.0));
    }

    #[test]
    fn after_a_while_done_goes_back_to_ready_with_its_face() {
        let mut v = view(Some("125 + 375 = 500"));
        (v.tone, v.gate) = (Tone::Success, GateState::Happy);
        v.back_to_ready();
        assert_eq!((v.title.as_str(), v.detail.as_deref(), v.gate), (ui().ready(), None, GateState::Idle));
        // A failure stays until something else happens.
        (v.title, v.tone, v.gate) = ("Failed".into(), Tone::Danger, GateState::Worried);
        v.back_to_ready();
        assert_eq!((v.title.as_str(), v.gate), ("Failed", GateState::Worried));
    }

    #[test]
    fn the_pilot_takes_the_place_of_the_dot() {
        let Ok(fonts) = Fonts::load() else { return };
        let s = 1.6;
        let mut v = view(Some("Abriendo la calculadora"));
        v.tone = Tone::Success;
        let at = |c: &Canvas, x: f64, y: f64| c.px[(y * s) as usize * c.w + (x * s) as usize];
        // Without the companion, the color dot.
        let (dot, _) = draw(&fonts, &v, false, None, s);
        assert!(at(&dot, 19.0, PAD + TITLE_H / 2.0)[1] > 0.7, "the green dot");
        // With it, the capsule without face or dot: the face goes on top, with the status color.
        v.companion = Companion::Moving;
        let (mut c, _) = draw(&fonts, &v, false, None, s);
        let eye = (PAD + 0.39 * companion::SIZE, PAD + TITLE_H / 2.0);
        assert!(at(&c, eye.0, eye.1)[1] < 0.2, "nothing underneath");
        let (x, y, side) = gate_box(s);
        let mask = companion::draw(&Pose::idle(), x, y, side);
        c.paint(&mask, companion::color(v.tone));
        let p = at(&c, eye.0, eye.1);
        let green = companion::color(Tone::Success);
        assert!((p[1] - f32::from(green[1]) / 255.0).abs() < 0.08, "{p:?}");
        // Between the eyes, the dark visor; the text starts after the face.
        assert!(at(&c, PAD + companion::SIZE / 2.0, PAD + TITLE_H / 2.0)[1] < 0.2);
        assert_eq!(v.text_left(), PAD + companion::SIZE + GATE_GAP);
        // The face square fits in the capsule.
        let (_, _, w, h) = c.clip(&mask);
        assert_eq!((w, h), (mask.size, mask.size));
    }

    #[test]
    fn long_answers_wrap_and_stop_at_six_lines() {
        let Ok(fonts) = Fonts::load() else { return };
        let long = "palabra ".repeat(200);
        let l = layout(&fonts, &view(Some(&long)), false);
        assert_eq!(l.detail.len(), MAX_DETAIL_LINES);
        assert!(l.detail.last().unwrap().ends_with('…'));
        let short = layout(&fonts, &view(None), false);
        assert!(short.height < l.height);
        let menu = layout(&fonts, &view(None), true);
        assert_eq!(menu.items.len(), ITEMS.len());
        assert!(menu.height > short.height + ITEMS.len() as f64 * ITEM_H);
        // The steps option states what is present and moves to the next.
        assert_eq!(Item::Steps.label(&view(None)), ui().text("Steps per task: unlimited", "Pasos por tarea: sin límite"));
        assert_eq!(Item::Steps.choice(&view(None)), Choice::MaxTurns(20));
    }

    #[test]
    fn the_menu_puts_the_app_on_hold_and_back_to_work() {
        let mut v = view(None);
        assert_eq!((Item::Pause.label(&v), Item::Pause.choice(&v)), (ui().menu().pause.to_string(), Choice::Pause(true)));
        assert!(Item::Write.enabled(&v) && Item::HandsFree.enabled(&v));
        v.paused = true;
        assert_eq!((Item::Pause.label(&v), Item::Pause.choice(&v)), (ui().menu().unpause.to_string(), Choice::Pause(false)));
        assert!(!Item::Write.enabled(&v) && !Item::HandsFree.enabled(&v));
        // The settings are there in any case.
        assert!(Item::Settings.enabled(&v));
        assert_eq!(Item::Settings.choice(&v), Choice::Panel);
    }

    #[test]
    fn the_drawing_has_rounded_corners_and_text() {
        let Ok(fonts) = Fonts::load() else { return };
        let (c, _) = draw(&fonts, &view(Some("Abriendo la calculadora")), false, None, 1.6);
        assert_eq!(c.w, (WIDTH * 1.6).round() as usize);
        // The corner is transparent and the center, opaque.
        assert_eq!(c.px[0][3], 0.0);
        assert!(c.px[(c.h / 2) * c.w + c.w / 2][3] > 0.9);
        // There is clear text in the title row.
        let row = (PAD + 10.0) * 1.6;
        let light = (0..c.w).filter(|x| c.px[row as usize * c.w + x][0] > 0.7).count();
        assert!(light > 10);
    }
}
