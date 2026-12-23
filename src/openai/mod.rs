//! The OpenAI client: the model (Responses API over WebSocket, with HTTPS fallback), real-time transcription, the
//! key, and spend. Synchronous, thread-based; no runtime.

pub mod client;
pub mod ear;
pub mod file_audio;
pub mod http;
pub mod key;
pub mod net;
pub mod reply;
pub mod socket;
pub mod spend;
pub mod voice;
pub mod ws;

#[cfg(test)]
pub mod fake;
#[cfg(test)]
pub mod fake_voice;
#[cfg(test)]
pub(crate) mod tests;
