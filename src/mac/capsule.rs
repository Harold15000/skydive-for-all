//! The Mac capsule: a borderless panel that does not activate the app, like the OVC HUD (status bar level, on all
//! desktops and above full-screen apps), at the top center of the main screen. It states what the app is doing and
//! shows responses, like the Windows one, using the system font and menu. Click (left or right): write task,
//! hands-free, companion, own cursor, continue, stop, exit. «Escribir tarea…» opens a system dialog; Enter submits it
//! and Esc closes it.
//!
//! It does not appear in captures: the capture excludes the app's own windows, like in OVC.
//!
//! AppKit lives on the main thread: other threads store what to display and ask the main queue for it.

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSAttributedStringNSExtendedStringDrawing, NSBackingStoreType,
    NSBezierPath, NSColor, NSCompositingOperation, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSLineBreakMode, NSMenu, NSMenuItem,
    NSMutableParagraphStyle, NSPanel, NSParagraphStyleAttributeName, NSResponder, NSScreen, NSStatusWindowLevel,
    NSStringDrawingOptions, NSTextField, NSView, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSApplicationActivationOptions,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSObject, NSPoint, NSRect, NSSize, NSString};

use crate::app::{Choice, Screen, next_turns};
use crate::companion::{self, Companion, GateState};
use crate::core::geometry::Rect;
use crate::locale::ui;
use crate::run::hud::Tone;

/// «Done» stays for a while, then goes back to «Ready».
const DONE_MS: u64 = 5_000;
const WIDTH: f64 = 460.0;
const PAD: f64 = 12.0;
const TITLE_H: f64 = 20.0;
const DETAIL_LINE: f64 = 18.0;
const MAX_DETAIL_LINES: f64 = 6.0;
/// Where the text starts with the color dot.
const TEXT_LEFT: f64 = 32.0;
/// Between the companion's face and the text.
const GATE_GAP: f64 = 8.0;
const RADIUS: f64 = 18.0;
/// Below the menu bar, or above the Dock when it is hidden.
const MARGIN_TOP: f64 = 10.0;
const MARGIN_BOTTOM: f64 = 24.0;
const BACKGROUND: [u8; 3] = [30, 31, 34];
const BACKGROUND_ALPHA: f64 = 242.0 / 255.0;
const TITLE_COLOR: [u8; 3] = [245, 245, 247];
const DETAIL_COLOR: [u8; 3] = [200, 200, 205];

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
    /// The own cursor, for its menu item.
    pub cursor: Option<bool>,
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
            cursor: screen.cursor,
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

type OnChoice = Box<dyn Fn(Choice) + Send + Sync>;

/// The menu options, by their label (`tag`) in AppKit.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Write = 1,
    HandsFree = 2,
    Continue = 3,
    Stop = 4,
    Quit = 5,
    Companion = 6,
    Cursor = 7,
    /// `max_steps`: each click moves to the next option.
    Steps = 8,
    Settings = 9,
    /// The whole app on hold, or back to work. They are two: the app can change with the menu open, and each one does what it says.
    Pause = 10,
    Unpause = 11,
}

impl Item {
    fn from_tag(tag: isize) -> Option<Item> {
        [
            Item::Write,
            Item::HandsFree,
            Item::Continue,
            Item::Stop,
            Item::Quit,
            Item::Companion,
            Item::Cursor,
            Item::Steps,
            Item::Settings,
            Item::Pause,
            Item::Unpause,
        ]
        .into_iter()
        .find(|i| *i as isize == tag)
    }
}

struct Shared {
    view: Mutex<View>,
    on_choice: OnChoice,
    /// Moved down, because the model wanted what was covering the top.
    bottom: AtomicBool,
    gate: Mutex<companion::Clock>,
    /// The companion without motion: requested by configuration or the Mac has «Reduce motion».
    still: AtomicBool,
    /// How many times the face was drawn, to measure the companion cost.
    frames: AtomicU64,
    /// Increases with each new view: the «Done» of an old view does not clear the new one.
    generation: AtomicU64,
    /// The window number for the system; 0 until it exists.
    window: AtomicU64,
    closed: AtomicBool,
}

impl Shared {
    fn view(&self) -> View {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What is chosen in the menu, in another thread: what the app does can wait for the disk, and this is the one that draws.
    fn choose(self: &Arc<Self>, choice: Choice) {
        let shared = self.clone();
        let _ = std::thread::Builder::new().name("capsule-choice".into()).spawn(move || (shared.on_choice)(choice));
    }
}

fn color(rgb: [u8; 3], alpha: f64) -> Retained<NSColor> {
    let c = |v: u8| f64::from(v) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(rgb[0]), c(rgb[1]), c(rgb[2]), alpha)
}

fn tone_color(t: Tone) -> [u8; 3] {
    match t {
        Tone::Neutral => [142, 142, 147],
        Tone::Accent => [10, 132, 255],
        Tone::Warning => [255, 159, 10],
        Tone::Success => [48, 209, 88],
        Tone::Danger => [255, 69, 58],
    }
}

/// Text with its font and color; a single line is cut with «…», multiple lines break by words.
fn styled(text: &str, font: &NSFont, rgb: [u8; 3], one_line: bool) -> Retained<NSAttributedString> {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(if one_line { NSLineBreakMode::ByTruncatingTail } else { NSLineBreakMode::ByWordWrapping });
    if !one_line {
        style.setMinimumLineHeight(DETAIL_LINE);
        style.setMaximumLineHeight(DETAIL_LINE);
    }
    let fill = color(rgb, 1.0);
    // SAFETY: system keys, which do not change.
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font.as_ref(), fill.as_ref(), style.as_ref()];
    let attributes = NSDictionary::from_slices(&keys, &values);
    // SAFETY: text attributes with their types.
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attributes)) }
}

fn detail_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize(13.0)
}

/// The lines the detail occupies (at most six), in the remaining width.
fn detail_lines(view: &View) -> f64 {
    let Some(detail) = view.detail.as_deref().filter(|d| !d.trim().is_empty()) else { return 0.0 };
    let text = styled(detail, &detail_font(), DETAIL_COLOR, false);
    let width = WIDTH - view.text_left() - PAD;
    let size = text.boundingRectWithSize_options_context(
        NSSize::new(width, f64::MAX),
        NSStringDrawingOptions::UsesLineFragmentOrigin,
        None,
    );
    (size.size.height / DETAIL_LINE).round().clamp(1.0, MAX_DETAIL_LINES)
}

fn height(view: &View) -> f64 {
    let lines = detail_lines(view);
    PAD + TITLE_H + if lines > 0.0 { 4.0 + DETAIL_LINE * lines } else { 0.0 } + PAD
}

/// The companion's face in its current pose, as a tone-colored image, and where it goes (in points).
fn gate_image(shared: &Shared, view: &View, scale: f64) -> Option<(Retained<NSImage>, NSRect)> {
    let pose = {
        let mut clock = shared.gate.lock().unwrap_or_else(|e| e.into_inner());
        clock.pose(view.gate, crate::core::clock::now_ms(), shared.still.load(Ordering::SeqCst))
    };
    let (x, y, side) =
        ((PAD * scale).round(), ((PAD + TITLE_H / 2.0 - companion::SIZE / 2.0) * scale).round(), companion::SIZE * scale);
    let mask = companion::draw(&pose, x, y, side);
    if mask.size == 0 {
        return None;
    }
    let tint = companion::color(view.tone);
    // Premultiplied, in B, G, R, A memory order.
    let mut bytes = Vec::with_capacity(mask.size * mask.size * 4);
    for (i, a) in mask.alpha.iter().enumerate() {
        let [r, g, b] = mask.shade(i, tint);
        let a = a.clamp(0.0, 1.0);
        let p = |v: u8| (f32::from(v) * a).round() as u8;
        bytes.extend_from_slice(&[p(b), p(g), p(r), (a * 255.0).round() as u8]);
    }
    let image = super::bgra_image(&bytes, mask.size, mask.size)?;
    let points = mask.size as f64 / scale;
    let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, NSSize::new(points, points));
    let rect = NSRect::new(NSPoint::new(f64::from(mask.left) / scale, f64::from(mask.top) / scale), NSSize::new(points, points));
    Some((image, rect))
}

/// Draws the whole capsule in the view (top to bottom).
fn paint(shared: &Shared, bounds: NSRect, scale: f64) {
    let view = shared.view();
    color(BACKGROUND, BACKGROUND_ALPHA).setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, RADIUS, RADIUS).fill();
    let left = view.text_left();
    if view.companion.shown() {
        if let Some((image, rect)) = gate_image(shared, &view, scale) {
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
            shared.frames.fetch_add(1, Ordering::SeqCst);
        }
    } else {
        color(tone_color(view.tone), 1.0).setFill();
        let r = 5.0;
        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
            NSPoint::new(19.0 - r, PAD + TITLE_H / 2.0 - r),
            NSSize::new(2.0 * r, 2.0 * r),
        ))
        .fill();
    }
    let title = styled(&view.title, &NSFont::boldSystemFontOfSize(15.0), TITLE_COLOR, true);
    let options = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine;
    title.drawWithRect_options_context(
        NSRect::new(NSPoint::new(left, PAD), NSSize::new(WIDTH - left - PAD, TITLE_H)),
        options,
        None,
    );
    let lines = detail_lines(&view);
    if let Some(detail) = view.detail.as_deref().filter(|_| lines > 0.0) {
        let text = styled(detail, &detail_font(), DETAIL_COLOR, false);
        text.drawWithRect_options_context(
            NSRect::new(NSPoint::new(left, PAD + TITLE_H + 4.0), NSSize::new(WIDTH - left - PAD, DETAIL_LINE * lines)),
            options,
            None,
        );
    }
}

define_class!(
    // SAFETY: NSView requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllCapsuleView"]
    #[ivars = Arc<Shared>]
    struct CapsuleView;

    unsafe impl NSObjectProtocol for CapsuleView {}

    impl CapsuleView {
        /// Top-to-bottom coordinates, like on Windows and Linux.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The first click counts even if the app is not in front (it never is).
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let scale = self.window().map_or(2.0, |w| w.backingScaleFactor());
            paint(self.ivars(), self.bounds(), scale);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            open_menu(self);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            open_menu(self);
        }
    }
);

impl CapsuleView {
    fn new(shared: Arc<Shared>, frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(shared);
        // SAFETY: NSView init, on a freshly allocated object.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    // SAFETY: NSObject requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllCapsuleMenu"]
    #[ivars = Arc<Shared>]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            let shared = self.ivars();
            match Item::from_tag(item.tag()) {
                // The dialog is modal: it opens after the menu has closed.
                Some(Item::Write) => {
                    let shared = shared.clone();
                    DispatchQueue::main().exec_async(move || {
                        if let Some(mtm) = MainThreadMarker::new() {
                            write_task(&shared, mtm);
                        }
                    });
                }
                Some(Item::HandsFree) => shared.choose(Choice::HandsFree),
                Some(Item::Continue) => shared.choose(Choice::Continue),
                Some(Item::Stop) => shared.choose(Choice::Stop),
                Some(Item::Quit) => shared.choose(Choice::Quit),
                Some(Item::Companion) => shared.choose(Choice::Companion),
                Some(Item::Cursor) => shared.choose(Choice::Cursor),
                Some(Item::Steps) => {
                    let next = next_turns(shared.view().max_turns);
                    shared.choose(Choice::MaxTurns(next));
                }
                Some(Item::Settings) => shared.choose(Choice::Panel),
                Some(Item::Pause) => shared.choose(Choice::Pause(true)),
                Some(Item::Unpause) => shared.choose(Choice::Pause(false)),
                None => {}
            }
        }
    }
);

impl MenuTarget {
    fn new(shared: Arc<Shared>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(shared);
        // SAFETY: NSObject init, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// The menu target lives as long as the app: AppKit does not retain it, and the chosen option may arrive after
    /// the menu has closed.
    static MENU_TARGET: OnceCell<Retained<MenuTarget>> = const { OnceCell::new() };
}

/// The menu, below the capsule. Returns when something is chosen or it closes.
fn open_menu(view: &CapsuleView) {
    let mtm = view.mtm();
    let shared = view.ivars().clone();
    let v = shared.view();
    let target = MENU_TARGET.with(|t| t.get_or_init(|| MenuTarget::new(shared.clone(), mtm)).clone());
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(""));
    menu.setAutoenablesItems(false);
    let add = |item: Item, label: &str, checked: bool, enabled: bool| {
        // SAFETY: a selector that the target object has.
        let entry = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(label),
                Some(sel!(choose:)),
                &NSString::from_str(""),
            )
        };
        // SAFETY: the target lives as long as the menu, which is used right here.
        unsafe { entry.setTarget(Some(&target)) };
        entry.setTag(item as isize);
        entry.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
        entry.setEnabled(enabled);
        menu.addItem(&entry);
    };
    let texts = ui().menu();
    add(Item::Write, texts.write, false, !v.paused);
    add(Item::HandsFree, texts.hands_free, v.hands_free, !v.paused);
    add(Item::Companion, texts.companion, v.companion.shown(), true);
    if let Some(on) = v.cursor {
        add(Item::Cursor, texts.cursor, on, true);
    }
    add(Item::Steps, &ui().turns_label(v.max_turns), false, true);
    add(Item::Continue, texts.resume, false, v.resumable);
    add(Item::Stop, texts.stop, false, v.active);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(Item::Settings, texts.settings, false, true);
    let (hold, label) = if v.paused { (Item::Unpause, texts.unpause) } else { (Item::Pause, texts.pause) };
    add(hold, label, false, true);
    add(Item::Quit, texts.quit, false, true);
    let below = NSPoint::new(PAD, view.bounds().size.height + 4.0);
    menu.popUpMenuPositioningItem_atLocation_inView(None, below, Some(view));
}

/// The box for typing a task: brings the app to the front while open, then returns the keyboard to the app that had
/// it. What is running waits while typing.
fn write_task(shared: &Shared, mtm: MainThreadMarker) {
    let before = NSWorkspace::sharedWorkspace().frontmostApplication();
    (shared.on_choice)(Choice::Typing);
    let alert = NSAlert::new(mtm);
    let lang = ui();
    alert.setMessageText(&NSString::from_str(lang.text("Type a task", "Escribir tarea")));
    alert.setInformativeText(&NSString::from_str(lang.text("Return sends it; Esc, nothing.", "Intro la manda; Esc, nada.")));
    alert.addButtonWithTitle(&NSString::from_str(lang.text("Send", "Mandar")));
    // NSAlert only gives Esc to a button called «Cancel», in English.
    alert.addButtonWithTitle(&NSString::from_str(lang.text("Cancel", "Cancelar"))).setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let field = NSTextField::initWithFrame(
        NSTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 24.0)),
    );
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    NSApplication::sharedApplication(mtm).activate();
    let task = loop {
        let is_sent = alert.runModal() == NSAlertFirstButtonReturn;
        let text = field.stringValue().to_string().trim().to_string();
        if !is_sent || text.is_empty() {
            break None;
        }
        if !shared.view().paused {
            break Some(text);
        }
        // Put on hold meanwhile, nothing starts: what is written stays here until the app goes on.
        alert.setInformativeText(&NSString::from_str(lang.message("The app is paused.")));
    };
    if let Some(app) = before.filter(|a| a.processIdentifier() != std::process::id() as i32) {
        app.activateWithOptions(NSApplicationActivationOptions(0));
    }
    if let Some(text) = task {
        (shared.on_choice)(Choice::Task(text));
    }
}

/// What lives on the main thread.
struct Ui {
    panel: Retained<NSPanel>,
    view: Retained<CapsuleView>,
}

/// Places the panel for the current view and repaints it.
fn place(ui: &Ui, shared: &Shared, mtm: MainThreadMarker) {
    let view = shared.view();
    let h = height(&view);
    // The first screen is the main one, the menu bar one: the one that is captured.
    let screens = NSScreen::screens(mtm);
    let visible = screens.firstObject().map_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)), |s| s.visibleFrame());
    let x = (visible.origin.x + (visible.size.width - WIDTH) / 2.0).round();
    let y = if shared.bottom.load(Ordering::SeqCst) {
        visible.origin.y + MARGIN_BOTTOM
    } else {
        visible.origin.y + visible.size.height - h - MARGIN_TOP
    };
    ui.panel.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(WIDTH, h)), true);
    ui.view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, h)));
    ui.view.setNeedsDisplay(true);
    ui.panel.orderFrontRegardless();
}

fn open(shared: Arc<Shared>, mtm: MainThreadMarker) -> Ui {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, height(&shared.view())));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setLevel(NSStatusWindowLevel);
    panel.setHidesOnDeactivate(false);
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    // SAFETY: the panel is stored while the capsule lives; closing it does not release it.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    let view = CapsuleView::new(shared.clone(), frame, mtm);
    panel.setContentView(Some(&view));
    let ui = Ui { panel, view };
    place(&ui, &shared, mtm);
    // Already on screen: the window number is safe (without a window device it would be 0 or less).
    shared.window.store(ui.panel.windowNumber().max(0) as u64, Ordering::SeqCst);
    ui
}

pub struct Capsule {
    shared: Arc<Shared>,
    ui: MainThreadBound<Ui>,
}

impl Capsule {
    /// Opens the capsule on the main thread, which must be running its loop (or be this one).
    pub fn start(view: View, on_choice: OnChoice) -> Result<Arc<Capsule>, String> {
        let shared = Arc::new(Shared {
            view: Mutex::new(view),
            on_choice,
            bottom: AtomicBool::new(false),
            gate: Mutex::new(companion::Clock::default()),
            still: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            window: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        });
        let opened = shared.clone();
        let ui = dispatch2::run_on_main(move |mtm| MainThreadBound::new(open(opened, mtm), mtm));
        let capsule = Arc::new(Capsule { shared, ui });
        capsule.animate();
        capsule.update_motion();
        Ok(capsule)
    }

    /// Repaints the face while the companion moves; when still, it costs nothing.
    fn animate(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("capsule-companion".into()).spawn(move || {
            loop {
                let Some(capsule) = weak.upgrade() else { return };
                if capsule.shared.closed.load(Ordering::SeqCst) {
                    return;
                }
                let view = capsule.shared.view();
                let moving =
                    view.companion.shown() && view.gate.moves() && !capsule.shared.still.load(Ordering::SeqCst);
                if moving {
                    capsule.on_main(|ui, _, _| ui.view.setNeedsDisplay(true));
                }
                drop(capsule);
                std::thread::sleep(Duration::from_millis(if moving { companion::FRAME_MS as u64 } else { 100 }));
            }
        });
    }

    fn update_motion(&self) {
        let view = self.shared.view();
        let reduced = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        self.shared.still.store(view.companion == Companion::Still || reduced, Ordering::SeqCst);
    }

    /// Does `work` with the window on the main thread, without waiting.
    fn on_main(self: &Arc<Self>, work: impl FnOnce(&Ui, &Shared, MainThreadMarker) + Send + 'static) {
        let capsule = self.clone();
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                work(capsule.ui.get(mtm), &capsule.shared, mtm);
            }
        });
    }

    pub fn show(self: &Arc<Self>, view: View) {
        let done = view.tone == Tone::Success;
        {
            let mut v = self.shared.view.lock().unwrap_or_else(|e| e.into_inner());
            if *v == view {
                return;
            }
            *v = view;
        }
        let generation = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.update_motion();
        self.on_main(place);
        if done {
            let weak = Arc::downgrade(self);
            let _ = std::thread::Builder::new().name("capsule-done".into()).spawn(move || {
                std::thread::sleep(Duration::from_millis(DONE_MS));
                let Some(capsule) = weak.upgrade() else { return };
                if capsule.shared.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                capsule.shared.view.lock().unwrap_or_else(|e| e.into_inner()).back_to_ready();
                capsule.on_main(place);
            });
        }
    }

    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Ordering::SeqCst)
    }

    pub fn window(&self) -> Option<u64> {
        Some(self.shared.window.load(Ordering::SeqCst)).filter(|w| *w > 0)
    }

    pub fn move_aside(self: &Arc<Self>) {
        self.shared.bottom.fetch_xor(true, Ordering::SeqCst);
        self.on_main(place);
    }

    pub fn open_task_box(self: &Arc<Self>) {
        self.on_main(|_, shared, mtm| write_task(shared, mtm));
    }

    pub fn close(self: &Arc<Self>) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.window.store(0, Ordering::SeqCst);
        let capsule = self.clone();
        dispatch2::run_on_main(move |mtm| capsule.ui.get(mtm).panel.orderOut(None));
    }
}
