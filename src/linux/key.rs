//! The OpenAI key on Linux and macOS: `OPENAI_API_KEY`, or `key.txt` in the data folder, readable only by this user (if it
//! has more permissions, they are taken away before reading it). No system keyring: a 0600 file, like SSH keys. The key is
//! never printed.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::openai::key::Key;

pub fn load(data: &Path) -> Option<Key> {
    if let Some(key) = Key::from_env() {
        return Some(key);
    }
    let file = data.join("key.txt");
    let meta = std::fs::metadata(&file).ok()?;
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).ok()?;
    }
    Key::from_file(&file)
}

/// Keeps the key for the next time, in the place of the one there was.
pub fn save(data: &Path, key: &Key) -> Result<(), String> {
    crate::core::files::replace_private(&data.join("key.txt"), format!("{}\n", key.secret()).as_bytes())
        .map_err(|e| format!("key.txt: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_file_ends_up_private() {
        let dir = std::env::temp_dir().join(format!("skydive-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("key.txt");
        std::fs::write(&file, "not-a-real-key\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        // Without the environment variable: this test process does not have it.
        if std::env::var_os("OPENAI_API_KEY").is_none() {
            assert!(load(&dir).is_some());
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Another one takes its place, also private, and nothing else is left.
        save(&dir, &Key::new("another-made-up-key").unwrap()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "another-made-up-key\n");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
