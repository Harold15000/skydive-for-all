//! Linux (Wayland) pieces: capture, virtual input, the compositor (Hyprland or sway), the user watcher, the
//! microphone, the capsule, and the key. Compiles only on Linux; decision logic lives in the core.

pub mod allow;
pub mod app;
pub mod apps;
pub mod audio;
pub mod autostart;
pub mod capsule;
pub mod capture;
pub mod compositor;
pub mod desktop;
pub mod idle;
pub mod input;
pub mod key;
pub mod keymap;
pub mod look;
pub mod outputs;
pub mod overlay;
pub mod probe;
pub mod probe_voice;
pub mod protocols;
pub mod shm;
pub mod uinput;
pub mod watch;
pub mod window;

use std::path::{Path, PathBuf};

use wayland_client::Connection;

/// CPU time for this process (user and system), in ms, from `/proc/self/stat`.
pub fn process_cpu_ms() -> Result<f64, String> {
    let stat = std::fs::read_to_string("/proc/self/stat").map_err(|e| format!("/proc/self/stat: {e}"))?;
    // Behind the name (in parentheses) is field 3; utime and stime are fields 14 and 15, in 1/100 s ticks.
    let rest = stat.rsplit_once(')').map(|(_, r)| r).ok_or("/proc/self/stat has no name")?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let tick = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).ok_or("/proc/self/stat has no times");
    Ok((tick(14 - 3)? + tick(15 - 3)?) * 10.0)
}

/// The compositor socket for this session.
pub fn wayland_socket() -> Result<PathBuf, String> {
    let name = std::env::var("WAYLAND_DISPLAY").map_err(|_| concat!("WAYLAND_DISPLAY is not set: ", app_name!(), " needs a Wayland session").to_string())?;
    if name.starts_with('/') {
        return Ok(PathBuf::from(name));
    }
    let runtime = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "XDG_RUNTIME_DIR is not set".to_string())?;
    Ok(Path::new(&runtime).join(name))
}

/// Connects to the compositor of `WAYLAND_DISPLAY`. Never to the WSLg one: what is displayed or pressed there would
/// go to the Windows desktop.
pub fn connect() -> Result<Connection, String> {
    let socket = wayland_socket()?;
    if std::fs::canonicalize(&socket).is_ok_and(|real| real.starts_with("/mnt/wslg")) {
        return Err("WAYLAND_DISPLAY is the compositor of WSLg (the Windows desktop), which is not used".into());
    }
    Connection::connect_to_env().map_err(|e| format!("wayland: {e}"))
}
