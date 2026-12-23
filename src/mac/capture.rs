//! The screen on Mac, using ScreenCaptureKit. Port of `LiveScreen` from OVC (MIT, commit f343f64):
//! - the main display, at most 30 frames per second, at its own drawing resolution;
//! - without the pointer (otherwise every movement would be a changed screen) and without the app's windows;
//! - an «idle» frame means nothing changed: no new frame is produced, only the time until the next check is noted.
//!
//! Like the Windows capture, it runs only while someone uses it: requesting the screen starts it, and it stops on its
//! own after a while (on Mac, the recording indicator is visible while it runs).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CFArray;
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCFrameStatus, SCRunningApplication, SCShareableContent, SCStream,
    SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType, SCWindow,
};

use super::Sendable;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Rect;
use crate::core::motion::Motion;
use crate::core::screen::{Bgra, Frame, FrameSource};

/// As in OVC.
const FPS: i32 = 30;
/// If no one requests the screen within this time, the capture stops.
const IDLE_STOP_MS: f64 = 20_000.0;
/// How long the first frame may take to arrive (OVC: 3 s).
const FIRST_FRAME_MS: f64 = 3000.0;

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Arc<Frame>>>,
    /// What moves only in the capture (a video): the guards do not count it as a change.
    motion: Arc<Motion>,
    checked_at: AtomicU64,
    /// The main display, in points (event coordinates).
    display: Mutex<Rect>,
    error: Mutex<Option<String>>,
    /// How long someone wants the screen (ms).
    wanted_until: AtomicU64,
    /// The running capture failed: a new one must be started.
    failed: AtomicBool,
}

impl Shared {
    fn keep(&self, now: f64) {
        let until = now + IDLE_STOP_MS;
        let old = f64::from_bits(self.wanted_until.load(Ordering::SeqCst));
        if until > old {
            self.wanted_until.store(until.to_bits(), Ordering::SeqCst);
        }
    }

    fn wanted(&self, now: f64) -> bool {
        now <= f64::from_bits(self.wanted_until.load(Ordering::SeqCst))
    }

    fn confirm(&self) {
        if self.latest.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            self.checked_at.store(now_ms().to_bits(), Ordering::SeqCst);
        }
    }

    fn set_error(&self, e: String) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
    }
}

define_class!(
    // SAFETY: NSObject requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSObject))]
    #[name = "SkydiveForAllScreenOutput"]
    #[ivars = Arc<Shared>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen {
                take(self.ivars(), sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let shared = self.ivars();
            shared.set_error(error.localizedDescription().to_string());
            shared.failed.store(true, Ordering::SeqCst);
        }
    }
);

impl Output {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: NSObject init, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// The state of a frame: «complete» brings new image data; «idle» means nothing changed.
fn frame_status(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    // SAFETY: reading the attachments of a live buffer; not creating them.
    let attachments = unsafe { sample.sample_attachments_array(false) }?;
    // SAFETY: CFArray and NSArray are the same object (zero-cost bridge); the array lives as long as `attachments`.
    let array: &NSArray<AnyObject> = unsafe { &*(&*attachments as *const CFArray).cast::<NSArray<AnyObject>>() };
    let first = array.firstObject()?;
    let info = first.downcast::<NSDictionary<AnyObject, AnyObject>>().ok()?;
    // SAFETY: the key is a system constant.
    let key: &AnyObject = unsafe { SCStreamFrameInfoStatus };
    let status = info.objectForKey(key)?.downcast::<NSNumber>().ok()?;
    Some(SCFrameStatus(status.integerValue()))
}

/// Copies the BGRA pixels of a frame.
fn copy_bgra(buffer: &CVPixelBuffer) -> Option<Bgra> {
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: it is locked for reading and unlocked below, no matter what happens.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, read_only) } != 0 {
        return None;
    }
    let (width, height) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
    let out = (!base.is_null() && width > 0 && height > 0 && stride >= width * 4).then(|| {
        let mut data = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            // SAFETY: row `row` is within the locked buffer: `stride` bytes per row, `height` rows.
            let line = unsafe { std::slice::from_raw_parts(base.add(row * stride), width * 4) };
            data.extend_from_slice(line);
        }
        Bgra { width: width as u32, height: height as u32, data }
    });
    // SAFETY: same buffer and same flags as when locking.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, read_only) };
    out
}

fn take(shared: &Shared, sample: &CMSampleBuffer) {
    let Some(status) = frame_status(sample) else { return };
    if status == SCFrameStatus::Idle {
        shared.confirm();
        return;
    }
    if status != SCFrameStatus::Complete {
        return;
    }
    // SAFETY: reading the image from a live buffer.
    let Some(image) = (unsafe { sample.image_buffer() }) else { return };
    let captured = now_ms();
    let Some(bgra) = copy_bgra(&image) else { return };
    let display = *shared.display.lock().unwrap_or_else(|e| e.into_inner());
    let frame = Arc::new(Frame::from_capture(bgra, display, captured));
    shared.motion.observe(&frame);
    *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
    shared.checked_at.store(captured.to_bits(), Ordering::SeqCst);
}

/// The capture in progress and what sustains it.
struct Running {
    stream: Retained<SCStream>,
    _output: Retained<Output>,
}

fn shareable_content() -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel::<Result<Sendable<Retained<SCShareableContent>>, String>>();
    let tx = Mutex::new(Some(tx));
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: if not null, it is a live object retained to pass to the other thread.
        let result = match unsafe { Retained::retain(content) } {
            Some(c) => Ok(Sendable(c)),
            None => Err(unsafe { error.as_ref() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "no Screen Recording permission".into())),
        };
        if let Some(tx) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(result);
        }
    });
    // SAFETY: the block lives until the system releases it.
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, false, &handler) };
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(r) => r.map(|s| s.0),
        Err(_) => Err("ScreenCaptureKit did not answer".into()),
    }
}

/// How long to look for the app itself in the list of the system.
const OWN_APP_MS: f64 = 1_500.0;

/// What can be captured, and this app in it, to leave its windows out: the capsule and the marks. The list only has the
/// apps with some window, and a window that has just been opened takes a moment to be in it. Without this wait, a capture
/// that starts together with the app would show the model what the app itself draws.
fn content_with_own_app() -> Result<(Retained<SCShareableContent>, Vec<Retained<SCRunningApplication>>), String> {
    let own_pid = std::process::id() as i32;
    let until = now_ms() + OWN_APP_MS;
    loop {
        let content = shareable_content()?;
        // SAFETY: reads from the list of apps provided by the system.
        let own: Vec<_> = unsafe { content.applications() }.iter().filter(|a| unsafe { a.processID() } == own_pid).collect();
        if !own.is_empty() || now_ms() > until {
            return Ok((content, own));
        }
        sleep_ms(50.0);
    }
}

fn start_stream(shared: &Arc<Shared>) -> Result<Running, String> {
    let (content, own) = content_with_own_app()?;
    let main = CGMainDisplayID();
    // SAFETY: reads from the list of screens and apps provided by the system.
    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .find(|d| unsafe { d.displayID() } == main)
        .ok_or_else(|| "the main display was not found".to_string())?;
    let bounds = CGDisplayBounds(main);
    *shared.display.lock().unwrap_or_else(|e| e.into_inner()) =
        Rect::new(bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height);
    let own = NSArray::from_retained_slice(&own);
    let none: Retained<NSArray<SCWindow>> = NSArray::new();
    // SAFETY: a new filter with live objects.
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &own,
            &none,
        )
    };
    // The pixels of the screen's own drawing: points per scale (also in scaled modes, as in OVC).
    let scale = f64::from(unsafe { filter.pointPixelScale() }).max(1.0);
    let config = unsafe { SCStreamConfiguration::new() };
    // SAFETY: configuration values, before starting.
    unsafe {
        config.setWidth((bounds.size.width * scale).round() as usize);
        config.setHeight((bounds.size.height * scale).round() as usize);
        config.setCaptureResolution(SCCaptureResolutionType::Best);
        config.setMinimumFrameInterval(CMTime::new(1, FPS));
        config.setPixelFormat(kCVPixelFormatType_32BGRA);
        config.setShowsCursor(false);
        config.setQueueDepth(5);
    }
    let output = Output::new(shared.clone());
    let delegate: &ProtocolObject<dyn SCStreamDelegate> = ProtocolObject::from_ref(&*output);
    let sink: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*output);
    // SAFETY: a new stream with live filter, configuration, and delegate (the delegate is stored in `Running`).
    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(delegate))
    };
    let queue = DispatchQueue::new("skydive-for-all.screen", None);
    // SAFETY: the output lives in `Running` as long as the stream.
    unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(sink, SCStreamOutputType::Screen, Some(&queue)) }
        .map_err(|e| e.localizedDescription().to_string())?;
    let (tx, rx) = mpsc::channel::<Option<String>>();
    let tx = Mutex::new(Some(tx));
    let started = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: if not null, it is a live error during the call.
        let e = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
        if let Some(tx) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(e);
        }
    });
    // SAFETY: the block lives until the system releases it.
    unsafe { stream.startCaptureWithCompletionHandler(Some(&started)) };
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(None) => {}
        Ok(Some(e)) => return Err(e),
        Err(_) => return Err("the capture did not start".into()),
    }
    // Until the first frame, as in OVC.
    let deadline = now_ms() + FIRST_FRAME_MS;
    while shared.latest.lock().unwrap_or_else(|e| e.into_inner()).is_none() && now_ms() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let running = Running { stream, _output: output };
    if shared.latest.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        stop_stream(running);
        return Err("the capture gives no image".into());
    }
    Ok(running)
}

fn stop_stream(running: Running) {
    // SAFETY: stopping a live stream; no response block.
    unsafe { running.stream.stopCaptureWithCompletionHandler(None) };
}

pub struct MacFrames {
    shared: Arc<Shared>,
}

impl MacFrames {
    pub fn start() -> Result<Arc<MacFrames>, String> {
        let shared = Arc::new(Shared::default());
        let main = CGMainDisplayID();
        let b = CGDisplayBounds(main);
        *shared.display.lock().unwrap_or_else(|e| e.into_inner()) =
            Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height);
        let s = shared.clone();
        std::thread::Builder::new()
            .name("screen".into())
            .spawn(move || run(s))
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(MacFrames { shared }))
    }

    /// The main screen, in points.
    pub fn display(&self) -> Rect {
        *self.shared.display.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl FrameSource for MacFrames {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.shared.keep(now_ms());
        self.shared.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn checked_at(&self) -> f64 {
        self.shared.keep(now_ms());
        f64::from_bits(self.shared.checked_at.load(Ordering::SeqCst))
    }

    fn wake(&self) {
        self.shared.keep(now_ms());
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        Some(self.shared.motion.clone())
    }
}

/// Starts the capture when someone wants it, stops it when they stop wanting it, and starts another if it fails.
fn run(shared: Arc<Shared>) {
    let mut running: Option<Running> = None;
    let mut retry_at = 0.0;
    loop {
        let now = now_ms();
        let failed = shared.failed.swap(false, Ordering::SeqCst);
        if failed || (running.is_some() && !shared.wanted(now)) {
            if let Some(r) = running.take() {
                stop_stream(r);
            }
            // The previous one is no longer the screen.
            *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
            shared.checked_at.store(0f64.to_bits(), Ordering::SeqCst);
        }
        if running.is_none() && shared.wanted(now) && now >= retry_at {
            match start_stream(&shared) {
                Ok(r) => {
                    *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    shared.motion.awake(now_ms());
                    running = Some(r);
                }
                Err(e) => {
                    shared.set_error(e);
                    retry_at = now + 2000.0;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
