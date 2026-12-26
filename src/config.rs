//! The settings: `skydive-for-all.conf` in the data folder, with `key = value` lines and `#` comments. If the file does
//! not exist, it is written with the default values commented out, ready to be edited by hand.

use std::path::{Path, PathBuf};

use crate::core::geometry::{Geometry, Point};
use crate::core::screens::{OpenOn, ReadRules, Rules, Seen};
use crate::locale::{Locale, ui};

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// `language`: the language of the capsule and its menu: `auto` (the one of the system), `en` or `es`. People can speak
    /// any language.
    pub language: String,
    /// `voice_languages`: the languages the transcription should expect, as ISO 639-1 codes, or `auto`.
    pub voice_languages: String,
    /// `model`: the OpenAI model, or `simulated` (free: it answers what `script` says).
    pub model: String,
    /// `effort`: none, low, medium…
    pub effort: String,
    /// `tier`: the service tier (fast); empty to leave it out.
    pub tier: Option<String>,
    /// `budget_usd`: the most that is spent on OpenAI, counting every session; 0 is no limit.
    pub cap_usd: f64,
    /// `only_esc_stops`: only Esc stops a task; the mouse and the keyboard do not.
    pub only_escape: bool,
    /// `api_url`: the OpenAI API.
    pub base_url: String,
    /// `port`: local control for an assistant or another program of the user, on 127.0.0.1.
    pub port: u16,
    /// `script`: with the simulated model, the file with its answers, in the data folder.
    pub script: String,
    /// `capsule_in_captures`: the capsule shows up in screenshots (to test or to record). By default the model never
    /// sees it.
    pub capsule_in_captures: bool,
    /// `test_voice`: a WAV (16-bit PCM, mono, 24 kHz) that plays the part of the microphone, to test the voice. A
    /// relative path starts at the data folder.
    pub test_voice: Option<String>,
    /// `words`: names the transcription should know (the user's, their things), separated by commas.
    pub words: Vec<String>,
    /// `memory`: learn how to do tasks (recipes and app facts). With `no`, nothing is learned or looked up.
    pub memory: bool,
    /// `max_steps`: how many requests a task can make to the model; 0 is no limit.
    pub max_turns: usize,
    /// `companion`: the drop of the capsule: `yes`, `still` (no motion) or `no`.
    pub companion: crate::companion::Companion,
    /// `cursor`: a cursor of its own that flies to where it is going to click. Only on Windows, and off by default.
    pub cursor: bool,
    /// `live_ear`: in hands-free mode, a second live ear to act while the user is still speaking. With `no`, a sentence
    /// arrives whole at its end and is transcribed once.
    pub ear: bool,
    /// `screens`: the monitors it may see and use: `all`, their names separated by commas, or `all` and the ones to leave out
    /// with a - before. `ctl screens` lists them.
    pub screens: Seen,
    /// `open_on`: where the apps it opens go when the user does not say: `usual` (where each one opens by itself), `pointer`
    /// (the monitor where the pointer is) or the name of one.
    pub open_on: OpenOn,
    /// `blocked_apps`: apps where it never acts, besides the built-in ones (password managers, sign-in screens), by
    /// process name or, on a Mac, by identifier, and separated by commas.
    pub blocked_apps: Vec<String>,
    /// `blocked_keys`: shortcuts it never presses, besides the built-in ones (lock the session), separated by commas. A
    /// modifier alone (`win`) blocks that key and every combination with it.
    pub blocked_keys: Vec<String>,
    /// `only_new_windows`: the screen goes to the model only if what is on it belongs to programs that started after the
    /// app, or is the empty desktop; if not, the task ends before sending it. For test runs on a computer with somebody's
    /// things open.
    pub only_new_windows: bool,
    /// `test_folder`: with `only_new_windows`, File Explorer is also fine if it shows this folder or something inside,
    /// even though its process is the one of the desktop. A relative path starts at the data folder.
    pub test_folder: Option<String>,
    /// `allowed_apps`: with `only_new_windows`, the programs (name of the executable) whose windows are fine if they
    /// started after the app. Without a list, none.
    pub allowed_apps: Vec<String>,
    /// `browser_profile`: with `only_new_windows`, a browser is only fine if it was opened with this profile
    /// (`--user-data-dir`), never with the usual one. A relative path starts at the data folder.
    pub browser_profile: Option<String>,
    /// `ignored_overlays`: with `only_new_windows`, window classes (exact name) of transparent layers that do not count
    /// while they let clicks through, such as the cursor of another agent. Without a list, all of them count.
    pub ignored_overlays: Vec<String>,
    /// `sandbox_marker`: with `only_new_windows`, on Linux, a window is only fine if its process sees this file (absolute
    /// path), which only exists inside the sandbox (`bwrap`) where the tests open their apps.
    pub sandbox_marker: Option<String>,
    /// `launch_prefix`: on Linux, a command that goes before every app the model opens (the sandbox of the tests).
    pub launch_prefix: Option<String>,
    /// `talk_key`: Right Ctrl, or Pause, F13… F24 to keep Right Ctrl. On a Mac, the right Cmd, Option or Ctrl.
    pub talk_key: crate::core::talk::TalkKey,
    /// `swallow_talk_key`: apps do not see the talk key while it is in use, and a click can go out while the user speaks.
    /// With `no` they see it, and with Right Ctrl every input waits until it is released.
    pub swallow_talk_key: bool,
    /// `mark_color`, `mark_width`, `mark_text`, `mark_seconds` and `mark_follow`: how the marks on the screen are drawn. The
    /// user can also change them by asking for it.
    pub pen: crate::core::pen::Pen,
    /// Keys that were not understood, to report them.
    pub unknown: Vec<String>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            language: "auto".into(),
            voice_languages: "auto".into(),
            model: "gpt-6.1-terra".into(),
            effort: "low".into(),
            tier: Some("fast".into()),
            cap_usd: 5.0,
            only_escape: false,
            base_url: "https://api.openai.com/v1".into(),
            port: 47613,
            script: "script.txt".into(),
            capsule_in_captures: false,
            test_voice: None,
            words: Vec::new(),
            memory: true,
            // No limit of steps by default: the budget is the net.
            max_turns: 0,
            companion: crate::companion::Companion::Moving,
            cursor: false,
            ear: true,
            screens: Seen::All,
            open_on: OpenOn::Usual,
            blocked_apps: Vec::new(),
            blocked_keys: Vec::new(),
            only_new_windows: false,
            test_folder: None,
            allowed_apps: Vec::new(),
            browser_profile: None,
            ignored_overlays: Vec::new(),
            sandbox_marker: None,
            launch_prefix: None,
            talk_key: crate::core::talk::TalkKey::DEFAULT,
            swallow_talk_key: true,
            pen: crate::core::pen::Pen::default(),
            unknown: Vec::new(),
        }
    }
}

pub const FILE: &str = crate::brand::CONFIG_FILE;

/// Where apps keep their data on Linux and macOS: `$XDG_DATA_HOME`, or `~/.local/share`.
pub fn data_base() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Where each copy of the app keeps its data on Windows.
pub fn data_next_to(exe: &Path) -> Result<PathBuf, String> {
    Ok(exe.parent().ok_or("the executable is not in a folder")?.join("data"))
}

/// The data folder: `data` next to the executable on Windows, the app's own XDG folder elsewhere. It is not created.
pub fn data_path() -> Result<PathBuf, String> {
    if cfg!(windows) {
        data_next_to(&std::env::current_exe().map_err(|e| format!("cannot find the executable: {e}"))?)
    } else {
        Ok(data_base().ok_or("HOME is not set")?.join(crate::brand::TECH))
    }
}

/// The data folder, created if needed.
pub fn data_dir() -> Result<PathBuf, String> {
    let dir = data_path()?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    // For this user only: next to the key there is what the app learned and what it spent.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// `language`, read before anything else so that every notice comes out in it. Writes nothing.
pub fn language() -> String {
    let text = data_path().ok().and_then(|d| read_text(&d).ok().flatten()).unwrap_or_default();
    Config::parse(&text).language
}

/// Each setting with its default value, and what it does in English and Spanish.
const TEMPLATE: &[(&str, &str, &str)] = &[
    ("language = auto", "language of the capsule: auto (the system's), en, es", "idioma de la cápsula: auto (el del sistema), en, es"),
    (
        "voice_languages = auto",
        "languages you speak, e.g. es, en",
        "idiomas en los que hablas: «es, en»",
    ),
    (
        "words =",
        "names the voice should recognize, e.g. Agora, Pixel",
        "nombres que la voz debe reconocer, con comas: «Ágora, Pixel»",
    ),
    #[cfg(target_os = "macos")]
    ("talk_key = right_cmd", "or right_option, right_ctrl", "o right_option (Opción derecha), right_ctrl (Control derecho)"),
    #[cfg(not(target_os = "macos"))]
    (
        "talk_key = right_ctrl",
        "or pause, f13… f24 to keep Right Ctrl as a modifier",
        "o pause, f13… f24, para conservar Ctrl derecho",
    ),
    (
        "swallow_talk_key = yes",
        "no: apps also see the talk key (with Right Ctrl, clicks wait until you release it)",
        "no: las apps también ven la tecla de hablar (con Ctrl derecho, un clic espera a soltarla)",
    ),
    (
        "live_ear = yes",
        "no: in hands-free mode, act when you finish a sentence instead of while you say it (half the voice cost)",
        "no: en manos libres actúa al acabar la frase, no mientras se dice (la mitad de gasto en voz)",
    ),
    ("model = gpt-6.1-terra", "or simulated: free, answers what script says", "o simulated: sin gastar, contesta lo que diga script"),
    ("effort = low", "none, low, medium, high", "none, low, medium, high"),
    ("tier = fast", "leave blank to not ask for a service tier", "vacío para no pedir nivel de servicio"),
    ("budget_usd = 5", "the most it spends on OpenAI in total; 0: no limit", "lo más que gasta en OpenAI en total; 0: sin tope"),
    ("max_steps = 0", "requests per task; 0: no limit (also in the menu)", "peticiones por tarea; 0: sin límite (también en el menú)"),
    (
        "memory = yes",
        "no: do not learn, and forget what you asked when the app is closed",
        "no: no aprende, y al cerrar la app olvida lo que le has pedido",
    ),
    (
        "catalog = yes",
        "no: without the recipes that come with the app, only with what it learned",
        "no: sin las recetas que vienen con la app, solo con lo que ha aprendido",
    ),
    (
        "context_files =",
        "files of yours that it reads with every order, so that it knows what you mean",
        "ficheros tuyos que lee con cada orden, para saber de qué hablas",
    ),
    (
        "context_service =",
        "the address of a service of yours that knows more, and searches while you speak",
        "la dirección de un servicio tuyo que sabe más, y busca mientras hablas",
    ),
    ("only_esc_stops = no", "yes: your mouse and keyboard do not pause a task", "yes: tu ratón y tu teclado no paran una tarea"),
    (
        "screens = all",
        "with several monitors, the ones it may see and use: their names, or all but one: all, -NAME (ctl screens lists them)",
        "con varios monitores, los que puede ver y usar: sus nombres, o todos menos uno: all, -NOMBRE (los dice ctl screens)",
    ),
    (
        "open_on = usual",
        "where it opens apps if you do not say: usual, pointer (the monitor where the mouse is) or the name of a monitor",
        "dónde abre las apps si no lo dices: usual, pointer (el monitor donde está el ratón) o el nombre de un monitor",
    ),
    (
        "blocked_apps =",
        "apps where it never acts, e.g. whatsapp, chrome; on a Mac, com.google.Chrome (besides the built-in ones)",
        "apps donde no actúa nunca: «whatsapp, chrome»; en un Mac, «com.google.Chrome» (además de las de siempre)",
    ),
    (
        "blocked_keys =",
        "shortcuts it never presses, e.g. win, alt+tab (win alone: every shortcut with it)",
        "atajos que no pulsa nunca: «win, alt+tab» (win solo: todo atajo con esa tecla)",
    ),
    (
        "companion = yes",
        "still: no motion; no: hide the drop (also in the menu)",
        "still: sin movimiento; no: ocultar la gota (también en el menú)",
    ),
    (
        "cursor = no",
        "yes: a second cursor flies to each click (Windows only; also in the menu)",
        "yes: un cursor propio va a cada clic (solo en Windows; también en el menú)",
    ),
    (
        "mark_color = blue",
        "what it draws on the screen: blue, red, yellow, green, orange, or six digits such as ff3b30",
        "lo que pinta en la pantalla: blue, red, yellow, green, orange, o seis cifras como ff3b30",
    ),
    ("mark_width = 3.5", "thickness of its lines, from 2 to 11", "grosor de sus líneas, de 2 a 11"),
    ("mark_text = 1", "size of its letters, from 0.7 to 3", "tamaño de sus letras, de 0.7 a 3"),
    ("mark_seconds = 8", "how long what it draws stays, from 2 to 600", "cuánto dura lo que pinta, de 2 a 600"),
    (
        "mark_follow = yes",
        "what it draws moves with the page or the window; no: it stays where it was",
        "lo que pinta se mueve con la página o la ventana; no: se queda donde estaba",
    ),
    (
        "capsule_in_captures = no",
        "yes: screenshots and recordings show the capsule, and the model sees it too (Windows only)",
        "yes: la cápsula sale en capturas y grabaciones, y el modelo la ve (solo en Windows)",
    ),
    ("port = 47613", "local control for your other programs (127.0.0.1)", "la entrada local para otros programas tuyos (127.0.0.1)"),
];

/// The settings for test runs: they work, but the file does not offer them. `docs/CONFIGURATION.md` explains them.
#[cfg(test)]
const TEST_KEYS: [&str; 10] = [
    "api_url",
    "script",
    "test_voice",
    "only_new_windows",
    "test_folder",
    "allowed_apps",
    "browser_profile",
    "ignored_overlays",
    "sandbox_marker",
    "launch_prefix",
];

/// Whether the setting does something on this system: the file does not offer the ones that do not.
fn offered(setting: &str) -> bool {
    let is = |names: &[&str]| names.iter().any(|name| setting.split_once(" =").is_some_and(|(key, _)| key == *name));
    let elsewhere = !cfg!(windows) && is(&["cursor", "capsule_in_captures"]);
    // On a Mac, apps always see the talk key.
    let not_on_mac = cfg!(target_os = "macos") && is(&["swallow_talk_key"]);
    !elsewhere && !not_on_mac
}

fn template(lang: Locale) -> String {
    let mut text = String::from(lang.text(
        concat!(
            "# Settings of ",
            app_name!(),
            ". The everyday ones change at once in the panel of the app. By hand: remove the first # of a line, change its value ",
            "and restart the app.\n"
        ),
        concat!(
            "# Ajustes de ",
            app_name!(),
            ". Los de cada día se cambian al momento en el panel de la app. A mano: quita el primer # de una línea, cambia su ",
            "valor y reinicia la app.\n"
        ),
    ));
    for (setting, en, es) in TEMPLATE.iter().filter(|(setting, ..)| offered(setting)) {
        text.push_str(&format!("# {setting:<25} # {}\n", lang.text(en, es)));
    }
    text
}

fn yes(value: &str) -> Option<bool> {
    match value.to_lowercase().as_str() {
        "yes" | "true" | "on" | "1" | "sí" | "si" => Some(true),
        "no" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// The items of a comma-separated value.
fn list(value: &str) -> Vec<String> {
    value.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

impl Config {
    pub fn parse(text: &str) -> Config {
        let mut c = Config::default();
        for (index, line) in text.lines().enumerate() {
            let Some((key, value)) = setting(line) else {
                if !line.trim_start_matches(BOM).split('#').next().unwrap_or("").trim().is_empty() {
                    c.unknown.push(format!("line {}", index + 1));
                }
                continue;
            };
            let key = key.to_lowercase();
            if !c.set(&key, value) {
                c.unknown.push(key);
            }
        }
        c
    }

    /// Sets one value. False if the key or the value is not understood.
    fn set(&mut self, key: &str, value: &str) -> bool {
        let flag = |to: &mut bool| yes(value).map(|v| *to = v).is_some();
        let filled = |to: &mut String| {
            if !value.is_empty() {
                *to = value.to_string();
            }
            !value.is_empty()
        };
        let path = |to: &mut Option<String>| {
            *to = (!value.is_empty()).then(|| value.to_string());
            to.is_some()
        };
        match key {
            "language" if ["auto", "en", "es"].contains(&value.to_lowercase().as_str()) => {
                self.language = value.to_lowercase();
                true
            }
            "voice_languages" => {
                self.voice_languages = value.to_lowercase();
                true
            }
            "model" => filled(&mut self.model),
            "effort" => filled(&mut self.effort) && {
                self.effort = self.effort.to_lowercase();
                true
            },
            "tier" => {
                self.tier = (!value.is_empty()).then(|| value.to_string());
                true
            }
            "budget_usd" => {
                value.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| self.cap_usd = v).is_some()
            }
            "only_esc_stops" => flag(&mut self.only_escape),
            "api_url" => filled(&mut self.base_url) && {
                self.base_url = self.base_url.trim_end_matches('/').to_string();
                true
            },
            "port" => value.parse::<u16>().ok().filter(|p| *p != 0).map(|p| self.port = p).is_some(),
            "script" => filled(&mut self.script),
            "capsule_in_captures" => flag(&mut self.capsule_in_captures),
            "test_voice" => {
                self.test_voice = (!value.is_empty()).then(|| value.to_string());
                true
            }
            "words" => {
                self.words = list(value);
                true
            }
            // Read by core/brain/context, at the start of each order.
            "context_files" | "context_service" => true,
            "memory" => flag(&mut self.memory),
            // The memory reads it by itself at the start of each task: here, only whether the value is one.
            "catalog" => flag(&mut false),
            "max_steps" => value.parse::<usize>().ok().map(|v| self.max_turns = v).is_some(),
            "companion" => crate::companion::Companion::parse(value).map(|v| self.companion = v).is_some(),
            "cursor" => flag(&mut self.cursor),
            "live_ear" => flag(&mut self.ear),
            "screens" => {
                let (seen, odd) = Seen::read(value);
                self.unknown.extend(odd.iter().map(|word| format!("screens: {word}")));
                self.screens = seen;
                true
            }
            "open_on" => {
                self.open_on = OpenOn::parse(value);
                true
            }
            "blocked_apps" => {
                self.blocked_apps = list(value);
                true
            }
            "blocked_keys" => {
                // Those that are not understood are reported one by one; the others count.
                let (good, bad): (Vec<_>, Vec<_>) =
                    list(value).into_iter().partition(|k| crate::core::safety::BlockedKey::parse(k).is_some());
                self.unknown.extend(bad.iter().map(|k| format!("blocked_keys: {k}")));
                self.blocked_keys = good;
                true
            }
            "only_new_windows" => flag(&mut self.only_new_windows),
            "test_folder" => path(&mut self.test_folder),
            "allowed_apps" => {
                self.allowed_apps = list(value);
                true
            }
            "browser_profile" => path(&mut self.browser_profile),
            "ignored_overlays" => {
                self.ignored_overlays = list(value);
                true
            }
            "sandbox_marker" if value.starts_with('/') => path(&mut self.sandbox_marker),
            "launch_prefix" => path(&mut self.launch_prefix),
            "talk_key" => crate::core::talk::TalkKey::parse(value).map(|k| self.talk_key = k).is_some(),
            "swallow_talk_key" => flag(&mut self.swallow_talk_key),
            "mark_color" => crate::core::pen::Pen::parse_color(value).map(|c| self.pen.color = c).is_some(),
            "mark_width" => crate::core::pen::Pen::parse_width(value).map(|w| self.pen.width = w).is_some(),
            "mark_text" => crate::core::pen::Pen::parse_text(value).map(|t| self.pen.text = t).is_some(),
            "mark_seconds" => crate::core::pen::Pen::parse_seconds(value).map(|s| self.pen.seconds = s).is_some(),
            "mark_follow" => flag(&mut self.pen.follows),
            _ => false,
        }
    }

    /// Reads the settings of the data folder; without a file, it leaves the template and uses the default values. With one that
    /// cannot be read there are no settings: the default ones would let the app do what the user told it not to.
    pub fn load(data: &Path) -> Result<Config, String> {
        /// An editor or a backup can have it in its hands for a moment.
        const TRIES: usize = if cfg!(test) { 3 } else { 100 };
        let mut text = read_text(data);
        for _ in 1..TRIES {
            if text.is_ok() {
                break;
            }
            crate::core::clock::sleep_ms(50.0);
            text = read_text(data);
        }
        Ok(match text? {
            Some(text) => Config::parse(&text),
            None => {
                let _ = std::fs::write(data.join(FILE), template(ui()));
                Config::default()
            }
        })
    }

    /// The allow list of `only_new_windows`, from now on (when the app starts): what starts later can belong to the test
    /// run. The folder and the profile start at the data folder.
    pub fn new_windows_gate(&self, data: &Path) -> Option<crate::core::allow::NewWindows> {
        let program = |a: &String| {
            let a = a.to_lowercase();
            a.strip_suffix(".exe").unwrap_or(&a).to_string()
        };
        self.only_new_windows.then(|| crate::core::allow::NewWindows {
            since_ms: crate::core::clock::wall_ms(crate::core::clock::now_ms()),
            apps: self.allowed_apps.iter().map(program).collect(),
            folder: self.test_folder.as_ref().map(|f| data.join(f)),
            browser_profile: self.browser_profile.as_ref().map(|p| data.join(p)),
            overlays: self.ignored_overlays.clone(),
            sandbox_marker: self.sandbox_marker.as_ref().map(PathBuf::from),
        })
    }

    pub fn is_simulated(&self) -> bool {
        self.model == "simulated"
    }

    /// `screens` and `open_on`.
    pub fn rules(&self) -> Rules {
        Rules { seen: self.screens.clone(), open_on: self.open_on.clone() }
    }

    /// The same, for the ones who read them at the start of each order.
    pub fn read_rules(&self) -> ReadRules {
        std::sync::Arc::new(|| current().rules())
    }

    /// Keeps a value chosen in the capsule or in the panel for the next time: it changes the line of that key, or
    /// uncomments the one of the template, and leaves everything else as it was. Returns the new text.
    pub fn remember(data: &Path, key: &str, value: &str) -> Result<String, String> {
        Config::remember_all(data, &[(key, value.to_string())])
    }

    /// The same for several at once: all of them or none.
    pub fn remember_all(data: &Path, settings: &[(&str, String)]) -> Result<String, String> {
        /// Between reading and writing, nobody else writes.
        static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        for (key, value) in settings {
            // A `#` starts a comment, and a new line another setting.
            if value.contains('#') || value.chars().any(char::is_control) || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                return Err(format!("{key}: that value does not fit in {FILE}"));
            }
        }
        let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let text = read_text(data)?.unwrap_or_else(|| template(ui()));
        let next = settings.iter().fold(text.clone(), |text, (key, value)| with_value(&text, key, value));
        if next != text {
            write_text(data, &next)?;
        }
        Ok(next)
    }

    /// The limit of requests per task for the brain; `max_steps = 0` is no limit.
    pub fn turn_limit(&self) -> Option<usize> {
        (self.max_turns > 0).then_some(self.max_turns)
    }
}

/// The mark that some editors of Windows put at the start of the file.
const BOM: char = '\u{feff}';

/// `key = value` of a line, without its comment.
fn setting(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches(BOM).split('#').next()?;
    // Many files of settings are written with a colon.
    let (key, value) = line.split_once('=').or_else(|| line.split_once(':'))?;
    Some((key.trim(), value.trim()))
}

/// The value of `key` as it is in the text, if there is one: the last active line, which is the one that counts.
pub fn raw(text: &str, key: &str) -> Option<String> {
    text.lines().rev().filter_map(setting).find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.to_string())
}

/// The text of the settings with `key = value`: on the active line of that key, if there is one; if not, on the one of
/// the template (commented out); failing that, below the comments that name it, or at the end. No other line changes.
fn with_value(text: &str, key: &str, value: &str) -> String {
    let is_key = |s: Option<(&str, &str)>| s.is_some_and(|(k, _)| k.eq_ignore_ascii_case(key));
    let comment = |line: &str| line.trim_start_matches(BOM).trim_start().strip_prefix('#').map(str::to_string);
    let offered = TEMPLATE.iter().filter_map(|(s, ..)| setting(s)).find(|(k, _)| k.eq_ignore_ascii_case(key));
    let ends = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
    if let Some(last) = lines.last_mut().filter(|l| !l.ends_with('\n')) {
        last.push_str(ends);
    }
    let active = lines.iter().rposition(|l| is_key(setting(l)));
    let of_the_template = || lines.iter().rposition(|l| offered.is_some() && comment(l).is_some_and(|c| setting(&c) == offered));
    let Some(i) = active.or_else(of_the_template) else {
        let below = lines.iter().rposition(|l| comment(l).is_some_and(|c| is_key(setting(&c)))).map_or(lines.len(), |i| i + 1);
        lines.insert(below, format!("{key} = {value}{ends}"));
        return lines.concat();
    };
    let old = &lines[i];
    let mark = if old.starts_with(BOM) { BOM.to_string() } else { String::new() };
    let body = comment(old).unwrap_or_else(|| old.clone());
    // The comment of the line stays, if it had one.
    let note = body.split_once('#').map(|(_, n)| n.trim()).filter(|n| !n.is_empty());
    let note = note.map(|n| format!("    # {n}")).unwrap_or_default();
    let end = if old.ends_with("\r\n") { "\r\n" } else { "\n" };
    lines[i] = format!("{mark}{key} = {value}{note}{end}");
    lines.concat()
}

/// The text of the settings file. None if there is no file yet; an error if there is one that cannot be read, which is
/// not the same.
pub fn read_text(data: &Path) -> Result<Option<String>, String> {
    match std::fs::read(data.join(FILE)) {
        Ok(bytes) => Ok(Some(decoded(bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

/// What a text file says, in whatever encoding an editor saved it.
pub fn decoded(bytes: Vec<u8>) -> String {
    let wide = |pair: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| pair([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes.as_slice() {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8(bytes).unwrap_or_else(|e| western(e.as_bytes())),
    }
}

/// A text that is not UTF-8. The old editors of Windows save one byte per letter, in Windows-1252; and a script of theirs
/// can add a line like that to a file that is UTF-8: then only what does not fit is read so.
fn western(bytes: &[u8]) -> String {
    /// From 0x80 to 0x9f, where it is not Latin-1. The five that it does not use stay as they are.
    const OWN: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";
    let letter = |b: &u8| match b {
        0x80..=0x9f => OWN.chars().nth(usize::from(b - 0x80)).unwrap_or(char::from(*b)),
        _ => char::from(*b),
    };
    let whole: usize = bytes.utf8_chunks().map(|c| c.valid().chars().filter(|c| !c.is_ascii()).count()).sum();
    let loose: usize = bytes.utf8_chunks().map(|c| c.invalid().len()).sum();
    if whole <= loose {
        return bytes.iter().map(letter).collect();
    }
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().map(letter));
    }
    text
}

/// What is said of a settings file that whoever put it there does not want changed.
const READ_ONLY: &str = "the settings file is read-only";

/// Replaces the settings file at once: whoever reads it finds the old text or the new one, never half.
fn write_text(data: &Path, text: &str) -> Result<(), String> {
    let path = data.join(FILE);
    // A link stays a link: what changes is the file it leads to.
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let allowed = std::fs::metadata(&path).ok().map(|m| m.permissions());
    // Outside Windows, the folder would let it be replaced all the same.
    if allowed.as_ref().is_some_and(std::fs::Permissions::readonly) {
        return Err(READ_ONLY.into());
    }
    let aside = path.with_extension("conf.new");
    let replace = || {
        let mut file = std::fs::File::create(&aside)?;
        std::io::Write::write_all(&mut file, text.as_bytes()).and_then(|()| file.sync_all())?;
        drop(file);
        #[cfg(unix)]
        if let Some(allowed) = allowed {
            let _ = std::fs::set_permissions(&aside, allowed);
        }
        // On Windows, an antivirus can have it open for a moment.
        for _ in 0..10 {
            if std::fs::rename(&aside, &path).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::rename(&aside, &path)
    };
    replace().map_err(|e| {
        let _ = std::fs::remove_file(&aside);
        format!("{FILE}: {e}")
    })
}

/// The settings as they are now, for whoever needs them while the app runs: they change without restarting it.
static CURRENT: std::sync::RwLock<Option<std::sync::Arc<Config>>> = std::sync::RwLock::new(None);

/// The settings of this moment. Read them where the work starts (each order), not only once when the app does.
pub fn current() -> std::sync::Arc<Config> {
    CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

pub fn set_current(config: std::sync::Arc<Config>) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = Some(config);
}

/// The script of the simulated model: blocks of commands separated by `---` lines. Each request gets the next block; when
/// the script is over, `done`.
pub fn script_blocks(text: &str) -> Vec<Vec<String>> {
    let mut blocks = vec![Vec::new()];
    for line in text.lines() {
        let line = line.trim();
        if line == "---" {
            blocks.push(Vec::new());
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some(last) = blocks.last_mut() {
                last.push(line.to_string());
            }
        }
    }
    blocks.retain(|b| !b.is_empty());
    blocks
}

/// The simulated model of the app (`model = simulated`): each new task starts the script from the beginning. A task is
/// told apart by the last words of the user (the history keeps messages of the previous ones; after a takeover, what is
/// said comes in as «New words from the user»): two tasks in a row need different texts.
pub fn scripted_model(data: &Path, config: &Config) -> std::sync::Arc<crate::core::model::ScriptedModel> {
    let path = data.join(&config.script);
    let state: std::sync::Mutex<(String, usize, Vec<Geometry>)> = Default::default();
    std::sync::Arc::new(crate::core::model::ScriptedModel::new(move |request| {
        let task = request
            .history
            .iter()
            .rev()
            .find(|m| {
                m.role == "user"
                    && (m.content.starts_with("Instruction: ") || m.content.starts_with("New words from the user: "))
            })
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let blocks = script_blocks(&std::fs::read_to_string(&path).unwrap_or_default());
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 != task {
            *s = (task, 0, Vec::new());
        }
        let block = blocks.get(s.1).cloned().unwrap_or_else(|| vec!["done".to_string()]);
        s.1 += 1;
        let others = request.scene.iter().flat_map(|s| s.all.iter().map(|(_, frame)| frame));
        let now = std::iter::once(&request.frame).chain(others).map(|f| f.geometry).collect();
        s.2 = recall(now, &s.2);
        block.iter().map(|line| to_image(line, &s.2)).collect()
    }))
}

/// The images the script can point at: those of this request and, as a model remembers them, the ones it was given before.
fn recall(mut now: Vec<Geometry>, before: &[Geometry]) -> Vec<Geometry> {
    for old in before {
        if now.iter().all(|g| g.display != old.display) {
            now.push(*old);
        }
    }
    now
}

/// In the script, `click@ X Y …`, `move@ X Y` and `scroll@ X Y …` take screen pixels; the model speaks in pixels of its
/// image. This turns them into the image of the request where they fall; `seen` are its images, and the first one is of the
/// screen it works on. The other lines stay as they are, `screen <n>` too.
fn to_image(line: &str, seen: &[Geometry]) -> String {
    let Some((verb, rest)) = line.split_once(' ') else { return line.to_string() };
    let Some(verb) = verb.strip_suffix('@').filter(|v| ["click", "move", "scroll"].contains(v)) else { return line.to_string() };
    let mut parts = rest.split_whitespace();
    let (Some(x), Some(y)) = (parts.next().and_then(|v| v.parse::<f64>().ok()), parts.next().and_then(|v| v.parse::<f64>().ok())) else {
        return line.to_string();
    };
    let p = Point::new(x, y);
    let Some(image) = seen.iter().find(|g| g.display.contains(p)).or(seen.first()) else { return line.to_string() };
    let at = image.to_image(p);
    let tail: Vec<&str> = parts.collect();
    let tail = if tail.is_empty() { String::new() } else { format!(" {}", tail.join(" ")) };
    format!("{verb} {} {}{tail}", at.x.round(), at.y.round())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::Companion;
    use crate::core::geometry::Rect;
    use crate::core::talk::TalkKey;

    #[test]
    fn the_template_is_the_default_configuration() {
        for lang in [Locale::En, Locale::Es] {
            let text = template(lang);
            assert_eq!(Config::parse(&text), Config::default(), "all commented out");
            // Uncommented, it is still the default one: no key misspelled, no value out of date.
            let active: String = text.lines().skip(1).map(|l| format!("{}\n", l.trim_start_matches("# "))).collect();
            assert_eq!(Config::parse(&active), Config::default(), "{active}");
        }
        assert!(template(Locale::En).contains("# budget_usd = 5"));
        assert!(template(Locale::Es).contains("# Ajustes de Skydive for All"));
        // Only what this system has.
        assert_eq!(template(Locale::En).contains("# cursor = no"), cfg!(windows));
        assert_eq!(template(Locale::En).contains("swallow_talk_key = "), !cfg!(target_os = "macos"));
        assert!(template(Locale::En).contains(if cfg!(target_os = "macos") { "# talk_key = right_cmd" } else { "# talk_key = right_ctrl" }));
    }

    /// Every setting that `docs/CONFIGURATION.md` explains exists, and every one that exists is explained.
    #[test]
    fn the_guide_explains_every_setting() {
        let guide = include_str!("../docs/CONFIGURATION.md").split("## The other files").next().unwrap();
        let explained: Vec<&str> =
            guide.lines().filter_map(|l| l.strip_prefix("| `")).filter_map(|l| l.split_once('`')).map(|(key, _)| key).collect();
        let regular = TEMPLATE.iter().map(|(s, ..)| s.split_once(" =").unwrap().0);
        let mut all: Vec<&str> = regular.chain(TEST_KEYS).collect();
        for key in &all {
            assert!(explained.contains(key), "{key} is not in the guide");
        }
        all.sort_unstable();
        let mut listed = explained.clone();
        listed.sort_unstable();
        assert_eq!(listed, all);
    }

    #[test]
    fn it_says_which_screens_may_be_seen_and_where_apps_open() {
        assert_eq!(Config::default().rules(), Rules { seen: Seen::All, open_on: OpenOn::Usual });
        let c = Config::parse("screens = DP-1, HDMI-A-1\nopen_on = pointer\n");
        assert_eq!(c.rules(), Rules { seen: Seen::Only(vec!["DP-1".into(), "HDMI-A-1".into()]), open_on: OpenOn::Pointer });
        assert!(c.unknown.is_empty());
        let c = Config::parse("screens = all\nopen_on = DP-1\n");
        assert_eq!(c.rules(), Rules { seen: Seen::All, open_on: OpenOn::Screen("DP-1".into()) });
        assert_eq!(Config::parse("screens =\nopen_on =\n"), Config::default());
    }

    /// After the first request there is only the image of one screen, and the model still remembers the others.
    #[test]
    fn the_script_can_point_at_a_screen_of_an_earlier_image() {
        let left = Geometry { display: Rect::new(-1280.0, 180.0, 1280.0, 720.0), width: 1280, height: 720 };
        let middle = Geometry { display: Rect::new(0.0, 0.0, 2048.0, 1152.0), width: 1280, height: 720 };
        let sharper = Geometry { width: 2048, height: 1152, ..middle };
        let seen = recall(vec![sharper], &[middle, left]);
        assert_eq!(seen, [sharper, left]);
        assert_eq!(to_image("click@ -1270 190", &seen), "click 10 10");
    }

    #[test]
    fn a_point_of_the_script_falls_on_the_image_of_its_screen() {
        let middle = Geometry { display: Rect::new(0.0, 0.0, 2048.0, 1152.0), width: 1280, height: 720 };
        let left = Geometry { display: Rect::new(-1280.0, 180.0, 1280.0, 720.0), width: 1280, height: 720 };
        let seen = [middle, left];
        assert_eq!(to_image("click@ 1024 576", &seen), "click 640 360");
        assert_eq!(to_image("click@ -1270 190 2", &seen), "click 10 10 2");
        assert_eq!(to_image("scroll@ -640 540 down 3", &seen), "scroll 640 360 down 3");
        assert_eq!(to_image("move@ 4096 576", &seen), "move 2560 360", "outside all of them, it is a point of the one it works on");
        assert_eq!(to_image("click 5 5", &seen), "click 5 5");
    }

    #[test]
    fn values_are_read_and_mistakes_are_reported() {
        let c = Config::parse(
            "model = gpt-6.2-sol\neffort = Medium\ntier =\nbudget_usd = 1,5\nonly_esc_stops = yes # note\nport = 0\ncolor = red\n",
        );
        assert_eq!((c.model.as_str(), c.effort.as_str()), ("gpt-6.2-sol", "medium"));
        assert_eq!(c.tier, None);
        assert_eq!(c.cap_usd, 1.5);
        assert!(c.only_escape);
        assert_eq!(c.port, 47613, "a port that is not valid changes nothing");
        assert_eq!(c.unknown, ["port", "color"]);
        assert_eq!(Config::parse("budget_usd = NaN\n").unknown, ["budget_usd"]);
        assert_eq!(Config::parse("budget_usd = -1\n").cap_usd, 5.0);

        let v = Config::parse("test_voice = C:\\Temp\\sentence.wav\nwords = Ágora, Pixel ,,Linux\n");
        assert_eq!(v.test_voice.as_deref(), Some("C:\\Temp\\sentence.wav"));
        assert_eq!(v.words, ["Ágora", "Pixel", "Linux"]);
        assert!(v.memory && v.ear && v.swallow_talk_key);
        assert!(!Config::parse("memory = no\n").memory);
        assert!(!Config::parse("live_ear = off\n").ear);

        assert_eq!((v.talk_key, v.max_turns), (TalkKey::DEFAULT, 0));
        let (name, key) = if cfg!(target_os = "macos") { ("Right_Option", TalkKey::RightOption) } else { ("F13", TalkKey::F(13)) };
        let k = Config::parse(&format!("talk_key = {name}\nswallow_talk_key = no\nmax_steps = 40\n"));
        assert_eq!((k.talk_key, k.swallow_talk_key, k.max_turns), (key, false, 40));
        let bad = Config::parse("talk_key = space\nmax_steps = many\nlanguage = klingon\n");
        assert_eq!((bad.talk_key, bad.max_turns, bad.language.as_str()), (TalkKey::DEFAULT, 0, "auto"));
        assert_eq!(bad.unknown, ["talk_key", "max_steps", "language"]);

        assert_eq!(Config::parse("language = ES\n").language, "es");
        assert_eq!(Config::parse("blocked_apps = chrome, WhatsApp.exe ,,\n").blocked_apps, ["chrome", "WhatsApp.exe"]);
        assert_eq!(Config::parse("max_steps = 40\n").turn_limit(), Some(40));
        assert_eq!(Config::default().turn_limit(), None);
    }

    /// Somebody can paste a key there by mistake, and all that is not understood goes to the log.
    #[test]
    fn a_line_that_is_not_a_setting_is_told_by_its_number() {
        assert_eq!(Config::parse("# notes\nsk-not-a-real-key\nmemory = no\nmy notes\n").unknown, ["line 2", "line 4"]);
    }

    /// Whoever writes it this way believes that the screen is left out.
    #[test]
    fn a_colon_does_as_well() {
        let text = "screens: all, -DP-2\ntest_voice = C:\\Temp\\sentence.wav\n";
        let c = Config::parse(text);
        assert!(c.unknown.is_empty() && !c.rules().seen.allows("DP-2") && c.rules().seen.allows("DP-1"));
        assert_eq!(c.test_voice.as_deref(), Some("C:\\Temp\\sentence.wav"));
        assert_eq!(raw(text, "screens").as_deref(), Some("all, -DP-2"));
        assert!(with_value(text, "screens", "all").starts_with("screens = all\n"));
    }

    #[test]
    fn the_settings_for_test_runs_are_read() {
        // Extra keys: those that are understood count; each one that is not is reported on its own.
        let k = Config::parse("blocked_keys = win, alt+tab, odd key ,, ctrl+esc\n");
        assert_eq!(k.blocked_keys, ["win", "alt+tab", "ctrl+esc"]);
        assert_eq!(k.unknown, ["blocked_keys: odd key"]);

        let n = Config::parse("only_new_windows = yes\ntest_folder = ..\\..\\Tests\n");
        assert!(n.only_new_windows && n.unknown.is_empty());
        assert_eq!(n.test_folder.as_deref(), Some("..\\..\\Tests"));
        let bad = Config::parse("only_new_windows = sometimes\ntest_folder =\nbrowser_profile =\nsandbox_marker = relative\n");
        assert!(!bad.only_new_windows);
        assert_eq!(bad.unknown, ["only_new_windows", "test_folder", "browser_profile", "sandbox_marker"]);
        // One by one too, and what it leaves out is never seen.
        let screens = Config::parse("screens = all, -DP-1, !DP-2, DP-3\n");
        assert_eq!(screens.unknown, ["screens: !DP-2", "screens: DP-3"]);
        assert!(["DP-1", "DP-2", "DP-3", "DP-4"].iter().all(|id| !screens.rules().seen.allows(id)));

        // Without the option there is no list; with it, programs without «.exe» and in lower case, and paths from the data.
        assert_eq!(Config::default().new_windows_gate(Path::new("/d")), None);
        let all = Config::parse(
            "only_new_windows = yes\ntest_folder = ../Tests\nallowed_apps = MSEdge.exe, calculatorapp\nbrowser_profile = ../edge\nignored_overlays = Cua.AgentCursorOverlay\n",
        );
        let gate = all.new_windows_gate(Path::new("/d/data")).expect("with the option, there is a list");
        assert_eq!(gate.apps, ["msedge", "calculatorapp"]);
        assert_eq!(gate.overlays, ["Cua.AgentCursorOverlay"], "the class, as it is");
        assert_eq!(gate.folder.as_deref(), Some(Path::new("/d/data/../Tests")));
        assert_eq!(gate.browser_profile.as_deref(), Some(Path::new("/d/data/../edge")));
        let wall = crate::core::clock::wall_ms(crate::core::clock::now_ms());
        assert!((wall - gate.since_ms).abs() < 5_000.0, "since the app started");
        let bare = Config::parse("only_new_windows = yes\n").new_windows_gate(Path::new("/d")).unwrap();
        assert!(bare.apps.is_empty() && bare.folder.is_none() && bare.browser_profile.is_none());
        assert!(bare.overlays.is_empty(), "without a list, every layer counts");
    }

    #[test]
    fn a_choice_in_the_capsule_stays_for_next_time() {
        // From the template: the line loses its # and keeps its comment; nothing else changes.
        let initial = template(Locale::En);
        let hidden = with_value(&initial, "companion", "no");
        assert_eq!(Config::parse(&hidden).companion, Companion::Hidden);
        assert_eq!(Config::parse(&hidden).unknown, Vec::<String>::new());
        assert_eq!(hidden.lines().count(), initial.lines().count());
        assert!(hidden.contains("\ncompanion = no    # still: no motion"), "{hidden}");
        // Again, on the line that is already active: no duplicate.
        assert_eq!(with_value("model = simulated\nCompanion = still\n", "companion", "yes"), "model = simulated\ncompanion = yes\n");
        // Without the line, at the end.
        assert_eq!(with_value("model = simulated", "companion", "no"), "model = simulated\ncompanion = no\n");
        let dir = folder("remember");
        Config::remember(&dir, "companion", "still").unwrap();
        assert_eq!(Config::load(&dir).unwrap().companion, Companion::Still);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{}-{name}-{}", crate::brand::TECH, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Changing a setting touches its line and no other: comments, settings that this version does not know, blank lines,
    /// the order and the ends of line of whoever wrote the file.
    #[test]
    fn a_change_leaves_the_rest_of_the_file_as_it_was() {
        let mine = "\u{feff}# my settings\r\n\r\nfuture = 1 # of a newer version\r\nbudget_usd = 2 # not more\r\n  words = Ana\r\nodd line\r\n";
        assert_eq!(Config::parse(mine).cap_usd, 2.0);
        assert_eq!(
            with_value(mine, "budget_usd", "7"),
            mine.replace("budget_usd = 2 # not more", "budget_usd = 7    # not more"),
            "only that line, with its comment"
        );
        assert_eq!(with_value(mine, "companion", "no"), format!("{mine}companion = no\r\n"));
        // The mark at the start of the file is not part of the first setting.
        let first = "\u{feff}budget_usd = 2\nwords = Ana\n";
        assert_eq!(Config::parse(first).cap_usd, 2.0);
        assert_eq!(with_value(first, "budget_usd", "3"), "\u{feff}budget_usd = 3\nwords = Ana\n");
        // With the setting twice, the last one counts when reading: that is the one that changes.
        let twice = with_value("budget_usd = 1\nbudget_usd = 2\n", "budget_usd", "9");
        assert_eq!((twice.as_str(), Config::parse(&twice).cap_usd), ("budget_usd = 1\nbudget_usd = 9\n", 9.0));
    }

    /// Only the line that the template wrote loses its `#`. What the user commented out is theirs: it stays, and the
    /// setting goes right below.
    #[test]
    fn a_comment_of_the_user_is_not_a_setting() {
        let mine = "# budget_usd = 20 was too much\n# words = Ana, Luis    # names\nmodel = simulated\n";
        let next = with_value(&with_value(mine, "budget_usd", "3"), "words", "Eva");
        assert_eq!(
            next,
            "# budget_usd = 20 was too much\nbudget_usd = 3\n# words = Ana, Luis    # names\nwords = Eva\nmodel = simulated\n"
        );
    }

    /// Every setting that the file offers can be written and is read back, with any language of the template.
    #[test]
    fn every_offered_setting_can_be_changed() {
        for lang in [Locale::En, Locale::Es] {
            for (setting, ..) in TEMPLATE.iter().filter(|(setting, ..)| offered(setting)) {
                let (key, value) = setting.split_once(" =").map(|(k, v)| (k, v.trim())).unwrap();
                let next = with_value(&template(lang), key, value);
                assert_eq!(next.lines().count(), template(lang).lines().count(), "{key}: no line is added");
                assert_eq!(raw(&next, key).as_deref(), Some(value));
                assert_eq!(Config::parse(&next), Config::default());
            }
        }
        assert_eq!(raw("# screens = all\n", "screens"), None, "commented out");
        assert_eq!(raw("Screens = DP-1, HDMI-1 # two\n", "screens").as_deref(), Some("DP-1, HDMI-1"));
    }

    #[test]
    fn a_value_that_would_break_the_file_is_refused() {
        let dir = folder("refused");
        Config::remember(&dir, "words", "Ana").unwrap();
        let before = std::fs::read(dir.join(FILE)).unwrap();
        for bad in ["Ana\nbudget_usd = 0", "Ana\rmemory = no", "C#", "\u{0}"] {
            assert!(Config::remember(&dir, "words", bad).is_err(), "{bad:?}");
        }
        assert!(Config::remember(&dir, "words = x\nmodel", "y").is_err(), "nor through the name");
        let [good, bad] = [("mark_width", "8".to_string()), ("mark_color", "#25b35b".to_string())];
        assert!(Config::remember_all(&dir, &[good.clone(), bad]).is_err(), "nor half of what comes together");
        assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), before);
        let text = Config::remember_all(&dir, &[good, ("mark_text", "2".to_string())]).unwrap();
        assert_eq!((raw(&text, "mark_width").as_deref(), raw(&text, "mark_text").as_deref()), (Some("8"), Some("2")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file that cannot be read is not a file that does not exist: the template never goes over it.
    #[test]
    fn a_file_in_another_encoding_is_read_and_not_replaced() {
        let dir = folder("encoding");
        let path = dir.join(FILE);
        // As an old editor of Windows saves it.
        std::fs::write(&path, b"words = \xc1gora\r\nbudget_usd = 2\r\n").unwrap();
        let c = Config::load(&dir).unwrap();
        assert_eq!((c.words, c.cap_usd), (vec!["Ágora".to_string()], 2.0));
        Config::remember(&dir, "budget_usd", "3").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "words = Ágora\r\nbudget_usd = 3\r\n");
        // The euro and the quotation marks are not where Latin-1 has nothing to write.
        std::fs::write(&path, b"# \x93Hasta 2 \x80\x94 \x97 S\xcd\x94\r\nwords = \x8a\xe1rka\r\n").unwrap();
        assert_eq!(read_text(&dir).unwrap().unwrap(), "# “Hasta 2 €” — SÍ”\r\nwords = Šárka\r\n");
        // A line of those at the end of a file that is UTF-8, as `Add-Content` leaves it: the rest is well as it is.
        let mixed = [template(Locale::Es).as_bytes(), b"words = \xc1gora\r\n"].concat();
        std::fs::write(&path, mixed).unwrap();
        assert_eq!(read_text(&dir).unwrap().unwrap(), template(Locale::Es) + "words = Ágora\r\n");
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("words = Ágora\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(&path, &wide).unwrap();
        assert_eq!(Config::load(&dir).unwrap().words, ["Ágora"]);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(Config::load(&dir).unwrap_err().starts_with(FILE), "it does not start as if there were none");
        assert!(Config::remember(&dir, "budget_usd", "3").is_err());
        assert!(path.is_dir(), "it stays as it was");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A read-only file belongs to whoever put it there: a change says that it cannot be, and leaves nothing behind.
    #[test]
    fn a_read_only_file_is_not_replaced() {
        let dir = folder("read-only");
        let path = dir.join(FILE);
        std::fs::write(&path, "budget_usd = 2\n").unwrap();
        let mut locked = std::fs::metadata(&path).unwrap().permissions();
        locked.set_readonly(true);
        std::fs::set_permissions(&path, locked).unwrap();
        assert_eq!(Config::remember(&dir, "budget_usd", "3"), Err(READ_ONLY.to_string()));
        assert_ne!(Locale::Es.diagnostic(READ_ONLY), READ_ONLY);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "budget_usd = 2\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whoever keeps their settings in another folder has a link here: the change goes to the real file.
    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_linked() {
        let dir = folder("linked");
        let real = dir.join("real.conf");
        std::fs::write(&real, "budget_usd = 2\n").unwrap();
        std::os::unix::fs::symlink(&real, dir.join(FILE)).unwrap();
        Config::remember(&dir, "budget_usd", "4").unwrap();
        assert!(std::fs::symlink_metadata(dir.join(FILE)).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "budget_usd = 4\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two changes at the same time are both kept.
    #[test]
    fn changes_at_the_same_time_do_not_step_on_each_other() {
        let dir = folder("together");
        std::thread::scope(|s| {
            for (key, value) in [("companion", "no"), ("budget_usd", "3"), ("words", "Ana"), ("max_steps", "20"), ("memory", "no")] {
                let dir = &dir;
                s.spawn(move || Config::remember(dir, key, value).unwrap());
            }
        });
        let c = Config::load(&dir).unwrap();
        assert_eq!((c.companion, c.cap_usd, c.words.len(), c.max_turns, c.memory), (Companion::Hidden, 3.0, 1, 20, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_script_is_split_in_turns() {
        let s = script_blocks("# a test\nopen_app Notepad\n---\n\ntype \"hello\"\nwait 500\n---\n---\ndone\n");
        assert_eq!(s, vec![vec!["open_app Notepad".to_string()], vec!["type \"hello\"".into(), "wait 500".into()], vec!["done".into()]]);
    }
}
