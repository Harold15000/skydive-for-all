//! The screen on Wayland: wlr-screencopy of each monitor, copied to shared memory. Works on Hyprland, sway and the other
//! wlroots compositors.
//!
//! As on Windows, the capture of a monitor opens when somebody asks for it (`wake`, or the brain looking) and closes by itself 15
//! s after the last time. While it is open, it asks for one frame after another; one equal to the previous one does
//! not make a new frame, it only says that the screen is still the same up to that look. The coordinates are the
//! logical ones of the compositor (those of its windows and the pointer); the original image has the real resolution
//! of the monitor.

use std::sync::Arc;

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};

use super::compositor::Compositor;
use super::outputs::{Listening, Outputs, is_sideways, listen};
use super::shm::{Shm, dispatch_for};
use crate::core::capture::{Capture, Shared, Trouble};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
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
    /// new), or if nobody knows (`is_unsure`).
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
        let waits = self.delivered && !std::mem::take(&mut self.is_unsure);
        if waits && frame.version() >= 2 {
            frame.copy_with_damage(&target.buffer);
        } else {
            frame.copy(&target.buffer);
        }
        // With damage, the compositor does not respond until something changes: meanwhile, the screen remains as it
        // was. If it misses changes, what the last image does not have may never come. With a single monitor it does: the
        // capsule of the app moves there, and every image is a whole one.
        let misses_changes = self.misses_changes && self.state.outputs.all.len() > 1;
        let silence = match (waits, misses_changes) {
            (false, _) => Silence::Slow,
            (true, true) => Silence::Unsure,
            (true, false) => Silence::Same,
        };
        if !is_answered(shared, silence, |ms| self.wait(|p| p.ready || p.failed, ms))? {
            self.is_unsure = true;
            return Ok(None);
        }
        if self.state.frame.failed {
            return Err("the compositor could not copy the screen".into());
        }
        let Some(target) = self.target.as_ref() else { return Err("no buffer".into()) };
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Silence {
    /// Nothing has changed since the last image.
    Same,
    /// Nothing has changed since it was asked. Before that, it may have: it does not tell.
    Unsure,
    /// It has been asked for what there is now, and it takes a while.
    Slow,
}

/// Waits for the answer to a request. False: it is not worth waiting any longer. `has_come` waits for it some milliseconds.
fn is_answered(shared: &Shared, silence: Silence, mut has_come: impl FnMut(f64) -> Result<bool, String>) -> Result<bool, String> {
    while !has_come(50.0)? {
        if silence == Silence::Same {
            shared.checked(now_ms() - LAG_MS);
        }
        if silence == Silence::Unsure && shared.wants_news() || !shared.is_wanted() {
            return Ok(false);
        }
    }
    Ok(true)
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
        let value = |s: &[u8]| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) | 0xff00_0000;
        if swap {
            pixels.for_each(|(d, s)| {
                let v = value(s);
                d.copy_from_slice(&(v & 0xff00_ff00 | v >> 16 & 0xff | (v & 0xff) << 16).to_le_bytes());
            });
        } else {
            pixels.for_each(|(d, s)| d.copy_from_slice(&value(s).to_le_bytes()));
        }
    }
    Bgra::new(width, height, data)
}

/// The image as it is seen, from the one of the panel of a monitor that is turned.
fn upright(raw: Arc<Bgra>, transform: wl_output::Transform) -> Arc<Bgra> {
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
    Arc::new(Bgra::new(width, height, data))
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
                    let composed = copied - 4.0;
                    shared.show(image, composed, looked.max(composed - LAG_MS));
                    s.delivered = true;
                }
                Ok(None) => {
                    if s.delivered && !s.is_unsure {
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
    use crate::core::geometry::Rect;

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
