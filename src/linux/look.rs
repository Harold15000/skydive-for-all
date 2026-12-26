//! Whether the desktop is light or dark, as its user chose it: `color-scheme` in the settings that GNOME, Hyprland and the rest share.
//! There is no notice of a change without a bus: when the file that keeps them is another one, it has to be asked again.

use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

use crate::capsule::Look;

/// The settings that the last answer was for.
#[derive(Default)]
pub struct Watched(Option<Vec<Option<SystemTime>>>);

impl Watched {
    /// Whether there are new settings since the last time, or it is the first one. It only reads two dates.
    pub fn is_new(&mut self) -> bool {
        let dates = Some(files().iter().map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()).collect());
        let is_new = self.0 != dates;
        self.0 = dates;
        is_new
    }
}

/// Where they are kept: in dconf, or in a file where there is none.
fn files() -> Vec<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let config = config.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    config.map(|c| vec![c.join("dconf/user"), c.join("glib-2.0/settings/keyfile")]).unwrap_or_default()
}

/// Runs a program: not where somebody waits.
pub fn ask() -> Look {
    let answer = Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "color-scheme"]).output();
    read(&answer.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
}

fn read(answer: &str) -> Look {
    if answer.contains("dark") { Look::Night } else { Look::Day }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_day_unless_the_desktop_says_that_it_is_dark() {
        assert_eq!(read("'prefer-dark'\n"), Look::Night);
        for other in ["'default'\n", "'prefer-light'\n", "", "No such schema “org.gnome.desktop.interface”\n"] {
            assert_eq!(read(other), Look::Day);
        }
    }

    #[test]
    fn it_only_asks_again_when_the_settings_are_new() {
        let mut watched = Watched::default();
        assert!(watched.is_new());
        assert!(!watched.is_new());
        watched.0 = Some(Vec::new());
        assert!(watched.is_new());
    }
}
