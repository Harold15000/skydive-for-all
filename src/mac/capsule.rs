//! The Mac capsule: a borderless panel that does not activate the app, like the OVC HUD (status bar level, on all
//! desktops and above full-screen apps), at the top center of the screen the user is on. It states what the app is doing and
//! shows responses, like the Windows one (`crate::capsule`), using the system font, shadow and menu. Click (left or right): write
//! task, hands-free, companion, own cursor, continue, stop, exit. «Escribir tarea…» opens a system dialog; Enter submits it
//! and Esc closes it.
//!
//! It does not appear in captures: the capture excludes the app's own windows, like in OVC.
//!
//! AppKit lives on the main thread: other threads store what to display and ask the main queue for it.

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSApplicationActivationOptions, NSAttributedStringNSExtendedStringDrawing, NSBackingStoreType, NSBezierPath, NSColor,
    NSCompositingOperation, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSFont, NSFontAttributeName,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSImage, NSLineBreakMode, NSMenu, NSMenuItem, NSMutableParagraphStyle,
    NSPanel, NSParagraphStyleAttributeName, NSResponder, NSStatusWindowLevel, NSStringDrawingOptions, NSTextField, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSArray, NSAttributedString, NSDictionary, NSObject, NSPoint, NSRect, NSSize, NSString};

use crate::app::{Choice, next_turns};
use crate::capsule::{DETAIL_EM, DETAIL_H, DONE_MS, DOT, Ink, KEY, KEY_EM, KEY_PAD, Look, Plan, Said, TITLE_EM, View, dot};
use crate::companion::{self, Companion, Pose};
use crate::core::clock::now_ms;
use crate::core::geometry::Rect;
use crate::locale::ui;
use crate::run::hud::Tone;

/// Below the menu bar, or above the Dock when it is hidden.
const MARGIN_TOP: f64 = 10.0;
const MARGIN_BOTTOM: f64 = 24.0;
/// How often it looks whether something has to move, while nothing does.
const CALM_MS: f64 = 100.0;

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

/// How it is on the screen.
struct Face {
    /// What it said when it was placed, whether it was open and for the pointer, and where everything went.
    view: View,
    open: bool,
    hints: bool,
    plan: Plan,
    clock: companion::Clock,
    /// The last drop painted.
    pose: Option<Pose>,
}

struct Shared {
    /// One of these two locks at a time, and not while it paints.
    said: Mutex<Said>,
    on_choice: OnChoice,
    /// Moved down, because the model wanted what was covering the top.
    bottom: AtomicBool,
    face: Mutex<Face>,
    /// What the main thread has been asked for, and has not begun: to put it in its place, and to paint it.
    to_place: AtomicBool,
    to_paint: AtomicBool,
    /// The drop without motion: requested by configuration or the Mac has «Reduce motion».
    still: AtomicBool,
    /// How many times the drop was drawn, to measure what it costs.
    frames: AtomicU64,
    /// Increases with each new view: the «Done» of an old view does not clear the new one.
    generation: AtomicU64,
    /// The window number for the system; 0 until it exists.
    window: AtomicU64,
    closed: AtomicBool,
}

impl Shared {
    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn view(&self) -> View {
        self.said().view.clone()
    }

    fn face(&self) -> MutexGuard<'_, Face> {
        self.face.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The drop now, and how long until it has to be painted again, if it moves.
    fn drop_now(&self) -> (Pose, Option<f64>) {
        let (gate, shown) = {
            let said = self.said();
            (said.view.gate, said.view.companion)
        };
        let (now, still) = (now_ms(), self.still.load(Ordering::SeqCst));
        let mut face = self.face();
        let next = face.clock.next(gate, now, if still && shown.shown() { Companion::Still } else { shown });
        (face.clock.pose(gate, now, still), next)
    }

    /// What is chosen in the menu, in another thread: what the app does can wait for the disk, and this is the one that draws.
    fn choose(self: &Arc<Self>, choice: Choice) {
        let shared = self.clone();
        let _ = std::thread::Builder::new().name("capsule-choice".into()).spawn(move || (shared.on_choice)(choice));
    }
}

fn color((rgb, alpha): Ink) -> Retained<NSColor> {
    let c = |v: u8| f64::from(v) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(rgb[0]), c(rgb[1]), c(rgb[2]), f64::from(alpha))
}

fn rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn rounded(r: Rect, round: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(r), round, round)
}

/// The line inside an edge.
fn edge(r: Rect, round: f64, look: Look) {
    color(look.edge()).setStroke();
    let line = rounded(Rect::new(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0), round - 0.5);
    line.setLineWidth(1.0);
    line.stroke();
}

/// Text with its font and color; a single line is cut with «…», multiple lines break by words.
fn styled(text: &str, font: &NSFont, ink: Ink, one_line: bool) -> Retained<NSAttributedString> {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(if one_line { NSLineBreakMode::ByTruncatingTail } else { NSLineBreakMode::ByWordWrapping });
    if !one_line {
        style.setMinimumLineHeight(DETAIL_H);
        style.setMaximumLineHeight(DETAIL_H);
    }
    let fill = color(ink);
    // SAFETY: system keys, which do not change.
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font.as_ref(), fill.as_ref(), style.as_ref()];
    let attributes = NSDictionary::from_slices(&keys, &values);
    // SAFETY: text attributes with their types.
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attributes)) }
}

/// How much room it takes in lines of `width`.
fn measure(text: &NSAttributedString, width: f64) -> NSSize {
    text.boundingRectWithSize_options_context(NSSize::new(width, f64::MAX), NSStringDrawingOptions::UsesLineFragmentOrigin, None).size
}

fn detail_text(view: &View, hints: bool, look: Look) -> Option<Retained<NSAttributedString>> {
    let text = view.says(hints).filter(|d| !d.trim().is_empty())?;
    Some(styled(text, &NSFont::systemFontOfSize(DETAIL_EM), look.soft(), false))
}

fn key_text(look: Look) -> Retained<NSAttributedString> {
    styled(KEY, &NSFont::systemFontOfSize(KEY_EM), look.soft(), true)
}

fn plan(view: &View, open: bool, hints: bool) -> Plan {
    if !open {
        return Plan::closed(view.companion);
    }
    let detail = detail_text(view, hints, Look::Day);
    let key = view.active.then(|| measure(&key_text(Look::Day), f64::MAX).width.ceil());
    let tall = |width: f64| detail.as_ref().map_or(0.0, |text| (measure(text, width).height / DETAIL_H).round().max(1.0) * DETAIL_H);
    Plan::open(view.companion, key, DETAIL_H, tall)
}

/// The drop as it is now, and where it goes (in points).
fn drop_image(shared: &Shared, sign: Rect, scale: f64) -> Option<(Retained<NSImage>, NSRect)> {
    let (pose, _) = shared.drop_now();
    let picture = companion::draw(&pose, (sign.x * scale).round(), (sign.y * scale).round(), sign.w * scale);
    let image = super::bgra_image(&picture.bgra(), picture.size, picture.size)?;
    shared.face().pose = Some(pose);
    let points = picture.size as f64 / scale;
    let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, NSSize::new(points, points));
    Some((image, rect(Rect::new(f64::from(picture.left) / scale, f64::from(picture.top) / scale, points, points))))
}

/// Draws the whole capsule in the view (top to bottom).
fn paint(shared: &Shared, look: Look, scale: f64) {
    let (view, hints, plan) = {
        let face = shared.face();
        (face.view.clone(), face.hints, face.plan)
    };
    let paper = Rect::new(0.0, 0.0, plan.w, plan.h);
    color(look.paper()).setFill();
    rounded(paper, plan.round()).fill();
    edge(paper, plan.round(), look);
    if view.companion.shown() {
        if let Some((image, place)) = drop_image(shared, plan.sign, scale) {
            // SAFETY: draws inside `drawRect:`, no hints.
            unsafe {
                image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                    place,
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
        color(dot(view.tone)).setFill();
        rounded(plan.sign, DOT / 2.0).fill();
    }
    let options = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine;
    let write = |text: &NSAttributedString, r: Rect| text.drawWithRect_options_context(rect(r), options, None);
    if let Some(r) = plan.title {
        // SAFETY: a number of the system, which does not change.
        let font = NSFont::systemFontOfSize_weight(TITLE_EM, unsafe { NSFontWeightSemibold });
        write(&styled(&view.title, &font, look.ink(), true), r);
    }
    if let Some((r, text)) = plan.detail.zip(detail_text(&view, hints, look)) {
        write(&text, r);
    }
    if let Some(r) = plan.key {
        color(look.key()).setFill();
        rounded(r, 8.0).fill();
        edge(r, 8.0, look);
        let text = key_text(look);
        let high = measure(&text, f64::MAX).height;
        write(&text, Rect::new(r.x + KEY_PAD, r.y + (r.h - high) / 2.0, r.w - KEY_PAD, high));
    }
}

/// Light or dark, as the user has the Mac.
fn look(view: &NSView) -> Look {
    // SAFETY: names of the system, which do not change.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let best = view.effectiveAppearance().bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]));
    if best.is_some_and(|name| &*name == dark) { Look::Night } else { Look::Day }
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
            paint(self.ivars(), look(self), scale);
        }

        /// At rest, the pointer opens it.
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.point(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.point(false);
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
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
        let area = NSTrackingArea::alloc();
        // SAFETY: the view, which gets the messages, has the area and lives longer than it.
        let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(area, NSRect::ZERO, options, Some(this.as_ref()), None) };
        this.addTrackingArea(&area);
        this
    }

    /// The pointer comes to it, or leaves.
    fn point(&self, pointed: bool) {
        let shared = self.ivars();
        let is_new = shared.said().point(pointed, now_ms());
        if let Some(panel) = self.window().filter(|_| is_new) {
            place(&panel, self, shared, self.mtm());
        }
    }
}

/// A menu and a dialog keep the events to themselves: nobody says afterwards that the pointer left the capsule meanwhile.
fn look_for_pointer(shared: &Shared, mtm: MainThreadMarker) {
    let number = shared.window.load(Ordering::SeqCst) as isize;
    let Some(panel) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number) else { return };
    let (at, size) = (panel.mouseLocationOutsideOfEventStream(), panel.frame().size);
    let is_on_it = (0.0..size.width).contains(&at.x) && (0.0..size.height).contains(&at.y);
    shared.said().point(is_on_it, now_ms());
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
    // It stays open while its menu is.
    let keep = |is_open: bool| {
        shared.said().menu = is_open;
        if let Some(panel) = view.window() {
            place(&panel, view, &shared, mtm);
        }
    };
    keep(true);
    let below = NSPoint::new(0.0, view.bounds().size.height + 6.0);
    menu.popUpMenuPositioningItem_atLocation_inView(None, below, Some(view));
    look_for_pointer(&shared, mtm);
    keep(false);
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
    look_for_pointer(shared, mtm);
    if let Some(text) = task {
        (shared.on_choice)(Choice::Task(text));
    }
}

/// What lives on the main thread.
struct Ui {
    panel: Retained<NSPanel>,
    view: Retained<CapsuleView>,
}

impl Ui {
    fn place(&self, shared: &Shared, mtm: MainThreadMarker) {
        place(&self.panel, &self.view, shared, mtm);
    }
}

/// Places the panel for the current view and repaints it.
fn place(panel: &NSWindow, capsule: &CapsuleView, shared: &Shared, mtm: MainThreadMarker) {
    let (view, open, hints) = {
        let (said, now) = (shared.said(), now_ms());
        (said.view.clone(), said.is_open(now), said.hints(now))
    };
    let plan = plan(&view, open, hints);
    let (w, h, display) = (plan.w, plan.h, view.display);
    {
        let mut face = shared.face();
        (face.view, face.open, face.hints, face.plan) = (view, open, hints, plan);
    }
    let screen = super::monitors::screen_at(display, mtm);
    let visible = screen.map_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)), |s| s.visibleFrame());
    let x = (visible.origin.x + (visible.size.width - w) / 2.0).round();
    let y = if shared.bottom.load(Ordering::SeqCst) {
        visible.origin.y + MARGIN_BOTTOM
    } else {
        visible.origin.y + visible.size.height - h - MARGIN_TOP
    };
    panel.setFrame_display(rect(Rect::new(x, y, w, h)), true);
    capsule.setFrame(rect(Rect::new(0.0, 0.0, w, h)));
    capsule.setNeedsDisplay(true);
    panel.orderFrontRegardless();
    // The shadow is the one of what is painted, which may have another shape now.
    panel.displayIfNeeded();
    panel.invalidateShadow();
}

fn open(shared: Arc<Shared>, mtm: MainThreadMarker) -> Ui {
    let plan = shared.face().plan;
    let frame = rect(Rect::new(0.0, 0.0, plan.w, plan.h));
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
    ui.place(&shared, mtm);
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
        let face = Face {
            view: view.clone(),
            open: true,
            hints: false,
            plan: Plan::closed(view.companion),
            clock: companion::Clock::default(),
            pose: None,
        };
        let shared = Arc::new(Shared {
            said: Mutex::new(Said::new(view, now_ms())),
            on_choice,
            bottom: AtomicBool::new(false),
            face: Mutex::new(face),
            to_place: AtomicBool::new(false),
            to_paint: AtomicBool::new(false),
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

    /// Repaints the drop while it moves, and closes the capsule when it is at rest; when still, it costs nothing.
    fn animate(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("capsule-companion".into()).spawn(move || {
            loop {
                let Some(capsule) = weak.upgrade() else { return };
                if capsule.shared.closed.load(Ordering::SeqCst) {
                    return;
                }
                let (pose, next) = capsule.shared.drop_now();
                let (open, shown) = {
                    let said = capsule.shared.said();
                    (said.is_open(now_ms()), said.view.companion.shown())
                };
                let (was_open, painted) = {
                    let face = capsule.shared.face();
                    (face.open, face.pose)
                };
                if open != was_open {
                    capsule.place();
                } else if shown && painted.is_some_and(|painted| painted != pose) {
                    capsule.once(|shared| &shared.to_paint, |ui, _, _| ui.view.setNeedsDisplay(true));
                }
                drop(capsule);
                std::thread::sleep(Duration::from_millis(next.unwrap_or(CALM_MS) as u64));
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

    /// The same, unless it has been asked for and has not begun: when it does, it finds the newest. The main thread can be busy for
    /// minutes, with a dialog, and all that would be left for it to do afterwards.
    fn once(self: &Arc<Self>, asked: fn(&Shared) -> &AtomicBool, work: fn(&Ui, &Shared, MainThreadMarker)) {
        if !asked(&self.shared).swap(true, Ordering::SeqCst) {
            self.on_main(move |ui, shared, mtm| {
                asked(shared).store(false, Ordering::SeqCst);
                work(ui, shared, mtm);
            });
        }
    }

    fn place(self: &Arc<Self>) {
        self.once(|shared| &shared.to_place, Ui::place);
    }

    pub fn show(self: &Arc<Self>, view: View) {
        let done = view.tone == Tone::Success;
        let generation = {
            let mut said = self.shared.said();
            if !said.say(|v| *v = view, now_ms()) {
                return;
            }
            self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1
        };
        self.update_motion();
        self.place();
        if done {
            let weak = Arc::downgrade(self);
            let _ = std::thread::Builder::new().name("capsule-done".into()).spawn(move || {
                std::thread::sleep(Duration::from_millis(DONE_MS as u64));
                let Some(capsule) = weak.upgrade() else { return };
                {
                    let mut said = capsule.shared.said();
                    if capsule.shared.generation.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    said.say(View::back_to_ready, now_ms());
                }
                capsule.place();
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
        self.place();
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
