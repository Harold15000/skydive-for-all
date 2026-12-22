//! The marks on the screen on macOS: a borderless panel over the main display, above menus and full-screen apps, that lets
//! the clicks through and never takes the focus. The capture of the app leaves out its own windows, so the model does not
//! see them; other recorders do, and that makes it possible to record a guide.
//!
//! A thread of its own lays the marks out and paints them, only when they change or while they appear or fade. The main
//! thread, the one of AppKit, puts the finished picture in the panel.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSCompositingOperation, NSImage, NSPanel,
    NSResponder, NSScreen, NSScreenSaverWindowLevel, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize};

use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{MarksView, Shown};
use crate::overlay::{Canvas, Fonts, Where, plan};

/// While something appears or fades, one picture every so often.
const FRAME_MS: f64 = 16.0;

/// A finished picture and where it goes, in points from the top left corner of the main display.
struct Picture {
    canvas: Canvas,
    at: Rect,
}

#[derive(Default)]
struct State {
    marks: Vec<Shown>,
    /// There is something the thread has not painted yet.
    fresh: bool,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    picture: Mutex<Option<Arc<Picture>>>,
    /// Pixels per point of the main display.
    scale: AtomicU64,
    frames: AtomicU64,
    /// How long the last picture took to paint, in µs.
    last_us: AtomicU64,
}

impl Shared {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn picture(&self) -> Option<Arc<Picture>> {
        self.picture.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn scale(&self) -> f64 {
        f64::from_bits(self.scale.load(Ordering::SeqCst))
    }
}

define_class!(
    // SAFETY: NSView requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllMarksView"]
    #[ivars = Arc<Shared>]
    struct MarksPicture;

    unsafe impl NSObjectProtocol for MarksPicture {}

    impl MarksPicture {
        /// Top-to-bottom coordinates, like those of the marks.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let Some(picture) = self.ivars().picture() else { return };
            let Some(image) = super::bgra_image(&picture.canvas.px, picture.canvas.w, picture.canvas.h) else { return };
            let rect = ns_rect(picture.at);
            let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, rect.size);
            // SAFETY: draws inside `drawRect:`, no hints.
            unsafe {
                image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                    rect,
                    NSRect::ZERO,
                    NSCompositingOperation::SourceOver,
                    1.0,
                    true,
                    None,
                );
            }
        }
    }
);

impl MarksPicture {
    fn new(shared: Arc<Shared>, frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(shared);
        // SAFETY: NSView init, on a freshly allocated object.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.max_x().max(b.max_x()) - x, a.max_y().max(b.max_y()) - y)
}

/// What lives on the main thread.
struct Ui {
    panel: Retained<NSPanel>,
    view: Retained<MarksPicture>,
    /// What the picture in the panel takes up: the next one has to clean it.
    painted: Cell<Option<Rect>>,
}

fn open(shared: Arc<Shared>, mtm: MainThreadMarker) -> Ui {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    // The user keeps using what is below.
    panel.setIgnoresMouseEvents(true);
    // Above the open menus: a guide points at their items.
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setHidesOnDeactivate(false);
    // SAFETY: the panel is stored while the marks live; closing it does not release it.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    let view = MarksPicture::new(shared.clone(), frame, mtm);
    panel.setContentView(Some(&view));
    let ui = Ui { panel, view, painted: Cell::new(None) };
    fit(&ui, &shared, mtm);
    ui
}

/// The panel over the whole main display, the one that is captured, and its scale.
fn fit(ui: &Ui, shared: &Shared, mtm: MainThreadMarker) {
    let Some(screen) = NSScreen::screens(mtm).firstObject() else { return };
    let frame = screen.frame();
    ui.panel.setFrame_display(frame, false);
    ui.view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
    shared.scale.store(screen.backingScaleFactor().max(1.0).to_bits(), Ordering::SeqCst);
}

/// Puts the last picture in the panel, or hides it if there is none.
fn put(ui: &Ui, shared: &Shared, mtm: MainThreadMarker) {
    let now = shared.picture().map(|p| p.at);
    let before = ui.painted.replace(now);
    let Some(now) = now else {
        ui.panel.orderOut(None);
        return;
    };
    if ui.panel.isVisible() {
        ui.view.setNeedsDisplayInRect(ns_rect(before.map_or(now, |b| union(b, now))));
    } else {
        // The displays may have changed since the last time; and nothing of the last picture may flash.
        fit(ui, shared, mtm);
        ui.view.setNeedsDisplay(true);
        ui.panel.displayIfNeeded();
        ui.panel.orderFrontRegardless();
    }
    shared.frames.fetch_add(1, Ordering::Relaxed);
}

pub struct Overlay {
    shared: Arc<Shared>,
}

impl Overlay {
    /// Opens the panel on the main thread, which must be running its loop (or be this one).
    pub fn start() -> Result<Arc<Overlay>, String> {
        let fonts = Fonts::load()?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            picture: Mutex::new(None),
            scale: AtomicU64::new(2.0f64.to_bits()),
            frames: AtomicU64::new(0),
            last_us: AtomicU64::new(0),
        });
        let opened = shared.clone();
        let ui = Arc::new(dispatch2::run_on_main(move |mtm| MainThreadBound::new(open(opened, mtm), mtm)));
        let painter = shared.clone();
        std::thread::Builder::new()
            .name("marks".into())
            .spawn(move || paint(&painter, &fonts, &ui))
            .map_err(|e| format!("marks: {e}"))?;
        Ok(Arc::new(Overlay { shared }))
    }

    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    pub fn last_frame_us(&self) -> u64 {
        self.shared.last_us.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.shared.state().closed = true;
        self.shared.changed.notify_all();
    }
}

impl MarksView for Overlay {
    fn show(&self, marks: Vec<Shown>) {
        {
            let mut state = self.shared.state();
            state.marks = marks;
            state.fresh = true;
        }
        self.shared.changed.notify_all();
    }
}

fn main_display() -> Rect {
    let b = CGDisplayBounds(CGMainDisplayID());
    Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
}

/// The marks at `now` as a picture, cut to the display and to whole pixels.
fn picture(marks: &[Shown], fonts: &Fonts, now: f64, display: Rect, scale: f64) -> Option<Picture> {
    // The unit of the desktop is already the point.
    let drawing = plan(marks, fonts, now, |_| Where { monitor: display, pt: 1.0 });
    let b = drawing.bounds?.intersection(&display)?;
    let (x0, y0) = (((b.x - display.x) * scale).floor(), ((b.y - display.y) * scale).floor());
    let w = (((b.max_x() - display.x) * scale).ceil() - x0) as usize;
    let h = (((b.max_y() - display.y) * scale).ceil() - y0) as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let mut canvas = Canvas::new(w, h);
    drawing.paint(&mut canvas, fonts, Point::new(display.x + x0 / scale, display.y + y0 / scale), scale);
    Some(Picture { canvas, at: Rect::new(x0 / scale, y0 / scale, w as f64 / scale, h as f64 / scale) })
}

/// The thread of the marks: a picture with each change, and one after another while they move. Still marks cost nothing.
fn paint(shared: &Arc<Shared>, fonts: &Fonts, ui: &Arc<MainThreadBound<Ui>>) {
    let mut next = f64::INFINITY;
    loop {
        let (marks, closed) = {
            let mut state = shared.state();
            loop {
                let left = next - now_ms();
                if state.fresh || state.closed || left <= 0.0 {
                    break;
                }
                state = if left.is_finite() {
                    let wait = Duration::from_secs_f64(left / 1000.0);
                    shared.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner()).0
                } else {
                    shared.changed.wait(state).unwrap_or_else(|e| e.into_inner())
                };
            }
            state.fresh = false;
            (if state.closed { Vec::new() } else { state.marks.clone() }, state.closed)
        };
        let (started, now) = (Instant::now(), now_ms());
        let made = picture(&marks, fonts, now, main_display(), shared.scale()).map(Arc::new);
        shared.last_us.store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        *shared.picture.lock().unwrap_or_else(|e| e.into_inner()) = made;
        let (shared_, ui_) = (shared.clone(), ui.clone());
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                put(ui_.get(mtm), &shared_, mtm);
            }
        });
        if closed {
            return;
        }
        let change = marks.iter().filter_map(|m| m.next_change(now)).fold(f64::INFINITY, f64::min);
        next = change.max(now + FRAME_MS);
    }
}

/// `marks TIMES`: a red circle on the main display, looked at with the capture of the app, which has to leave it out.
/// Returns the line of the measurement; it only counts pixels.
pub fn probe(times: u32) -> Result<String, String> {
    let mtm = MainThreadMarker::new().ok_or("marks: not on the main thread")?;
    NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(measure(times));
    });
    // The panel needs the loop of the main thread while the other one measures.
    loop {
        match rx.try_recv() {
            Ok(line) => return line,
            Err(TryRecvError::Disconnected) => return Err("the measurement stopped".into()),
            // SAFETY: a system constant.
            Err(TryRecvError::Empty) => {
                CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.02, false);
            }
        }
    }
}

fn measure(times: u32) -> Result<String, String> {
    use crate::core::clock::sleep_ms;
    use crate::core::screen::settled;
    use crate::overlay::{probe_mark, red_pixels};
    let overlay = Overlay::start()?;
    let frames = super::capture::MacFrames::start()?;
    let stop = || false;
    let first = settled(&*frames, now_ms() + 200.0, None, 5000.0, &stop).ok_or("the capture gave no images")?;
    let (mark, _) = probe_mark(frames.display());
    let (mut excluded, mut paint_us) = (Vec::new(), 0);
    for _ in 0..times {
        overlay.show(mark.clone());
        sleep_ms(400.0);
        let with = settled(&*frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
        excluded.push(red_pixels(&with.image, &first.image));
        paint_us = paint_us.max(overlay.last_frame_us());
        overlay.show(Vec::new());
        sleep_ms(200.0);
    }
    overlay.close();
    Ok(format!(
        "marks times={times} red_excluded={excluded:?} paint_us_max={paint_us} frames={} image={}x{}\n",
        overlay.frames(),
        first.image.width,
        first.image.height
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::marks::{Lit, Mark, Shape};

    #[test]
    fn a_picture_is_cut_to_whole_pixels_of_the_display() {
        let fonts = Fonts::load().unwrap();
        let display = Rect::new(0.0, 0.0, 400.0, 300.0);
        let shape = Shape::Circle { center: Point::new(390.0, 150.0), r: 40.0 };
        let mark = Mark { id: 1, shape, drawn_at: -10_000.0, name: None, lit: Lit::Off, struck_at: None };
        let shown = [Shown { mark, fade_at: None }];
        let p = picture(&shown, &fonts, 0.0, display, 2.0).unwrap();
        // It ends at the edge of the display, and its size in points is its size in pixels by the scale.
        assert_eq!(p.at.max_x(), 400.0);
        assert_eq!((p.canvas.w as f64, p.canvas.h as f64), (p.at.w * 2.0, p.at.h * 2.0));
        assert!(p.canvas.px.chunks_exact(4).any(|px| px[2] > 200 && px[3] == 255), "the red of the ring");
        assert!(picture(&[], &fonts, 0.0, display, 2.0).is_none());
    }
}
