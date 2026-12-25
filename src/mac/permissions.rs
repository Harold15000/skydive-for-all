//! The two permissions the app cannot work without. macOS asks for each one in a window of its own, which goes away if the
//! app ends, and it shows only one to each process: a second request brings the first window back, and the app never gets to
//! the other list of System Settings. So the app requests one, waits for it, and opens again for the next.

use std::process::Command;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSWorkspace};
use objc2_application_services::{AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSBundle, NSString, NSURL};

use crate::core::os::is_phone;
use crate::locale::{Locale, ui};

/// The command that tells whether the screen can be seen: 0 if it can. See `Permission::granted_now`.
pub const CHECK: &str = "screen-permission";
/// How often to look whether the user gave it, and after how long to say again what is missing.
const LOOK: Duration = Duration::from_millis(700);
const REMIND: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, PartialEq)]
enum Permission {
    Accessibility,
    Screen,
}

impl Permission {
    /// Its name in System Settings, and what it is for.
    fn what(self, lang: Locale) -> &'static str {
        match self {
            Permission::Accessibility => {
                lang.text("Accessibility, to use the mouse and the keyboard", "Accesibilidad, para usar el ratón y el teclado")
            }
            Permission::Screen => lang.text("Screen Recording, to see the screen", "Grabación de pantalla, para ver la pantalla"),
        }
    }

    fn granted(self) -> bool {
        match self {
            // SAFETY: it takes nothing and only answers.
            Permission::Accessibility => unsafe { AXIsProcessTrusted() },
            Permission::Screen => CGPreflightScreenCaptureAccess(),
        }
    }

    /// The same, for a permission that was missing: about the screen, a process can keep the answer it got first, so
    /// another one asks.
    fn granted_now(self) -> bool {
        self.granted()
            || self == Permission::Screen
                && std::env::current_exe().and_then(|app| Command::new(app).arg(CHECK).status()).is_ok_and(|s| s.success())
    }

    /// Takes the app off that list. After an update with another signature it stays there, turned on and giving nothing, and
    /// nobody would guess that it has to be taken off and put back.
    fn start_over(self) {
        let service = match self {
            Permission::Accessibility => "Accessibility",
            Permission::Screen => "ScreenCapture",
        };
        if let Some(id) = NSBundle::mainBundle().bundleIdentifier() {
            let _ = Command::new("/usr/bin/tccutil").args(["reset", service, &id.to_string()]).output();
        }
    }

    /// The window of macOS, with a button that opens the right list of System Settings. It also adds the app to that list.
    fn request(self) {
        match self {
            Permission::Accessibility => {
                // SAFETY: a system key, which does not change.
                let prompt: &CFString = unsafe { kAXTrustedCheckOptionPrompt };
                let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[prompt], &[CFBoolean::new(true)]);
                // SAFETY: a dictionary with the key and the value the function requires.
                unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
            }
            Permission::Screen => {
                CGRequestScreenCaptureAccess();
            }
        }
    }

    /// The list of System Settings itself: macOS may show its window only once.
    fn open_settings(self) {
        let list = match self {
            Permission::Accessibility => "Privacy_Accessibility",
            Permission::Screen => "Privacy_ScreenCapture",
        };
        let address = format!("x-apple.systempreferences:com.apple.preference.security?{list}");
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(&address)) {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }
}

/// What is said before macOS asks.
fn first_notice(missing: &[Permission], lang: Locale) -> String {
    let what: Vec<&str> = missing.iter().map(|p| p.what(lang)).collect();
    let app = app_name!();
    let several = what.len() > 1;
    match lang {
        Locale::En => format!(
            "It needs your permission for {}.\n\nmacOS asks for {} now. Choose “Open System Settings” and turn on {app}: the \
             rest goes by itself.",
            what.join(", and for "),
            if several { "the first one" } else { "it" }
        ),
        Locale::Es => format!(
            "Necesita tu permiso de {}.\n\nmacOS pide ahora {}. Elige «Abrir Ajustes del Sistema» y activa {app}: lo demás va \
             solo.",
            what.join(", y de "),
            if several { "el primero" } else { "el permiso" }
        ),
    }
}

/// What is said if the permission does not come.
fn reminder(missing: Permission, lang: Locale) -> String {
    let (what, app) = (missing.what(lang), app_name!());
    match lang {
        Locale::En => format!(
            "It still has no permission for {what}.\n\nTurn on {app} in System Settings. If it is not in the list, choose Quit \
             and open the app again."
        ),
        Locale::Es => format!(
            "Sigue sin permiso de {what}.\n\nActiva {app} en Ajustes del Sistema. Si no está en la lista, elige Salir y vuelve \
             a abrir la app."
        ),
    }
}

/// A notice with a button to go on; the other one quits the app.
fn tell(text: String, go: &'static str) {
    let (send, answer) = channel();
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(crate::brand::NAME));
        alert.setInformativeText(&NSString::from_str(&text));
        alert.addButtonWithTitle(&NSString::from_str(go));
        alert.addButtonWithTitle(&NSString::from_str(ui().text("Quit", "Salir")));
        NSApplication::sharedApplication(mtm).activate();
        let _ = send.send(alert.runModal() == NSAlertFirstButtonReturn);
    });
    if answer.recv() != Ok(true) {
        std::process::exit(0);
    }
}

/// Opens the app again as soon as this process ends, with the phone if it had one. Started from a terminal, there is no app to open.
fn reopen() -> ! {
    let app = NSBundle::mainBundle().bundlePath().to_string();
    if app.ends_with(".app") {
        let own = std::env::args().skip(1);
        let with: Vec<String> = if is_phone() { std::iter::once("--args".into()).chain(own).collect() } else { vec![] };
        let _ = Command::new("/bin/sh").args(["-c", "sleep 1; exec /usr/bin/open \"$0\" \"$@\"", &app]).args(with).spawn();
    }
    std::process::exit(0);
}

/// The ones that it needs. With a phone it does not look at this screen, and it still hears the keys.
fn needed() -> &'static [Permission] {
    if is_phone() { &[Permission::Accessibility] } else { &[Permission::Accessibility, Permission::Screen] }
}

/// Returns if the app has them all. If not, it gets one and opens the app again. Never from the main thread, which shows the
/// notices.
pub fn wait() {
    let missing: Vec<Permission> = needed().iter().copied().filter(|p| !p.granted()).collect();
    let Some(&next) = missing.first() else { return };
    let lang = ui();
    tell(first_notice(&missing, lang), lang.text("Continue", "Continuar"));
    next.start_over();
    next.request();
    let mut since = Instant::now();
    while !next.granted_now() {
        std::thread::sleep(LOOK);
        if since.elapsed() > REMIND {
            tell(reminder(next, lang), lang.text("Open System Settings", "Abrir Ajustes del Sistema"));
            next.open_settings();
            since = Instant::now();
        }
    }
    reopen()
}

/// `screen-permission`: see `CHECK`.
pub fn check() -> i32 {
    i32::from(!Permission::Screen.granted())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notices_say_what_is_missing_and_why() {
        let both = first_notice(&[Permission::Accessibility, Permission::Screen], Locale::En);
        assert!(both.starts_with(
            "It needs your permission for Accessibility, to use the mouse and the keyboard, and for Screen Recording, to see the screen."
        ));
        let one = first_notice(&[Permission::Screen], Locale::Es);
        assert!(one.starts_with("Necesita tu permiso de Grabación de pantalla, para ver la pantalla."));
        assert!(!one.contains("Accesibilidad"));
        assert!(reminder(Permission::Accessibility, Locale::En).starts_with("It still has no permission for Accessibility"));
    }
}
