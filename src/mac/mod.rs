//! Skydive for All on Mac: the system pieces for the same core as on Windows and Linux. What each one does comes from
//! OVC (MIT, commit f343f64), which originated here; the code uses objc2.

pub mod agent;
pub mod allow;
pub mod app;
pub mod audio;
pub mod autostart;
pub mod capsule;
pub mod capture;
pub mod desktop;
pub mod hooks;
pub mod input;
pub mod monitors;
pub mod overlay;
pub mod permissions;
pub mod window;
/// The key, as on Linux: `OPENAI_API_KEY`, or a private `key.txt` in the data folder. The one in the keychain belongs
/// to OVC: reading it from another app would ask the user for permission, and OVC stays untouched.
#[path = "../linux/key.rs"]
pub mod key;

/// The first language of the system, such as `es-ES`.
pub fn ui_language() -> Option<String> {
    objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|tag| tag.to_string())
}

/// An image of BGRA pixels, premultiplied and top to bottom, as the drawings of the app come.
pub(crate) fn bgra_image(px: &[u8], w: usize, h: usize) -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGImage>> {
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    };
    if w == 0 || h == 0 || px.len() != w * h * 4 {
        return None;
    }
    let data = objc2_core_foundation::CFData::from_bytes(px);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let space = CGColorSpace::new_device_rgb()?;
    let info = CGBitmapInfo(CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0);
    // SAFETY: `h` rows of `w` pixels of 4 bytes, checked above; no lookup table.
    unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            w * 4,
            Some(&space),
            info,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

/// A value that crosses threads even if its type does not say so: the Objective-C objects that do so here (the
/// ScreenCaptureKit response to its queue, for example) are used from one thread at a time.
pub(crate) struct Sendable<T>(pub T);

// SAFETY: see above; the user does not share it between two threads at once.
unsafe impl<T> Send for Sendable<T> {}
