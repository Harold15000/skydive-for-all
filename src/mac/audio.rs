//! The Mac microphone: an audio queue (AudioQueue) on the default input, with the system converting to 24 kHz mono
//! PCM16, which is what transcription expects. OVC uses AVAudioEngine and converts itself; here the queue does it.
//! Every time listening starts, a new queue opens, so AirPods connected between two phrases are already the input for
//! the next one. Without Microphone permission, macOS delivers exact silence.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use objc2_audio_toolbox::{
    AudioQueueAllocateBuffer, AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer, AudioQueueNewInput,
    AudioQueueRef, AudioQueueStart, AudioQueueStop,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, AudioStreamPacketDescription, AudioTimeStamp, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
};

use super::Sendable;
use crate::openai::voice::AudioSource;

const RATE: f64 = 24_000.0;
/// Three 50 ms buffers: voice level moves in time and nothing is lost if one is slow.
const BUFFERS: usize = 3;
const BUFFER_BYTES: u32 = (RATE as u32 / 20) * 2;

type Sink = Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>;

/// What the queue function sees. Lives until the queue is disposed.
struct State {
    sink: Sink,
    stopped: AtomicBool,
}

struct Queue {
    queue: Sendable<AudioQueueRef>,
    state: *mut State,
}

// SAFETY: the queue and its state are only touched when stopping it, from one thread at a time (see `close`).
unsafe impl Send for Queue {}

unsafe extern "C-unwind" fn delivered(
    user: *mut c_void,
    queue: AudioQueueRef,
    buffer: AudioQueueBufferRef,
    _start: NonNull<AudioTimeStamp>,
    _packets: u32,
    _descriptions: *const AudioStreamPacketDescription,
) {
    // SAFETY: `user` is this queue's state, which lives until after `AudioQueueDispose`.
    let state = unsafe { &*(user as *const State) };
    if state.stopped.load(Ordering::SeqCst) || buffer.is_null() {
        return;
    }
    // SAFETY: the buffer belongs to the queue and is ours until we put it back.
    let bytes = unsafe {
        let b = &*buffer;
        std::slice::from_raw_parts(b.mAudioData.as_ptr() as *const u8, b.mAudioDataByteSize as usize).to_vec()
    };
    if !bytes.is_empty() {
        (state.sink)(Some(bytes));
    }
    if !state.stopped.load(Ordering::SeqCst) {
        // SAFETY: returns the buffer to its queue, which is still alive.
        unsafe {
            AudioQueueEnqueueBuffer(queue, buffer, 0, std::ptr::null());
        }
    }
}

fn format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 2,
        mFramesPerPacket: 1,
        mBytesPerFrame: 2,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 16,
        mReserved: 0,
    }
}

fn open(sink: Sink) -> Result<Queue, String> {
    let state = Box::into_raw(Box::new(State { sink, stopped: AtomicBool::new(false) }));
    let mut format = format();
    let mut queue: AudioQueueRef = std::ptr::null_mut();
    // SAFETY: the format and output live during the call; without an event loop, the queue calls from its thread.
    let status = unsafe {
        AudioQueueNewInput(
            NonNull::from(&mut format),
            Some(delivered),
            state.cast(),
            None,
            None,
            0,
            NonNull::from(&mut queue),
        )
    };
    if status != 0 || queue.is_null() {
        // SAFETY: no one else has the state: the queue was not created.
        drop(unsafe { Box::from_raw(state) });
        return Err(format!("microphone: the queue did not open ({status})"));
    }
    let opened = Queue { queue: Sendable(queue), state };
    for _ in 0..BUFFERS {
        let mut buffer: AudioQueueBufferRef = std::ptr::null_mut();
        // SAFETY: buffers of the newly created queue.
        let status = unsafe {
            let s = AudioQueueAllocateBuffer(queue, BUFFER_BYTES, NonNull::from(&mut buffer));
            if s == 0 { AudioQueueEnqueueBuffer(queue, buffer, 0, std::ptr::null()) } else { s }
        };
        if status != 0 {
            drop(opened);
            return Err(format!("microphone: no buffers ({status})"));
        }
    }
    // SAFETY: starts now, no start time.
    let status = unsafe { AudioQueueStart(queue, std::ptr::null()) };
    if status != 0 {
        drop(opened);
        return Err(format!("microphone: it did not start ({status})"));
    }
    Ok(opened)
}

/// On drop, the queue stops and disposes, then its state is released: its function can no longer be called.
impl Drop for Queue {
    fn drop(&mut self) {
        // SAFETY: the state lives until the end of this function.
        unsafe { &*self.state }.stopped.store(true, Ordering::SeqCst);
        // SAFETY: the queue is ours; immediate `Dispose` waits for an in-progress delivery to finish.
        unsafe {
            AudioQueueStop(self.queue.0, true);
            AudioQueueDispose(self.queue.0, true);
            drop(Box::from_raw(self.state));
        }
    }
}

#[derive(Default)]
pub struct MacMic {
    running: Mutex<Option<Queue>>,
}

impl AudioSource for MacMic {
    fn start(&self, sink: Sink) -> Result<(), String> {
        self.stop();
        let queue = open(sink)?;
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(queue);
        Ok(())
    }

    /// No wait: anything that arrives after this is not delivered, and the queue is closed on another thread (or
    /// here, if that thread does not start: when the lock is released without running, the queue is released).
    fn stop(&self) {
        let Some(queue) = self.running.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        // SAFETY: the state lives until the queue is released.
        unsafe { &*queue.state }.stopped.store(true, Ordering::SeqCst);
        let _ = std::thread::Builder::new().name("microphone-close".into()).spawn(move || drop(queue));
    }
}
