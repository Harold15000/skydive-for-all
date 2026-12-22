//! The screen on Wayland: wlr-screencopy of the monitor the compositor says (the focused one), copied to shared
//! memory. Works on Hyprland, sway and the other wlroots compositors.
//!
//! As on Windows, the capture opens when somebody asks for it (`wake`, or the brain looking) and closes by itself 15
//! s after the last time. While it is open, it asks for one frame after another; one equal to the previous one does
//! not make a new frame, it only says that the screen is still the same up to that look. The coordinates are the
//! logical ones of the compositor (those of its windows and the pointer); the original image has the real resolution
//! of the monitor.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};

use super::shm::{Shm, dispatch_for};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::motion::Motion;
use crate::core::screen::{Bgra, Frame, FrameSource};

/// The minimum time between two frame requests (the compositor composes one per refresh).
const POLL_MS: f64 = 12.0;
/// The time it takes for a change to reach a frame: the next composition and the copy.
const LAG_MS: f64 = 22.0;
/// The capture closes this long after the last time someone requested it.
const IDLE_CLOSE_MS: f64 = 15_000.0;
/// How often to check if the desired monitor is still the same.
const PICK_CHECK_MS: f64 = 1_000.0;
/// The maximum wait for the buffer description or frame (without damage, sway does not send it until something
/// changes).
const BUFFER_WAIT_MS: f64 = 2_000.0;

/// A monitor seen by Wayland.
struct Output {
    global: u32,
    output: wl_output::WlOutput,
    name: Option<String>,
    /// Logical position and size (xdg-output): those of the windows and pointer.
    logical: (i32, i32, i32, i32),
    /// The same without xdg-output: `geometry` position and current mode between the scale.
    position: (i32, i32),
    mode: (i32, i32),
    scale: i32,
    has_logical: bool,
}

impl Output {
    fn rect(&self) -> Rect {
        if self.has_logical && self.logical.2 > 0 && self.logical.3 > 0 {
            let (x, y, w, h) = self.logical;
            return Rect::new(x as f64, y as f64, w as f64, h as f64);
        }
        let s = self.scale.max(1) as f64;
        Rect::new(self.position.0 as f64, self.position.1 as f64, self.mode.0 as f64 / s, self.mode.1 as f64 / s)
    }
}

/// What the compositor reports about the current frame.
#[derive(Default)]
struct Pending {
    /// Format, width, height, and bytes per row of the buffer in shared memory.
    buffer: Option<(WEnum<wl_shm::Format>, u32, u32, u32)>,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

struct State {
    outputs: Vec<Output>,
    frame: Pending,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::GlobalRemove { name } = event {
            state.outputs.retain(|o| o.global != name);
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.iter_mut().find(|o| o.global == *global) else { return };
        match event {
            wl_output::Event::Geometry { x, y, .. } => o.position = (x, y),
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. } if flags.contains(wl_output::Mode::Current) => {
                o.mode = (width, height)
            }
            wl_output::Event::Scale { factor } => o.scale = factor,
            wl_output::Event::Name { name } => o.name = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.iter_mut().find(|o| o.global == *global) else { return };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                o.logical.0 = x;
                o.logical.1 = y;
                o.has_logical = true;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical.2 = width;
                o.logical.3 = height;
                o.has_logical = true;
            }
            zxdg_output_v1::Event::Name { name } if o.name.is_none() => o.name = Some(name),
            _ => {}
        }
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
    /// The last capture, to avoid framing an identical screen.
    previous: Option<Vec<u8>>,
    delivered: bool,
}

impl Session {
    fn open() -> Result<Session, String> {
        let conn = super::connect()?;
        let (globals, mut queue): (GlobalList, EventQueue<State>) = registry_queue_init(&conn).map_err(|e| format!("wayland: {e}"))?;
        let qh = queue.handle();
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| "the compositor does not offer wl_shm".to_string())?;
        let manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| "the compositor does not allow screen capture (no wlr-screencopy)".to_string())?;
        let xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
        let mut state = State { outputs: Vec::new(), frame: Pending::default() };
        let listed: Vec<(u32, u32)> =
            globals.contents().with_list(|list| list.iter().filter(|g| g.interface == "wl_output").map(|g| (g.name, g.version)).collect());
        for (name, version) in listed {
            let output: wl_output::WlOutput = globals.registry().bind(name, version.min(4), &qh, name);
            if let Some(x) = &xdg {
                x.get_xdg_output(&output, &qh, name);
            }
            state.outputs.push(Output {
                global: name,
                output,
                name: None,
                logical: (0, 0, 0, 0),
                position: (0, 0),
                mode: (0, 0),
                scale: 1,
                has_logical: false,
            });
        }
        // Two round trips: the monitors and, after them, their xdg-output data.
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        if state.outputs.is_empty() {
            return Err("the compositor has no monitors".into());
        }
        Ok(Session { _conn: conn, queue, qh, state, shm, manager, target: None, previous: None, delivered: false })
    }

    /// The monitor named `wanted`, or the first one.
    fn output(&self, wanted: Option<&str>) -> usize {
        wanted.and_then(|w| self.state.outputs.iter().position(|o| o.name.as_deref() == Some(w))).unwrap_or(0)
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

    /// A frame from monitor `index`. None if it is the same as the previous one (or the compositor had nothing new).
    fn grab(&mut self, index: usize, shared: &Shared) -> Result<Option<Bgra>, String> {
        let output = self.state.outputs.get(index).ok_or("the monitor is gone")?.output.clone();
        self.state.frame = Pending::default();
        let frame = self.manager.capture_output(0, &output, &self.qh, ());
        let v3 = self.manager.version() >= 3;
        let described = self.wait(|p| p.failed || if v3 { p.buffer_done } else { p.buffer.is_some() }, BUFFER_WAIT_MS)?;
        let result = self.copy(&frame, described, shared);
        frame.destroy();
        result
    }

    fn copy(
        &mut self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        described: bool,
        shared: &Shared,
    ) -> Result<Option<Bgra>, String> {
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
        if frame.version() >= 2 {
            frame.copy_with_damage(&target.buffer);
        } else {
            frame.copy(&target.buffer);
        }
        // With damage, the compositor does not respond until something changes: meanwhile, the screen remains as it
        // was.
        loop {
            if self.wait(|p| p.ready || p.failed, 50.0)? {
                break;
            }
            if self.delivered {
                shared.bump(now_ms() - LAG_MS);
            }
            if now_ms() > shared.wanted_until() || shared.take_woken_peek() {
                return Ok(None);
            }
        }
        if self.state.frame.failed {
            return Err("the compositor could not copy the screen".into());
        }
        let Some(target) = self.target.as_ref() else { return Err("no buffer".into()) };
        let image = to_bgra(target.shm.bytes(), width, height, stride, swap, self.state.frame.y_invert);
        if self.previous.as_deref() == Some(image.data.as_slice()) {
            return Ok(None);
        }
        self.previous = Some(image.data.clone());
        Ok(Some(image))
    }
}

/// Converts the compositor copy to top-down, opaque BGRA.
fn to_bgra(bytes: &[u8], width: u32, height: u32, stride: u32, swap: bool, y_invert: bool) -> Bgra {
    let (w, h, stride) = (width as usize, height as usize, stride as usize);
    let mut data = vec![0u8; w * h * 4];
    for row in 0..h {
        let from = if y_invert { h - 1 - row } else { row };
        let src = &bytes[from * stride..from * stride + w * 4];
        let dst = &mut data[row * w * 4..(row + 1) * w * 4];
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            if swap {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
            } else {
                d[..3].copy_from_slice(&s[..3]);
            }
            d[3] = 255;
        }
    }
    Bgra::new(width, height, data)
}

struct Shared {
    latest: Mutex<Option<Arc<Frame>>>,
    /// What moves only in the capture (a video): the guards do not count it as a change.
    motion: Motion,
    checked_at: AtomicU64,
    wanted_until: AtomicU64,
    display: Mutex<Rect>,
    /// The outline of all monitors (for the virtual pointer).
    layout: Mutex<Rect>,
    woken: Mutex<bool>,
    signal: Condvar,
    error: Mutex<Option<String>>,
    /// The name of the monitor to capture; None for the first one.
    pick: Box<dyn Fn() -> Option<String> + Send + Sync>,
}

impl Shared {
    fn wanted_until(&self) -> f64 {
        f64::from_bits(self.wanted_until.load(Ordering::SeqCst))
    }

    fn bump(&self, checked: f64) {
        let old = f64::from_bits(self.checked_at.load(Ordering::SeqCst));
        if checked > old {
            self.checked_at.store(checked.to_bits(), Ordering::SeqCst);
        }
    }

    /// Check now (without consuming the notice: the loop reads it).
    fn take_woken_peek(&self) -> bool {
        *self.woken.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_error(&self, e: Option<String>) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = e;
    }
}

pub struct LinFrames {
    shared: Arc<Shared>,
}

impl LinFrames {
    /// Starts the capture thread, closed until someone requests it. First checks once that the compositor allows
    /// capture, to warn at startup and not on the first task.
    pub fn start(pick: Box<dyn Fn() -> Option<String> + Send + Sync>) -> Result<Arc<LinFrames>, String> {
        let probe = Session::open()?;
        let index = probe.output(pick().as_deref());
        let display = probe.state.outputs[index].rect();
        let layout = layout_of(&probe.state.outputs);
        drop(probe);
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            motion: Motion::default(),
            checked_at: AtomicU64::new(0f64.to_bits()),
            wanted_until: AtomicU64::new(0f64.to_bits()),
            display: Mutex::new(display),
            layout: Mutex::new(layout),
            woken: Mutex::new(false),
            signal: Condvar::new(),
            error: Mutex::new(None),
            pick,
        });
        let inner = shared.clone();
        std::thread::Builder::new().name("capture".into()).spawn(move || run(inner)).map_err(|e| format!("capture: {e}"))?;
        Ok(Arc::new(LinFrames { shared }))
    }

    /// The bounds of the captured monitor, in the compositor's logical coordinates.
    pub fn display(&self) -> Rect {
        *self.shared.display.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The outline of all monitors.
    pub fn layout(&self) -> Rect {
        *self.shared.layout.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn keep(&self, wake: bool) {
        let now = now_ms();
        let was = self.shared.wanted_until();
        self.shared.wanted_until.store((now + IDLE_CLOSE_MS).to_bits(), Ordering::SeqCst);
        if wake || was < now {
            *self.shared.woken.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.shared.signal.notify_all();
        }
    }
}

impl FrameSource for LinFrames {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.keep(false);
        self.shared.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn checked_at(&self) -> f64 {
        self.keep(false);
        f64::from_bits(self.shared.checked_at.load(Ordering::SeqCst))
    }

    fn wake(&self) {
        self.keep(true);
    }

    fn motion(&self) -> Option<&Motion> {
        Some(&self.shared.motion)
    }
}

fn layout_of(outputs: &[Output]) -> Rect {
    let rects: Vec<Rect> = outputs.iter().map(Output::rect).collect();
    let left = rects.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
    let top = rects.iter().map(|r| r.y).fold(f64::INFINITY, f64::min);
    let right = rects.iter().map(|r| r.x + r.w).fold(f64::NEG_INFINITY, f64::max);
    let bottom = rects.iter().map(|r| r.y + r.h).fold(f64::NEG_INFINITY, f64::max);
    if rects.is_empty() { Rect::new(0.0, 0.0, 0.0, 0.0) } else { Rect::new(left, top, right - left, bottom - top) }
}

fn run(shared: Arc<Shared>) {
    let mut session: Option<Session> = None;
    let mut index = 0;
    let mut picked_at = 0.0;
    loop {
        let now = now_ms();
        if now > shared.wanted_until() {
            session = None;
            let mut woken = shared.woken.lock().unwrap_or_else(|e| e.into_inner());
            while !*woken {
                woken = shared.signal.wait_timeout(woken, Duration::from_secs(1)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            continue;
        }
        let woken = std::mem::take(&mut *shared.woken.lock().unwrap_or_else(|e| e.into_inner()));
        if session.is_none() {
            match Session::open() {
                Ok(s) => {
                    session = Some(s);
                    shared.set_error(None);
                    shared.motion.awake(now_ms());
                    picked_at = 0.0;
                }
                Err(e) => {
                    shared.set_error(Some(e));
                    sleep_ms(500.0);
                    continue;
                }
            }
        }
        let Some(s) = session.as_mut() else { continue };
        if woken || now - picked_at > PICK_CHECK_MS {
            picked_at = now;
            let wanted = s.output((shared.pick)().as_deref());
            if wanted != index {
                index = wanted;
                s.delivered = false;
                s.previous = None;
            }
            let rect = s.state.outputs.get(index).map(Output::rect);
            if let Some(r) = rect {
                *shared.display.lock().unwrap_or_else(|e| e.into_inner()) = r;
            }
            *shared.layout.lock().unwrap_or_else(|e| e.into_inner()) = layout_of(&s.state.outputs);
        }
        let looked = now_ms();
        match s.grab(index, &shared) {
            Ok(Some(image)) => {
                let display = *shared.display.lock().unwrap_or_else(|e| e.into_inner());
                let composed = now_ms() - 4.0;
                let frame = Arc::new(Frame::from_capture(image, display, composed));
                shared.motion.observe(&frame);
                *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
                s.delivered = true;
                shared.bump(looked.max(composed - LAG_MS));
            }
            Ok(None) => {
                if s.delivered {
                    shared.bump(looked);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rows_and_channels() {
        // Two pixels per row with 4 bytes of padding, XBGR format (R, G, B, X in memory) and inverted.
        let stride = 12;
        let mut bytes = vec![0u8; stride * 2];
        bytes[..8].copy_from_slice(&[10, 20, 30, 0, 11, 21, 31, 0]);
        bytes[12..20].copy_from_slice(&[40, 50, 60, 0, 41, 51, 61, 0]);
        let img = to_bgra(&bytes, 2, 2, stride as u32, true, true);
        assert_eq!(&img.data[..8], &[60, 50, 40, 255, 61, 51, 41, 255]);
        assert_eq!(&img.data[8..], &[30, 20, 10, 255, 31, 21, 11, 255]);
        let plain = to_bgra(&bytes, 2, 2, stride as u32, false, false);
        assert_eq!(&plain.data[..4], &[10, 20, 30, 255]);
    }
}
