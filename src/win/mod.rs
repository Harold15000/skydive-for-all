//! Windows pieces: capture, windows, accessibility, input, hooks, microphone, capsule and key. Compiles only on
//! Windows; decisions live in the core and are tested on any system. Several pieces come from the Freefall Windows
//! client (MIT), with the origin note in each file.

pub mod allow;
pub mod app;
pub mod apps;
pub mod audio;
pub mod autostart;
pub mod capsule;
pub mod capture;
pub mod cursor;
pub mod desktop;
pub mod hooks;
pub mod input;
pub mod key;
pub mod monitors;
pub mod opening;
pub mod overlay;
pub mod uia;
pub mod window;
pub mod winlist;

use std::cell::Cell;

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

/// Once per process, before any window: each coordinate is a physical pixel.
pub fn init() {
    // SAFETY: process-wide adjustment, before creating windows. Fails if already set: no matter.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

thread_local! {
    static COM: Cell<bool> = const { Cell::new(false) };
}

/// COM in this thread (MTA), once. UI Automation and the Shell are used from windowless threads.
pub fn ensure_com() {
    COM.with(|done| {
        if !done.get() {
            // SAFETY: initializes COM in the current thread; if already in another mode, continues with that.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            done.set(true);
        }
    });
}

/// COM apartment (STA) for the app's window thread.
pub fn ensure_com_sta() {
    COM.with(|done| {
        if !done.get() {
            // SAFETY: as above, in apartment mode.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            done.set(true);
        }
    });
}

/// This is a windowed app (no console). For commands that write (`ctl`, `--version`), the launcher's console, if
/// there is no output yet (over SSH the output is a pipe and that is enough).
pub fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // SAFETY: reads of the own process; AttachConsole fails harmlessly if there is no parent console.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.map_or(true, |h| h.is_invalid() || h.0.is_null()) {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// How long this session has been without mouse or keyboard (including injected input, like Lan Mouse), in ms.
pub fn idle_ms() -> Option<u64> {
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a own structure with its size set.
    let ok = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    // The last input counter is 32 bits: the subtraction wraps with it. SAFETY: no arguments.
    ok.then(|| u64::from((unsafe { GetTickCount64() } as u32).wrapping_sub(info.dwTime)))
}

/// The Windows session of this process (1 is the desktop one; 0, the services and SSH one).
pub fn session_id() -> Option<u32> {
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    let mut session = 0u32;
    // SAFETY: the own pid and a own output.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok().map(|_| session)
}

/// Keep the screen from turning off (or on) while measuring something visible: with it off, the compositor does not
/// compose and the GPU does nothing. It is not input: it does not count as the user touching the PC. On release, the
/// screen turns off when its power plan says so.
pub fn keep_display_on(on: bool) {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState};
    let flags = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: a setting of this thread, no pointers.
    unsafe {
        SetThreadExecutionState(flags);
    }
}

/// The CPU time of this process (user and kernel), in ms.
pub fn process_cpu_ms() -> Result<f64, String> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut ended, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the own process and own outputs.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut ended, &mut kernel, &mut user) }
        .map_err(|e| format!("GetProcessTimes: {e}"))?;
    // In units of 100 ns.
    let ms = |f: FILETIME| ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 10_000.0;
    Ok(ms(kernel) + ms(user))
}

/// The first language of the Windows interface, such as `es-ES`.
pub fn ui_language() -> Option<String> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: without a buffer it only says how long the list is.
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) }.ok()?;
    let mut text = vec![0u16; length as usize];
    // SAFETY: a buffer of the length it asked for.
    unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(windows::core::PWSTR(text.as_mut_ptr())), &mut length) }.ok()?;
    let first = text.split(|c| *c == 0).next()?;
    (!first.is_empty()).then(|| String::from_utf16_lossy(first))
}

/// Text for the Windows API, null-terminated.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
