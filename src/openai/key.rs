//! The OpenAI key. Never printed: `Debug` hides it and `Display` is not implemented. It only appears in the
//! `Authorization` header of each connection.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The key in use came from the environment.
static FROM_ENV: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct Key(Arc<String>);

impl Key {
    pub fn new(text: &str) -> Option<Key> {
        let key = text.trim();
        (!key.is_empty() && !key.contains(char::is_whitespace)).then(|| Key(Arc::new(key.to_string())))
    }

    /// For the `Authorization` header.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }

    /// Only for encrypted storage (DPAPI on Windows).
    pub fn secret(&self) -> &str {
        &self.0
    }

    pub fn from_file(path: &Path) -> Option<Key> {
        std::fs::read_to_string(path).ok().and_then(|text| Key::new(&text))
    }

    /// `OPENAI_API_KEY`, which is removed from the environment so nothing spawned inherits it.
    pub fn from_env() -> Option<Key> {
        let key = std::env::var("OPENAI_API_KEY").ok().and_then(|text| Key::new(&text));
        // SAFETY: called at startup, before spawning any other thread.
        unsafe { std::env::remove_var("OPENAI_API_KEY") };
        FROM_ENV.store(key.is_some(), Ordering::SeqCst);
        key
    }

    /// The app started with a key in `OPENAI_API_KEY`: the next time that one counts again, and not the one it keeps.
    pub fn env_wins() -> bool {
        FROM_ENV.load(Ordering::SeqCst)
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_shows_itself() {
        let key = Key::new("  not-a-real-key\n").unwrap();
        assert_eq!(format!("{key:?}"), "Key(***)");
        assert_eq!(key.bearer(), "Bearer not-a-real-key");
        assert!(Key::new("   ").is_none());
    }
}
