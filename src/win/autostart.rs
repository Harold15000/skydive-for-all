//! Opening with the session of Windows: a value of the user in the registry, which is where Task Manager and the settings of
//! Windows list the programs that start on their own.

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

use super::wide;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows keeps that the user has turned one off, without deleting it.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn is_on() -> bool {
    let (run, approved, name) = (wide(RUN), wide(APPROVED), wide(crate::brand::NAME));
    // SAFETY: null-terminated strings that live for the duration of the call; it only asks whether the value is there.
    let there = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(run.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, None, None) };
    let mut state = [0u8; 12];
    let mut size = state.len() as u32;
    // SAFETY: as above; the buffer has the size it is given.
    let known = unsafe {
        let to = Some(state.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(approved.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_BINARY, None, to, Some(&mut size))
    };
    // An odd first byte is off.
    there.is_ok() && !(known.is_ok() && size > 0 && state[0] & 1 == 1)
}

pub fn set(on: bool) -> Result<(), String> {
    let name = wide(crate::brand::NAME);
    let delete = |key: &str| {
        let key = wide(key);
        // SAFETY: null-terminated strings that live for the duration of the call.
        let done = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
        if done == ERROR_FILE_NOT_FOUND { Ok(()) } else { done.ok().map_err(|e| e.message()) }
    };
    // What the user turned off there, they turn on here.
    delete(APPROVED)?;
    if !on {
        return delete(RUN);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = wide(&format!("\"{}\" {}", exe.display(), crate::BACKGROUND));
    let key = wide(RUN);
    // SAFETY: as above; the size is that of the text in bytes, with its final zero.
    let done = unsafe {
        let bytes = (command.len() * 2) as u32;
        RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(command.as_ptr().cast()), bytes)
    };
    done.ok().map_err(|e| e.message())
}

/// Windows always looks there.
pub fn by_hand() -> Option<String> {
    None
}
