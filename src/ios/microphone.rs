//! The microphone of the iPhone. It is the same audio queue as on a Mac, once iOS has given its sound to the app: that is asked for in
//! Swift, which is also who knows whether the person allows it.

use std::sync::Arc;

use super::Host;
use crate::openai::voice::AudioSource;
use queue::MacMic;

#[path = "../mac/audio.rs"]
mod queue;

/// A value that crosses threads even if its type does not say so. `queue` needs it, as on the Mac.
struct Sendable<T>(pub T);

// SAFETY: the queue of sound that is kept in it is only used from one thread at a time.
unsafe impl<T> Send for Sendable<T> {}

pub struct Microphone {
    host: Arc<dyn Host>,
    queue: MacMic,
}

impl Microphone {
    pub fn new(host: Arc<dyn Host>) -> Microphone {
        Microphone { host, queue: MacMic::default() }
    }
}

impl AudioSource for Microphone {
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        if !self.host.microphone(true) {
            return Err("iOS does not give the microphone to the app".into());
        }
        self.queue.start(sink).inspect_err(|_| {
            self.host.microphone(false);
        })
    }

    fn stop(&self) {
        self.queue.stop();
        self.host.microphone(false);
    }
}
