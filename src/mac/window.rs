//! The window of the settings on a Mac: another process of this same program, with a window and the web view that comes with
//! macOS. The app does not load WebKit: with the settings closed, it costs what it did. If that window does not come, the
//! browser of the user.

use std::cell::OnceCell;
use std::io::{BufRead, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dispatch2::DispatchQueue;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType, NSMenu, NSMenuItem, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSError, NSNotification, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLErrorCancelled, NSURLRequest};

use crate::locale::ui;
use crate::panel::window::{SIZE, Way};

/// What this program is started with to be only that window.
pub const COMMAND: &str = "settings-window";

const WEBKIT: &std::ffi::CStr = c"/System/Library/Frameworks/WebKit.framework/WebKit";

// The app.

/// The process with the window, while there is one.
#[derive(Default)]
pub struct Helper {
    /// Where it reads the addresses. When the app ends, it closes, and the window with it.
    pipe: Mutex<Option<ChildStdin>>,
    alive: Arc<AtomicBool>,
}

impl Helper {
    /// The one that is open goes to the new address and comes to the front; if there is none, it starts.
    fn open(&self, address: &str) -> Result<(), String> {
        let mut pipe = self.pipe.lock().unwrap_or_else(|e| e.into_inner());
        if self.alive.load(Ordering::SeqCst) && pipe.as_mut().is_some_and(|p| writeln!(p, "{address}").is_ok()) {
            return Ok(());
        }
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        // By the pipe and not among the arguments, which any program can read.
        let mut child = Command::new(program)
            .arg(COMMAND)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut input = child.stdin.take().ok_or("no pipe")?;
        writeln!(input, "{address}").map_err(|e| e.to_string())?;
        *pipe = Some(input);
        self.alive.store(true, Ordering::SeqCst);
        let alive = self.alive.clone();
        let waits = move || {
            let _ = child.wait();
            alive.store(false, Ordering::SeqCst);
        };
        std::thread::Builder::new().name("settings-window".into()).spawn(waits).map(drop).map_err(|e| e.to_string())
    }
}

pub fn ways(helper: &Arc<Helper>) -> Vec<Way> {
    let own = |name: &str, only_new: bool| {
        let (opens, asks) = (helper.clone(), helper.clone());
        let mut way = Way::new(name, move |address| {
            if only_new && opens.alive.load(Ordering::SeqCst) { Err("the one that is open does not answer".into()) } else { opens.open(address) }
        });
        way.gone = Some(Box::new(move || !asks.alive.load(Ordering::SeqCst)));
        way
    };
    let browser = Way::new("default browser", |address| {
        let url = NSURL::URLWithString(&NSString::from_str(address)).ok_or("a wrong address")?;
        if NSWorkspace::sharedWorkspace().openURL(&url) { Ok(()) } else { Err("nothing opens it".into()) }
    });
    // The one that was open can be closing just when it is asked: then, another one.
    vec![own("own window", false), own("own window, again", true), browser]
}

// The window.

define_class!(
    // SAFETY: NSObject requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SkydiveForAllSettings"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// With its icon in the Dock and its menu bar, while it is open. Not before this moment: since macOS 10.15, the menus
        /// of whoever asks for them earlier do not answer until another app has been in front.
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _notification: &NSNotification) {
            NSApplication::sharedApplication(self.mtm()).setActivationPolicy(NSApplicationActivationPolicy::Regular);
            with_shown(Shown::front);
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn last_window_closed(&self, _app: &NSApplication) -> bool {
            true
        }

        /// Opening the app in the Finder, or its icon in the Dock.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _visible: bool) -> bool {
            with_shown(Shown::front);
            false
        }
    }

    // What WebKit asks of its delegates.
    impl Delegate {
        /// The page closed itself: the app is closed, or the settings are in another window.
        #[unsafe(method(webViewDidClose:))]
        fn page_closed(&self, _view: &AnyObject) {
            with_shown(|shown| shown.window.close());
        }

        /// Until there is something to see, the window is empty: without this it would be white in the dark theme too.
        #[unsafe(method(webView:didFinishNavigation:))]
        fn loaded(&self, _view: &AnyObject, _navigation: Option<&AnyObject>) {
            with_shown(|shown| shown.view.setHidden(false));
        }

        /// It cannot show the page: the app sees it end and opens the browser.
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, _view: &AnyObject, _navigation: Option<&AnyObject>, error: &NSError) {
            // One that another replaces is no failure.
            if error.code() != NSURLErrorCancelled {
                std::process::exit(1);
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn ended(&self, _view: &AnyObject) {
            std::process::exit(1);
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject init, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// What lives on the main thread while the window is open.
struct Shown {
    window: Retained<NSWindow>,
    /// The `WKWebView`.
    view: Retained<NSView>,
    /// AppKit and WebKit do not retain it.
    _delegate: Retained<Delegate>,
}

thread_local! {
    static SHOWN: OnceCell<Shown> = const { OnceCell::new() };
}

fn with_shown(f: impl FnOnce(&Shown)) {
    SHOWN.with(|shown| {
        if let Some(shown) = shown.get() {
            f(shown);
        }
    });
}

impl Shown {
    fn front(&self) {
        self.window.makeKeyAndOrderFront(None);
        // The one in front is another app, and macOS may not give way: at least the window is seen.
        self.window.orderFrontRegardless();
        // The one that is not deprecated asks the app in front to give way, and it knows nothing of this.
        #[allow(deprecated)]
        NSApplication::sharedApplication(self.window.mtm()).activateIgnoringOtherApps(true);
    }

    fn load(&self, address: &str) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) else { return };
        let request = NSURLRequest::requestWithURL(&url);
        // SAFETY: `loadRequest:` of WKWebView, which this view is.
        let _: Option<Retained<AnyObject>> = unsafe { msg_send![&self.view, loadRequest: &*request] };
    }
}

fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| format!("{} does not exist", name.to_string_lossy()))
}

/// A web view that keeps nothing on the disk.
fn web_view(frame: NSRect, delegate: &Delegate) -> Result<Retained<NSView>, String> {
    // SAFETY: a system library, which stays loaded until the process ends.
    if unsafe { libc::dlopen(WEBKIT.as_ptr(), libc::RTLD_NOW) }.is_null() {
        return Err("WebKit cannot be loaded".into());
    }
    let (setup, store, view) = (class(c"WKWebViewConfiguration")?, class(c"WKWebsiteDataStore")?, class(c"WKWebView")?);
    // SAFETY: the public methods of WebKit, with their types; everything happens on the main thread.
    unsafe {
        let setup: Retained<AnyObject> = msg_send![setup, new];
        let store: Retained<AnyObject> = msg_send![store, nonPersistentDataStore];
        let _: () = msg_send![&setup, setWebsiteDataStore: &*store];
        // The tabulator reaches the buttons too, and not only where something is written. macOS 10.12.4 and later.
        let choices: Retained<AnyObject> = msg_send![&setup, preferences];
        let reach_all = sel!(setTabFocusesLinks:);
        let knows: bool = msg_send![&choices, respondsToSelector: reach_all];
        if knows {
            let _: () = msg_send![&choices, setTabFocusesLinks: true];
        }
        let view: Allocated<AnyObject> = msg_send![view, alloc];
        let view: Retained<AnyObject> = msg_send![view, initWithFrame: frame, configuration: &*setup];
        // It keeps neither of them alive: `Shown` does.
        let _: () = msg_send![&view, setUIDelegate: delegate];
        let _: () = msg_send![&view, setNavigationDelegate: delegate];
        view.downcast::<NSView>().map_err(|_| "WKWebView is not a view".into())
    }
}

/// The menu bar while the settings are in front. Without «Edit», the shortcuts to copy and paste would do nothing.
fn menus(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let texts = ui().window_menu();
    let menu = |title: &str| NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    let bar = menu("");
    let add = |title: &str, items: &[(&str, objc2::runtime::Sel, &str)]| {
        let list = menu(title);
        for (label, action, key) in items {
            // SAFETY: standard actions, which whoever has the focus answers.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(label),
                    Some(*action),
                    &NSString::from_str(key),
                )
            };
            list.addItem(&item);
        }
        let entry = NSMenuItem::new(mtm);
        entry.setSubmenu(Some(&list));
        bar.addItem(&entry);
    };
    add(
        crate::brand::NAME,
        &[
            (texts.hide, sel!(hide:), "h"),
            (texts.minimize, sel!(performMiniaturize:), "m"),
            (texts.close, sel!(performClose:), "w"),
            // Only this window: the app goes on. To quit it, its capsule.
            (texts.quit, sel!(terminate:), "q"),
        ],
    );
    add(
        texts.edit,
        &[
            (texts.undo, sel!(undo:), "z"),
            (texts.cut, sel!(cut:), "x"),
            (texts.copy, sel!(copy:), "c"),
            (texts.paste, sel!(paste:), "v"),
            (texts.select_all, sel!(selectAll:), "a"),
        ],
    );
    bar
}

/// Only the settings of the app, which are on this computer.
fn is_ours(address: &str) -> bool {
    address.starts_with("http://127.0.0.1:") || address.starts_with("http://127.0.0.1/")
}

/// The whole process: the addresses arrive in lines, and it ends with its window or with the app.
pub fn main() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the window has to start on the main thread")?;
    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    let first = lines.next().filter(|a| is_ours(a)).ok_or("this only opens the settings, and the app does it")?;
    drop(lines);

    let app = NSApplication::sharedApplication(mtm);
    app.setMainMenu(Some(&menus(mtm)));
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(f64::from(SIZE.0), f64::from(SIZE.1)));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    // SAFETY: a normal window, with the size of above.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false)
    };
    // SAFETY: `Shown` keeps it while the process lives; closing it does not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&format!("{} · {}", crate::brand::NAME, ui().panel("settings"))));
    window.setContentMinSize(NSSize::new(360.0, 420.0));
    // Opened again, it comes to where the user is, and does not take them to where it was.
    window.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace);
    let view = web_view(frame, &delegate)?;
    view.setHidden(true);
    window.setContentView(Some(&view));
    window.center();
    let shown = Shown { window, view, _delegate: delegate };
    shown.load(&first);
    SHOWN.with(|slot| slot.set(shown).map_err(|_| "two windows"))?;

    let reads = || {
        for address in std::io::stdin().lock().lines().map_while(Result::ok).filter(|a| is_ours(a)) {
            DispatchQueue::main().exec_async(move || {
                with_shown(|shown| {
                    shown.load(&address);
                    shown.front();
                });
            });
        }
        // The app has ended.
        std::process::exit(0);
    };
    std::thread::Builder::new().name("addresses".into()).spawn(reads).map_err(|e| e.to_string())?;
    app.run();
    Ok(())
}
