//! Which programs can show the window of the settings on Linux: a browser of the Chromium family, which makes a window with
//! only the page, or the one that the user has for everything.

use std::io::Read;
use std::path::{Path, PathBuf};

use super::app::{find, quoted};
use super::compositor::Compositor;
use crate::panel::window::{SIZE, Way, alone};

const CHROMIUM: [&str; 10] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "brave",
    "brave-browser",
    "microsoft-edge-stable",
    "microsoft-edge",
    "vivaldi-stable",
    "vivaldi",
];

/// `folder` is for the browser: what it keeps for this window stays apart from the one of the user.
pub fn ways(folder: &Path, compositor: &Compositor) -> Vec<Way> {
    let mut ways: Vec<Way> = Vec::new();
    let mut known: Vec<PathBuf> = Vec::new();
    for (name, path) in CHROMIUM.iter().filter_map(|name| Some((name, find(name)?))) {
        // Two names of the same one do not make two ways.
        let real = path.canonicalize().unwrap_or(path);
        if known.contains(&real) {
            continue;
        }
        let folder = (!is_snap(&real)).then(|| folder.to_path_buf());
        known.push(real);
        let compositor = compositor.clone();
        ways.push(Way::new(name, move |address| {
            let args = alone(address, folder.as_deref());
            compositor.exec_floating(&line(name, &args), SIZE)
        }));
    }
    if let Some(name) = ["xdg-open", "firefox"].into_iter().find(|name| find(name).is_some()) {
        let compositor = compositor.clone();
        ways.push(Way::new(name, move |address| compositor.exec(&line(name, &[address.to_string()]))));
    }
    ways
}

/// Whether it is one of snap, which cannot write in a hidden folder. On Ubuntu, `chromium-browser` is a script that runs it.
fn is_snap(program: &Path) -> bool {
    let mut start = Vec::new();
    let _ = std::fs::File::open(program).and_then(|file| file.take(4096).read_to_end(&mut start));
    let runs_it = start.starts_with(b"#!") && String::from_utf8_lossy(&start).contains("/snap/bin/");
    runs_it || program.starts_with("/snap") || program.ends_with("snap")
}

/// For the shell of the compositor: every argument between quotes, because Sway splits by commas outside them.
fn line(program: &str, args: &[String]) -> String {
    let args: Vec<String> = args.iter().map(|a| quoted(a)).collect();
    format!("{program} {}", args.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_and_the_folder_reach_the_browser_whole() {
        let args = alone("http://127.0.0.1:1/panel#ab", Some(Path::new("/opt/it's mine/window")));
        let line = line("chromium", &args);
        assert!(line.starts_with("chromium '--app=http://127.0.0.1:1/panel#ab' '--window-size=980,700' "), "{line}");
        assert!(line.contains(r"'--user-data-dir=/opt/it'\''s mine/window'"), "{line}");
        // With the browser of the user, nothing that changes it.
        assert_eq!(alone("a", None), ["--app=a", "--window-size=980,700"]);
    }

    #[test]
    fn the_browser_of_a_snap_is_known_also_behind_a_script() {
        let script = |name: &str, text: &str| {
            let path = std::env::temp_dir().join(format!("skydive-browser-{}-{name}", std::process::id()));
            std::fs::write(&path, text).unwrap();
            let is_snap = is_snap(&path);
            std::fs::remove_file(&path).unwrap();
            is_snap
        };
        assert!(script("ubuntu", "#!/bin/sh\n\nif ! [ -x /snap/bin/chromium ]; then\n    exit 1\nfi\nexec /snap/bin/chromium \"$@\"\n"));
        assert!(!script("google", "#!/bin/bash\nHERE=\"`dirname \"$0\"`\"\nexec \"$HERE/chrome\" \"$@\"\n"));
        assert!(!script("program", "\u{7f}ELF /snap/bin/"));
        assert!(is_snap(Path::new("/usr/bin/snap")) && is_snap(Path::new("/snap/chromium/1/chrome")) && !is_snap(Path::new("/nowhere/chromium")));
    }
}
