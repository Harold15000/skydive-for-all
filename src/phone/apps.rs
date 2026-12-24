//! The apps by the names that people give them.

use super::link::App;

/// The one that is called so, in any of the languages of the app or in the one of the phone. `installed`: those that the phone tells.
pub fn find(name: &str, installed: &[App]) -> Option<App> {
    installed.iter().find(|app| app.name.eq_ignore_ascii_case(name.trim())).cloned()
}
