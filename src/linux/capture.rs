//! The screen on Wayland: wlr-screencopy of each monitor, copied to shared memory. Works on Hyprland, sway and the other
//! wlroots compositors.
//!
//! As on Windows, the capture of a monitor opens when somebody asks for it (`wake`, or the brain looking) and closes by itself 15
//! s after the last time. While it is open, it asks for one frame after another; one equal to the previous one does
//! not make a new frame, it only says that the screen is still the same up to that look. The coordinates are the
//! logical ones of the compositor (those of its windows and the pointer); the original image has the real resolution
//! of the monitor.
//!
//! The marks come out in the images, and one that moves makes another image each time. The compositor says where it changes, and
//! the app knows where it has painted: if that is all there is, nothing is made of it until somebody looks.

use std::sync::Arc;

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};

use super::compositor::Compositor;
use super::outputs::{Listening, Outputs, is_sideways, listen};
use super::overlay::repainted;
use super::shm::{Shm, dispatch_for};
use crate::core::capture::{Capture, Shared, Trouble};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::marks::COPIED_MS;
use crate::core::screen::{Bgra, FrameSource};
use crate::core::screens::Monitor;

/// The minimum time between two frame requests (the compositor composes one per refresh).
const POLL_MS: f64 = 12.0;
/// The time it takes for a change to reach a frame: the next composition and the copy.
const LAG_MS: f64 = 22.0;
/// The capture closes this long after the last time someone requested it.
const IDLE_CLOSE_MS: f64 = 15_000.0;
/// The maximum wait for the buffer description or frame (without damage, sway does not send it until something
/// changes).
const BUFFER_WAIT_MS: f64 = 2_000.0;
/// If all that has changed for this long is what the app has painted, the whole image is taken anyway: something may have
/// changed under it.
const LOOK_MS: f64 = 500.0;
/// What is painted takes less than this to be seen.
const PRESENT_MS: f64 = 100.0;
/// How many pixels further than where it was painted a mark may be, if the compositor stretches it.
const STRETCH: f64 = 2.0;
/// More pieces than these are not worth looking at one by one. An arrow across the screen has five hundred.
const MOST_PIECES: usize = 2_000;
/// Some compositors say each time that all of the monitor has changed. Then one row of this many is compared, and the next time the
/// next one.
const ROWS_APART: usize = 4;

/// What the compositor reports about the current frame.
#[derive(Default)]
struct Pending {
    /// Format, width, height, and bytes per row of the buffer in shared memory.
    buffer: Option<(WEnum<wl_shm::Format>, u32, u32, u32)>,
    buffer_done: bool,
    y_invert: bool,
    /// Where it has changed since the one before, in its pixels.
    damage: Vec<Rect>,
    ready: bool,
    failed: bool,
}

struct State {
    outputs: Outputs,
    frame: Pending,
}

impl AsMut<Outputs> for State {
    fn as_mut(&mut self) -> &mut Outputs {
        &mut self.outputs
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        state.outputs.registry_event(registry, &event, qh);
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_screencopy_frame_v1::{Event, Flags};
        match event {
            Event::Buffer { format, width, height, stride } => state.frame.buffer = Some((format, width, height, stride)),
            Event::BufferDone => state.frame.buffer_done = true,
            Event::Flags { flags: WEnum::Value(f) } => state.frame.y_invert = f.contains(Flags::YInvert),
            Event::Damage { x, y, width, height } => {
                state.frame.damage.push(Rect::new(f64::from(x), f64::from(y), f64::from(width), f64::from(height)));
            }
            Event::Ready { .. } => state.frame.ready = true,
            Event::Failed => state.frame.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1);
delegate_noop!(State: zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_dispatch!(State: [wl_output::WlOutput: u32] => Outputs);
delegate_dispatch!(State: [zxdg_output_v1::ZxdgOutputV1: u32] => Outputs);

/// The memory where the compositor copies, as long as size and format do not change.
struct Target {
    key: (u32, u32, u32, u32),
    shm: Shm,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

/// An open connection with the compositor to capture.
struct Session {
    _conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    shm: wl_shm::WlShm,
    manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    target: Option<Target>,
    /// Which way up the monitor was for it.
    transform: Option<wl_output::Transform>,
    /// The last capture, to avoid framing an identical screen.
    previous: Option<Arc<Bgra>>,
    /// The one before: once nobody has it, its memory is for the next one.
    spare: Option<Arc<Bgra>>,
    delivered: bool,
    /// The compositor does not tell what changes between two requests (`Compositor::misses_changes`).
    misses_changes: bool,
    /// Nobody knows if the screen is still like the last image: the next request does not wait for a change.
    is_unsure: bool,
    /// When the compositor answered last, and when all of an image was taken last.
    answered_at: f64,
    taken_at: f64,
    /// The marks are no longer where they are in the last image. The rest is.
    is_behind: bool,
    /// How many times that has been seen.
    turn: usize,
}

impl Session {
    fn open(misses_changes: bool) -> Result<Session, String> {
        let conn = super::connect()?;
        let (globals, mut queue): (GlobalList, EventQueue<State>) = registry_queue_init(&conn).map_err(|e| format!("wayland: {e}"))?;
        let qh = queue.handle();
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| "the compositor does not offer wl_shm".to_string())?;
        let manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| "the compositor does not allow screen capture (no wlr-screencopy)".to_string())?;
        let mut state = State { outputs: Outputs::bind(&globals, &qh), frame: Pending::default() };
        // Two round trips: the monitors and, after them, their xdg-output data.
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        if state.outputs.all.is_empty() {
            return Err("the compositor has no monitors".into());
        }
        Ok(Session {
            _conn: conn,
            queue,
            qh,
            state,
            shm,
            manager,
            target: None,
            transform: None,
            previous: None,
            spare: None,
            delivered: false,
            misses_changes,
            is_unsure: false,
            answered_at: 0.0,
            taken_at: 0.0,
            is_behind: false,
            turn: 0,
        })
    }

    fn wait(&mut self, done: impl Fn(&Pending) -> bool, ms: f64) -> Result<bool, String> {
        let until = now_ms() + ms;
        while !done(&self.state.frame) {
            let left = until - now_ms();
            if left <= 0.0 {
                return Ok(false);
            }
            dispatch_for(&mut self.queue, &mut self.state, left.min(50.0))?;
        }
        Ok(true)
    }

    /// A frame of the monitor, and when it was copied. None if it is the same as the previous one (or the compositor had nothing
    /// new), if only the marks have moved (`is_behind`), or if nobody knows (`is_unsure`).
    fn grab(&mut self, shared: &Shared) -> Result<Option<(Arc<Bgra>, f64)>, String> {
        let monitor = self.state.outputs.named(&shared.monitor.id).ok_or("the monitor is gone")?;
        let (output, transform) = (monitor.output.clone(), monitor.facts.transform);
        // Half way round it is as big as it was, and what is known of it is upside down.
        if self.transform.replace(transform).is_some_and(|t| t != transform) {
            (self.previous, self.delivered) = (None, false);
        }
        self.state.frame = Pending::default();
        let frame = self.manager.capture_output(0, &output, &self.qh, ());
        let v3 = self.manager.version() >= 3;
        let described = self.wait(|p| p.failed || if v3 { p.buffer_done } else { p.buffer.is_some() }, BUFFER_WAIT_MS)?;
        let result = self.copy(&frame, described, shared);
        // To turn a big one takes tens of milliseconds, and it is not newer for that.
        let copied = now_ms();
        frame.destroy();
        Ok(result?.map(|image| (upright(image, transform), copied)))
    }

    fn copy(
        &mut self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        described: bool,
        shared: &Shared,
    ) -> Result<Option<Arc<Bgra>>, String> {
        if !described || self.state.frame.failed {
            return Err("the compositor did not describe the frame".into());
        }
        let Some((format, width, height, stride)) = self.state.frame.buffer else {
            return Err("the compositor does not offer capture in shared memory".into());
        };
        let WEnum::Value(format) = format else { return Err("unknown capture format".into()) };
        let swap = match format {
            wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => false,
            wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => true,
            other => return Err(format!("unsupported capture format: {other:?}")),
        };
        let key = (format as u32, width, height, stride);
        if self.target.as_ref().is_none_or(|t| t.key != key) {
            self.target = None;
            let len = stride as usize * height as usize;
            let shm = Shm::new(len)?;
            let pool = self.shm.create_pool(shm.fd(), len as i32, &self.qh, ());
            let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, &self.qh, ());
            self.target = Some(Target { key, shm, pool, buffer });
            self.previous = None;
        }
        let Some(target) = self.target.as_ref() else { return Err("no buffer".into()) };
        // The first one does not wait for a change: up to 0.53, Hyprland would not send it while nothing moves on the monitor, and
        // nothing does on the ones that the user is not on.
        let look_at = self.taken_at + LOOK_MS;
        let is_late = self.is_behind && (shared.wants_news() || now_ms() >= look_at);
        let waits = self.delivered && !std::mem::take(&mut self.is_unsure) && !is_late;
        if waits && frame.version() >= 2 {
            frame.copy_with_damage(&target.buffer);
        } else {
            frame.copy(&target.buffer);
        }
        // With damage, the compositor does not respond until something changes: meanwhile, the screen remains as it
        // was. If it misses changes, what the last image does not have may never come. With a single monitor it does: the
        // capsule of the app moves there, and every image is a whole one.
        let misses_changes = self.misses_changes && self.state.outputs.all.len() > 1;
        let silence = match (waits, self.is_behind, misses_changes) {
            (false, ..) => Silence::Slow,
            (true, true, _) => Silence::Behind(look_at),
            (true, false, true) => Silence::Unsure,
            (true, false, false) => Silence::Same,
        };
        if !is_answered(shared, silence, |ms| self.wait(|p| p.ready || p.failed, ms))? {
            self.is_unsure = true;
            return Ok(None);
        }
        if self.state.frame.failed {
            return Err("the compositor could not copy the screen".into());
        }
        let since = std::mem::replace(&mut self.answered_at, now_ms()) - PRESENT_MS;
        let Some(target) = self.target.as_ref() else { return Err("no buffer".into()) };
        let turned = self.transform.filter(|_| !self.state.frame.y_invert).map(|t| Turned::of(t, (width, height)));
        if waits
            && now_ms() < look_at
            && shared.is_only_glanced()
            && let (Some(turned), Some(last)) = (turned, &self.previous)
        {
            let ours = on_panel(&repainted(since), shared.monitor.rect, turned);
            let is_same = |piece: &Rect, rows| is_same(target.shm.bytes(), stride, swap, last, piece, rows);
            if is_only_ours(&self.state.frame.damage, &ours, (width, height), self.turn, is_same) {
                (self.is_behind, self.turn) = (true, self.turn + 1);
                return Ok(None);
            }
        }
        (self.taken_at, self.is_behind) = (now_ms(), false);
        let memory = self.spare.take().and_then(|s| Arc::try_unwrap(s).ok()).map(|s| s.data).unwrap_or_default();
        let image = Arc::new(to_bgra(target.shm.bytes(), width, height, stride, swap, self.state.frame.y_invert, memory));
        if self.previous.as_ref() == Some(&image) {
            self.spare = Some(image);
            return Ok(None);
        }
        self.spare = self.previous.replace(image.clone());
        Ok(Some(image))
    }
}

/// What it means that the compositor does not answer yet.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Silence {
    /// Nothing has changed since the last image.
    Same,
    /// Nothing has changed since it was asked. Before that, it may have: it does not tell.
    Unsure,
    /// Nothing but the marks has changed since the last image, and until then nobody needs them.
    Behind(f64),
    /// It has been asked for what there is now, and it takes a while.
    Slow,
}

/// Waits for the answer to a request. False: it is not worth waiting any longer. `has_come` waits for it some milliseconds.
fn is_answered(shared: &Shared, silence: Silence, mut has_come: impl FnMut(f64) -> Result<bool, String>) -> Result<bool, String> {
    // Whoever looks when the last image is behind has to wait for another one.
    let step = if matches!(silence, Silence::Behind(_)) { 8.0 } else { 50.0 };
    while !has_come(step)? {
        let is_over = match silence {
            Silence::Same => {
                shared.checked(now_ms() - LAG_MS);
                false
            }
            Silence::Unsure => shared.wants_news(),
            Silence::Behind(until) => shared.wants_news() || now_ms() >= until,
            Silence::Slow => false,
        };
        if is_over || !shared.is_wanted() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Pieces of the desktop, in the pixels of the panel of a monitor, with what the compositor may add to them.
fn on_panel(pieces: &[Rect], monitor: Rect, turned: Turned) -> Vec<Rect> {
    let whole = Rect::new(0.0, 0.0, turned.width as f64, turned.height as f64);
    let (across, down) = (whole.w / monitor.w, whole.h / monitor.h);
    let place = |r: &Rect| {
        let (x, y) = (((r.x - monitor.x) * across).floor() - STRETCH, ((r.y - monitor.y) * down).floor() - STRETCH);
        let (to_x, to_y) = (((r.max_x() - monitor.x) * across).ceil() + STRETCH, ((r.max_y() - monitor.y) * down).ceil() + STRETCH);
        Rect::new(x, y, to_x - x, to_y - y).intersection(&whole)
    };
    pieces.iter().filter_map(place).map(|r| turned.in_panel(&r)).collect()
}

/// Which rows of a piece: the first one, counted from the top of the image, and how many from each one to the next.
type Rows = (usize, usize);

/// Whether nothing but what the app has painted, `ours`, has changed in a copy of that size. `damage` is where the compositor says
/// that it has. Some always say that everywhere: what is not ours is only believed after comparing it, with `is_same`, and in that
/// case some of its rows in each `turn`.
fn is_only_ours(
    damage: &[Rect],
    ours: &[Rect],
    (width, height): (u32, u32),
    turn: usize,
    mut is_same: impl FnMut(&Rect, Rows) -> bool,
) -> bool {
    let whole = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let mut left: Vec<Rect> = if damage.is_empty() { vec![whole] } else { damage.iter().filter_map(|d| d.intersection(&whole)).collect() };
    let rows = if left.contains(&whole) { (turn % ROWS_APART, ROWS_APART) } else { (0, 1) };
    for hole in ours {
        left = left.iter().flat_map(|piece| around(piece, hole)).collect();
        if left.len() > MOST_PIECES {
            return false;
        }
    }
    left.iter().all(|piece| is_same(piece, rows))
}

/// What is left of a piece without a hole.
fn around(piece: &Rect, hole: &Rect) -> impl Iterator<Item = Rect> + use<> {
    let (piece, cut) = (*piece, piece.intersection(hole));
    let sides = cut.map_or([piece, Rect::default(), Rect::default(), Rect::default()], |cut| {
        [
            Rect::new(piece.x, piece.y, piece.w, cut.y - piece.y),
            Rect::new(piece.x, cut.max_y(), piece.w, piece.max_y() - cut.max_y()),
            Rect::new(piece.x, cut.y, cut.x - piece.x, cut.h),
            Rect::new(cut.max_x(), cut.y, piece.max_x() - cut.max_x(), cut.h),
        ]
    });
    sides.into_iter().filter(|side| !side.is_empty())
}

/// Whether those rows of a piece of the copy of the compositor are as in the last image.
fn is_same(bytes: &[u8], stride: u32, swap: bool, last: &Bgra, piece: &Rect, (first, apart): Rows) -> bool {
    let [x, y, w, h] = [piece.x, piece.y, piece.w, piece.h].map(|v| v as usize);
    let (stride, row) = (stride as usize, last.width as usize * 4);
    (y + (first + apart - y % apart) % apart..y + h).step_by(apart).all(|y| {
        let now = bytes[y * stride + x * 4..][..w * 4].chunks_exact(4);
        let both = now.zip(last.data[y * row + x * 4..][..w * 4].chunks_exact(4));
        // All of the row, without stopping at the first one: the processor does several pixels at once.
        let differ = |sum: u32, (now, last): (&[u8], &[u8]), of: fn(&[u8]) -> u32| sum | (of(now) ^ word(last));
        0 == if swap { both.fold(0, |sum, pair| differ(sum, pair, swapped)) } else { both.fold(0, |sum, pair| differ(sum, pair, opaque)) }
    })
}

fn word(pixel: &[u8]) -> u32 {
    u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]])
}

/// Of a pixel of the compositor, the one of an image. The fourth byte can be anything.
fn opaque(pixel: &[u8]) -> u32 {
    word(pixel) | 0xff00_0000
}

/// The same, with the red where the blue goes.
fn swapped(pixel: &[u8]) -> u32 {
    let v = opaque(pixel);
    v & 0xff00_ff00 | v >> 16 & 0xff | (v & 0xff) << 16
}

/// Converts the compositor copy to top-down, opaque BGRA. `memory` is that of an image that is no longer needed, if there is one.
fn to_bgra(bytes: &[u8], width: u32, height: u32, stride: u32, swap: bool, y_invert: bool, memory: Vec<u8>) -> Bgra {
    let (w, h, stride) = (width as usize, height as usize, stride as usize);
    let mut data = memory;
    data.resize(w * h * 4, 0);
    for (row, dst) in data.chunks_exact_mut(w * 4).enumerate() {
        let from = if y_invert { h - 1 - row } else { row };
        // Four bytes at a time, and always the same with each: the processor does several pixels at once.
        let pixels = dst.chunks_exact_mut(4).zip(bytes[from * stride..from * stride + w * 4].chunks_exact(4));
        if swap {
            pixels.for_each(|(d, s)| d.copy_from_slice(&swapped(s).to_le_bytes()));
        } else {
            pixels.for_each(|(d, s)| d.copy_from_slice(&opaque(s).to_le_bytes()));
        }
    }
    Bgra::new(width, height, data)
}

/// Where what is seen on a monitor that may be turned is in its panel.
#[derive(Clone, Copy)]
struct Turned {
    /// How big it is as it is seen, and how many pixels a row of the panel has.
    width: isize,
    height: isize,
    row: isize,
    /// In the panel: where the first pixel is, and how far the next one across and the next one down are.
    first: isize,
    across: isize,
    down: isize,
}

impl Turned {
    fn of(transform: wl_output::Transform, (width, height): (u32, u32)) -> Turned {
        use wl_output::Transform;
        let (w, h) = (width as isize, height as isize);
        let (last_column, last_row) = (w - 1, (h - 1) * w);
        let (first, across, down) = match transform {
            Transform::_90 => (last_row, -w, 1),
            Transform::_180 => (last_row + last_column, -1, -w),
            Transform::_270 => (last_column, w, -1),
            Transform::Flipped => (last_column, -1, w),
            Transform::Flipped90 => (0, w, 1),
            Transform::Flipped180 => (last_row, 1, -w),
            Transform::Flipped270 => (last_row + last_column, -w, -1),
            _ => (0, 1, w),
        };
        let (width, height) = if is_sideways(transform) { (h, w) } else { (w, h) };
        Turned { width, height, row: w, first, across, down }
    }

    fn at(&self, x: isize, y: isize) -> isize {
        self.first + x * self.across + y * self.down
    }

    /// A piece of what is seen, all of it inside.
    fn in_panel(&self, piece: &Rect) -> Rect {
        let of = |x: f64, y: f64| {
            let at = self.at(x as isize, y as isize);
            ((at % self.row) as f64, (at / self.row) as f64)
        };
        let (a, b) = (of(piece.x, piece.y), of(piece.max_x() - 1.0, piece.max_y() - 1.0));
        Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs() + 1.0, (a.1 - b.1).abs() + 1.0)
    }
}

/// The image as it is seen, from the one of the panel of a monitor that is turned.
fn upright(raw: Arc<Bgra>, transform: wl_output::Transform) -> Arc<Bgra> {
    if transform == wl_output::Transform::Normal {
        return raw;
    }
    let turned = Turned::of(transform, (raw.width, raw.height));
    let mut data = Vec::with_capacity(raw.data.len());
    for y in 0..turned.height {
        for x in 0..turned.width {
            let at = turned.at(x, y) as usize * 4;
            data.extend_from_slice(&raw.data[at..at + 4]);
        }
    }
    Arc::new(Bgra::new(turned.width as u32, turned.height as u32, data))
}

/// The monitors of the compositor.
struct Wayland {
    monitors: Listening,
    /// The name of the one the user is on.
    pick: Box<dyn Fn() -> Option<String> + Send + Sync>,
    misses_changes: bool,
    error: Trouble,
}

impl Displays for Wayland {
    fn monitors(&self) -> Vec<Monitor> {
        self.monitors.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn user_on(&self) -> Option<String> {
        (self.pick)()
    }

    fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
        let misses_changes = self.misses_changes;
        Arc::new(Capture::start(monitor.clone(), self.error.clone(), IDLE_CLOSE_MS, move |shared| run(shared, misses_changes)))
    }

    fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub type LinFrames = Captures;

impl Captures {
    /// The monitors, with their captures closed until someone requests them. `pick` says which one the user is on, by its name.
    /// First checks once that the compositor allows capture, to warn at startup and not on the first task.
    pub fn start(pick: Box<dyn Fn() -> Option<String> + Send + Sync>) -> Result<Arc<Captures>, String> {
        let misses_changes = Compositor::detect().misses_changes();
        drop(Session::open(misses_changes)?);
        Ok(Arc::new(Captures::new(Box::new(Wayland { monitors: listen()?, pick, misses_changes, error: Trouble::default() }))))
    }
}

fn run(shared: &Shared, misses_changes: bool) {
    while shared.rest() {
        let mut session: Option<Session> = None;
        while shared.is_wanted() {
            if session.is_none() {
                match Session::open(misses_changes) {
                    Ok(s) => {
                        session = Some(s);
                        shared.set_error(None);
                        shared.motion.awake(now_ms());
                    }
                    Err(e) => {
                        shared.set_error(Some(e));
                        sleep_ms(500.0);
                        continue;
                    }
                }
            }
            let Some(s) = session.as_mut() else { continue };
            let looked = now_ms();
            match s.grab(shared) {
                Ok(Some((image, copied))) => {
                    let composed = copied - COPIED_MS;
                    shared.show(image, composed, looked.max(composed - LAG_MS));
                    s.delivered = true;
                }
                Ok(None) => {
                    if s.delivered && !s.is_unsure && !s.is_behind {
                        shared.checked(looked);
                    }
                }
                Err(e) => {
                    shared.set_error(Some(e));
                    session = None;
                    sleep_ms(200.0);
                    continue;
                }
            }
            let spent = now_ms() - looked;
            if spent < POLL_MS {
                sleep_ms(POLL_MS - spent);
            }
            shared.pause(looked);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use super::*;

    /// A capture with an image, which asks for the next one to a compositor that never answers. It tells when it has the image and
    /// when it stops waiting for the answer.
    fn in_silence(silence: Silence) -> (Capture, Receiver<&'static str>) {
        let (tell, told) = channel();
        let rect = Rect::new(0.0, 0.0, 8.0, 4.0);
        let monitor = Monitor { id: "DP-1".into(), name: "DP-1".into(), rect, width: 8, height: 4, scale: 1.0 };
        let capture = Capture::start(monitor, Trouble::default(), 600.0, move |shared| {
            shared.rest();
            shared.show(Bgra::filled(8, 4, 0, 0, 0), now_ms(), now_ms());
            let _ = tell.send("image");
            let nothing_comes = |ms: f64| {
                sleep_ms(ms.min(20.0));
                Ok(false)
            };
            assert_eq!(is_answered(shared, silence, nothing_comes), Ok(false));
            let _ = tell.send("over");
        });
        capture.wake();
        assert_eq!(told.recv_timeout(Duration::from_secs(2)), Ok("image"));
        (capture, told)
    }

    #[test]
    fn a_silent_compositor_says_that_nothing_changes() {
        let (capture, told) = in_silence(Silence::Same);
        let asked = now_ms();
        while capture.checked_at() < asked && now_ms() < asked + 2_000.0 {
            sleep_ms(5.0);
        }
        assert!(capture.checked_at() >= asked);
        assert!(told.try_recv().is_err(), "it goes on waiting for the change");
        assert_eq!(told.recv_timeout(Duration::from_secs(2)), Ok("over"), "until nobody looks");
    }

    #[test]
    fn the_silence_of_one_that_misses_changes_says_nothing() {
        let (capture, told) = in_silence(Silence::Unsure);
        assert!(told.recv_timeout(Duration::from_millis(150)).is_err(), "nobody looks: there is no hurry to know");
        let known = capture.checked_at();
        assert_eq!(told.recv_timeout(Duration::from_millis(300)), Ok("over"), "somebody does: it has to ask again");
        assert_eq!(capture.checked_at(), known);
    }

    #[test]
    fn what_there_is_now_is_waited_for() {
        let (capture, told) = in_silence(Silence::Slow);
        let known = capture.checked_at();
        assert!(told.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(capture.checked_at(), known);
    }

    #[test]
    fn whoever_looks_when_the_last_image_is_behind_has_another_one() {
        // It does not say that the screen is like the last image, and it ends as soon as somebody looks.
        let (capture, told) = in_silence(Silence::Behind(now_ms() + 60_000.0));
        assert!(told.recv_timeout(Duration::from_millis(150)).is_err(), "nobody looks: there is no hurry");
        let known = capture.checked_at();
        assert_eq!(told.recv_timeout(Duration::from_millis(100)), Ok("over"));
        assert_eq!(capture.checked_at(), known);
        // And, without anybody, at its time.
        let (_capture, told) = in_silence(Silence::Behind(now_ms() + 150.0));
        assert_eq!(told.recv_timeout(Duration::from_millis(400)), Ok("over"));
    }

    /// The copy of a monitor of 400 x 300 over a page, in the memory of the compositor: with gaps between rows, the fourth byte
    /// of each pixel with anything, and red and blue the other way round if `swap`.
    struct Copy {
        bytes: Vec<u8>,
        swap: bool,
    }

    const STRIDE: u32 = 400 * 4 + 32;

    impl Copy {
        fn of(image: &Bgra, swap: bool) -> Copy {
            let row = |(y, row): (usize, &[u8])| {
                let pixel = move |(x, p): (usize, &[u8])| {
                    let [blue, red] = if swap { [p[2], p[0]] } else { [p[0], p[2]] };
                    [blue, p[1], red, (x * 7 + y) as u8]
                };
                row.chunks_exact(4).enumerate().flat_map(pixel).chain([9; 32]).collect::<Vec<u8>>()
            };
            Copy { bytes: image.data.chunks_exact(400 * 4).enumerate().flat_map(row).collect(), swap }
        }

        /// In how many of four turns it is seen that it brings more than what the app has painted, after `last`.
        fn tells(&self, last: &Bgra, damage: &[Rect], ours: &[Rect]) -> usize {
            let is_same = |piece: &Rect, rows| is_same(&self.bytes, STRIDE, self.swap, last, piece, rows);
            (6..10).filter(|turn| !is_only_ours(damage, ours, (400, 300), *turn, is_same)).count()
        }
    }

    fn page() -> Bgra {
        let mut image = Bgra::filled(400, 300, 250, 250, 250);
        (0..15).for_each(|i| image.fill_rect(Rect::new(20.0, 10.0 + 19.0 * f64::from(i), 330.0, 9.0), 40, 60, 80));
        image
    }

    /// The mark of a box: four bars, `out` pixels further out in each beat.
    fn bars(out: f64) -> [Rect; 4] {
        let r = Rect::new(100.0, 80.0, 160.0, 120.0).inset(-out);
        let (w, h) = (6.0, 6.0);
        [
            Rect::new(r.x, r.y, r.w, h),
            Rect::new(r.x, r.max_y() - h, r.w, h),
            Rect::new(r.x, r.y, w, r.h),
            Rect::new(r.max_x() - w, r.y, w, r.h),
        ]
    }

    fn with_box(out: f64) -> Bgra {
        let mut image = page();
        bars(out).iter().for_each(|bar| image.fill_rect(*bar, 200, 30, 220));
        image
    }

    const EVERYWHERE: [Rect; 1] = [Rect::new(0.0, 0.0, 400.0, 300.0)];

    #[test]
    fn a_beat_of_a_mark_brings_nothing() {
        let (last, painted) = (with_box(0.0), [bars(0.0), bars(3.0)].concat());
        for swap in [false, true] {
            let beat = Copy::of(&with_box(3.0), swap);
            assert_eq!(beat.tells(&last, &painted, &painted), 0, "a compositor that says where");
            // Some always say that everything has changed, and nothing says that a copy without it is the same.
            assert_eq!(beat.tells(&last, &EVERYWHERE, &painted), 0, "one that does not");
            assert_eq!(beat.tells(&last, &[], &painted), 0, "and one that says nothing");
            assert_eq!(beat.tells(&last, &EVERYWHERE, &[]), 4, "if it was not the app, it is something else");
        }
    }

    #[test]
    fn what_changes_at_the_same_time_is_not_lost_under_a_mark() {
        let (last, painted) = (with_box(0.0), [bars(0.0), bars(3.0)].concat());
        // In the middle of the mark, which is where one looks: a letter, a text cursor. Beside it, and in the last corner.
        let places = [
            Rect::new(170.0, 130.0, 8.0, 9.0),
            Rect::new(181.0, 124.0, 1.0, 14.0),
            Rect::new(109.5, 90.0, 1.0, 1.0),
            Rect::new(399.0, 299.0, 1.0, 1.0),
        ];
        for (place, swap) in places.iter().flat_map(|p| [(p, false), (p, true)]) {
            let mut now = with_box(3.0);
            now.fill_rect(*place, 0, 0, 0);
            let (copy, damage) = (Copy::of(&now, swap), [&painted[..], &[*place]].concat());
            assert_eq!(copy.tells(&last, &damage, &painted), 4, "{place:?}");
            // To compare all of a big monitor in each beat takes long: what is less than four rows tall waits for its turn.
            assert_eq!(copy.tells(&last, &EVERYWHERE, &painted), if place.h < 4.0 { 1 } else { 4 }, "{place:?}");
            assert_eq!(copy.tells(&last, &[], &painted), if place.h < 4.0 { 1 } else { 4 }, "{place:?}");
        }
    }

    #[test]
    fn a_long_arrow_that_moves_brings_nothing_either() {
        // The compositor says each row of it apart, and the app has painted it in other pieces.
        let row = |i: usize| Rect::new(i as f64 / 4.0, (i % 300) as f64, 12.0, 1.0);
        let damage: Vec<Rect> = (0..1200).map(row).map(|r| Rect::new(r.x.floor(), r.y, r.w, r.h)).collect();
        let ours: Vec<Rect> = (0..600).map(|i| row(2 * i).union(row(2 * i + 1)).inset(-1.0)).collect();
        assert!(is_only_ours(&damage, &ours, (400, 300), 0, |piece, _| panic!("{piece:?} is ours")));
    }

    #[test]
    fn what_the_app_paints_is_found_in_the_pixels_of_its_monitor() {
        // At the left of the main one, and at 150 %.
        let monitor = Rect::new(-1280.0, 200.0, 1280.0, 720.0);
        let as_it_is = Turned::of(wl_output::Transform::Normal, (1920, 1080));
        let ours = on_panel(&[Rect::new(-1180.0, 300.0, 101.0, 10.5)], monitor, as_it_is);
        assert_eq!(ours, [Rect::new(148.0, 148.0, 156.0, 20.0)]);
    }

    #[test]
    fn what_the_app_paints_is_found_in_the_panel_of_a_turned_monitor() {
        use wl_output::Transform::{_90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270, Normal};
        // One in the middle, and another one that goes out of a corner. Another one is not on this monitor.
        let pieces = [Rect::new(130.0, 220.0, 20.0, 7.0), Rect::new(95.0, 195.0, 15.0, 15.0), Rect::new(0.0, 200.0, 50.0, 10.0)];
        for transform in [Normal, _90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270] {
            let (width, height) = if is_sideways(transform) { (60, 90) } else { (90, 60) };
            let ours = on_panel(&pieces, Rect::new(100.0, 200.0, f64::from(width), f64::from(height)), Turned::of(transform, (90, 60)));
            assert_eq!(ours.len(), 2, "{transform:?}");
            let mut raw = Bgra::filled(90, 60, 250, 250, 250);
            ours.iter().for_each(|piece| raw.fill_rect(*piece, 0, 0, 0));
            let mut seen = Bgra::filled(width, height, 250, 250, 250);
            pieces.iter().for_each(|p| seen.fill_rect(Rect::new(p.x - 100.0, p.y - 200.0, p.w, p.h).inset(-STRETCH), 0, 0, 0));
            assert!(*upright(Arc::new(raw), transform) == seen, "{transform:?}");
        }
    }

    /// What a sway with its monitor turned each way gives for a background with red, green and blue in the top left, top right
    /// and bottom left corners, against what grim shows. (Sway turns clockwise: its `transform 90` is 270 here.)
    #[test]
    fn a_turned_monitor_is_seen_upright() {
        use wl_output::Transform::{_90, _180, _270, Flipped, Flipped90, Flipped180, Flipped270, Normal};
        let picture = |w: u32, rows: [&str; 2]| {
            let pixels = rows.concat().bytes().flat_map(|c| [c, c, c, 255]).collect();
            Bgra::new(w, 2, pixels)
        };
        let wide = picture(3, ["r-g", "b-x"]);
        for (turned, raw) in [
            (Normal, picture(3, ["r-g", "b-x"])),
            (_180, picture(3, ["x-b", "g-r"])),
            (Flipped, picture(3, ["g-r", "x-b"])),
            (Flipped180, picture(3, ["b-x", "r-g"])),
        ] {
            assert_eq!(*upright(Arc::new(raw), turned), wide, "{turned:?}");
        }
        // On its side: two across and three down.
        let tall = Bgra::new(2, 3, "rg--bx".bytes().flat_map(|c| [c, c, c, 255]).collect());
        for (turned, raw) in [
            (_270, picture(3, ["b-r", "x-g"])),
            (_90, picture(3, ["g-x", "r-b"])),
            (Flipped270, picture(3, ["x-g", "b-r"])),
            (Flipped90, picture(3, ["r-b", "g-x"])),
        ] {
            assert_eq!(*upright(Arc::new(raw), turned), tall, "{turned:?}");
        }
    }

    /// `cargo test --release what_an_image_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_an_image_costs() {
        use crate::core::motion::Motion;
        use crate::core::screen::Frame;
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let page = |by: u32| -> Vec<u8> { (0..w * h).flat_map(|i| [(((i + by * w) * 2_654_435_761) >> 24) as u8, (i >> 9) as u8, 90, 0]).collect() };
            let raw = [page(0), page(7)];
            let ms = |name: &str, run: &mut dyn FnMut(usize)| {
                let start = std::time::Instant::now();
                (0..20).for_each(run);
                println!("{w}x{h} {name}: {:.2} ms", start.elapsed().as_secs_f64() * 50.0);
            };
            let mut memory = Vec::new();
            for swap in [false, true] {
                ms(if swap { "to convert it, other way round" } else { "to convert it" }, &mut |i| {
                    memory = to_bgra(&raw[i % 2], w, h, w * 4, swap, false, std::mem::take(&mut memory)).data;
                });
            }
            let images = [0, 1].map(|i| Arc::new(to_bgra(&raw[i], w, h, w * 4, false, false, Vec::new())));
            let same = Bgra::clone(&images[0]);
            ms("to compare it", &mut |_| assert!(std::hint::black_box(&same) == &*images[0]));
            for swap in [false, true] {
                let last = to_bgra(&raw[0], w, h, w * 4, swap, false, Vec::new());
                let whole = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
                for (name, apart) in [("to compare it where it is", 1), ("some of its rows", ROWS_APART)] {
                    ms(name, &mut |i| assert!(is_same(std::hint::black_box(&raw[0]), w * 4, swap, &last, &whole, (i % apart, apart))));
                }
            }
            let rect = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
            ms("to make a frame", &mut |i| drop(Frame::from_capture(images[i % 2].clone(), rect, i as f64)));
            let (motion, frames) = (Motion::default(), [0, 1].map(|i| Frame::from_capture(images[i].clone(), rect, i as f64)));
            ms("to know what moves", &mut |i| motion.observe(&frames[i % 2]));
        }
    }

    #[test]
    fn converts_rows_and_channels() {
        // Two pixels per row with 4 bytes of padding, XBGR format (R, G, B, X in memory) and inverted.
        let stride = 12;
        let mut bytes = vec![0u8; stride * 2];
        bytes[..8].copy_from_slice(&[10, 20, 30, 0, 11, 21, 31, 0]);
        bytes[12..20].copy_from_slice(&[40, 50, 60, 0, 41, 51, 61, 0]);
        let img = to_bgra(&bytes, 2, 2, stride as u32, true, true, Vec::new());
        assert_eq!(&img.data[..8], &[60, 50, 40, 255, 61, 51, 41, 255]);
        assert_eq!(&img.data[8..], &[30, 20, 10, 255, 31, 21, 11, 255]);
        // Over the memory of another image, bigger than this one.
        let plain = to_bgra(&bytes, 2, 2, stride as u32, false, false, vec![7; 40]);
        assert_eq!(plain.data, [10, 20, 30, 255, 11, 21, 31, 255, 40, 50, 60, 255, 41, 51, 61, 255]);
    }
}
