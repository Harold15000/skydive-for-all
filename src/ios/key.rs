//! The OpenAI key on the phone. It is kept in the Keychain of iOS, which is of Swift: it comes with the start of the app, and one that is
//! written in the settings goes back the same way. It is never printed.

use std::path::Path;

use crate::openai::key::Key;

/// Keeps the key for the next time, in the place of the one there was.
pub fn save(_data: &Path, key: &Key) -> Result<(), String> {
    let host = super::host().ok_or("the app has not started")?;
    if host.keep_key(key.secret()) { Ok(()) } else { Err("the Keychain of the iPhone did not take it".into()) }
}

/// The one that the app has given or, in a simulator, the one that a test has left in the folder.
pub fn first(given: &str, data: &Path) -> Option<Key> {
    let left = || cfg!(any(target_abi = "sim", test)).then(|| Key::from_file(&data.join("key.txt"))).flatten();
    Key::new(given).or_else(left)
}
