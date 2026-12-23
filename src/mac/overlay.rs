//! The marks on the screen on macOS: a borderless panel over each display, above menus and full-screen apps, that lets the
//! clicks through and never takes the focus. One for all of them would not do: a window is only seen on one display when each
//! has its own spaces. The capture of the app leaves out its own windows, so the model does not see them; other recorders do,
//! and that makes it possible to record a guide.
//!
//! A thread of its own lays the marks out and paints them, only when they change or while they appear or fade. The main
//! thread, the one of AppKit, puts the finished pictures in the panels.

use std::cell::RefCell;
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
    NSResponder, NSScreenSaverWindowLevel, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize};

use super::monitors::{Display, displays, frame_of};
use crate::core::clock::now_ms;
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{MarksView, Shown, on_monitor, out_of_date};
use crate::overlay::{Canvas, Fonts, Where, plan};

/// While something appears or fades, one picture every so often.
const FRAME_MS: f64 = 16.0;
/// While there are marks, how often to see if a display was plugged in, moved or taken away.
const LOOK_AGAIN_MS: f64 = 1_000.0;

/// A finished picture and where it goes, in points from the top left corner of its display.
struct Picture {
    canvas: Canvas,
    at: Rect,
}

/// What has to be seen on a display.
#[derive(Clone)]
struct Sheet {
    display: Display,
    picture: Option<Arc<Picture>>,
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
    /// The last picture of each display.
    sheets: Mutex<Vec<Sheet>>,
    frames: AtomicU64,
    /// How long the last pictures took to paint, in µs.
    last_us: AtomicU64,
}

impl Shared {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sheets(&self) -> std::sync::MutexGuard<'_, Vec<Sheet>> {
        self.sheets.lock().unwrap_or_else(|e| e.into_inner())
    }
}

define_class!(
    // SAFETY: NSView requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllMarksView"]
    #[ivars = RefCell<Option<Arc<Picture>>>]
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
            let Some(picture) = self.ivars().borrow().clone() else { return };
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
    fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(None));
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

/// What a display is drawn on. It lives on the main thread.
struct Pane {
    display: Display,
    panel: Retained<NSPanel>,
    view: Retained<MarksPicture>,
}

impl Pane {
    fn open(display: Display, mtm: MainThreadMarker) -> Pane {
        let frame = frame_of(display.rect);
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
        let view = MarksPicture::new(NSRect::new(NSPoint::new(0.0, 0.0), frame.size), mtm);
        panel.setContentView(Some(&view));
        Pane { display, panel, view }
    }

    /// Puts a picture in the panel, or hides it if there is none.
    fn put(&self, picture: Option<Arc<Picture>>) {
        let now = picture.as_ref().map(|p| p.at);
        // The new one has to clean what the last one takes up.
        let before = self.view.ivars().replace(picture).map(|p| p.at);
        let Some(now) = now else {
            self.panel.orderOut(None);
            return;
        };
        if self.panel.isVisible() {
            self.view.setNeedsDisplayInRect(ns_rect(before.map_or(now, |b| union(b, now))));
        } else {
            // Nothing of the last picture may flash.
            self.panel.setFrame_display(frame_of(self.display.rect), false);
            self.view.setNeedsDisplay(true);
            self.panel.displayIfNeeded();
            self.panel.orderFrontRegardless();
        }
    }
}

/// The pane of each display.
struct Ui {
    panes: RefCell<Vec<Pane>>,
}

impl Ui {
    fn open(mtm: MainThreadMarker) -> Ui {
        Ui { panes: RefCell::new(displays().into_iter().map(|display| Pane::open(display, mtm)).collect()) }
    }

    /// Puts the last picture of each display in its pane.
    fn put(&self, shared: &Shared, mtm: MainThreadMarker) {
        let sheets = shared.sheets().clone();
        let mut panes = self.panes.borrow_mut();
        // Its display has gone, or is somewhere else now.
        panes.retain(|p| {
            let stays = sheets.iter().any(|s| s.display == p.display);
            if !stays {
                p.panel.orderOut(None);
            }
            stays
        });
        for sheet in sheets {
            shared.frames.fetch_add(u64::from(sheet.picture.is_some()), Ordering::Relaxed);
            if let Some(pane) = panes.iter().find(|p| p.display == sheet.display) {
                pane.put(sheet.picture);
            } else if sheet.picture.is_some() {
                let pane = Pane::open(sheet.display, mtm);
                pane.put(sheet.picture);
                panes.push(pane);
            }
        }
    }
}

pub struct Overlay {
    shared: Arc<Shared>,
}

impl Overlay {
    /// Opens the panels on the main thread, which must be running its loop (or be this one).
    pub fn start() -> Result<Arc<Overlay>, String> {
        let fonts = Fonts::load()?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            sheets: Mutex::default(),
            frames: AtomicU64::new(0),
            last_us: AtomicU64::new(0),
        });
        let ui = Arc::new(dispatch2::run_on_main(|mtm| MainThreadBound::new(Ui::open(mtm), mtm)));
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

/// The marks at `now`, each on its display.
fn sheets(marks: &[Shown], fonts: &Fonts, now: f64, displays: Vec<Display>) -> Vec<Sheet> {
    let own = |d: &Display| picture(&on_monitor(marks, d.rect), fonts, now, d.rect, d.scale).map(Arc::new);
    displays.into_iter().map(|display| Sheet { picture: own(&display), display }).collect()
}

/// The thread of the marks: a picture with each change, and one after another while they move. Still marks are not painted again
/// unless the displays change.
fn paint(shared: &Arc<Shared>, fonts: &Fonts, ui: &Arc<MainThreadBound<Ui>>) {
    let (mut next, mut look_at) = (f64::INFINITY, f64::INFINITY);
    let mut painted_on = Vec::new();
    loop {
        let (marks, closed, is_new) = {
            let mut state = shared.state();
            loop {
                let left = next.min(look_at) - now_ms();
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
            let is_new = std::mem::take(&mut state.fresh) || state.closed;
            (if state.closed { Vec::new() } else { state.marks.clone() }, state.closed, is_new)
        };
        let (started, now, on) = (Instant::now(), now_ms(), displays());
        look_at = if marks.iter().all(|m| m.gone(now)) { f64::INFINITY } else { now + LOOK_AGAIN_MS };
        if !is_new && now < next && on == painted_on {
            continue;
        }
        painted_on = on.clone();
        let made = sheets(&marks, fonts, now, on);
        shared.last_us.store(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        *shared.sheets() = made;
        let (shared_, ui_) = (shared.clone(), ui.clone());
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                ui_.get(mtm).put(&shared_, mtm);
            }
        });
        if closed {
            return;
        }
        let change = out_of_date(&marks, now);
        next = change.max(now + FRAME_MS);
    }
}

/// `marks TIMES`: a red circle on each display, looked at with the captures of the app, which have to leave it out. Returns a
/// line of the measurement for each one; it only counts pixels.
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
    use crate::core::screen::{Frame, FrameSource, settled};
    use crate::overlay::{probe_mark, red_pixels};
    struct Look {
        frames: Arc<dyn FrameSource>,
        first: Arc<Frame>,
        excluded: Vec<usize>,
    }
    let overlay = Overlay::start()?;
    let captures = super::capture::MacFrames::start()?;
    let mut all: Vec<Arc<dyn FrameSource>> = captures.screens().into_iter().filter_map(|s| s.frames).collect();
    if all.is_empty() {
        all.push(captures.clone());
    }
    let stop = || false;
    let (mut marks, mut looks, mut paint_us) = (Vec::new(), Vec::new(), 0);
    for frames in all {
        let first = settled(&*frames, now_ms() + 200.0, None, 5000.0, &stop).ok_or("the capture gave no images")?;
        marks.extend(probe_mark(first.geometry.display).0);
        looks.push(Look { frames, first, excluded: Vec::new() });
    }
    for _ in 0..times {
        overlay.show(marks.clone());
        sleep_ms(400.0);
        for look in &mut looks {
            let with = settled(&*look.frames, now_ms(), None, 2000.0, &stop).ok_or("the capture stopped")?;
            look.excluded.push(red_pixels(&with.image, &look.first.image));
        }
        paint_us = paint_us.max(overlay.last_frame_us());
        overlay.show(Vec::new());
        sleep_ms(200.0);
    }
    overlay.close();
    let line = |look: &Look| {
        format!(
            "marks times={times} red_excluded={:?} paint_us_max={paint_us} frames={} image={}x{}\n",
            look.excluded,
            overlay.frames(),
            look.first.image.width,
            look.first.image.height
        )
    };
    Ok(looks.iter().map(line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::marks::{Lit, Mark, Shape};

    fn circle(x: f64, y: f64) -> Shown {
        let shape = Shape::Circle { center: Point::new(x, y), r: 40.0 };
        let mark = Mark { id: 1, shape, drawn_at: -10_000.0, name: None, lit: Lit::Off, struck_at: None, kept: false };
        Shown { mark, fade_at: None }
    }

    #[test]
    fn a_picture_is_cut_to_whole_pixels_of_the_display() {
        let fonts = Fonts::load().unwrap();
        let display = Rect::new(0.0, 0.0, 400.0, 300.0);
        let shown = [circle(390.0, 150.0)];
        let p = picture(&shown, &fonts, 0.0, display, 2.0).unwrap();
        // It ends at the edge of the display, and its size in points is its size in pixels by the scale.
        assert_eq!(p.at.max_x(), 400.0);
        assert_eq!((p.canvas.w as f64, p.canvas.h as f64), (p.at.w * 2.0, p.at.h * 2.0));
        assert!(p.canvas.px.chunks_exact(4).any(|px| px[2] > 200 && px[3] == 255), "the red of the ring");
        assert!(picture(&[], &fonts, 0.0, display, 2.0).is_none());
    }

    #[test]
    fn each_mark_goes_on_its_display() {
        let fonts = Fonts::load().unwrap();
        let main = Display { rect: Rect::new(0.0, 0.0, 400.0, 300.0), scale: 2.0 };
        let left = Display { rect: Rect::new(-500.0, -100.0, 500.0, 400.0), scale: 1.0 };
        let made = sheets(&[circle(-250.0, 100.0)], &fonts, 0.0, vec![left, main]);
        assert_eq!(made.iter().map(|s| (s.display, s.picture.is_some())).collect::<Vec<_>>(), [(left, true), (main, false)]);
        // Its place counts from the corner of its display.
        let at = made[0].picture.as_ref().unwrap().at;
        assert!((at.x + at.w / 2.0 - 250.0).abs() <= 1.0 && (at.y + at.h / 2.0 - 200.0).abs() <= 1.0, "{at:?}");
    }
}
