//! Skydive for All on Mac: the system pieces for the same core as on Windows and Linux. What each one does comes from
//! OVC (MIT, commit f343f64), which originated here; the code uses objc2.

pub mod allow;
pub mod app;
pub mod audio;
pub mod capsule;
pub mod capture;
pub mod desktop;
pub mod hooks;
pub mod input;
/// The key, as on Linux: `OPENAI_API_KEY`, or a private `key.txt` in the data folder. The one in the keychain belongs
/// to OVC: reading it from another app would ask the user for permission, and OVC stays untouched.
#[path = "../linux/key.rs"]
pub mod key;

/// The first language of the system, such as `es-ES`.
pub fn ui_language() -> Option<String> {
    objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|tag| tag.to_string())
}

/// A value that crosses threads even if its type does not say so: the Objective-C objects that do so here (the
/// ScreenCaptureKit response to its queue, for example) are used from one thread at a time.
pub(crate) struct Sendable<T>(pub T);

// SAFETY: see above; the user does not share it between two threads at once.
unsafe impl<T> Send for Sendable<T> {}
