//! Which programs can show the window of the settings on Windows: Edge, which comes with it and makes a window with only the
//! page, another browser of its family, or the one that the user has for everything.

use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{PCWSTR, w};

use super::{ensure_com, wide, winlist};
use crate::locale::ui;
use crate::panel::window::{Way, alone};

/// The program, and where it usually is.
const CHROMIUM: [(&str, &str); 4] = [
    ("msedge", r"Microsoft\Edge\Application"),
    ("chrome", r"Google\Chrome\Application"),
    ("brave", r"BraveSoftware\Brave-Browser\Application"),
    ("vivaldi", r"Vivaldi\Application"),
];

/// `folder` is for the browser: what it keeps for this window stays apart from the one of the user.
pub fn ways(folder: &Path) -> Vec<Way> {
    let mut ways: Vec<Way> = Vec::new();
    for (name, usual) in CHROMIUM {
        let Some(program) = installed(name, usual) else { continue };
        let folder = folder.to_path_buf();
        let mut way = Way::new(name, move |address| {
            allow_front();
            Command::new(&program).args(alone(address, Some(&folder))).spawn().map(drop).map_err(|e| e.to_string())
        });
        way.front = Some(Box::new(move || bring(name)));
        ways.push(way);
    }
    ways.push(Way::new("default browser", |address| {
        allow_front();
        ensure_com();
        let address = wide(address);
        // SAFETY: null-terminated strings that live for the duration of the call.
        let done = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(address.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        if done.0 as isize > 32 { Ok(()) } else { Err(format!("ShellExecute: {}", done.0 as isize)) }
    }));
    ways
}

/// The new window belongs to another program, and Windows leaves in front the one that was there. If this one may come to
/// the front, it lets the others.
pub fn allow_front() {
    // SAFETY: a call without pointers; without the permission it does nothing.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

fn bring(program: &str) {
    let mut found: Vec<_> = winlist::app_windows(std::process::id())
        .into_iter()
        .filter(|(_, pid, title)| title.starts_with(crate::brand::NAME) && winlist::process_name(*pid).as_deref() == Some(program))
        .collect();
    // The browser of the user can have a page open that is also called like that, and says it before the name of the browser.
    let own = [crate::brand::NAME.to_string(), format!("{} · {}", crate::brand::NAME, ui().panel("settings"))];
    found.sort_by_key(|(.., title)| !own.contains(title));
    if let Some((window, ..)) = found.first() {
        winlist::activate(*window);
    }
}

/// Where the installer said that the program is, or where it usually is.
fn installed(name: &str, usual: &str) -> Option<PathBuf> {
    let said = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().filter_map(|root| app_path(root, name));
    let places = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].into_iter().filter_map(std::env::var_os);
    let usual = places.map(|base| Path::new(&base).join(usual).join(format!("{name}.exe")));
    said.chain(usual).find(|path| path.is_file())
}

fn app_path(root: HKEY, name: &str) -> Option<PathBuf> {
    let key = wide(&format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}.exe"));
    let mut text = [0u16; 1024];
    let mut size = std::mem::size_of_val(&text) as u32;
    // SAFETY: null-terminated strings that live for the duration of the call; the buffer has the size it is given, in bytes.
    let read = unsafe {
        RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size))
    };
    read.ok().ok()?;
    let long = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    let path = String::from_utf16_lossy(&text[..long]);
    Some(PathBuf::from(path.trim().trim_matches('"')))
}
