//! Whether the desktop is light or dark, as its user chose it: `color-scheme` in the settings that GNOME, Hyprland and the rest share.
//! There is no notice of a change without a bus: when the file that keeps them is another one, it is asked again.

use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

use crate::capsule::Look;

/// The last answer, and the settings that it was for.
#[derive(Default)]
pub struct Watched {
    look: Look,
    seen: Option<Vec<Option<SystemTime>>>,
}

impl Watched {
    /// Reads two dates, and asks only if one is new.
    pub fn now(&mut self) -> Look {
        let dates = Some(files().iter().map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()).collect());
        if self.seen != dates {
            self.seen = dates;
            self.look = ask();
        }
        self.look
    }
}

/// Where they are kept: in dconf, or in a file where there is none.
fn files() -> Vec<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let config = config.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    config.map(|c| vec![c.join("dconf/user"), c.join("glib-2.0/settings/keyfile")]).unwrap_or_default()
}

fn ask() -> Look {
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
        watched.now();
        // Nothing new: it stays with what it has.
        watched.look = Look::Night;
        assert_eq!(watched.now(), Look::Night);
    }
}
