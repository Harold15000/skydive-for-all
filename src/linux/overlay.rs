//! The marks on the screen on Linux: a wlr-layer-shell layer above everything, the size of the monitor of the marks, without
//! keyboard and with an empty input region (the clicks go through). In Hyprland 0.56, `noscreenshare` paints black boxes
//! over the captures (ScreenshareFrame.cpp): that is why the layer steps aside while the capture for the model is taken (a
//! transparent 1×1 buffer, stretched) and comes back as soon as it is done. It lives on its own thread, with its own
//! connection; without marks, the layer is closed.

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use super::shm::Shm;
use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{MarksView, Shown, out_of_date};
use crate::overlay::{Canvas, Fonts, Where, mark_bounds, plan};

/// The layer name: the desktop skips it when listing what is on screen, like the other private ones.
pub const NAMESPACE: &str = concat!(tech_name!(), "-marks");
/// While something appears or fades, a frame every so often.
const FRAME_MS: f64 = 16.0;
/// No marks for a while, the layer closes.
const CLOSE_AFTER_MS: f64 = 1_000.0;
/// The maximum time to wait for the compositor to compose the screen without the marks.
const HIDE_WAIT_MS: f64 = 250.0;
/// Content buffers at most: the one shown, the one released, and one more.
const MAX_BUFFERS: usize = 3;

#[derive(Default)]
struct Wanted {
    marks: Vec<Shown>,
    changed: bool,
    /// Someone is waiting for a capture without the marks.
    hide: bool,
    /// Since when they have not been visible, for the one waiting. Set by the layer thread.
    hidden_since: Option<f64>,
    quit: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    signal: Condvar,
    wake: OwnedFd,
    frames: AtomicU64,
    /// The number of times it stepped aside and the number of times the mark-free composition did not arrive in
    /// time.
    hides: AtomicU64,
    hide_timeouts: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn poke(&self) {
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
    }
}

pub struct Overlay {
    shared: Arc<Shared>,
    /// To report what the marks occupy without bothering the layer thread.
    fonts: Fonts,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Overlay {
    /// Opens the layer connection on its thread. The layer itself opens with the first mark.
    pub fn start() -> Result<Arc<Overlay>, String> {
        let wake = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| format!("marks: {e}"))?;
        let shared = Arc::new(Shared {
            wanted: Mutex::new(Wanted::default()),
            signal: Condvar::new(),
            wake,
            frames: AtomicU64::new(0),
            hides: AtomicU64::new(0),
            hide_timeouts: AtomicU64::new(0),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("marks".into())
            .spawn(move || {
                let mut ui = match Ui::open(sh.clone()) {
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
                ui.close_layer();
                let _ = ui.conn.flush();
                // The one waiting for a mark-free capture does not hang.
                let mut w = sh.lock();
                w.hidden_since.get_or_insert_with(now_ms);
                sh.signal.notify_all();
            })
            .map_err(|e| format!("marks: {e}"))?;
        ready_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "marks: the thread did not start".to_string())??;
        Ok(Arc::new(Overlay { shared, fonts: Fonts::load()?, thread: Mutex::new(Some(thread)) }))
    }

    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    /// The number of times it stepped aside for a capture and the number of times the compositor did not say in time
    /// that they were no longer visible.
    pub fn hides(&self) -> (u64, u64) {
        (self.shared.hides.load(Ordering::Relaxed), self.shared.hide_timeouts.load(Ordering::Relaxed))
    }

    pub fn close(&self) {
        self.shared.lock().quit = true;
        self.shared.poke();
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

impl MarksView for Overlay {
    fn show(&self, marks: Vec<Shown>) {
        {
            let mut w = self.shared.lock();
            w.marks = marks;
            w.changed = true;
        }
        self.shared.poke();
    }

    fn in_captures(&self) -> bool {
        true
    }

    fn occupied(&self, marks: &[Shown], monitor: Rect) -> Vec<Rect> {
        mark_bounds(marks, &self.fonts, Where { monitor, pt: 1.0 })
    }

    fn hidden(&self, take: &mut dyn FnMut(f64)) {
        let since = {
            let mut w = self.shared.lock();
            w.hide = true;
            w.hidden_since = None;
            self.shared.poke();
            let deadline = now_ms() + HIDE_WAIT_MS + 50.0;
            while w.hidden_since.is_none() {
                let left = deadline - now_ms();
                if left <= 0.0 {
                    break;
                }
                w = self.shared.signal.wait_timeout(w, Duration::from_micros((left * 1000.0) as u64)).unwrap_or_else(|e| e.into_inner()).0;
            }
            w.hidden_since.unwrap_or_else(now_ms)
        };
        take(since);
        {
            let mut w = self.shared.lock();
            w.hide = false;
            w.hidden_since = None;
        }
        self.shared.poke();
    }
}

/// `marks TIMES`: a red circle in the center of the captured monitor. Each run checks the continuous capture (which
/// sees it), the one taken with the layer aside (which must not see it), how long it takes to move aside, and how
/// long the screen stays without marks. Returns the measurement line; only counts pixels.
pub fn probe(times: u32) -> Result<String, String> {
    use crate::core::clock::sleep_ms;
    use crate::core::screen::{FrameSource, settled};
    use crate::overlay::{offsets, probe_mark, probe_offset, red_center, red_pixels};
    // Like the app: the focus monitor.
    let compositor = super::compositor::Compositor::detect();
    let frames = super::capture::LinFrames::start(Box::new(move || compositor.focused_output()))?;
    let overlay = Overlay::start()?;
    let stop = || false;
    let first = settled(&*frames, now_ms() + 200.0, None, 3000.0, &stop).ok_or("the capture gave no images")?;
    let (mark, center) = probe_mark(frames.display());
    let expected = first.geometry.to_image(center);
    let (mut seen, mut clean, mut hide_ms, mut gone_ms) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut off = Vec::new();
    for _ in 0..times {
        overlay.show(mark.clone());
        sleep_ms(300.0);
        let with = settled(&*frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
        seen.push(red_pixels(&with.image, &first.image));
        off.push(probe_offset(red_center(&with.image, &first.image), expected));
        let asked = now_ms();
        let mut taken = None;
        overlay.hidden(&mut |since| {
            hide_ms.push((since - asked).round());
            taken = settled(&*frames, since, None, 400.0, &stop);
        });
        gone_ms.push((now_ms() - asked).round());
        let taken = taken.ok_or("the capture stopped")?;
        clean.push(red_pixels(&taken.image, &first.image));
        overlay.show(Vec::new());
        sleep_ms(300.0);
    }
    let (hides, late) = overlay.hides();
    let drawn = overlay.frames();
    overlay.close();
    let _ = frames.latest();
    Ok(format!(
        "marks times={times} red_in_captures={seen:?} red_aside={clean:?} aside_ms={hide_ms:?} \
without_marks_ms={gone_ms:?} set_aside={hides} late={late} frames={drawn} image={}x{} \
expected_center=[{:.1}, {:.1}] {}\n",
        first.image.width,
        first.image.height,
        expected.x,
        expected.y,
        offsets(&off)
    ))
}

/// A monitor: name, logical rectangle (xdg-output, or what wl_output says) and integer scale.
struct Output {
    output: wl_output::WlOutput,
    logical: Option<(i32, i32, i32, i32)>,
    position: (i32, i32),
    mode: (i32, i32),
    scale: i32,
}

impl Output {
    fn rect(&self) -> Rect {
        if let Some((x, y, w, h)) = self.logical.filter(|l| l.2 > 0 && l.3 > 0) {
            return Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
        }
        let s = f64::from(self.scale.max(1));
        Rect::new(
            f64::from(self.position.0),
            f64::from(self.position.1),
            f64::from(self.mode.0) / s,
            f64::from(self.mode.1) / s,
        )
    }
}

/// What the compositor says, via events.
struct State {
    outputs: Vec<Output>,
    /// The preferred fractional scale of the open layer.
    fractional: Option<f64>,
    /// The last configure of the layer: serial, logical width and height.
    configure: Option<(u32, u32, u32)>,
    closed: bool,
    /// The frame request notice arrived when moving the layer away: the compositor already composed without the
    /// marks.
    frame_done: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: zxdg_output_manager_v1::ZxdgOutputManagerV1);

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, released: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            released.store(true, Ordering::SeqCst);
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event {
            state.frame_done = true;
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = state.outputs.get_mut(*index) else { return };
        match event {
            wl_output::Event::Geometry { x, y, .. } => o.position = (x, y),
            wl_output::Event::Mode { flags, width, height, .. } => {
                if flags.into_result().is_ok_and(|f| f.contains(wl_output::Mode::Current)) {
                    o.mode = (width, height);
                }
            }
            wl_output::Event::Scale { factor } => o.scale = factor,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = state.outputs.get_mut(*index) else { return };
        let l = o.logical.get_or_insert((0, 0, 0, 0));
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (l.0, l.1) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => (l.2, l.3) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.fractional = Some(f64::from(scale) / 120.0);
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => state.configure = Some((serial, width, height)),
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

/// A rectangle in buffer pixels.
type Px = (usize, usize, usize, usize);

fn union(a: Option<Px>, b: Option<Px>) -> Option<Px> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let (x, y) = (a.0.min(b.0), a.1.min(b.1));
            Some((x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y))
        }
        (a, b) => a.or(b),
    }
}

struct Buf {
    buffer: wl_buffer::WlBuffer,
    shm: Shm,
    released: Arc<AtomicBool>,
    size: (usize, usize),
    /// What is painted in it: the rest is transparent.
    painted: Option<Px>,
}

impl Buf {
    fn new(shm_global: &wl_shm::WlShm, qh: &QueueHandle<State>, w: usize, h: usize) -> Result<Buf, String> {
        let stride = w * 4;
        // Just created, memory is zero: transparent.
        let shm = Shm::new(stride * h)?;
        let pool = shm_global.create_pool(shm.fd(), shm.len() as i32, qh, ());
        let released = Arc::new(AtomicBool::new(true));
        let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, qh, released.clone());
        pool.destroy();
        Ok(Buf { buffer, shm, released, size: (w, h), painted: None })
    }

    fn free(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }

    fn clear(&mut self, r: Px) {
        let stride = self.size.0 * 4;
        let bytes = self.shm.bytes_mut();
        for y in r.1..(r.1 + r.3).min(self.size.1) {
            let row = y * stride;
            bytes[row + r.0 * 4..row + (r.0 + r.2).min(self.size.0) * 4].fill(0);
        }
    }

    fn blit(&mut self, canvas: &Canvas, at: (usize, usize)) {
        let stride = self.size.0 * 4;
        let w = canvas.w.min(self.size.0.saturating_sub(at.0));
        let bytes = self.shm.bytes_mut();
        for y in 0..canvas.h.min(self.size.1.saturating_sub(at.1)) {
            let to = (at.1 + y) * stride + at.0 * 4;
            let from = y * canvas.w * 4;
            bytes[to..to + w * 4].copy_from_slice(&canvas.px[from..from + w * 4]);
        }
    }
}

/// The layer open over a monitor.
struct Layer {
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: Option<wp_viewport::WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    output: usize,
    /// The monitor, in compositor logical coordinates.
    rect: Rect,
    /// The logical size given by the compositor.
    size: Option<(u32, u32)>,
    buffers: Vec<Buf>,
    /// The transparent buffer used to move it away.
    clear: Option<Buf>,
    /// What is painted in the visible buffer.
    shown: Option<Px>,
    /// Mark the whole layer as changed next time (after moving it aside).
    whole: bool,
}

struct Ui {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    shared: Arc<Shared>,
    fonts: Fonts,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    layer: Option<Layer>,
    marks: Vec<Shown>,
    dirty: bool,
    /// Moved aside for a capture: when it was requested, and whether the compositor already composed without it.
    hiding: Option<f64>,
    hidden: bool,
    empty_since: Option<f64>,
}

impl Ui {
    fn open(shared: Arc<Shared>) -> Result<Ui, String> {
        let fonts = Fonts::load()?;
        let conn = super::connect()?;
        let (globals, mut queue): (GlobalList, EventQueue<State>) =
            registry_queue_init(&conn).map_err(|e| format!("marks: {e}"))?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 1..=4, ()).map_err(|_| "marks: the compositor has no wl_compositor".to_string())?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| "marks: no wl_shm".to_string())?;
        let layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals
            .bind(&qh, 1..=4, ())
            .map_err(|_| "marks: the compositor has no layers (wlr-layer-shell)".to_string())?;
        let fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
        let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
        let xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
        let mut state = State { outputs: Vec::new(), fractional: None, configure: None, closed: false, frame_done: false };
        let listed: Vec<(u32, u32)> = globals.contents().with_list(|list| {
            list.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name).map(|g| (g.name, g.version)).collect()
        });
        for (i, (name, version)) in listed.into_iter().enumerate() {
            let output: wl_output::WlOutput = globals.registry().bind(name, version.min(4), &qh, i);
            if let Some(x) = &xdg {
                x.get_xdg_output(&output, &qh, i);
            }
            state.outputs.push(Output { output, logical: None, position: (0, 0), mode: (0, 0), scale: 1 });
        }
        // Two round trips: the monitors and, after them, their xdg-output data.
        queue.roundtrip(&mut state).map_err(|e| format!("marks: {e}"))?;
        queue.roundtrip(&mut state).map_err(|e| format!("marks: {e}"))?;
        if state.outputs.is_empty() {
            return Err("marks: the compositor has no monitors".into());
        }
        Ok(Ui {
            conn,
            queue,
            state,
            shared,
            fonts,
            compositor,
            shm,
            layer_shell,
            fractional,
            viewporter,
            layer: None,
            marks: Vec::new(),
            dirty: false,
            hiding: None,
            hidden: false,
            empty_since: None,
        })
    }

    /// The monitor at a desktop location, or the first one.
    fn output_at(&self, p: Point) -> usize {
        self.state.outputs.iter().position(|o| o.rect().contains(p)).unwrap_or(0)
    }

    fn open_layer(&mut self, output: usize) {
        let qh = self.queue.handle();
        let o = &self.state.outputs[output];
        let surface = self.compositor.create_surface(&qh, ());
        let layer = self.layer_shell.get_layer_surface(
            &surface,
            Some(&o.output),
            zwlr_layer_shell_v1::Layer::Overlay,
            NAMESPACE.into(),
            &qh,
            (),
        );
        use zwlr_layer_surface_v1::Anchor;
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_size(0, 0);
        // -1: the whole monitor, without moving aside from the bars.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        // No input region: the mouse and clicks go to what is underneath.
        let region = self.compositor.create_region(&qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let fractional = self.fractional.as_ref().map(|f| f.get_fractional_scale(&surface, &qh, ()));
        let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, ()));
        surface.commit();
        self.state.fractional = None;
        self.state.configure = None;
        self.state.closed = false;
        self.layer = Some(Layer {
            surface,
            layer,
            viewport,
            fractional,
            output,
            rect: o.rect(),
            size: None,
            buffers: Vec::new(),
            clear: None,
            shown: None,
            whole: true,
        });
    }

    fn close_layer(&mut self) {
        let Some(l) = self.layer.take() else { return };
        for b in l.buffers.iter().chain(l.clear.iter()) {
            b.buffer.destroy();
        }
        if let Some(v) = &l.viewport {
            v.destroy();
        }
        if let Some(f) = &l.fractional {
            f.destroy();
        }
        l.layer.destroy();
        l.surface.destroy();
    }

    fn scale(&self) -> f64 {
        let integer = self.layer.as_ref().map_or(1, |l| self.state.outputs[l.output].scale.max(1));
        match (self.state.fractional, self.viewporter.is_some()) {
            (Some(f), true) => f,
            _ => f64::from(integer),
        }
    }

    /// What the other threads requested. False to finish.
    fn take_wanted(&mut self) -> bool {
        let mut w = self.shared.lock();
        if w.quit {
            return false;
        }
        if w.changed {
            w.changed = false;
            self.marks = w.marks.clone();
            self.dirty = true;
        }
        let hide = w.hide;
        drop(w);
        if hide && self.hiding.is_none() && !self.hidden {
            self.begin_hide();
        } else if !hide && (self.hidden || self.hiding.is_some()) {
            // Return: the current state, with the whole layer marked as changed.
            self.hiding = None;
            self.hidden = false;
            if let Some(l) = self.layer.as_mut() {
                l.whole = true;
                l.shown = None;
            }
            self.dirty = true;
        }
        true
    }

    /// Set the transparent buffer and request a frame notification: when it arrives, the compositor has already
    /// composed without the marks.
    fn begin_hide(&mut self) {
        self.shared.hides.fetch_add(1, Ordering::Relaxed);
        let now = now_ms();
        let qh = self.queue.handle();
        let shm = self.shm.clone();
        let has_viewport = self.viewporter.is_some();
        let scale = self.scale();
        let Some(l) = self.layer.as_mut().filter(|l| l.size.is_some() && l.shown.is_some()) else {
            // Nothing is visible: done.
            self.hidden = true;
            self.mark_hidden(now);
            return;
        };
        let (lw, lh) = l.size.unwrap_or((1, 1));
        if l.clear.is_none() {
            // With viewporter, a stretched pixel; without it, a transparent buffer the size of the layer.
            let (w, h) = if has_viewport {
                (1, 1)
            } else {
                ((f64::from(lw) * scale).round() as usize, (f64::from(lh) * scale).round() as usize)
            };
            match Buf::new(&shm, &qh, w.max(1), h.max(1)) {
                Ok(b) => l.clear = Some(b),
                Err(_) => {
                    self.hidden = true;
                    self.mark_hidden(now);
                    return;
                }
            }
        }
        let Some(clear) = l.clear.as_mut() else { return };
        l.surface.attach(Some(&clear.buffer), 0, 0);
        clear.released.store(false, Ordering::SeqCst);
        match &l.viewport {
            Some(v) => {
                l.surface.set_buffer_scale(1);
                v.set_destination(lw as i32, lh as i32);
            }
            None => l.surface.set_buffer_scale(scale.round().max(1.0) as i32),
        }
        if l.surface.version() >= 4 {
            l.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        } else {
            l.surface.damage(0, 0, i32::MAX, i32::MAX);
        }
        self.state.frame_done = false;
        l.surface.frame(&qh, ());
        l.surface.commit();
        self.hiding = Some(now);
    }

    fn mark_hidden(&self, at: f64) {
        let mut w = self.shared.lock();
        if w.hide {
            w.hidden_since = Some(at);
            self.shared.signal.notify_all();
        }
    }

    /// The current state, in a free buffer, with the change told to the compositor only where it changed.
    fn render(&mut self) -> Result<(), String> {
        let now = now_ms();
        let qh = self.queue.handle();
        let scale = self.scale();
        let shm = self.shm.clone();
        let Some(l) = self.layer.as_mut() else { return Ok(()) };
        let Some((lw, lh)) = l.size else { return Ok(()) };
        let (bw, bh) = ((f64::from(lw) * scale).round().max(1.0) as usize, (f64::from(lh) * scale).round().max(1.0) as usize);
        let monitor = l.rect;
        let drawing = plan(&self.marks, &self.fonts, now, |_| Where { monitor, pt: 1.0 });
        // What they occupy, in buffer pixels.
        let wanted = drawing.bounds.and_then(|b| b.intersection(&monitor)).and_then(|b| {
            let x0 = ((b.x - monitor.x) * scale).floor().max(0.0) as usize;
            let y0 = ((b.y - monitor.y) * scale).floor().max(0.0) as usize;
            let x1 = (((b.max_x() - monitor.x) * scale).ceil().max(0.0) as usize).min(bw);
            let y1 = (((b.max_y() - monitor.y) * scale).ceil().max(0.0) as usize).min(bh);
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
        });
        if wanted.is_none() && l.shown.is_none() && !l.whole {
            return Ok(());
        }
        // A buffer the compositor already released and the size of now; if none, a new one.
        l.buffers.retain(|b| {
            let keep = b.size == (bw, bh) || !b.free();
            if !keep {
                b.buffer.destroy();
            }
            keep
        });
        let free = l.buffers.iter().position(|b| b.free() && b.size == (bw, bh));
        let index = match free {
            Some(i) => i,
            None if l.buffers.len() < MAX_BUFFERS => {
                l.buffers.push(Buf::new(&shm, &qh, bw, bh)?);
                l.buffers.len() - 1
            }
            // All in use: try again when the compositor releases one.
            None => {
                self.dirty = true;
                return Ok(());
            }
        };
        let buf = &mut l.buffers[index];
        if let Some(old) = buf.painted.take() {
            buf.clear(old);
        }
        if let Some((x0, y0, w, h)) = wanted {
            let mut canvas = Canvas::new(w, h);
            let origin = Point::new(monitor.x + x0 as f64 / scale, monitor.y + y0 as f64 / scale);
            drawing.paint(&mut canvas, &self.fonts, origin, scale);
            buf.blit(&canvas, (x0, y0));
            buf.painted = wanted;
        }
        l.surface.attach(Some(&buf.buffer), 0, 0);
        buf.released.store(false, Ordering::SeqCst);
        match &l.viewport {
            Some(v) => {
                l.surface.set_buffer_scale(1);
                v.set_destination(lw as i32, lh as i32);
            }
            None => l.surface.set_buffer_scale(scale.round().max(1.0) as i32),
        }
        let damage = if l.whole { Some((0, 0, bw, bh)) } else { union(l.shown, wanted) };
        if let Some((x, y, w, h)) = damage {
            if l.surface.version() >= 4 {
                l.surface.damage_buffer(x as i32, y as i32, w as i32, h as i32);
            } else {
                // In surface coordinates: with some margin for rounding.
                let s = scale.max(1.0);
                l.surface.damage(
                    (x as f64 / s).floor() as i32 - 1,
                    (y as f64 / s).floor() as i32 - 1,
                    (w as f64 / s).ceil() as i32 + 2,
                    (h as f64 / s).ceil() as i32 + 2,
                );
            }
        }
        l.surface.commit();
        l.shown = wanted;
        l.whole = false;
        self.shared.frames.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Open, move, or close the layer according to the marks.
    fn arrange(&mut self, now: f64) {
        let first = self.marks.iter().find(|m| !m.gone(now)).map(|m| m.mark.shape.anchor());
        match first {
            Some(at) => {
                self.empty_since = None;
                let output = self.output_at(at);
                if self.layer.as_ref().is_some_and(|l| l.output != output) {
                    self.close_layer();
                }
                if self.layer.is_none() {
                    self.open_layer(output);
                }
            }
            None => {
                let since = *self.empty_since.get_or_insert(now);
                if self.layer.is_some() && self.hiding.is_none() && !self.hidden && now - since >= CLOSE_AFTER_MS {
                    self.close_layer();
                }
            }
        }
    }

    /// `painted`: when the last frame was.
    fn next_timeout_ms(&self, painted: f64) -> Option<i32> {
        let now = now_ms();
        let mut next = out_of_date(&self.marks, painted);
        if next.is_finite() {
            next = next.max(now + FRAME_MS);
        }
        if let Some(asked) = self.hiding {
            next = next.min(asked + HIDE_WAIT_MS);
        }
        if let (Some(since), Some(_)) = (self.empty_since, self.layer.as_ref()) {
            next = next.min(since + CLOSE_AFTER_MS);
        }
        if self.dirty && !self.hidden && self.hiding.is_none() {
            next = next.min(now + FRAME_MS);
        }
        next.is_finite().then(|| ((next - now).max(0.0).ceil() as i32).min(60_000))
    }

    fn run(&mut self) -> Result<(), String> {
        let mut painted = 0.0;
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(|e| format!("marks: {e}"))?;
            if !self.take_wanted() {
                return Ok(());
            }
            let now = now_ms();
            if self.state.closed {
                // The compositor closed it (for example, its monitor went away): another one opens with the next
                // mark.
                self.state.closed = false;
                self.close_layer();
                self.dirty = true;
            }
            if let Some((serial, w, h)) = self.state.configure.take()
                && let Some(l) = self.layer.as_mut()
            {
                l.layer.ack_configure(serial);
                let (w, h) = if w == 0 || h == 0 { (l.rect.w as u32, l.rect.h as u32) } else { (w, h) };
                l.size = Some((w, h));
                l.whole = true;
                self.dirty = true;
            }
            if let Some(asked) = self.hiding {
                if self.state.frame_done || now - asked >= HIDE_WAIT_MS {
                    if !self.state.frame_done {
                        self.shared.hide_timeouts.fetch_add(1, Ordering::Relaxed);
                    }
                    self.hiding = None;
                    self.hidden = true;
                    self.mark_hidden(now_ms());
                }
            }
            self.arrange(now);
            if self.layer.is_none() {
                // Nowhere to paint: there is no frame to wait for.
                painted = now;
            }
            // While something appears or fades, another frame when it is due.
            if out_of_date(&self.marks, painted) <= now && now - painted >= FRAME_MS - 1.0 {
                self.dirty = true;
            }
            if self.dirty && !self.hidden && self.hiding.is_none() && self.layer.as_ref().is_some_and(|l| l.size.is_some()) {
                self.dirty = false;
                painted = now;
                self.render()?;
            }
            let sent = super::shm::flush(self.conn.flush()).map_err(|e| format!("marks: {e}"))?;
            let Some(guard) = self.queue.prepare_read() else { continue };
            let timeout = if sent { self.next_timeout_ms(painted) } else { Some(10) };
            let (wayland_ready, wake_ready) = {
                let fd = guard.connection_fd();
                let flags = if sent { PollFlags::IN } else { PollFlags::IN | PollFlags::OUT };
                let mut fds = [PollFd::new(&fd, flags), PollFd::new(&self.shared.wake, PollFlags::IN)];
                let timeout = timeout.map(|ms| Timespec { tv_sec: i64::from(ms / 1000), tv_nsec: i64::from(ms % 1000) * 1_000_000 });
                match poll(&mut fds, timeout.as_ref()) {
                    Ok(_) => (!fds[0].revents().is_empty(), !fds[1].revents().is_empty()),
                    Err(rustix::io::Errno::INTR) => (false, false),
                    Err(e) => return Err(format!("marks: {e}")),
                }
            };
            if wayland_ready {
                super::shm::read_events(guard).map_err(|e| format!("marks: {e}"))?;
            } else {
                drop(guard);
            }
            if wake_ready {
                let mut buf = [0u8; 8];
                let _ = rustix::io::read(&self.shared.wake, &mut buf);
            }
        }
    }
}
