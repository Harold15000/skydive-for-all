//! Which programs can show the window of the settings on Windows: Edge, which comes with it and makes a window with only the
//! page, another browser of its family, or the one that the user has for everything.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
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

/// How often the browser is looked at, and how many times in a row without its window until it is ended.
const LOOK: Duration = Duration::from_millis(500);
const LOOKS: u32 = 6;

/// `folder` is for the browser: what it keeps for this window stays apart from the one of the user.
pub fn ways(folder: &Path) -> Vec<Way> {
    let mut ways: Vec<Way> = Vec::new();
    for (name, usual) in CHROMIUM {
        let Some(program) = installed(name, usual) else { continue };
        let folder = folder.to_path_buf();
        let mut way = Way::new(name, move |address| {
            allow_front();
            let browser = Command::new(&program).args(alone(address, Some(&folder))).spawn().map_err(|e| e.to_string())?;
            end_with_the_app(&browser);
            let _ = std::thread::Builder::new().name("panel-browser".into()).spawn(move || end_with_its_window(browser));
            Ok(())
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

/// Edge stays there after its last window closes, whatever it is asked for, with the folder in its hands, and there would be one
/// more each time that the settings are opened. The others end by themselves, as does one that passes the address to the
/// browser that was already open.
fn end_with_its_window(mut browser: Child) {
    let (own, pid) = (std::process::id(), browser.id());
    let (mut windows, mut looks) = (Vec::new(), None);
    while let Ok(None) = browser.try_wait() {
        std::thread::sleep(LOOK);
        for (window, whose, _) in winlist::app_windows(own) {
            if whose == pid && !windows.contains(&window) {
                windows.push(window);
                looks = Some(0);
            }
        }
        // A window counts while it is there, although it is not seen: who has several desktops hides the ones of the others.
        windows.retain(|window| winlist::pid_of(*window) == pid);
        if windows.is_empty() {
            // Until it has had one, it is still opening it.
            looks = looks.map(|n| n + 1);
        }
        if looks.is_some_and(|n| n >= LOOKS) {
            let _ = browser.kill();
        }
    }
}

/// However this app ends, its browser does not outlive it.
fn end_with_the_app(browser: &Child) {
    // Nobody closes this handle: Windows does when the process ends, and with it goes what is inside.
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let job = JOB.get_or_init(|| {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of_val(&limits) as u32;
        // SAFETY: `limits` lives for the duration of the call and goes with its size.
        unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), size).ok()?;
            Some(job.0 as usize)
        }
    });
    if let Some(job) = job {
        // SAFETY: both handles are open: nobody closes the first, and the second is the one of `browser`.
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(*job as *mut c_void), HANDLE(browser.as_raw_handle()));
        }
    }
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
