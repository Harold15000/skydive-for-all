//! Opening with the session of Windows: a value of the user in the registry, which is where Task Manager and the settings of
//! Windows list the programs that start on their own.

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

use super::wide;
use crate::core::files::{is_same, program_of};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows keeps that the user has turned one off, without deleting it.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// What Windows runs for the app when the session starts, if there is something.
fn command() -> Option<String> {
    let (run, name) = (wide(RUN), wide(crate::brand::NAME));
    // Windows does not run a longer one than 260.
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: null-terminated strings that live for the duration of the call; the buffer has the size it is given, in bytes.
    let read = unsafe {
        let to = Some(text.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(run.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, to, Some(&mut size))
    };
    read.is_ok().then(|| String::from_utf16_lossy(&text[..size as usize / 2]).trim_end_matches('\0').to_string())
}

/// One of another copy, or of a folder that is not there any more, does not open this app.
pub fn is_on() -> bool {
    let is_this = |command: String| std::env::current_exe().is_ok_and(|exe| is_same(program_of(&command), &exe));
    if !command().is_some_and(is_this) {
        return false;
    }
    let (approved, name) = (wide(APPROVED), wide(crate::brand::NAME));
    let mut state = [0u8; 12];
    let mut size = state.len() as u32;
    // SAFETY: as above.
    let known = unsafe {
        let to = Some(state.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(approved.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_BINARY, None, to, Some(&mut size))
    };
    // An odd first byte is off.
    !(known.is_ok() && size > 0 && state[0] & 1 == 1)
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
