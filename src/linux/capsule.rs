//! The Linux capsule: a Wayland layer (wlr-layer-shell) above everything, centered at the top of the monitor and
//! below reserved bars, that does not grab the keyboard. It shows what the app is doing and displays responses, like
//! the Windows version (`crate::capsule`). A click opens its menu within the same layer: write task, hands-free, continue, stop,
//! exit. If the pointer leaves the menu, it closes shortly.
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
    wl_buffer, wl_compositor, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use super::look::Watched;
use super::outputs::{Output, Outputs};
use super::shm::Shm;
use crate::app::{Choice, Screen, next_turns};
use crate::capsule::{
    Backdrop, Canvas, DETAIL_EM, DETAIL_H, DONE_MS, DOT, Ink, KEY, KEY_EM, KEY_PAD, Look, Plan, Rest, SHADE, TITLE_EM, View, dot,
};
use crate::companion::{self, Companion, Pose};
use crate::core::clock::now_ms;
use crate::core::geometry::Rect;
use crate::core::screens::{Monitor, holding, in_order};
use crate::locale::ui;
use crate::run::hud::Tone;

/// The layer name: how it is identified in the compositor's layer list.
pub const NAMESPACE: &str = tech_name!();
/// The menu closes after this delay once the pointer leaves the capsule.
const MENU_LEAVE_MS: f64 = 1_500.0;
/// If the compositor closes it, it opens again when at least this long has gone by since the last time.
const REOPEN_MS: f64 = 1_000.0;
/// The most that it waits, before it comes up, to know if the desktop is light or dark.
const FIRST_LOOK: std::time::Duration = std::time::Duration::from_millis(300);
const MAX_DETAIL_LINES: usize = 6;
const ITEM_H: f64 = 28.0;
const ITEM_EM: f64 = 13.5;
const SEPARATOR_H: f64 = 9.0;
/// At the sides of the menu and under it, and where its words start.
const MENU_PAD: f64 = 10.0;
const MENU_LEFT: f64 = 38.0;
/// From the edge of the monitor to its layer, which starts where its shadow does.
const MARGIN_TOP: i32 = 10 - SHADE.1 as i32;
const MARGIN_BOTTOM: i32 = 24 - SHADE.2 as i32;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

type OnChoice = Box<dyn Fn(Choice) + Send + Sync>;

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
        let bold = match find_font("sans-serif:semibold", &BOLD) {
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

#[cfg(test)]
thread_local! {
    /// How many letters have been measured on this thread, for the tests of what it costs: the time depends on the computer.
    static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn measure(font: &FontVec, em: f32, text: &str) -> f32 {
    #[cfg(test)]
    MEASURED.set(MEASURED.get() + text.chars().count());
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

/// `text` without its last letter, as whoever reads it counts them: with its accents, or a whole emoji.
fn without_last(text: &str) -> &str {
    const JOINER: char = '\u{200d}';
    let is_flag = |c: char| matches!(c, '\u{1f1e6}'..='\u{1f1ff}');
    // Accents and marks, what says how an emoji looks, and the tones of skin: they go with what is before them.
    let goes_with = |c: char| {
        matches!(c, JOINER | '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e01ef}')
    };
    let mut rest = text;
    while let Some(last) = rest.chars().next_back() {
        rest = &rest[..rest.len() - last.len_utf8()];
        // Two letters are a flag: the first of a pair is alone only if it is cut there.
        let is_half = is_flag(last) && rest.chars().rev().take_while(|c| is_flag(*c)).count() % 2 == 1;
        if !goes_with(last) && !is_half && !rest.ends_with(JOINER) {
            break;
        }
    }
    rest
}

/// What fits of `text` in `width`, with «…» if truncated.
fn ellipsize(font: &FontVec, em: f32, text: &str, width: f32) -> String {
    if measure(font, em, text) <= width {
        return text.to_string();
    }
    // Up to where it fits alone, and from there back: it can be a whole page.
    let scaled = font.as_scaled(px_scale(font, em));
    let mut long = 0.0;
    let fits = text.char_indices().find(|(_, c)| {
        long += scaled.h_advance(scaled.glyph_id(*c));
        long > width + em
    });
    let mut out = &text[..fits.map_or(text.len(), |(at, c)| at + c.len_utf8())];
    while !out.is_empty() {
        out = without_last(out);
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

/// Writes a line with the baseline at `baseline`, all in pixels.
fn write(c: &mut Canvas, font: &FontVec, em: f32, (x, baseline): (f64, f64), text: &str, ink: Ink) {
    let scale = px_scale(font, em);
    let scaled = font.as_scaled(scale);
    let mut pen = x as f32;
    let mut prev = None;
    for letter in text.chars() {
        let id = scaled.glyph_id(letter);
        if let Some(p) = prev {
            pen += scaled.kern(p, id);
        }
        let glyph = id.with_scale_and_position(scale, point(pen, baseline.round() as f32));
        pen += scaled.h_advance(id);
        prev = Some(id);
        if let Some(outlined) = font.outline_glyph(glyph) {
            let b = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                c.blend(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, (ink.0, ink.1 * coverage));
            });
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

/// How it is open, besides what it says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Held {
    /// With letters, or only the drop.
    open: bool,
    /// It says how it is used: the pointer is on it, or has just left.
    hints: bool,
    /// The pointer is on it.
    pointed: bool,
    menu: bool,
    /// The option of the menu under the pointer.
    hover: Option<Item>,
}

/// Where each thing goes, in logical units from the corner of its paper.
struct Layout {
    plan: Plan,
    detail: Vec<String>,
    /// Above each menu option, if open.
    items: Vec<(Item, f64)>,
    /// How high it is, with its menu.
    height: f64,
}

impl Layout {
    /// The size of its layer: the paper and its shadow around.
    fn size(&self) -> (f64, f64) {
        let (side, top, bottom) = SHADE;
        (self.plan.w + 2.0 * side, self.height + top + bottom)
    }
}

fn layout(fonts: &Fonts, view: &View, held: Held) -> Layout {
    if !held.open && !held.menu {
        let plan = Plan::closed(view.companion);
        return Layout { plan, detail: Vec::new(), items: Vec::new(), height: plan.h };
    }
    let mut detail = Vec::new();
    let key = view.active.then(|| f64::from(measure(&fonts.regular, KEY_EM as f32, KEY)));
    let plan = Plan::open(view.companion, key, DETAIL_H, |width| {
        detail = view
            .says(held.hints || held.menu)
            .map(|d| wrap(&fonts.regular, DETAIL_EM as f32, d, width as f32, MAX_DETAIL_LINES))
            .unwrap_or_default();
        DETAIL_H * detail.len() as f64
    });
    let mut items = Vec::new();
    let mut y = plan.h;
    if held.menu {
        y += SEPARATOR_H;
        for item in ITEMS {
            if item == AFTER_LINE {
                y += SEPARATOR_H;
            }
            items.push((item, y));
            y += ITEM_H;
        }
        y += MENU_PAD;
    }
    Layout { plan, detail, items, height: y }
}

/// The square of the drop in its layer, in whole pixels.
fn sign_box(plan: &Plan, s: f64) -> (f64, f64, f64) {
    (((plan.sign.x + SHADE.0) * s).round(), ((plan.sign.y + SHADE.1) * s).round(), plan.sign.w * s)
}

/// Draws the capsule at scale `s` (buffer pixels per logical unit), without the drop: that is painted on top in each frame
/// (`Ui::render`).
fn draw(fonts: &Fonts, view: &View, held: Held, look: Look, s: f64) -> (Canvas, Layout) {
    let l = layout(fonts, view, held);
    let size = l.size();
    let mut c = Canvas::new(((size.0 * s).round() as usize).max(1), ((size.1 * s).round() as usize).max(1));
    let em = |v: f64| (v * s) as f32;
    let (left, top) = ((SHADE.0 * s).round(), (SHADE.1 * s).round());
    let at = |r: Rect| Rect::new(left + r.x * s, top + r.y * s, r.w * s, r.h * s);
    let paper = Rect::new(left, top, (l.plan.w * s).round(), (l.height * s).round());
    c.paper(paper, l.plan.round() * s, look, s);
    if !view.companion.shown() {
        c.rounded(at(l.plan.sign), DOT / 2.0 * s, dot(view.tone));
    }
    if let Some(r) = l.plan.title {
        let title = ellipsize(&fonts.bold, em(TITLE_EM), &view.title, em(r.w));
        write(&mut c, &fonts.bold, em(TITLE_EM), (left + r.x * s, top + (r.y + 14.2) * s), &title, look.ink());
    }
    if let Some(r) = l.plan.detail {
        for (i, line) in l.detail.iter().enumerate() {
            let baseline = top + (r.y + DETAIL_H * i as f64 + 12.6) * s;
            write(&mut c, &fonts.regular, em(DETAIL_EM), (left + r.x * s, baseline), line, look.soft());
        }
    }
    if let Some(r) = l.plan.key {
        c.rounded(at(r), 8.0 * s, look.key());
        c.edge(at(r), 8.0 * s, look, s);
        let place = (left + (r.x + KEY_PAD) * s, top + (r.y + r.h / 2.0 + 4.3) * s);
        write(&mut c, &fonts.regular, em(KEY_EM), place, KEY, look.soft());
    }
    if held.menu {
        let mut line = |y: f64| c.rounded(at(Rect::new(MENU_PAD, y, l.plan.w - 2.0 * MENU_PAD, 1.0)), 0.0, look.edge());
        line(l.plan.h + SEPARATOR_H / 2.0);
        for (item, top) in &l.items {
            if *item == AFTER_LINE {
                line(top - SEPARATOR_H / 2.0 - 0.5);
            }
        }
        for &(item, y) in &l.items {
            let enabled = item.enabled(view);
            if enabled && held.hover == Some(item) {
                c.rounded(at(Rect::new(MENU_PAD, y, l.plan.w - 2.0 * MENU_PAD, ITEM_H)), 9.0 * s, look.key());
            }
            let ink = if enabled { look.ink() } else { look.faint() };
            let baseline = top + (y + 18.7) * s;
            write(&mut c, &fonts.regular, em(ITEM_EM), (left + MENU_LEFT * s, baseline), &item.label(view), ink);
            if item.checked(view) {
                write(&mut c, &fonts.bold, em(ITEM_EM), (left + (MENU_PAD + 9.0) * s, baseline), "✓", ink);
            }
        }
    }
    (c, l)
}

// --- Wayland ------------------------------------------------------------------------------------------------------

struct Wanted {
    view: View,
    bottom: bool,
    /// Light or dark, as the desktop.
    look: Look,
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

/// Whether the desktop is light or dark. To know it a program has to run, in another thread: the capsule waits for nothing, for
/// somebody can be waiting for it to go away from where it is.
fn ask_look(shared: &Arc<Shared>, told: Option<std::sync::mpsc::Sender<()>>) -> Option<JoinHandle<()>> {
    let shared = shared.clone();
    let asks = move || {
        let look = super::look::ask();
        shared.wanted.lock().unwrap_or_else(|e| e.into_inner()).look = look;
        shared.poke();
        if let Some(told) = told {
            let _ = told.send(());
        }
    };
    std::thread::Builder::new().name("capsule-look".into()).spawn(asks).ok()
}

/// What it is like on the screen.
#[derive(Clone, Copy)]
struct Drawn {
    size: (f64, f64),
    is_bottom: bool,
    /// The monitor it is on.
    display: Rect,
}

impl Drawn {
    /// Where it is, in logical coordinates, if the compositor placed it where requested (no bars reserving space).
    fn rect(&self) -> Rect {
        let (d, (w, h)) = (self.display, self.size);
        let y = if self.is_bottom { d.max_y() - h - f64::from(MARGIN_BOTTOM) } else { d.y + f64::from(MARGIN_TOP) };
        Rect::new(d.x + (d.w - w) / 2.0, y, w, h)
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

/// The capsule drawn without the drop, and where everything goes in it.
struct Base {
    backdrop: Backdrop,
    layout: Layout,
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
    /// How it is open, and when it closes.
    held: Held,
    rest: Rest,
    /// By itself, if it does.
    closes: Option<f64>,
    /// Light or dark, as the desktop; when that has to be asked again, and who is asking.
    look: Look,
    watched: Watched,
    asks_look: Option<JoinHandle<()>>,
    /// The pointer, from the corner of the paper.
    pointer_at: Option<(f64, f64)>,
    menu_close_at: Option<f64>,
    done_at: Option<f64>,
    items: Vec<(Item, f64)>,
    /// What was just drawn, until sent.
    drawn: Option<Drawn>,
    /// The capsule without the drop, to paint only the drop in each frame.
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
        if !self.held.menu {
            self.held.menu = true;
            self.dirty = true;
            return;
        }
        let picked = self.items.iter().find(|(_, top)| y >= *top && y < top + ITEM_H).map(|(item, _)| *item);
        match picked {
            Some(item) if item.enabled(&self.view) => {
                (self.held.menu, self.held.hover) = (false, None);
                self.dirty = true;
                let choice = item.choice(&self.view);
                self.choose(choice);
            }
            Some(_) => {}
            None => {
                self.held.menu = false;
                self.dirty = true;
            }
        }
    }

    /// The pointer comes to it, or leaves.
    fn point(&mut self, at: Option<(f64, f64)>) {
        self.pointer_at = at.map(|(x, y)| (x - SHADE.0, y - SHADE.1));
        self.held.pointed = at.is_some();
        self.rest.point(at.is_some(), now_ms());
        self.hover_at();
    }

    fn hover_at(&mut self) {
        let hover = match (self.held.menu, self.pointer_at) {
            (true, Some((_, y))) => self.items.iter().find(|(_, top)| y >= *top && y < top + ITEM_H).map(|(i, _)| *i),
            _ => None,
        };
        if hover != self.held.hover {
            self.held.hover = hover;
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
delegate_noop!(State: wl_region::WlRegion);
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
                state.menu_close_at = None;
                state.point(Some((surface_x, surface_y)));
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.point(Some((surface_x, surface_y)));
            }
            wl_pointer::Event::Leave { .. } => {
                state.point(None);
                if state.held.menu {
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
        rest: Rest::of(&view, now_ms()),
        view,
        bottom: false,
        held: Held { open: true, ..Held::default() },
        closes: None,
        look: Look::default(),
        watched: Watched::default(),
        asks_look: None,
        pointer_at: None,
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
        s.point(None);
        s.held.menu = false;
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
        let is_held = now.is_some() && !self.state.closed && (self.state.held.menu || self.state.held.pointed);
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
        let l = layout(&self.state.fonts, &self.state.view, self.state.held);
        let (w, h) = l.size();
        self.state.items = l.items;
        let want = (w.round() as u32, h.round() as u32, self.state.bottom);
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

    /// Draws and sends the capsule. With `gate_only`, only the drop changes: the rest comes from what is
    /// already drawn, and the compositor is told that only its square changed.
    fn render(&mut self, gate_only: bool) -> Result<(), String> {
        let Some(open) = &self.layer else { return Ok(()) };
        let qh = self.queue.handle();
        let s = self.state.scale();
        if !gate_only || self.state.base.is_none() {
            let (canvas, layout) = draw(&self.state.fonts, &self.state.view, self.state.held, self.state.look, s);
            // Its shadow takes no clicks.
            let region = self.compositor.create_region(&qh, ());
            let whole = |v: f64| v.round() as i32;
            region.add(whole(SHADE.0), whole(SHADE.1), whole(layout.plan.w), whole(layout.height));
            open.surface.set_input_region(Some(&region));
            region.destroy();
            self.state.base = Some(Base { backdrop: Backdrop::new(canvas), layout, scale: s });
        }
        let base = self.state.base.as_mut().expect("just drawn");
        let ((w, h), size) = (base.backdrop.size(), base.layout.size());
        let stride = w * 4;
        let mut shm = Shm::new(stride * h)?;
        let view = &self.state.view;
        let drop = view.companion.shown().then(|| {
            let pose = self.state.clock.pose(view.gate, now_ms(), view.companion == Companion::Still);
            let (x, y, side) = sign_box(&base.layout.plan, s);
            self.state.pose = Some(pose);
            companion::draw(&pose, x, y, side)
        });
        let gate_rect = base.backdrop.paint(drop.as_ref(), shm.bytes_mut());
        let pool = self.shm.create_pool(shm.fd(), shm.len() as i32, &qh, ());
        let released = Arc::new(AtomicBool::new(false));
        let buffer =
            pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, &qh, released.clone());
        pool.destroy();
        open.surface.attach(Some(&buffer), 0, 0);
        match &open.viewport {
            Some(v) => {
                open.surface.set_buffer_scale(1);
                v.set_destination(size.0.round() as i32, size.1.round() as i32);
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
        self.state.drawn = Some(Drawn { size, is_bottom: self.state.bottom, display: open.monitor.rect });
        self.state.gate_dirty = false;
        self.state.shared.frames.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// The drop, while it moves: one frame after another, drawn only if it looks different (without voice there are no waves and
    /// nothing to draw).
    fn gate_frame(&mut self) {
        let now = now_ms();
        if self.state.next_frame.is_some_and(|t| now < t) {
            return;
        }
        let (gate, shown) = (self.state.view.gate, self.state.view.companion);
        self.state.next_frame = self.state.clock.next(gate, now, shown).map(|ms| now + ms);
        if shown.shown() {
            let pose = self.state.clock.pose(gate, now, shown == Companion::Still);
            self.state.gate_dirty |= self.state.pose.as_ref() != Some(&pose);
        }
    }

    /// It opens and closes by itself, and it is light or dark as the desktop: it looks when it is about to say something.
    fn hold(&mut self) {
        let (now, s) = (now_ms(), &mut self.state);
        let is = (s.rest.is_open(now), s.rest.hints(now));
        if is != (s.held.open, s.held.hints) {
            (s.held.open, s.held.hints) = is;
            s.dirty = true;
        }
        s.closes = s.rest.closes_at(now);
        if s.dirty && s.asks_look.as_ref().is_none_or(|asks| asks.is_finished()) && s.watched.is_new() {
            s.asks_look = ask_look(&s.shared, None);
        }
    }

    /// What the other threads requested.
    fn take_wanted(&mut self) -> bool {
        let w = self.state.shared.wanted.lock().unwrap_or_else(|e| e.into_inner());
        if w.quit {
            return false;
        }
        if w.view != self.state.view {
            let before = std::mem::replace(&mut self.state.view, w.view.clone());
            self.state.rest.view(&before, &w.view, now_ms());
            self.state.done_at = (w.view.tone == Tone::Success).then(|| now_ms() + DONE_MS);
            self.state.dirty = true;
        }
        if (w.bottom, w.look) != (self.state.bottom, self.state.look) {
            (self.state.bottom, self.state.look) = (w.bottom, w.look);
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
            if !self.state.held.pointed {
                (self.state.held.menu, self.state.held.hover) = (false, None);
                self.state.dirty = true;
            }
        }
    }

    fn next_timeout_ms(&self) -> Option<i32> {
        // It can be past by now: it closes at once, and not when something else wakes it up.
        let timers = [self.state.done_at, self.state.menu_close_at, self.state.next_frame, self.state.closes, self.reopen_at()];
        let next = timers.into_iter().flatten().fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.min(t))))?;
        Some(((next - now_ms()).max(0.0).ceil() as i32).min(60_000))
    }

    fn run(&mut self) -> Result<(), String> {
        // It is already light or dark when it comes up, unless the answer takes too long.
        if self.state.watched.is_new() {
            let (told, answer) = std::sync::mpsc::channel();
            self.state.asks_look = ask_look(&self.state.shared, Some(told));
            let _ = answer.recv_timeout(FIRST_LOOK);
        }
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(|e| format!("capsule: {e}"))?;
            self.timers();
            if !self.take_wanted() {
                return Ok(());
            }
            self.follow();
            self.hold();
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
            wanted: Mutex::new(Wanted { view: view.clone(), bottom: false, look: Look::default(), quit: false }),
            wake,
            visible: AtomicBool::new(false),
            shown: Mutex::new(Drawn { size: (0.0, 0.0), is_bottom: false, display: view.display }),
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
    use crate::capsule::tests::view;
    use crate::companion::GateState;

    const OPEN: Held = Held { open: true, hints: false, pointed: false, menu: false, hover: None };

    /// What it looks like in a moment: title, detail, tone, state, milliseconds in it, voice level and companion mode.
    type Case<'a> = (&'a str, &'a str, Tone, GateState, f64, f64, Companion);

    /// The capsule, drawn exactly as on screen.
    fn shot(fonts: &Fonts, case: &Case, still: bool, held: Held, look: Look, s: f64) -> Canvas {
        let (title, detail, tone, gate, t, level, shown) = *case;
        let mut v = view(if detail.is_empty() { None } else { Some(detail) });
        (v.title, v.tone, v.gate, v.companion) = (title.into(), tone, gate, shown);
        v.active = matches!(gate, GateState::Thinking | GateState::Working);
        v.resumable = gate == GateState::Resting;
        let (mut c, l) = draw(fonts, &v, held, look, s);
        if shown.shown() {
            let (x, y, side) = sign_box(&l.plan, s);
            c.put(&companion::draw(&companion::pose(gate, t, level, still), x, y, side));
        }
        c
    }

    /// What somebody pastes in the box of the tasks can be a single word: an address, or a picture made of letters.
    #[test]
    fn a_word_as_long_as_a_page_is_cut_at_once() {
        let fonts = Fonts::load().unwrap();
        // How many letters are measured to write it.
        let cost = |text: &str| {
            MEASURED.set(0);
            (layout(&fonts, &view(Some(text)), OPEN).detail, MEASURED.get())
        };
        let page = "abcdefghi ".repeat(200);
        let (lines, usual) = cost(&page);
        assert_eq!(lines.len(), MAX_DETAIL_LINES);
        let (lines, long) = cost(&page.replace(' ', "x"));
        assert!(lines.len() == 1 && lines[0].ends_with('…'), "{lines:?}");
        assert!(long < 2 * usual, "{long} letters without spaces, {usual} with them");
        // As it was cut before: as many letters as fit.
        let (font, em) = (&fonts.regular, DETAIL_EM as f32);
        let cut = ellipsize(font, em, &page, 300.0);
        let longer = format!("{}{}…", cut.trim_end_matches('…'), &page[cut.len() - '…'.len_utf8()..][..2]);
        assert!(measure(font, em, &cut) <= 300.0 && measure(font, em, &longer) > 300.0, "{cut}");
        assert_eq!((ellipsize(font, em, "short", 300.0), ellipsize(font, em, "word", 1.0)), ("short".into(), "…".into()));
    }

    /// An accent can be a letter of its own for the computer, and a family is five.
    #[test]
    fn what_is_cut_ends_in_a_whole_letter() {
        let fonts = Fonts::load().unwrap();
        for letter in ["e\u{301}", "👨\u{200d}👩\u{200d}👧", "👍🏽", "❤\u{fe0f}", "🇪🇸"] {
            for width in [120.0, 125.0, 130.0, 300.0] {
                let cut = ellipsize(&fonts.regular, DETAIL_EM as f32, &letter.repeat(200), width);
                let left = cut.strip_suffix('…').unwrap();
                assert!(!left.is_empty() && left.replace(letter, "").is_empty(), "{letter} in {width}: {cut}");
            }
        }
    }

    /// To look at it: the capsule in each state, by day and by night, in the JPEG named by `CAPSULE_SHEET`.
    #[test]
    #[ignore]
    fn sample_sheet() {
        let Ok(path) = std::env::var("CAPSULE_SHEET") else { return };
        let fonts = Fonts::load().unwrap();
        let still = std::env::var("CAPSULE_STILL").is_ok();
        use Companion::{Hidden, Moving};
        let hint = ui().talk_hint("Right Ctrl");
        let more = ui().more_hint("Right Ctrl");
        let closed = Held { open: false, ..OPEN };
        let menu = Held { menu: true, hover: Some(Item::HandsFree), ..OPEN };
        let long = "The largest is Finance with 412 files. After it come Photos with 380, Work with 215 and Music with 97. The rest have less than ten files each, and there are three that are empty: Old, Drafts and Untitled folder. I have not opened any of them.";
        let cases: [(Case, Held); 13] = [
            (("Ready", "", Tone::Neutral, GateState::Idle, 0.0, 0.0, Moving), closed),
            (("Ready", &hint, Tone::Neutral, GateState::Idle, 0.0, 0.0, Moving), OPEN),
            (("Ready", &more, Tone::Neutral, GateState::Idle, 0.0, 0.0, Moving), OPEN),
            (("Listening", "“open the sales report and”", Tone::Warning, GateState::Voice, 600.0, 0.6, Moving), OPEN),
            (("Thinking", "“open the sales report and export it as a PDF”", Tone::Accent, GateState::Thinking, 1_300.0, 0.0, Moving), OPEN),
            (("Checking", "Checking the screen before clicking", Tone::Accent, GateState::Working, 760.0, 0.0, Moving), OPEN),
            (("Answer", long, Tone::Accent, GateState::Happy, 0.0, 0.0, Moving), OPEN),
            (("Done", "Report exported as a PDF", Tone::Success, GateState::Happy, 0.0, 0.0, Moving), OPEN),
            (("Failed", "Connection lost. Check your network and try again.", Tone::Danger, GateState::Worried, 0.0, 0.0, Moving), OPEN),
            (("Paused", "It does not listen, look or spend", Tone::Neutral, GateState::Resting, 0.0, 0.0, Moving), OPEN),
            (("Thinking", "Without the drop there is a dot", Tone::Accent, GateState::Thinking, 0.0, 0.0, Hidden), OPEN),
            (("Ready", "", Tone::Neutral, GateState::Idle, 0.0, 0.0, Hidden), closed),
            (("Thinking", "“open the sales report”", Tone::Accent, GateState::Thinking, 1_300.0, 0.0, Moving), menu),
        ];
        let s = 2.0;
        let column = ((crate::capsule::WIDE + 40.0) * s) as usize;
        let rows: Vec<[Canvas; 2]> =
            cases.iter().map(|(case, held)| [Look::Day, Look::Night].map(|look| shot(&fonts, case, still, *held, look, s))).collect();
        let h: usize = rows.iter().map(|c| c[0].h + 12).sum::<usize>() + 12;
        let w = 2 * column;
        let mut rgb: Vec<u8> = (0..w * h).flat_map(|i| if i % w < column { [226, 232, 240] } else { [22, 27, 36] }).collect();
        let mut top = 12;
        for pair in &rows {
            for (k, c) in pair.iter().enumerate() {
                let left = k * column + (column - c.w) / 2;
                for (i, p) in c.px.iter().enumerate() {
                    let o = ((top + i / c.w) * w + left + i % c.w) * 3;
                    for (v, new) in rgb[o..o + 3].iter_mut().zip(p) {
                        *v = companion::byte(new + f32::from(*v) / 255.0 * (1.0 - p[3]));
                    }
                }
            }
            top += pair[0].h + 12;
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
            let bytes: Vec<u8> = c.px.iter().flat_map(|p| p.map(companion::byte)).collect();
            std::fs::write(format!("{dir}/{index:04}-{}x{}.rgba", c.w, c.h), bytes).unwrap();
            index += 1;
        };
        let mut hold = |ms: f64, title: &str, tone: Tone, gate: GateState, detail: &dyn Fn(f64) -> String| {
            let mut t = 0.0;
            while t < ms {
                let detail = detail(t);
                let level = if gate == GateState::Voice { voice(t) } else { 0.0 };
                let held = Held { open: !detail.is_empty(), ..OPEN };
                put(shot(&fonts, &(title, &detail, tone, gate, t, level, Companion::Moving), false, held, Look::Day, 2.0));
                t += step;
            }
        };
        // The times are those of a real task: the words appear while they are said, and it acts before the last one.
        use GateState::{Happy, Idle, Thinking, Voice, Working};
        let waiting = format!("While you hold {}", ui().talk_key("Right Ctrl"));
        hold(1100.0, "Ready", Tone::Neutral, Idle, &|_| String::new());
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
        let top = Drawn { size: (354.0, 70.0), is_bottom: false, display };
        assert_eq!(top.rect(), Rect::new(-1280.0 + 463.0, 185.0, 354.0, 70.0));
        assert_eq!(Drawn { is_bottom: true, ..top }.rect(), Rect::new(-1280.0 + 463.0, 900.0 - 70.0 - 15.0, 354.0, 70.0));
    }

    /// In Linux the model sees it: it must not cover more of what there is under it than the one of before, which was 460 wide, 44
    /// high with only a title and 48 plus 18 for each line with more.
    #[test]
    fn the_model_does_not_see_more_of_it_than_before() {
        let Ok(fonts) = Fonts::load() else { return };
        let covers = |v: &View, held| {
            let l = layout(&fonts, v, held);
            assert!(l.size().0 <= 460.0, "{:?}", l.plan);
            (l.plan.w * l.height, l.detail.len())
        };
        let words = "abre el informe de ventas del trimestre y expórtalo en PDF ";
        for detail in ["", "abre", &words[..30], words, &words.repeat(2), &words.repeat(4), &words.repeat(40)] {
            let v = view(Some(detail).filter(|d| !d.is_empty()));
            let (area, lines) = covers(&v, OPEN);
            let before = 460.0 * if lines == 0 { 44.0 } else { 48.0 + 18.0 * lines as f64 };
            assert!(area <= before, "{lines} lines: {area} and {before}");
        }
        let (rest, _) = covers(&view(None), Held { open: false, ..OPEN });
        assert!(rest < 460.0 * 66.0 / 10.0, "{rest}");
    }

    #[test]
    fn the_drop_is_seen_on_its_paper_and_a_dot_takes_its_place() {
        let Ok(fonts) = Fonts::load() else { return };
        let s = 1.6;
        let mut v = view(Some("Abriendo la calculadora"));
        v.tone = Tone::Success;
        let at = |c: &Canvas, r: Rect| {
            let (x, y) = ((r.x + r.w / 2.0 + SHADE.0) * s, (r.y + r.h / 2.0 + SHADE.1) * s);
            c.px[y as usize * c.w + x as usize]
        };
        for look in [Look::Day, Look::Night] {
            // Without the companion, the dot of the state.
            v.companion = Companion::Hidden;
            let (dot, l) = draw(&fonts, &v, OPEN, look, s);
            let [r, g, b, _] = at(&dot, l.plan.sign);
            assert!(g > 0.7 && r < 0.4 && b < 0.5, "the green dot");
            // With it, nothing under it: it goes on top in each frame, and it fits.
            v.companion = Companion::Moving;
            let (mut c, l) = draw(&fonts, &v, OPEN, look, s);
            let paper = at(&c, l.plan.sign);
            assert!((paper[0] - paper[2]).abs() < 0.1, "{paper:?}");
            let (x, y, side) = sign_box(&l.plan, s);
            let loud = companion::draw(&companion::pose(GateState::Voice, 900.0, 1.0, false), x, y, side);
            assert_eq!((c.clip(&loud).2, c.clip(&loud).3), (loud.size, loud.size));
            c.put(&companion::draw(&Pose::idle(), x, y, side));
            let [r, _, b, _] = at(&c, l.plan.sign);
            assert!(b > 0.9 && r < 0.5, "{r} {b}");
        }
    }

    #[test]
    fn long_answers_wrap_and_stop_at_six_lines() {
        let Ok(fonts) = Fonts::load() else { return };
        let long = "palabra ".repeat(200);
        let l = layout(&fonts, &view(Some(&long)), OPEN);
        assert_eq!(l.detail.len(), MAX_DETAIL_LINES);
        assert!(l.detail.last().unwrap().ends_with('…'));
        let short = layout(&fonts, &view(None), OPEN);
        assert!(short.height < l.height);
        let menu = layout(&fonts, &view(None), Held { menu: true, ..OPEN });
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
    fn the_drawing_is_a_pill_with_text() {
        let Ok(fonts) = Fonts::load() else { return };
        let (c, l) = draw(&fonts, &view(Some("Abriendo la calculadora")), OPEN, Look::Day, 1.6);
        assert_eq!((c.w, c.h), ((l.size().0 * 1.6).round() as usize, (l.size().1 * 1.6).round() as usize));
        // Outside of its corners there is only shadow, and it is opaque in the middle.
        assert!(c.px[(SHADE.1 * 1.6) as usize * c.w + (SHADE.0 * 1.6) as usize][3] < 0.2);
        assert!(c.px[(c.h / 2) * c.w + c.w / 2][3] > 0.9);
        // There is dark text in the title row.
        let title = l.plan.title.unwrap();
        let row = ((title.y + 9.0 + SHADE.1) * 1.6) as usize;
        let dark = (0..c.w).filter(|x| c.px[row * c.w + x][0] < 0.3 && c.px[row * c.w + x][3] > 0.9).count();
        assert!(dark > 10, "{dark}");
        // And the key that stops it, while there is something to stop.
        assert!(l.plan.key.is_some());
        let ready = View { active: false, ..view(None) };
        assert!(layout(&fonts, &ready, OPEN).plan.key.is_none());
    }
}
