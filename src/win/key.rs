//! The OpenAI key on Windows: `OPENAI_API_KEY`, or `key.dpapi` in the data folder, encrypted with DPAPI for this user. If a
//! `key.txt` shows up, it is encrypted and the text is deleted. The key is never printed.

use std::path::Path;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

use crate::openai::key::Key;

fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: DPAPI reserved `cbData` bytes in `pbData`; they are copied and freed with LocalFree.
    unsafe {
        let out = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(blob.pbData as *mut _)));
        out
    }
}

fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let label = crate::win::wide(crate::brand::NAME);
    // SAFETY: the input and label live for the duration of the call; the output is reserved by DPAPI.
    unsafe {
        CryptProtectData(&input, PCWSTR(label.as_ptr()), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
    }
        .map_err(|e| format!("DPAPI: {e}"))?;
    Ok(take(output))
}

fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    unsafe { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output) }
        .map_err(|e| format!("DPAPI: {e}"))?;
    Ok(take(output))
}

/// The key, wherever it is. `key.txt` is encrypted and deleted; if it cannot be encrypted, it stays as it is.
pub fn load(data: &Path) -> Option<Key> {
    if let Some(key) = Key::from_env() {
        return Some(key);
    }
    let plain = data.join("key.txt");
    let sealed = data.join("key.dpapi");
    if let Some(key) = Key::from_file(&plain) {
        if let Ok(blob) = protect(key.secret().as_bytes()) {
            if std::fs::write(&sealed, blob).is_ok() && unprotect(&std::fs::read(&sealed).unwrap_or_default()).is_ok() {
                let _ = std::fs::remove_file(&plain);
            }
        }
        return Some(key);
    }
    let blob = std::fs::read(&sealed).ok()?;
    let text = unprotect(&blob).ok()?;
    Key::new(std::str::from_utf8(&text).ok()?)
}

/// Keeps the key for the next time, encrypted, in the place of the one there was. A `key.txt` would count before it: it goes.
pub fn save(data: &Path, key: &Key) -> Result<(), String> {
    let sealed = data.join("key.dpapi");
    crate::core::files::replace_private(&sealed, &protect(key.secret().as_bytes())?).map_err(|e| format!("key.dpapi: {e}"))?;
    match std::fs::remove_file(data.join("key.txt")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("key.txt: {e}")),
        _ => Ok(()),
    }
}
