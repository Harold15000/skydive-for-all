//! The door of the engine for the app, which is written in Swift: four functions of C, as in `phone/ios/App/Engine.h`. What goes through them
//! is JSON.

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Host, Start};
use crate::locale::ui;

/// What the app does for the engine, from any of its threads.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SkydiveHost {
    /// It goes in each call, as it came.
    pub context: *mut c_void,
    pub told: extern "C" fn(*mut c_void, *const c_char),
    /// 0: it is there. 1: the person does not allow it. Any other number: not now, since something else has it.
    pub microphone: extern "C" fn(*mut c_void, bool) -> i32,
    pub keep_key: extern "C" fn(*mut c_void, *const c_char) -> bool,
}

// SAFETY: the app gives functions that any thread can call, with a context that lives as long as it does.
unsafe impl Send for SkydiveHost {}
unsafe impl Sync for SkydiveHost {}

/// No text that goes out has a zero inside, unless somebody has written it.
fn written(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

impl Host for SkydiveHost {
    fn told(&self, what: &Value) {
        (self.told)(self.context, written(&what.to_string()).as_ptr());
    }

    fn microphone(&self, on: bool) -> Result<(), String> {
        let why = match (self.microphone)(self.context, on) {
            0 => return Ok(()),
            1 => ("iOS does not let the app listen. Allow it in the settings of the iPhone", "iOS no deja escuchar a la app. Permítelo en los ajustes del iPhone"),
            _ => ("something else is using it now, such as a call", "ahora lo usa otra cosa, como una llamada"),
        };
        Err(ui().text(why.0, why.1).into())
    }

    fn keep_key(&self, key: &str) -> bool {
        (self.keep_key)(self.context, written(key).as_ptr())
    }
}

/// None: it is not JSON.
///
/// # Safety
/// It is null or a text of C.
unsafe fn read(text: *const c_char) -> Option<Value> {
    if text.is_null() {
        return None;
    }
    // SAFETY: as the function says.
    serde_json::from_slice(unsafe { CStr::from_ptr(text) }.to_bytes()).ok()
}

fn give(text: &str) -> *mut c_char {
    written(text).into_raw()
}

/// Starts the engine: `{"app", "name", "folder", "link", "language", "texts", "key"}`. Null if it has started. Otherwise, why not.
///
/// # Safety
/// `how` is a text of C, and what is in `host` can be used until the process ends.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn skydive_start(how: *const c_char, host: SkydiveHost) -> *mut c_char {
    // SAFETY: as the function says.
    let how = unsafe { read(how) }.and_then(|how| serde_json::from_value::<Start>(how).ok());
    let started = catch_unwind(AssertUnwindSafe(|| match &how {
        Some(how) => super::start(how, Arc::new(host)),
        None => Err("what it was started with cannot be read".into()),
    }));
    match started.unwrap_or_else(|_| Err("the engine has failed".into())) {
        Ok(()) => std::ptr::null_mut(),
        Err(why) => give(&ui().diagnostic(&why)),
    }
}

/// Asks the engine for something, and answers with JSON. `{"wrong", "message"}` if it could not be.
///
/// # Safety
/// `asked` is a text of C.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn skydive_ask(asked: *const c_char) -> *mut c_char {
    // SAFETY: as the function says.
    let asked = unsafe { read(asked) }.unwrap_or_default();
    let told = catch_unwind(AssertUnwindSafe(|| super::ask(&asked)));
    give(&told.unwrap_or_else(|_| json!({"wrong": "failed", "message": ""})).to_string())
}

/// How loud the person is talking, from 0 to 1.
#[unsafe(no_mangle)]
pub extern "C" fn skydive_level() -> f64 {
    crate::companion::amplitude()
}

/// Gives back what the engine has answered.
///
/// # Safety
/// It is null, or it came from one of the other two and has not been given back yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn skydive_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: as the function says.
        drop(unsafe { CString::from_raw(text) });
    }
}
