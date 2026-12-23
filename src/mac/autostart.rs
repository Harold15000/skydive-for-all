//! Opening with the session of the Mac: an agent of the user, which macOS lists in Login Items. It opens the app as Finder
//! does, so that the permissions are the ones of the app.

use std::path::{Path, PathBuf};

use objc2_foundation::NSBundle;

/// The app this program is in, and its identifier. None if it runs without one (a build).
fn bundle() -> Option<(String, String)> {
    let main = NSBundle::mainBundle();
    Some((main.bundlePath().to_string(), main.bundleIdentifier()?.to_string()))
}

fn file() -> Option<PathBuf> {
    let name = bundle().map_or_else(|| crate::brand::TECH.to_string(), |(_, id)| id);
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/LaunchAgents").join(format!("{name}.plist")))
}

/// This program, for when it runs without an app around it.
fn program() -> Result<String, String> {
    Ok(std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned())
}

/// One of another copy, or of a folder that is not there any more, does not open this app.
pub fn is_on() -> bool {
    let text = file().and_then(|path| std::fs::read_to_string(path).ok());
    let this = bundle().map(|(app, _)| app).or_else(|| program().ok());
    text.zip(this).is_some_and(|(text, this)| super::agent::opens(&text, &this))
}

pub fn set(on: bool) -> Result<(), String> {
    let path = file().ok_or("HOME is not set")?;
    let explain = |e: std::io::Error| format!("{}: {e}", path.display());
    if on {
        let (bundle, exe) = (bundle(), program()?);
        // From the folder of the downloads, macOS opens a copy that is in another place each time.
        if exe.contains("/AppTranslocation/") {
            return Err("move the app to the Applications folder first, and open it from there".into());
        }
        let text = super::agent::agent(bundle.as_ref().map(|(app, id)| (app.as_str(), id.as_str())), &exe);
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/"))).map_err(explain)?;
        return crate::core::files::replace_private(&path, text.as_bytes()).map_err(explain);
    }
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(explain(e)),
        _ => Ok(()),
    }
}

/// macOS always looks there.
pub fn by_hand() -> Option<String> {
    None
}
