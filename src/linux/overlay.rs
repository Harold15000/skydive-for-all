//! The marks on the screen on Linux: a wlr-layer-shell layer above everything on each monitor that has marks, the size of it,
//! without keyboard and with an empty input region (the clicks go through). In Hyprland 0.56, `noscreenshare` paints black
//! boxes over the captures (ScreenshareFrame.cpp): that is why the layers step aside while the capture for the model is taken
//! (a transparent 1×1 buffer, stretched) and come back as soon as it is done. They live on their own thread, with their own
//! connection; without marks, there are no layers.

use std::collections::{HashMap, VecDeque};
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
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_dispatch, delegate_noop};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use super::outputs::{Output, Outputs};
use super::shm::Shm;
use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{Cover, MarksView, Shown, on_monitor, out_of_date};
use crate::core::screens::Monitor;
use crate::overlay::{Canvas, Drawing, FRAME_MS, Fonts, Where, cover, mark_bounds, pace, pixels, plan};

/// The layer name: the desktop skips it when listing what is on screen, like the other private ones.
pub const NAMESPACE: &str = concat!(tech_name!(), "-marks");
/// No marks on a monitor for a while, its layer closes.
const CLOSE_AFTER_MS: f64 = 1_000.0;
/// If it is the compositor that closes it, it opens again after this long: it could close it once and again.
const REOPEN_MS: f64 = 1_000.0;
/// The maximum time to wait for the compositor to compose the screen without the marks.
const HIDE_WAIT_MS: f64 = 250.0;
/// Content buffers at most: the one shown, the one released, and one more.
const MAX_BUFFERS: usize = 3;
/// How long it is remembered what was painted again.
const REMEMBER_MS: f64 = 1_000.0;
/// If it is more than this part of a monitor, it is not: other things change there too.
const MOST_OF_IT: f64 = 0.1;

/// What the layers have painted again lately, and when.
static REPAINTED: Mutex<VecDeque<(f64, Vec<Rect>)>> = Mutex::new(VecDeque::new());

fn remember(changed: Vec<Rect>, monitor: Rect, now: f64) {
    let mut repainted = REPAINTED.lock().unwrap_or_else(|e| e.into_inner());
    repainted.retain(|(at, _)| now - at < REMEMBER_MS);
    if changed.iter().map(|r| r.w * r.h).sum::<f64>() <= MOST_OF_IT * monitor.w * monitor.h {
        repainted.push_back((now, changed));
    }
}

/// Where the marks have been painted again since then, the last ones first. The marks come out in the captures, and by this it is
/// known that what has changed on the screen is only them.
pub fn repainted(since: f64) -> Vec<Rect> {
    let repainted = REPAINTED.lock().unwrap_or_else(|e| e.into_inner());
    repainted.iter().rev().take_while(|(at, _)| *at >= since).flat_map(|(_, rects)| rects.iter().copied()).collect()
}

#[derive(Default)]
struct Wanted {
    marks: Vec<Shown>,
    changed: bool,
    /// How many captures are being taken without the marks. They come back after the last one.
    captures: usize,
    /// Since when they have not been visible, for the ones waiting. Set by the thread of the layers.
    hidden_since: Option<f64>,
    quit: bool,
}

/// Whether the layers are out of the way of the captures.
#[derive(Clone, Copy, Default, PartialEq)]
enum Aside {
    #[default]
    No,
    /// They were asked to go at that time, and the compositor has not said yet that it has composed without them.
    Leaving(f64),
    /// Nobody has seen them since then.
    Gone(f64),
}

impl Wanted {
    /// Whether the layers have to be out of the way. A capture that begins before they come back is told since when they are.
    fn is_hiding(&mut self, aside: Aside) -> bool {
        if let (1.., Aside::Gone(since)) = (self.captures, aside) {
            self.hidden_since = Some(since);
        }
        self.captures > 0
    }
}

struct Shared {
    wanted: Mutex<Wanted>,
    signal: Condvar,
    wake: OwnedFd,
    frames: AtomicU64,
    /// The number of times they stepped aside and the number of times the mark-free composition did not arrive in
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
    /// To report what the marks occupy without bothering the thread of the layers.
    fonts: Fonts,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Overlay {
    /// Opens the connection on its thread. The layer of each monitor opens with its first mark.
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
                for layer in ui.layers.drain(..) {
                    layer.close();
                }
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

    /// The number of times they stepped aside for a capture and the number of times the compositor did not say in time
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

    fn cover(&self, marks: &[Shown], area: Rect, monitor: Rect, per: f64, now: f64) -> Option<Cover> {
        Some(cover(marks, &self.fonts, Where { monitor, pt: 1.0 }, area, per, now))
    }

    fn hidden(&self, take: &mut dyn FnMut(f64)) {
        // However long they have been away for another capture, this one has to have what is on the screen from now on.
        let asked = now_ms();
        let since = {
            let mut w = self.shared.lock();
            w.captures += 1;
            self.shared.poke();
            let deadline = asked + HIDE_WAIT_MS + 50.0;
            while w.hidden_since.is_none() {
                let left = deadline - now_ms();
                if left <= 0.0 {
                    break;
                }
                w = self.shared.signal.wait_timeout(w, Duration::from_micros((left * 1000.0) as u64)).unwrap_or_else(|e| e.into_inner()).0;
            }
            w.hidden_since.map_or_else(now_ms, |since| since.max(asked))
        };
        take(since);
        {
            let mut w = self.shared.lock();
            w.captures -= 1;
            w.hidden_since = None;
        }
        self.shared.poke();
    }
}

/// `marks TIMES`: a red circle on each monitor, all at once. Each run checks the continuous captures (which see them), the
/// ones taken with the layers aside (which must not see them), how long it takes to move aside, and how long the screen
/// stays without marks. Returns a measurement line per monitor; only counts pixels.
pub fn probe(times: u32) -> Result<String, String> {
    use crate::core::clock::sleep_ms;
    use crate::core::screen::{Frame, FrameSource, settled};
    use crate::overlay::{offsets, probe_mark, probe_offset, red_center, red_pixels};
    struct Look {
        frames: Arc<dyn FrameSource>,
        first: Arc<Frame>,
        expected: Point,
        seen: Vec<usize>,
        clean: Vec<usize>,
        off: Vec<Option<[f64; 2]>>,
    }
    // Like the app: the focus monitor, when there is only one.
    let compositor = super::compositor::Compositor::detect();
    let captures = super::capture::LinFrames::start(Box::new(move || compositor.focused_output()))?;
    let mut all: Vec<Arc<dyn FrameSource>> = captures.screens().into_iter().filter_map(|s| s.frames).collect();
    if all.is_empty() {
        all.push(captures.clone());
    }
    let overlay = Overlay::start()?;
    let stop = || false;
    let (mut marks, mut looks) = (Vec::new(), Vec::new());
    for frames in all {
        let first = settled(&*frames, now_ms() + 200.0, None, 3000.0, &stop).ok_or("the capture gave no images")?;
        let (mark, center) = probe_mark(first.geometry.display);
        let expected = first.geometry.to_image(center);
        marks.extend(mark);
        looks.push(Look { frames, first, expected, seen: Vec::new(), clean: Vec::new(), off: Vec::new() });
    }
    let (mut hide_ms, mut gone_ms) = (Vec::new(), Vec::new());
    for _ in 0..times {
        overlay.show(marks.clone());
        sleep_ms(300.0);
        for look in &mut looks {
            let with = settled(&*look.frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
            look.seen.push(red_pixels(&with.image, &look.first.image));
            look.off.push(probe_offset(red_center(&with.image, &look.first.image), look.expected));
        }
        let asked = now_ms();
        overlay.hidden(&mut |since| {
            hide_ms.push((since - asked).round());
            for look in &mut looks {
                let taken = settled(&*look.frames, since, None, 400.0, &stop);
                look.clean.extend(taken.map(|taken| red_pixels(&taken.image, &look.first.image)));
            }
        });
        gone_ms.push((now_ms() - asked).round());
        overlay.show(Vec::new());
        sleep_ms(300.0);
    }
    let (hides, late) = overlay.hides();
    let drawn = overlay.frames();
    overlay.close();
    let line = |look: &Look| {
        format!(
            "marks times={times} red_in_captures={:?} red_aside={:?} aside_ms={hide_ms:?} \
without_marks_ms={gone_ms:?} set_aside={hides} late={late} frames={drawn} image={}x{} \
expected_center=[{:.1}, {:.1}] {}\n",
            look.seen,
            look.clean,
            look.first.image.width,
            look.first.image.height,
            look.expected.x,
            look.expected.y,
            offsets(&look.off)
        )
    };
    Ok(looks.iter().map(line).collect())
}

/// What the compositor says of a layer.
#[derive(Default)]
struct Said {
    /// The fractional scale it prefers.
    fractional: Option<f64>,
    /// The last configure: serial, logical width and height.
    configure: Option<(u32, u32, u32)>,
    closed: bool,
    /// The frame request notice arrived when moving the layer away: the compositor already composed without the
    /// marks.
    frame_done: bool,
}

/// What the compositor says, via events.
struct State {
    outputs: Outputs,
    /// Of each open layer, by its number.
    layers: HashMap<u32, Said>,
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

impl Dispatch<wl_callback::WlCallback, u32> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, layer: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let (wl_callback::Event::Done { .. }, Some(said)) = (event, state.layers.get_mut(layer)) {
            said.frame_done = true;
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
        if let (wp_fractional_scale_v1::Event::PreferredScale { scale }, Some(said)) = (event, state.layers.get_mut(layer)) {
            said.fractional = Some(f64::from(scale) / 120.0);
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        layer: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(said) = state.layers.get_mut(layer) else { return };
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => said.configure = Some((serial, width, height)),
            zwlr_layer_surface_v1::Event::Closed => said.closed = true,
            _ => {}
        }
    }
}

/// A rectangle in buffer pixels.
type Px = (usize, usize, usize, usize);

struct Buf {
    buffer: wl_buffer::WlBuffer,
    shm: Shm,
    released: Arc<AtomicBool>,
    size: (usize, usize),
    /// What is painted in it: the rest is transparent. None if it was left half painted.
    painted: Option<Arc<Drawing>>,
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
        Ok(Buf { buffer, shm, released, size: (w, h), painted: Some(Arc::default()) })
    }

    fn free(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }
}

/// What the layers are made with.
struct Tools {
    qh: QueueHandle<State>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
}

/// The layer open over a monitor.
struct Layer {
    number: u32,
    monitor: Monitor,
    /// The scale of the monitor for a compositor that only gives whole ones.
    whole_scale: i32,
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: Option<wp_viewport::WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    /// The logical size given by the compositor.
    size: Option<(u32, u32)>,
    buffers: Vec<Buf>,
    /// The transparent buffer used to move it away.
    clear: Option<Buf>,
    /// The marks of this monitor.
    marks: Vec<Shown>,
    dirty: bool,
    /// When its last frame was, and what it took.
    painted_at: f64,
    took_ms: f64,
    /// Since when it has no marks.
    empty_since: Option<f64>,
    /// What is painted in the visible buffer, if there is anything.
    shown: Option<Arc<Drawing>>,
    /// Mark the whole layer as changed next time (after moving it aside).
    whole: bool,
    /// It was moved aside, and it is waiting for the compositor to compose without it.
    is_leaving: bool,
}

impl Layer {
    fn open(number: u32, monitor: Monitor, output: &Output, tools: &Tools) -> Layer {
        let qh = &tools.qh;
        let surface = tools.compositor.create_surface(qh, ());
        let layer = tools.layer_shell.get_layer_surface(
            &surface,
            Some(&output.output),
            zwlr_layer_shell_v1::Layer::Overlay,
            NAMESPACE.into(),
            qh,
            number,
        );
        use zwlr_layer_surface_v1::Anchor;
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_size(0, 0);
        // -1: the whole monitor, without moving aside from the bars.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        // No input region: the mouse and clicks go to what is underneath.
        let region = tools.compositor.create_region(qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let fractional = tools.fractional.as_ref().map(|f| f.get_fractional_scale(&surface, qh, number));
        let viewport = tools.viewporter.as_ref().map(|v| v.get_viewport(&surface, qh, ()));
        surface.commit();
        Layer {
            number,
            monitor,
            whole_scale: output.facts.scale.max(1),
            surface,
            layer,
            viewport,
            fractional,
            size: None,
            buffers: Vec::new(),
            clear: None,
            marks: Vec::new(),
            dirty: true,
            painted_at: 0.0,
            took_ms: 0.0,
            empty_since: None,
            shown: None,
            whole: true,
            is_leaving: false,
        }
    }

    fn close(self) {
        for b in self.buffers.iter().chain(self.clear.iter()) {
            b.buffer.destroy();
        }
        if let Some(v) = &self.viewport {
            v.destroy();
        }
        if let Some(f) = &self.fractional {
            f.destroy();
        }
        self.layer.destroy();
        self.surface.destroy();
    }

    fn configure(&mut self, (serial, w, h): (u32, u32, u32)) {
        self.layer.ack_configure(serial);
        let monitor = self.monitor.rect;
        self.size = Some(if w == 0 || h == 0 { (monitor.w as u32, monitor.h as u32) } else { (w, h) });
        self.whole = true;
        self.dirty = true;
    }

    fn scale(&self, said: &Said) -> f64 {
        match (said.fractional, &self.viewport) {
            (Some(f), Some(_)) => f,
            _ => f64::from(self.whole_scale),
        }
    }

    /// It is time for another frame: something changed, or something is appearing or fading.
    fn is_due(&self, now: f64) -> bool {
        self.size.is_some() && (self.dirty || self.next_frame() <= now + 1.0)
    }

    /// When what is painted has to be painted again, if the marks do not change.
    fn next_frame(&self) -> f64 {
        out_of_date(&self.marks, self.painted_at).max(self.painted_at + pace(self.took_ms))
    }

    /// Set the transparent buffer and request a frame notification: when it arrives, the compositor has already
    /// composed without the marks. False if there is nothing to wait for.
    fn step_aside(&mut self, said: &mut Said, tools: &Tools) -> bool {
        let scale = self.scale(said);
        let Some((lw, lh)) = self.size.filter(|_| self.shown.is_some()) else { return false };
        if self.clear.is_none() {
            // With viewporter, a stretched pixel; without it, a transparent buffer the size of the layer.
            let (w, h) = if self.viewport.is_some() {
                (1, 1)
            } else {
                ((f64::from(lw) * scale).round() as usize, (f64::from(lh) * scale).round() as usize)
            };
            self.clear = Buf::new(&tools.shm, &tools.qh, w.max(1), h.max(1)).ok();
        }
        let Some(clear) = &self.clear else { return false };
        self.surface.attach(Some(&clear.buffer), 0, 0);
        clear.released.store(false, Ordering::SeqCst);
        self.stretch(scale, (lw, lh));
        if self.surface.version() >= 4 {
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        } else {
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
        }
        said.frame_done = false;
        self.surface.frame(&tools.qh, self.number);
        self.surface.commit();
        self.is_leaving = true;
        true
    }

    /// The current state again, with the whole layer marked as changed.
    fn come_back(&mut self) {
        self.is_leaving = false;
        self.whole = true;
        self.shown = None;
        self.dirty = true;
    }

    /// The buffer takes up the whole layer.
    fn stretch(&self, scale: f64, (lw, lh): (u32, u32)) {
        match &self.viewport {
            Some(v) => {
                self.surface.set_buffer_scale(1);
                v.set_destination(lw as i32, lh as i32);
            }
            None => self.surface.set_buffer_scale(scale.round().max(1.0) as i32),
        }
    }

    /// The current state, in a free buffer, with the change told to the compositor only where it changed. False if there was
    /// nothing to draw.
    fn render(&mut self, now: f64, said: &Said, tools: &Tools, fonts: &Fonts, shared: &Shared) -> Result<bool, String> {
        self.dirty = false;
        self.painted_at = now;
        let Some((lw, lh)) = self.size else { return Ok(false) };
        let scale = self.scale(said);
        let (bw, bh) = ((f64::from(lw) * scale).round().max(1.0) as usize, (f64::from(lh) * scale).round().max(1.0) as usize);
        let monitor = self.monitor.rect;
        let drawing = Arc::new(plan(&self.marks, fonts, now, |_| Where { monitor, pt: 1.0 }));
        if drawing.is_empty() && self.shown.is_none() && !self.whole {
            return Ok(false);
        }
        // A buffer the compositor already released and the size of now; if none, a new one.
        self.buffers.retain(|b| {
            let keep = b.size == (bw, bh) || !b.free();
            if !keep {
                b.buffer.destroy();
            }
            keep
        });
        let free = self.buffers.iter().position(|b| b.free() && b.size == (bw, bh));
        let index = match free {
            Some(i) => i,
            None if self.buffers.len() < MAX_BUFFERS => {
                self.buffers.push(Buf::new(&tools.shm, &tools.qh, bw, bh)?);
                self.buffers.len() - 1
            }
            // All in use: try again when the compositor releases one.
            None => {
                self.dirty = true;
                return Ok(false);
            }
        };
        // What it had, from two or three frames ago, is mostly what it has to have now.
        let buf = &mut self.buffers[index];
        let origin = Point::new(monitor.x, monitor.y);
        let mut canvas = Canvas::over(bw, bh, buf.shm.bytes_mut());
        let before = buf.painted.take().unwrap_or_else(|| {
            canvas.clear();
            Arc::default()
        });
        // Whoever waits for them to step aside does not wait for a long frame.
        let is_over = || {
            let wanted = shared.lock();
            wanted.captures > 0 || wanted.quit
        };
        if !drawing.repaint(&before, &mut canvas, fonts, origin, scale, &is_over) {
            self.dirty = true;
            return Ok(false);
        }
        buf.painted = Some(drawing.clone());
        self.took_ms = now_ms() - now;
        self.surface.attach(Some(&buf.buffer), 0, 0);
        buf.released.store(false, Ordering::SeqCst);
        self.stretch(scale, (lw, lh));
        let changed = drawing.changes(self.shown.as_deref().unwrap_or(&Drawing::default()));
        let damage: Vec<Px> = if self.whole {
            vec![(0, 0, bw, bh)]
        } else {
            changed.iter().filter_map(|r| pixels(r, origin, scale, (bw, bh))).collect()
        };
        remember(changed, monitor, now_ms());
        for (x, y, w, h) in damage {
            if self.surface.version() >= 4 {
                self.surface.damage_buffer(x as i32, y as i32, w as i32, h as i32);
            } else {
                // In surface coordinates: with some margin for rounding.
                let s = scale.max(1.0);
                self.surface.damage(
                    (x as f64 / s).floor() as i32 - 1,
                    (y as f64 / s).floor() as i32 - 1,
                    (w as f64 / s).ceil() as i32 + 2,
                    (h as f64 / s).ceil() as i32 + 2,
                );
            }
        }
        self.surface.commit();
        self.shown = (!drawing.is_empty()).then_some(drawing);
        self.whole = false;
        Ok(true)
    }
}

struct Ui {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    shared: Arc<Shared>,
    fonts: Fonts,
    tools: Tools,
    layers: Vec<Layer>,
    /// The number of the last layer.
    opened: u32,
    marks: Vec<Shown>,
    /// The marks are not the ones that were shared out.
    fresh: bool,
    /// The monitors they were shared out among.
    monitors: Vec<Monitor>,
    /// When a layer that the compositor closed can open again.
    reopen_at: Option<f64>,
    aside: Aside,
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
        let mut state = State { outputs: Outputs::bind(&globals, &qh), layers: HashMap::new() };
        // Two round trips: the monitors and, after them, their xdg-output data.
        queue.roundtrip(&mut state).map_err(|e| format!("marks: {e}"))?;
        queue.roundtrip(&mut state).map_err(|e| format!("marks: {e}"))?;
        Ok(Ui {
            conn,
            queue,
            state,
            shared,
            fonts,
            tools: Tools { qh, compositor, shm, layer_shell, fractional, viewporter },
            layers: Vec::new(),
            opened: 0,
            marks: Vec::new(),
            fresh: false,
            monitors: Vec::new(),
            reopen_at: None,
            aside: Aside::No,
        })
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
            self.fresh = true;
        }
        let is_hiding = w.is_hiding(self.aside);
        drop(w);
        self.shared.signal.notify_all();
        if is_hiding && !self.is_aside() {
            self.begin_hide();
        } else if !is_hiding && self.is_aside() {
            self.aside = Aside::No;
            for layer in &mut self.layers {
                layer.come_back();
            }
        }
        true
    }

    /// Every layer steps aside.
    fn begin_hide(&mut self) {
        self.shared.hides.fetch_add(1, Ordering::Relaxed);
        let now = now_ms();
        let mut is_waiting = false;
        for layer in &mut self.layers {
            if let Some(said) = self.state.layers.get_mut(&layer.number) {
                is_waiting |= layer.step_aside(said, &self.tools);
            }
        }
        if is_waiting {
            self.aside = Aside::Leaving(now);
        } else {
            // Nothing is visible: done.
            self.mark_hidden(now);
        }
    }

    /// They are not visible once the compositor has composed all their monitors, or when it takes too long to say it.
    fn end_hide(&mut self, now: f64) {
        let Aside::Leaving(asked) = self.aside else { return };
        let said = &self.state.layers;
        let is_waiting = self.layers.iter().any(|l| l.is_leaving && said.get(&l.number).is_some_and(|s| !s.frame_done));
        if is_waiting && now - asked < HIDE_WAIT_MS {
            return;
        }
        if is_waiting {
            self.shared.hide_timeouts.fetch_add(1, Ordering::Relaxed);
        }
        self.mark_hidden(now_ms());
    }

    fn mark_hidden(&mut self, at: f64) {
        self.aside = Aside::Gone(at);
        self.shared.lock().is_hiding(self.aside);
        self.shared.signal.notify_all();
    }

    fn close_layers(&mut self, is_over: impl Fn(&Layer, &Said) -> bool) {
        let said = &mut self.state.layers;
        let (over, kept): (Vec<Layer>, Vec<Layer>) =
            std::mem::take(&mut self.layers).into_iter().partition(|l| said.get(&l.number).is_none_or(|s| is_over(l, s)));
        self.layers = kept;
        for layer in over {
            said.remove(&layer.number);
            layer.close();
        }
    }

    /// Shares the marks out among the monitors: a layer opens with the first mark of its monitor, and closes some time after
    /// the last one.
    fn arrange(&mut self, now: f64) {
        let monitors: Vec<Monitor> = self.state.outputs.all.iter().filter_map(Output::monitor).collect();
        // Its monitor is gone or is no longer the same, or the compositor closed it: then another one opens a bit later.
        if self.state.layers.values().any(|said| said.closed) {
            self.reopen_at = Some(now + REOPEN_MS);
        }
        self.close_layers(|l, said| said.closed || !monitors.contains(&l.monitor));
        self.fresh |= self.reopen_at.take_if(|at| now >= *at).is_some();
        if std::mem::take(&mut self.fresh) || monitors != self.monitors {
            for output in &self.state.outputs.all {
                let Some(monitor) = output.monitor() else { continue };
                let marks = on_monitor(&self.marks, monitor.rect);
                let open = self.layers.iter().position(|l| l.monitor == monitor);
                if open.is_none() && marks.iter().all(|m| m.gone(now)) {
                    continue;
                }
                let index = open.unwrap_or_else(|| {
                    self.opened += 1;
                    self.state.layers.insert(self.opened, Said::default());
                    self.layers.push(Layer::open(self.opened, monitor, output, &self.tools));
                    self.layers.len() - 1
                });
                let layer = &mut self.layers[index];
                if layer.marks != marks {
                    layer.marks = marks;
                    layer.dirty = true;
                }
            }
            self.monitors = monitors;
        }
        if self.is_aside() {
            return;
        }
        for layer in &mut self.layers {
            let is_empty = layer.marks.iter().all(|m| m.gone(now));
            layer.empty_since = is_empty.then(|| layer.empty_since.unwrap_or(now));
        }
        self.close_layers(|l, _| l.empty_since.is_some_and(|since| now - since >= CLOSE_AFTER_MS));
    }

    fn is_aside(&self) -> bool {
        self.aside != Aside::No
    }

    fn next_timeout_ms(&self) -> Option<i32> {
        let now = now_ms();
        let leaving = if let Aside::Leaving(asked) = self.aside { asked + HIDE_WAIT_MS } else { f64::INFINITY };
        let mut next = leaving.min(self.reopen_at.unwrap_or(f64::INFINITY));
        for layer in self.layers.iter().filter(|_| !self.is_aside()) {
            let change = if layer.dirty { now + FRAME_MS } else { layer.next_frame() };
            next = next.min(change).min(layer.empty_since.map_or(f64::INFINITY, |since| since + CLOSE_AFTER_MS));
        }
        next.is_finite().then(|| ((next - now).max(0.0).ceil() as i32).min(60_000))
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(|e| format!("marks: {e}"))?;
            if !self.take_wanted() {
                return Ok(());
            }
            let now = now_ms();
            self.arrange(now);
            self.end_hide(now);
            let is_aside = self.is_aside();
            for layer in &mut self.layers {
                let Some(said) = self.state.layers.get_mut(&layer.number) else { continue };
                if let Some(size) = said.configure.take() {
                    layer.configure(size);
                }
                if !is_aside && layer.is_due(now) && layer.render(now, said, &self.tools, &self.fonts, &self.shared)? {
                    self.shared.frames.fetch_add(1, Ordering::Relaxed);
                }
            }
            let sent = super::shm::flush(self.conn.flush()).map_err(|e| format!("marks: {e}"))?;
            let Some(guard) = self.queue.prepare_read() else { continue };
            let timeout = if sent { self.next_timeout_ms() } else { Some(10) };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::clock::sleep_ms;

    /// What the thread of the layers does with the captures, with a compositor that takes 20 ms to compose without them.
    fn layers(shared: &Shared, is_seen: &AtomicBool) {
        let mut aside = Aside::No;
        loop {
            let mut w = shared.lock();
            if w.quit {
                return;
            }
            let is_hiding = w.is_hiding(aside);
            drop(w);
            shared.signal.notify_all();
            match aside {
                Aside::No if is_hiding => aside = Aside::Leaving(now_ms()),
                Aside::Leaving(at) if is_hiding && now_ms() - at >= 20.0 => {
                    is_seen.store(false, Ordering::SeqCst);
                    aside = Aside::Gone(now_ms());
                }
                Aside::Leaving(_) | Aside::Gone(_) if !is_hiding => {
                    is_seen.store(true, Ordering::SeqCst);
                    aside = Aside::No;
                }
                _ => sleep_ms(1.0),
            }
        }
    }

    #[test]
    fn it_is_known_for_a_while_what_was_painted_again() {
        let monitor = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let bar = |x: f64| Rect::new(x, 0.0, 10.0, 200.0);
        REPAINTED.lock().unwrap().clear();
        remember(vec![bar(1.0), bar(2.0)], monitor, 1_000.0);
        // A light that dims the screen is painted everywhere: what changes there may be something else.
        remember(vec![Rect::new(0.0, 0.0, 1000.0, 900.0), bar(3.0)], monitor, 1_016.0);
        remember(vec![bar(4.0)], monitor, 1_033.0);
        assert_eq!(repainted(1_020.0), [bar(4.0)]);
        assert_eq!(repainted(900.0), [bar(4.0), bar(1.0), bar(2.0)], "the last ones first");
        remember(vec![bar(5.0)], monitor, 2_010.0);
        assert_eq!(repainted(0.0), [bar(5.0), bar(4.0)], "it does not grow for ever");
    }

    /// The one of a request to the model, and the one of a magnifier that another program asks for.
    #[test]
    fn two_captures_at_once_do_not_have_the_marks() {
        let Ok(fonts) = Fonts::load() else { return };
        let wake = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let count = || AtomicU64::new(0);
        let (wanted, signal) = (Mutex::default(), Condvar::new());
        let shared = Arc::new(Shared { wanted, signal, wake, frames: count(), hides: count(), hide_timeouts: count() });
        let is_seen = Arc::new(AtomicBool::new(true));
        let thread = std::thread::spawn({
            let (shared, is_seen) = (shared.clone(), is_seen.clone());
            move || layers(&shared, &is_seen)
        });
        let overlay = Overlay { shared, fonts, thread: Mutex::new(Some(thread)) };
        // Whether it is told soon, and of its own time, and whether the marks come back before its image.
        let capture = |takes: f64| {
            let (asked, mut told) = (now_ms(), None);
            overlay.hidden(&mut |since| {
                let is_right = now_ms() - asked < 200.0 && since >= asked && since <= now_ms();
                sleep_ms(takes);
                told = Some((is_right, is_seen.load(Ordering::SeqCst)));
            });
            told.unwrap()
        };
        for (later, first, second) in [(5.0, 60.0, 60.0), (40.0, 60.0, 60.0), (40.0, 100.0, 10.0), (75.0, 60.0, 60.0)] {
            let (a, b) = std::thread::scope(|s| {
                let a = s.spawn(|| capture(first));
                sleep_ms(later);
                (capture(second), a.join().unwrap())
            });
            assert_eq!((a, b), ((true, false), (true, false)), "the second one {later} ms later");
            // One right after another does not wait either.
            assert_eq!(capture(1.0), (true, false));
        }
        overlay.close();
    }
}
