//! The screen on Mac, using ScreenCaptureKit. Port of `LiveScreen` from OVC (MIT, commit f343f64):
//! - each display, at most 30 frames per second, at its own drawing resolution;
//! - without the pointer (otherwise every movement would be a changed screen) and without the app's windows;
//! - an «idle» frame means nothing changed: no new frame is produced, only the time until the next check is noted;
//! - a «complete» one may also be like the last one: Apple does not say that it is not when it is a window that is left out that
//!   changes, as each time that a mark moves. They are compared (`glance`): some rows of them, while nobody looks;
//! - an image is of when the system showed it, and not of when it is read: it may have waited behind another one;
//! - it may stop saying anything, not even that nothing has changed. While somebody waits to know how the screen is, an image is
//!   asked for apart then (`stream`).
//!
//! Like the Windows capture, it runs only while someone uses it: requesting the screen starts it, and it stops on its
//! own after a while (on Mac, the recording indicator is visible while it runs).

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFArray, CFRetained};
use objc2_core_graphics::CGDirectDisplayID;
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCFrameStatus, SCRunningApplication, SCScreenshotManager, SCShareableContent,
    SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfo, SCStreamFrameInfoDisplayTime,
    SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType, SCWindow,
};

use super::Sendable;
use super::monitors::Monitors;
use crate::core::capture::{Capture, Shared, Trouble};
use crate::core::captures::{Captures, Displays};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::glance::{Arrived, Glance, are_same_rows, copy_rows, renew_some_rows};
use crate::core::screen::{Bgra, FrameSource};
use crate::core::screens::Monitor;
use crate::core::stream::{Stream, composed_at};

/// As in OVC.
const FPS: i32 = 30;
/// If no one requests the screen within this time, the capture stops.
const IDLE_STOP_MS: f64 = 20_000.0;
/// How long the first frame may take to arrive (OVC: 3 s).
const FIRST_FRAME_MS: f64 = 3000.0;
/// After a start that failed, the next one.
const RETRY_MS: f64 = 2000.0;

/// Where the frames of a stream go.
struct Sink {
    shared: Arc<Shared>,
    /// It has stopped, by itself or because nobody needs it any more: what still arrives does not count.
    is_over: AtomicBool,
    known: Mutex<Known>,
}

/// What is known of the images of a stream.
#[derive(Default)]
struct Known {
    glance: Glance,
    /// The last one and when it was on the screen, while only some of its rows have been compared.
    doubt: Option<(CFRetained<CVPixelBuffer>, f64)>,
    stream: Stream,
}

define_class!(
    // SAFETY: NSObject requires nothing on inheritance; no custom Drop.
    #[unsafe(super(NSObject))]
    #[name = "SkydiveForAllScreenOutput"]
    #[ivars = Sink]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            let sink = self.ivars();
            if kind == SCStreamOutputType::Screen && !sink.is_over.load(Ordering::SeqCst) {
                take(sink, sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let sink = self.ivars();
            if !sink.is_over.swap(true, Ordering::SeqCst) {
                sink.shared.set_error(Some(error.localizedDescription().to_string()));
            }
        }
    }
);

impl Output {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Sink { shared, is_over: AtomicBool::new(false), known: Mutex::default() });
        // SAFETY: NSObject init, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// A number that comes with a frame.
fn frame_info(sample: &CMSampleBuffer, key: &SCStreamFrameInfo) -> Option<Retained<NSNumber>> {
    // SAFETY: reading the attachments of a live buffer; not creating them.
    let attachments = unsafe { sample.sample_attachments_array(false) }?;
    // SAFETY: CFArray and NSArray are the same object (zero-cost bridge); the array lives as long as `attachments`.
    let array: &NSArray<AnyObject> = unsafe { &*(&*attachments as *const CFArray).cast::<NSArray<AnyObject>>() };
    let first = array.firstObject()?;
    let info = first.downcast::<NSDictionary<AnyObject, AnyObject>>().ok()?;
    info.objectForKey(key)?.downcast().ok()
}

/// The state of a frame: «complete» brings new image data; «idle» means nothing changed.
fn frame_status(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    // SAFETY: the key is a system constant.
    frame_info(sample, unsafe { SCStreamFrameInfoStatus }).map(|status| SCFrameStatus(status.integerValue()))
}

/// How long ago the system showed a frame, in milliseconds.
fn frame_age(sample: &CMSampleBuffer) -> Option<f64> {
    // SAFETY: the key is a system constant.
    let shown = frame_info(sample, unsafe { SCStreamFrameInfoDisplayTime })?.unsignedLongLongValue();
    // SAFETY: they read the clock of the system and turn its units into seconds.
    let since = unsafe { CMClock::host_time_clock().time().seconds() - CMClock::make_host_time_from_system_units(shown).seconds() };
    Some(since * 1000.0)
}

/// The BGRA pixels of a frame, while it is locked for reading.
struct Locked<'a> {
    width: usize,
    height: usize,
    /// Bytes from one row to the next.
    stride: usize,
    bytes: &'a [u8],
    /// Nobody is looking at the screen, and the app draws something that moves: some rows are enough for now.
    is_glanced: bool,
}

impl Arrived for Locked<'_> {
    fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    fn small(&mut self, last: &mut Vec<u8>) -> Option<bool> {
        self.is_glanced.then(|| renew_some_rows(last, self.width * 4, self.stride, self.bytes, self.height))
    }

    fn is(&mut self, other: &Bgra) -> bool {
        self.size() == (other.width, other.height) && are_same_rows(&other.data, self.width * 4, self.stride, self.bytes)
    }

    fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String> {
        let data = copy_rows(memory, self.width * 4, self.stride, self.bytes, self.height);
        Ok(Bgra::new(self.width as u32, self.height as u32, data))
    }
}

/// What `read` makes of the pixels of a frame. None if they are not there.
fn locked<R>(buffer: &CVPixelBuffer, is_glanced: bool, read: impl FnOnce(&mut Locked) -> R) -> Option<R> {
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: it is locked for reading and unlocked below, no matter what happens.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, read_only) } != 0 {
        return None;
    }
    let (width, height) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
    let out = (!base.is_null() && width > 0 && height > 0 && stride >= width * 4).then(|| {
        // SAFETY: the locked buffer has `height` rows of `stride` bytes; of the last one, only its pixels are taken.
        let bytes = unsafe { std::slice::from_raw_parts(base, stride * (height - 1) + width * 4) };
        read(&mut Locked { width, height, stride, bytes, is_glanced })
    });
    // SAFETY: same buffer and same flags as when locking.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, read_only) };
    out
}

fn take(sink: &Sink, sample: &CMSampleBuffer) {
    let shared = &sink.shared;
    let Some(status) = frame_status(sample) else { return };
    let (now, is_new) = (now_ms(), status == SCFrameStatus::Complete);
    // Only when it says that nothing has changed is it talking of now.
    let at = if is_new { composed_at(frame_age(sample), now) } else { now };
    let mut known = sink.known.lock().unwrap_or_else(|e| e.into_inner());
    let Known { glance, doubt, stream } = &mut *known;
    if is_new {
        // SAFETY: reading the image from a live buffer.
        let Some(image) = (unsafe { sample.image_buffer() }) else { return stream.compared(false) };
        if !stream.sends(at) {
            // One that came apart is later. If they are alike, that nothing changes from now on is also said of that one.
            return stream.compared(locked(&image, false, |image| glance.is_last(image)) == Some(true));
        }
        *doubt = Some((image, at));
    } else if status != SCFrameStatus::Idle || !stream.vouches() {
        return;
    }
    let captured = doubt.as_ref().map_or(at, |(_, composed)| *composed);
    let seen = match doubt {
        Some((image, _)) if is_new => locked(image, shared.is_only_glanced(), |image| glance.look(image, now)),
        // Nothing else comes for now: what is left to compare of the last one, now.
        Some((image, _)) => locked(image, false, |image| glance.finish(image)),
        None => Some(Ok(None)),
    };
    let is_sure = !glance.is_unsure();
    if is_sure {
        *doubt = None;
    }
    match seen {
        Some(Ok(Some(image))) => shared.show(image, captured, at),
        // Like the last one, which is there. While only some rows say it, whoever looks at the screen waits for the next one.
        Some(Ok(None)) if is_sure && shared.has_image() => shared.checked(at),
        Some(Ok(None)) => {}
        // It cannot be read: the last one there is is of before.
        Some(Err(_)) | None => return stream.compared(false),
    }
    stream.heard(now_ms());
}

/// The image asked for apart at `asked` has come. None: the system does not give it. The screen is like it at that time or later.
fn take_apart(Sendable((output, sample)): Sendable<(Retained<Output>, Option<CFRetained<CMSampleBuffer>>)>, asked: f64) {
    let Sink { shared, is_over, known } = output.ivars();
    if is_over.load(Ordering::SeqCst) {
        return;
    }
    let mut known = known.lock().unwrap_or_else(|e| e.into_inner());
    let Known { glance, doubt, stream } = &mut *known;
    // SAFETY: reading the image from a live buffer.
    let image = sample.and_then(|sample| unsafe { sample.image_buffer() });
    let seen = image.as_ref().filter(|_| stream.is_news(asked)).and_then(|image| locked(image, false, |image| glance.look(image, asked)));
    if let Some(Ok(new)) = seen {
        // What was left to compare of the last one of the stream does not matter any more, and nobody knows if it is like this one.
        stream.is_known_apart(asked, doubt.take().is_some() || new.is_some());
        match new {
            Some(image) => shared.show(image, asked, asked),
            None if shared.has_image() => shared.checked(asked),
            None => {}
        }
    }
    stream.answered(asked, image.is_some(), now_ms());
}

/// The capture in progress and what sustains it.
struct Running {
    stream: Retained<SCStream>,
    output: Retained<Output>,
    /// Where the frames come, one at a time.
    queue: DispatchRetained<DispatchQueue>,
    filter: Retained<SCContentFilter>,
    config: Retained<SCStreamConfiguration>,
}

impl Running {
    /// The system stopped it.
    fn is_over(&self) -> bool {
        self.output.ivars().is_over.load(Ordering::SeqCst)
    }

    /// The stream says nothing, and somebody waits to know how the screen is: an image of now, with nothing of the app either.
    fn look_apart(&self) {
        let asked = now_ms();
        // If somebody has it, a frame is being read: something will be known at once.
        if !self.output.ivars().known.try_lock().is_ok_and(|mut known| known.stream.asks(asked)) {
            return;
        }
        let (output, queue) = (self.output.clone(), self.queue.clone());
        let came = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
            // SAFETY: if not null, it is a live object, retained to read it where the frames are.
            let sample = NonNull::new(sample).map(|sample| unsafe { CFRetained::retain(sample) });
            let sent = Sendable((output.clone(), sample));
            queue.exec_async(move || take_apart(sent, asked));
        });
        // SAFETY: live filter and configuration, those of the stream; the block lives until the system releases it.
        unsafe {
            SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(&self.filter, &self.config, Some(&came))
        };
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.output.ivars().is_over.store(true, Ordering::SeqCst);
        // SAFETY: stopping a live stream; no response block.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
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

fn start_stream(shared: &Arc<Shared>, number: CGDirectDisplayID) -> Result<Running, String> {
    let (content, own) = content_with_own_app()?;
    // SAFETY: reads from the list of screens and apps provided by the system.
    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .find(|d| unsafe { d.displayID() } == number)
        .ok_or_else(|| "the display was not found".to_string())?;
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
        config.setWidth((shared.monitor.rect.w * scale).round() as usize);
        config.setHeight((shared.monitor.rect.h * scale).round() as usize);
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
    let running = Running { stream, output, queue, filter, config };
    // Until the first frame, as in OVC.
    let deadline = now_ms() + FIRST_FRAME_MS;
    while !shared.has_image() {
        if now_ms() >= deadline {
            return Err("the capture gives no image".into());
        }
        sleep_ms(10.0);
    }
    Ok(running)
}

/// The displays of a Mac, each with its capture. The user is on the one with the pointer.
struct Desk {
    monitors: Arc<Monitors>,
    error: Trouble,
}

impl Displays for Desk {
    fn monitors(&self) -> Vec<Monitor> {
        self.monitors.now().into_iter().map(|(_, monitor)| monitor).collect()
    }

    fn user_on(&self) -> Option<String> {
        self.monitors.under_pointer().map(|monitor| monitor.id)
    }

    fn capture(&self, monitor: &Monitor) -> Arc<dyn FrameSource> {
        let monitors = self.monitors.clone();
        Arc::new(Capture::start(monitor.clone(), self.error.clone(), IDLE_STOP_MS, move |shared| run(shared, &monitors)))
    }

    fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub type MacFrames = Captures;

impl Captures {
    /// The displays, with their captures stopped until someone requests them.
    pub fn start() -> Result<Arc<Captures>, String> {
        Ok(Arc::new(Captures::new(Box::new(Desk { monitors: Arc::default(), error: Trouble::default() }))))
    }
}

/// Starts the capture when someone wants it, stops it when they stop wanting it, and starts another if it fails.
fn run(shared: &Arc<Shared>, monitors: &Monitors) {
    let mut retry_at = 0.0;
    while shared.rest() {
        let mut running: Option<Running> = None;
        while shared.is_wanted() {
            let now = now_ms();
            if running.as_ref().is_some_and(Running::is_over) {
                running = None;
                // The previous one is no longer the screen.
                shared.forget();
            }
            if running.is_none() && now >= retry_at {
                let number = monitors.number(&shared.monitor).ok_or_else(|| "the display is gone".to_string());
                match number.and_then(|number| start_stream(shared, number)) {
                    Ok(started) => {
                        shared.set_error(None);
                        shared.motion.awake(now_ms());
                        running = Some(started);
                    }
                    Err(e) => {
                        shared.set_error(Some(e));
                        retry_at = now + RETRY_MS;
                    }
                }
            }
            if let Some(running) = running.as_ref().filter(|_| shared.wants_news()) {
                running.look_apart();
            }
            sleep_ms(50.0);
        }
        drop(running);
        shared.forget();
    }
}
