//! The screen on Wayland: wlr-screencopy of each monitor, copied to shared memory. Works on Hyprland, sway and the other
//! wlroots compositors.
//!
//! As on Windows, the capture of a monitor opens when somebody asks for it (`wake`, or the brain looking) and closes by itself 15
//! s after the last time. While it is open, it asks for one frame after another; one equal to the previous one does
//! not make a new frame, it only says that the screen is still the same up to that look. The coordinates are the
//! logical ones of the compositor (those of its windows and the pointer); the original image has the real resolution
//! of the monitor.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};

use super::outputs::{Listening, Outputs, is_sideways, listen};
use super::shm::{Shm, dispatch_for};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::motion::Motion;
use crate::core::screen::{Bgra, Frame, FrameSource};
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
        let mut state = State { outputs: Outputs::bind(&globals, &qh), frame: Pending::default() };
        // Two round trips: the monitors and, after them, their xdg-output data.
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
        if state.outputs.all.is_empty() {
            return Err("the compositor has no monitors".into());
        }
        Ok(Session { _conn: conn, queue, qh, state, shm, manager, target: None, previous: None, delivered: false })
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

    /// A frame of the monitor. None if it is the same as the previous one (or the compositor had nothing new).
    fn grab(&mut self, shared: &Shared) -> Result<Option<Bgra>, String> {
        let monitor = self.state.outputs.named(&shared.monitor.id).ok_or("the monitor is gone")?;
        let (output, transform) = (monitor.output.clone(), monitor.facts.transform);
        self.state.frame = Pending::default();
        let frame = self.manager.capture_output(0, &output, &self.qh, ());
        let v3 = self.manager.version() >= 3;
        let described = self.wait(|p| p.failed || if v3 { p.buffer_done } else { p.buffer.is_some() }, BUFFER_WAIT_MS)?;
        let result = self.copy(&frame, described, shared);
        frame.destroy();
        Ok(result?.map(|image| upright(image, transform)))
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
            if now_ms() > shared.wanted_until() || shared.is_over() {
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

/// The image as it is seen, from the one of the panel of a monitor that is turned.
fn upright(raw: Bgra, transform: wl_output::Transform) -> Bgra {
    use wl_output::Transform;
    let (w, h) = (raw.width as isize, raw.height as isize);
    let (last_column, last_row) = (w - 1, (h - 1) * w);
    // In the panel: where the first pixel is, and how far the next one across and the next one down are.
    let (first, across, down) = match transform {
        Transform::_90 => (last_row, -w, 1),
        Transform::_180 => (last_row + last_column, -1, -w),
        Transform::_270 => (last_column, w, -1),
        Transform::Flipped => (last_column, -1, w),
        Transform::Flipped90 => (0, w, 1),
        Transform::Flipped180 => (last_row, 1, -w),
        Transform::Flipped270 => (last_row + last_column, -w, -1),
        _ => return raw,
    };
    let (width, height) = if is_sideways(transform) { (raw.height, raw.width) } else { (raw.width, raw.height) };
    let mut data = Vec::with_capacity(raw.data.len());
    for y in 0..height as isize {
        for x in 0..width as isize {
            let at = (first + x * across + y * down) as usize * 4;
            data.extend_from_slice(&raw.data[at..at + 4]);
        }
    }
    Bgra::new(width, height, data)
}

struct Shared {
    monitor: Monitor,
    latest: Mutex<Option<Arc<Frame>>>,
    /// What moves only in the capture (a video): the guards do not count it as a change.
    motion: Arc<Motion>,
    checked_at: AtomicU64,
    wanted_until: AtomicU64,
    woken: Mutex<bool>,
    signal: Condvar,
    /// Nobody has this capture any more.
    is_over: AtomicBool,
    error: Trouble,
}

/// What went wrong last in the captures, until one works again.
type Trouble = Arc<Mutex<Option<String>>>;

impl Shared {
    fn wanted_until(&self) -> f64 {
        f64::from_bits(self.wanted_until.load(Ordering::SeqCst))
    }

    fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst)
    }

    fn bump(&self, checked: f64) {
        let old = f64::from_bits(self.checked_at.load(Ordering::SeqCst));
        if checked > old {
            self.checked_at.store(checked.to_bits(), Ordering::SeqCst);
        }
    }

    fn set_error(&self, e: Option<String>) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = e;
    }

    fn poke(&self) {
        *self.woken.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.signal.notify_all();
    }
}

/// The capture of a monitor, as it was when it was asked for: if it moves or changes its size, it needs another one.
struct Capture {
    shared: Arc<Shared>,
}

impl Capture {
    /// On a thread of its own, closed until someone requests it.
    fn start(monitor: Monitor, error: Trouble) -> Capture {
        let shared = Arc::new(Shared {
            monitor,
            latest: Mutex::new(None),
            motion: Arc::default(),
            checked_at: AtomicU64::new(0f64.to_bits()),
            wanted_until: AtomicU64::new(0f64.to_bits()),
            woken: Mutex::new(false),
            signal: Condvar::new(),
            is_over: AtomicBool::new(false),
            error,
        });
        let inner = shared.clone();
        if let Err(e) = std::thread::Builder::new().name("capture".into()).spawn(move || run(&inner)) {
            shared.set_error(Some(format!("capture: {e}")));
        }
        Capture { shared }
    }

    fn keep(&self, wake: bool) {
        let now = now_ms();
        let was = self.shared.wanted_until();
        self.shared.wanted_until.store((now + IDLE_CLOSE_MS).to_bits(), Ordering::SeqCst);
        if wake || was < now {
            self.shared.poke();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::SeqCst);
        self.shared.poke();
    }
}

impl FrameSource for Capture {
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

    fn motion(&self) -> Option<Arc<Motion>> {
        Some(self.shared.motion.clone())
    }
}

/// The monitors of the compositor.
struct Wayland {
    monitors: Listening,
    /// The name of the one the user is on.
    pick: Box<dyn Fn() -> Option<String> + Send + Sync>,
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
        Arc::new(Capture::start(monitor.clone(), self.error.clone()))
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
        drop(Session::open()?);
        Ok(Arc::new(Captures::new(Box::new(Wayland { monitors: listen()?, pick, error: Trouble::default() }))))
    }
}

fn run(shared: &Shared) {
    let mut session: Option<Session> = None;
    while !shared.is_over() {
        if now_ms() > shared.wanted_until() {
            session = None;
            let mut woken = shared.woken.lock().unwrap_or_else(|e| e.into_inner());
            while !*woken {
                woken = shared.signal.wait_timeout(woken, Duration::from_secs(1)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            *woken = false;
            continue;
        }
        if session.is_none() {
            match Session::open() {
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
            Ok(Some(image)) => {
                let composed = now_ms() - 4.0;
                let frame = Arc::new(Frame::from_capture(image, shared.monitor.rect, composed));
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
            assert_eq!(upright(raw, turned), wide, "{turned:?}");
        }
        // On its side: two across and three down.
        let tall = Bgra::new(2, 3, "rg--bx".bytes().flat_map(|c| [c, c, c, 255]).collect());
        for (turned, raw) in [
            (_270, picture(3, ["b-r", "x-g"])),
            (_90, picture(3, ["g-x", "r-b"])),
            (Flipped270, picture(3, ["x-g", "b-r"])),
            (Flipped90, picture(3, ["r-b", "g-x"])),
        ] {
            assert_eq!(upright(raw, turned), tall, "{turned:?}");
        }
    }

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
