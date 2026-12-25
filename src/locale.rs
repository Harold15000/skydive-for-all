//! The language of the app itself: the capsule, its menu and its notices. What people say or type, what the model
//! answers and the names of the settings are never translated.
//!
//! The source text is English. To add a language: add it to `Locale`, give it a text in each `match`, a table of fixed
//! notices like `SPANISH`, and its column in the texts of the panel (`locale/panel.rs`).

mod panel;

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Locale {
    En,
    Es,
}

/// The language in use: 0 while nobody chose one, then `Locale::number`.
static LANGUAGE: AtomicU8 = AtomicU8::new(0);

/// Sets the language, before anything is shown and each time it changes in the panel. `setting` is `language` in the
/// settings file; the environment variable `SKYDIVE_LANG` wins over it.
pub fn choose(setting: &str) {
    let env = std::env::var("SKYDIVE_LANG").ok();
    let chosen = Locale::from_setting(env.as_deref().unwrap_or(setting), system_language().as_deref());
    LANGUAGE.store(chosen.number(), Ordering::Relaxed);
}

/// Whether the variable chooses the language, whatever the settings say.
pub fn env_wins() -> bool {
    std::env::var("SKYDIVE_LANG").is_ok()
}

/// The language in use. English if nobody chose one.
pub fn ui() -> Locale {
    let number = LANGUAGE.load(Ordering::Relaxed);
    if let Some(chosen) = [Locale::En, Locale::Es].into_iter().find(|l| l.number() == number) {
        return chosen;
    }
    let first = Locale::from_setting(std::env::var("SKYDIVE_LANG").as_deref().unwrap_or("en"), None);
    let _ = LANGUAGE.compare_exchange(0, first.number(), Ordering::Relaxed, Ordering::Relaxed);
    first
}

/// The language of the system, as an ISO 639-1 code («es»).
pub fn system_language() -> Option<String> {
    #[cfg(windows)]
    let tag = crate::win::ui_language();
    #[cfg(target_os = "macos")]
    let tag = crate::mac::ui_language();
    #[cfg(target_os = "ios")]
    let tag = crate::ios::language();
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    let tag = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    language_of(&tag?)
}

/// The language of a tag such as `es-ES`, `es_ES.UTF-8` or `es`. None for `C` and `POSIX`.
fn language_of(tag: &str) -> Option<String> {
    let code = tag.split(['-', '_', '.', '@']).next()?.to_lowercase();
    (code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase())).then_some(code)
}

/// The languages the transcription should expect, from `voice_languages`: `auto`, or a list of ISO 639-1 codes. On an
/// English system `auto` expects nothing in particular, since many people keep the system in English and speak another
/// language; on any other, its language and English.
pub fn voice_languages(setting: &str, system: Option<&str>) -> Vec<String> {
    if setting.trim().is_empty() || setting.trim().eq_ignore_ascii_case("auto") {
        return match system {
            Some(code) if code != "en" => vec![code.to_string(), "en".to_string()],
            _ => Vec::new(),
        };
    }
    setting.split(',').filter_map(language_of_word).collect()
}

fn language_of_word(word: &str) -> Option<String> {
    language_of(word.trim())
}

/// What the capsule menu says, on every system.
pub struct Menu {
    pub write: &'static str,
    pub hands_free: &'static str,
    pub companion: &'static str,
    pub cursor: &'static str,
    pub steps: &'static str,
    pub resume: &'static str,
    pub stop: &'static str,
    pub settings: &'static str,
    /// To put the whole app on hold, and to take it back to work: one or the other.
    pub pause: &'static str,
    pub unpause: &'static str,
    pub quit: &'static str,
}

/// What the menu bar says on a Mac while the window of the settings is in front.
#[cfg(target_os = "macos")]
pub struct WindowMenu {
    pub hide: &'static str,
    pub minimize: &'static str,
    pub close: &'static str,
    pub quit: &'static str,
    pub edit: &'static str,
    pub undo: &'static str,
    pub cut: &'static str,
    pub copy: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
}

/// The fixed notices that can reach the capsule or a dialog.
const SPANISH: &[(&str, &str)] = &[
    ("Starting", "Arrancando"),
    ("Voice needs an OpenAI API key.", "Sin clave de OpenAI no hay voz."),
    ("Missing OpenAI API key.", "Falta la clave de OpenAI."),
    ("OpenAI rejected the API key. Check it.", "OpenAI no acepta la clave. Revísala."),
    (
        "This API key cannot use the model. Check model in the settings.",
        "La clave no puede usar este modelo. Revisa model en la configuración.",
    ),
    ("OpenAI rejected the request.", "OpenAI rechazó la petición."),
    ("OpenAI asks to wait. Try again in a moment.", "OpenAI pide esperar. Prueba otra vez en un momento."),
    ("Your OpenAI account is out of credit. Check your billing.", "La cuenta de OpenAI no tiene saldo. Revisa la facturación."),
    ("OpenAI failed. Try again in a moment.", "OpenAI falló. Prueba otra vez en un momento."),
    ("OpenAI did not answer in time. Try again in a moment.", "OpenAI no contestó a tiempo. Prueba otra vez en un momento."),
    ("Connection lost. Check your network and try again.", "Se cortó la conexión. Revisa la red y prueba otra vez."),
    ("OpenAI answered with a redirect, which is not followed.", "OpenAI contestó con una redirección, que no se sigue."),
    ("Spending limit reached. Raise it in Settings.", "Se llegó al tope de gasto. Súbelo en Ajustes."),
    (
        "What was spent cannot be read (spend.jsonl), so the limit cannot be kept. Try again in a moment.",
        "No se puede leer lo gastado (spend.jsonl), y sin eso no hay tope. Prueba otra vez en un momento.",
    ),
    ("The app is paused.", "La app está en pausa."),
    ("The window of the settings could not be opened.", "No se pudo abrir la ventana de los ajustes."),
    ("Could not read the model's answer.", "La respuesta del modelo no se pudo leer."),
    ("OpenAI's answer did not end. Try again.", "La respuesta de OpenAI no se acababa. Prueba otra vez."),
    ("Could not open the microphone.", "No se pudo abrir el micrófono."),
    ("The microphone stopped.", "El micrófono se paró."),
    ("The transcription service returned an error.", "El servicio de transcripción dio un error."),
    ("Could not transcribe a sentence.", "No se pudo transcribir una frase."),
    (
        "No keyboard access: the talk key and Esc will not work. See the README.",
        "Sin acceso al teclado: la tecla de hablar y Esc no van. Mira el README.",
    ),
    (
        "Your desktop has a shortcut on the talk key, so the app does not hear it. Choose another key in Settings.",
        "Tu escritorio tiene un atajo en la tecla de hablar y la app no la oye. Elige otra en Ajustes.",
    ),
    (
        "Everything was sent, but the screen does not show whether it worked.",
        "Todo se envió, pero la pantalla no muestra si funcionó.",
    ),
    ("It may not be finished: something still looked missing.", "Puede que no esté terminado: al mirarlo, parecía que faltaba algo."),
    ("No action was taken.", "No se hizo nada."),
    ("No further action was taken.", "No se hizo nada más."),
    (
        "The screen kept changing, so no key was pressed.",
        "La pantalla no paraba de cambiar, así que no se pulsó ninguna tecla.",
    ),
    ("HOME is not set", "no hay HOME"),
    ("the settings file is read-only", "el fichero de los ajustes es de solo lectura"),
    ("the path of the app has odd letters", "la ruta de la app tiene letras raras"),
    (
        "move the app to the Applications folder first, and open it from there",
        "pon antes la app en la carpeta Aplicaciones y ábrela desde ahí",
    ),
    ("capsule: no font found", "cápsula: no hay ningún tipo de letra"),
    ("the compositor does not allow screen capture (no wlr-screencopy)", "el compositor no deja capturar la pantalla (falta wlr-screencopy)"),
    ("capsule: the compositor has no layers (wlr-layer-shell)", "cápsula: el compositor no tiene capas (wlr-layer-shell)"),
    ("could not install the keyboard and mouse hooks", "no se pudieron poner los ganchos de teclado y ratón"),
    (
        "Windows.Graphics.Capture is not available in this session",
        "Windows.Graphics.Capture no está disponible en esta sesión",
    ),
    ("the iPhone is locked, or its notices are open", "el iPhone está bloqueado, o tiene abiertos los avisos"),
    ("the iPhone did not answer in time", "el iPhone no contestó a tiempo"),
    (
        "the iPhone does not know this computer any more. Run phone/ios/start again",
        "el iPhone ya no conoce este ordenador. Ejecuta phone/ios/start otra vez",
    ),
    ("the hand is not running. Run phone/ios/start", "la mano no está en marcha. Ejecuta phone/ios/start"),
    ("the hand is of another version. Run phone/ios/start again", "la mano es de otra versión. Ejecuta phone/ios/start otra vez"),
    ("there is no iPhone plugged in", "no hay ningún iPhone enchufado"),
    ("that iPhone is not plugged in", "ese iPhone no está enchufado"),
    ("it has just been unplugged", "se acaba de desenchufar"),
    ("it takes too long", "tarda demasiado"),
    ("the connection was cut off", "se cortó la conexión"),
];

/// Notices that end with a detail of the system, which stays as it is.
const SPANISH_PREFIXES: &[(&str, &str)] = &[
    ("Screen capture did not start: ", "La captura de pantalla no arrancó: "),
    ("Local control did not start: ", "La entrada local no arrancó: "),
    ("the iPhone does not answer: ", "el iPhone no contesta: "),
    ("the iPhone says: ", "el iPhone dice: "),
];

impl Locale {
    /// `auto` follows the system; anything unknown is English.
    fn from_setting(value: &str, system: Option<&str>) -> Self {
        let code = match value.trim().to_lowercase().as_str() {
            "auto" | "" => system.unwrap_or("en").to_string(),
            other => other.to_string(),
        };
        if language_of(&code).as_deref() == Some("es") { Self::Es } else { Self::En }
    }

    fn number(self) -> u8 {
        self as u8 + 1
    }

    /// Its ISO 639-1 code.
    pub fn code(self) -> &'static str {
        self.text("en", "es")
    }

    pub fn text<'a>(self, en: &'a str, es: &'a str) -> &'a str {
        match self {
            Self::En => en,
            Self::Es => es,
        }
    }

    pub fn ready(self) -> &'static str {
        self.text("Ready", "Listo")
    }

    /// Words between the quotation marks of the language.
    pub fn quote(self, text: &str) -> String {
        match self {
            Self::En => format!("“{text}”"),
            Self::Es => format!("«{text}»"),
        }
    }

    /// The name of the talk key; `label` is its English name.
    pub fn talk_key(self, label: &str) -> &str {
        match (self, label) {
            (Self::Es, "Right Ctrl") => "Ctrl derecho",
            (Self::Es, "Right Cmd") => "Cmd derecho",
            (Self::Es, "Right Option") => "Opción derecha",
            (Self::Es, "Pause") => "Pausa",
            _ => label,
        }
    }

    /// How to give a task: what the capsule says when there is nothing else to say.
    pub fn talk_hint(self, key: &str) -> String {
        let key = self.talk_key(key);
        match self {
            Self::En => format!("Hold {key} and talk"),
            Self::Es => format!("Mantén {key} y habla"),
        }
    }

    /// And the rest of what it takes, for whoever has the pointer on it.
    pub fn more_hint(self, key: &str) -> String {
        let more = self.text("Tap it twice for hands-free. Click here for the menu.", "Dos toques: manos libres. Clic aquí: menú.");
        format!("{}. {more}", self.talk_hint(key))
    }

    /// A fixed notice of the app. What is not in the table stays in English: never pass it a transcript, a typed task or
    /// an answer of the model.
    pub fn message(self, source: &str) -> &str {
        match self {
            Self::En => source,
            Self::Es => SPANISH.iter().find(|(en, _)| *en == source).map_or(source, |(_, es)| es),
        }
    }

    /// The note of a task without a clear result: a fixed sentence and, sometimes, what the model said, which stays as it is.
    pub fn note(self, source: &str) -> String {
        match source.split_once(" The model replied: ") {
            Some((lead, reply)) => {
                format!("{} {} {reply}", self.message(lead), self.text("The model replied:", "El modelo contestó:"))
            }
            None => self.message(source).into(),
        }
    }

    /// A notice that can carry a detail of the system.
    pub fn diagnostic(self, source: &str) -> String {
        if self == Self::Es {
            if let Some(app) = source.strip_suffix(" is already running.") {
                return format!("{app} ya está en marcha.");
            }
            for (en, es) in SPANISH_PREFIXES {
                if let Some(detail) = source.strip_prefix(en) {
                    return format!("{es}{}", self.message(detail));
                }
            }
        }
        self.message(source).into()
    }

    fn action(self, verb: &str) -> &'static str {
        match verb {
            "click" => self.text("clicking", "hacer clic"),
            "double_click" => self.text("double-clicking", "hacer doble clic"),
            "right_click" => self.text("right-clicking", "hacer clic derecho"),
            "type" => self.text("typing", "escribir"),
            "key" => self.text("pressing the key", "pulsar la tecla"),
            "scroll" => self.text("scrolling", "desplazar"),
            "drag" => self.text("dragging", "arrastrar"),
            "hold" => self.text("holding the mouse button", "arrastrar"),
            "release" => self.text("releasing the mouse button", "arrastrar"),
            "move" => self.text("moving the pointer", "mover el puntero"),
            "open_app" => self.text("opening the app", "abrir la app"),
            "wait" => self.text("waiting", "esperar"),
            _ => self.text("running the command", "ejecutar la orden"),
        }
    }

    pub fn checking(self, verb: &str) -> String {
        let action = self.action(verb);
        match self {
            Self::En => format!("Checking the screen before {action}"),
            Self::Es => format!("Mirando la pantalla antes de {action}"),
        }
    }

    pub fn posted(self, verb: &str) -> String {
        let action = self.action(verb);
        match self {
            Self::En => format!("Checking the screen after {action}"),
            Self::Es => format!("Mirando la pantalla después de {action}"),
        }
    }

    pub fn menu(self) -> Menu {
        Menu {
            write: self.text("Type a task…", "Escribir tarea…"),
            hands_free: self.text("Hands-free", "Manos libres"),
            companion: self.text("Drop", "Gota"),
            cursor: self.text("Custom cursor", "Cursor propio"),
            steps: self.text("Steps per task", "Pasos por tarea"),
            resume: self.text("Resume", "Continuar"),
            stop: self.text("Stop", "Parar"),
            settings: self.text("Settings…", "Ajustes…"),
            pause: self.text("Pause the app", "Pausar la app"),
            unpause: self.text("Resume the app", "Reanudar la app"),
            quit: self.text("Quit", "Salir"),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn window_menu(self) -> WindowMenu {
        WindowMenu {
            hide: self.text("Hide", "Ocultar"),
            minimize: self.text("Minimize", "Minimizar"),
            close: self.text("Close", "Cerrar"),
            quit: self.text("Quit Settings", "Salir de los ajustes"),
            edit: self.text("Edit", "Edición"),
            undo: self.text("Undo", "Deshacer"),
            cut: self.text("Cut", "Cortar"),
            copy: self.text("Copy", "Copiar"),
            paste: self.text("Paste", "Pegar"),
            select_all: self.text("Select All", "Seleccionar todo"),
        }
    }

    /// What it means that the whole app is on hold.
    pub fn on_hold(self) -> &'static str {
        self.panel("on_hold")
    }

    pub fn turn_option(self, turns: usize) -> String {
        match (self, turns) {
            (Self::En, 0) => "Unlimited".into(),
            (Self::En, _) => format!("Up to {turns}"),
            (Self::Es, 0) => "Sin límite".into(),
            (Self::Es, _) => format!("Hasta {turns}"),
        }
    }

    pub fn turns_label(self, turns: usize) -> String {
        format!("{}: {}", self.menu().steps, self.turn_option(turns).to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_decides_unless_the_user_does() {
        assert_eq!(Locale::from_setting("auto", None), Locale::En);
        assert_eq!(Locale::from_setting("auto", Some("es")), Locale::Es);
        assert_eq!(Locale::from_setting("auto", Some("fr")), Locale::En);
        assert_eq!(Locale::from_setting("en", Some("es")), Locale::En);
        assert_eq!(Locale::from_setting(" ES ", None), Locale::Es);
        assert_eq!(Locale::from_setting("es-MX", None), Locale::Es);
        assert_eq!(Locale::from_setting("nonsense", Some("es")), Locale::En);
        for (tag, code) in [("es_ES.UTF-8", Some("es")), ("pt-BR", Some("pt")), ("de", Some("de")), ("C.UTF-8", None), ("POSIX", None), ("", None)] {
            assert_eq!(language_of(tag).as_deref(), code, "{tag}");
        }
    }

    #[test]
    fn the_voice_expects_the_language_of_the_system() {
        assert_eq!(voice_languages("auto", Some("es")), ["es", "en"]);
        assert!(voice_languages("auto", Some("en")).is_empty());
        assert!(voice_languages("", None).is_empty());
        assert_eq!(voice_languages("es, pt-BR ,nonsense", Some("en")), ["es", "pt"]);
    }

    #[test]
    fn notices_have_a_translation_and_keep_the_details() {
        assert_eq!(Locale::Es.message("The microphone stopped."), "El micrófono se paró.");
        assert_eq!(Locale::En.message("The microphone stopped."), "The microphone stopped.");
        assert_eq!(Locale::Es.message("device 7 is gone"), "device 7 is gone");
        let failed = "Screen capture did not start: device 7";
        assert_eq!(Locale::En.diagnostic(failed), failed);
        assert_eq!(Locale::Es.diagnostic(failed), "La captura de pantalla no arrancó: device 7");
        assert_eq!(Locale::Es.diagnostic("App is already running."), "App ya está en marcha.");
        let note = "No action was taken. The model replied: “Which file?”";
        assert_eq!(Locale::En.note(note), note);
        assert_eq!(Locale::Es.note(note), "No se hizo nada. El modelo contestó: “Which file?”");
        assert_eq!(Locale::Es.note("I cannot see the button"), "I cannot see the button");
        for (i, (en, es)) in SPANISH.iter().enumerate() {
            assert!(!en.is_empty() && !es.is_empty() && en != es, "{en}");
            assert!(SPANISH[..i].iter().all(|(other, _)| other != en), "twice: {en}");
        }
    }

    #[test]
    fn commands_are_described_in_words() {
        assert_eq!(Locale::En.checking("open_app"), "Checking the screen before opening the app");
        assert_eq!(Locale::Es.checking("open_app"), "Mirando la pantalla antes de abrir la app");
        assert_eq!(Locale::En.posted("double_click"), "Checking the screen after double-clicking");
        assert_eq!(Locale::Es.posted("double_click"), "Mirando la pantalla después de hacer doble clic");
        assert_eq!(Locale::En.checking("unknown_verb"), "Checking the screen before running the command");
    }

    #[test]
    fn the_talk_key_has_a_name_in_each_language() {
        assert_eq!(Locale::En.talk_hint("Right Ctrl"), "Hold Right Ctrl and talk");
        assert_eq!(Locale::Es.talk_hint("Right Ctrl"), "Mantén Ctrl derecho y habla");
        assert_eq!(Locale::Es.more_hint("Right Ctrl"), "Mantén Ctrl derecho y habla. Dos toques: manos libres. Clic aquí: menú.");
        assert!(Locale::Es.talk_hint("Pause").contains("Pausa"));
        for lang in [Locale::En, Locale::Es] {
            assert!(lang.talk_hint("F13").contains("F13"));
        }
    }

    #[test]
    fn the_menu_says_the_same_in_both_languages() {
        let (en, es) = (Locale::En.menu(), Locale::Es.menu());
        for (a, b) in [
            (en.write, es.write),
            (en.hands_free, es.hands_free),
            (en.companion, es.companion),
            (en.cursor, es.cursor),
            (en.steps, es.steps),
            (en.resume, es.resume),
            (en.stop, es.stop),
            (en.settings, es.settings),
            (en.pause, es.pause),
            (en.unpause, es.unpause),
            (en.quit, es.quit),
        ] {
            assert!(!a.is_empty() && !b.is_empty() && a != b, "{a}");
        }
        assert_eq!(Locale::En.turns_label(0), "Steps per task: unlimited");
        assert_eq!(Locale::En.turns_label(40), "Steps per task: up to 40");
        assert_eq!(Locale::Es.turns_label(0), "Pasos por tarea: sin límite");
        assert_eq!(Locale::Es.turns_label(40), "Pasos por tarea: hasta 40");
    }
}
