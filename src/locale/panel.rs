//! What the window of the settings says. The page asks for it with its key and never writes a sentence of its own.

use serde_json::Value;

use super::Locale;

/// Key, English and Spanish. What goes in braces is filled in by whoever shows it.
const TEXTS: &[(&str, &str, &str)] = &[
    // The left side: how the app is.
    ("pause", "Pause", "Pausar"),
    ("resume", "Resume", "Reanudar"),
    ("stop", "Stop", "Parar"),
    ("hold_and_talk", "Hold {key} and talk", "Mantén {key} y habla"),
    ("just_talk", "Hands-free: just talk", "Manos libres: habla sin más"),
    ("settling", "One moment…", "Un momento…"),
    ("on_hold", "It does not listen, look or spend", "No escucha, no mira y no gasta"),
    ("esc_stops", "Esc stops whatever it is doing", "Esc detiene lo que esté haciendo"),
    ("key_is_free", "{key} is a normal key again", "{key} vuelve a ser una tecla normal"),
    ("no_key_title", "Your key is missing", "Falta tu clave"),
    ("no_key_about", "It needs an OpenAI API key to work.", "Necesita una clave de OpenAI para trabajar."),
    ("simulated_about", "Test model: it does not listen, you type to it.", "Modelo de pruebas: no escucha, se le escribe."),
    ("state", "How it is", "Cómo está"),
    ("settings", "Settings", "Ajustes"),
    // The tabs.
    ("tab_screens", "Screens", "Pantallas"),
    ("tab_voice", "Voice", "Voz"),
    ("tab_drawing", "Drawing", "Dibujo"),
    ("tab_memory", "Memory", "Memoria"),
    ("tab_spending", "Spending", "Gasto"),
    ("tab_general", "General", "General"),
    // Screens.
    ("screens_title", "Your screens", "Tus pantallas"),
    (
        "screens_about",
        "Press one and it stops seeing it and acting on it.",
        "Pulsa una para que deje de verla y de actuar en ella.",
    ),
    ("screens_last", "Leave it at least one.", "Déjale al menos una."),
    ("screen_unseen", "Not seen", "No la ve"),
    ("screen_pointer", "The pointer is here", "Aquí está el puntero"),
    ("open_on", "Open things on", "Abrir las cosas en"),
    (
        "open_on_about",
        "If something opens on another one, it follows it there. If you say “on the right one”, that is what counts.",
        "Si algo se abre en otra, lo sigue hasta allí. Si dices «en la de la derecha», manda lo que digas.",
    ),
    ("open_usual", "The usual one", "La de siempre"),
    ("open_pointer", "The one with the pointer", "La del puntero"),
    ("open_gone", "{name} (not connected)", "{name} (sin conectar)"),
    // Voice.
    ("voice_title", "How it listens to you", "Cómo te escucha"),
    (
        "voice_about",
        "It only hears you while you hold the key, except in hands-free.",
        "Solo oye mientras mantienes la tecla, salvo en manos libres.",
    ),
    ("talk_key", "Key to talk", "Tecla para hablar"),
    ("talk_key_taken", "Your desktop already has a shortcut on that key.", "Tu escritorio ya tiene un atajo en esa tecla."),
    (
        "talk_key_pause",
        "Many keyboards let go of this one at once, even if you hold it. If yours does, tap it twice and use hands-free.",
        "Muchos teclados la sueltan al momento, aunque la mantengas. Si el tuyo lo hace, dale dos toques y usa manos libres.",
    ),
    ("hands_free", "Hands-free", "Manos libres"),
    (
        "hands_free_about",
        "Two taps of the key, and you talk without holding it.",
        "Dos toques a la tecla y hablas sin mantenerla.",
    ),
    ("hands_free_later", "It will start when you resume.", "Empezará cuando reanudes."),
    ("languages", "Languages you speak", "Idiomas en los que hablas"),
    ("languages_auto", "Automatic: the one of your system, and English.", "Automático: el de tu sistema, e inglés."),
    ("languages_any", "Automatic: whichever you speak.", "Automático: el que hables."),
    ("add_language", "Add a language…", "Añadir un idioma…"),
    ("words", "Names it should recognize", "Nombres que debe reconocer"),
    ("words_about", "People, projects or brands, as you write them.", "Personas, proyectos o marcas, tal como tú los escribes."),
    ("new_word", "New name", "Nombre nuevo"),
    ("add", "Add", "Añadir"),
    ("remove", "Remove {name}", "Quitar {name}"),
    ("word_wrong", "A name cannot have commas or #.", "Un nombre no puede llevar comas ni #."),
    // Drawing.
    ("drawing_title", "What it draws on the screen", "Lo que pinta en la pantalla"),
    (
        "drawing_about",
        "When you ask it “show me where”, it circles, points and numbers the steps on top of your programs.",
        "Cuando le pides «enséñame dónde», rodea, señala y numera los pasos encima de tus programas.",
    ),
    ("color", "Colour", "Color"),
    ("red", "Red", "Rojo"),
    ("yellow", "Yellow", "Amarillo"),
    ("green", "Green", "Verde"),
    ("blue", "Blue", "Azul"),
    ("orange", "Orange", "Naranja"),
    ("width", "Thickness", "Grosor"),
    ("mark_follow", "Follow what it points at", "Seguir lo que señala"),
    ("mark_follow_about", "The drawing moves with the window or the page.", "La marca se mueve con la ventana o la página."),
    ("drawing_by_voice", "Also by voice: “lines in green and thicker”.", "También por voz: «líneas en verde y más gruesas»."),
    ("sample_button", "Export", "Exportar"),
    ("sample_mark", "Press here", "Pulsa aquí"),
    // Memory.
    ("memory_title", "What it already knows how to do", "Lo que ya sabe hacer"),
    (
        "memory_about",
        "It learns from what you ask it. If something is wrong, make it forget it.",
        "Aprende de lo que le pides. Si algo está mal, haz que lo olvide.",
    ),
    ("memory_empty", "It has learned nothing yet. It will as you use it.", "Aún no ha aprendido nada. Lo hará según lo uses."),
    ("learned_here", "Learned here", "Aprendido aquí"),
    ("built_in", "Built in", "De fábrica"),
    ("programs", "About your programs", "Sobre tus programas"),
    ("advice", "Advice it gave itself", "Consejos que se ha dado"),
    ("find", "Find", "Buscar"),
    ("find_nothing", "Nothing like that.", "No hay nada así."),
    ("show_more", "Show {count} more", "Ver {count} más"),
    ("forget", "Forget", "Olvidar"),
    ("forget_one", "Forget: {name}", "Olvidar: {name}"),
    ("forgotten", "Forgotten", "Olvidado"),
    ("learn", "Learn from what you do", "Aprender de lo que haces"),
    (
        "learn_about",
        "Turned off, it keeps nothing new and uses neither the recipes nor the advice it gave itself. What you had asked is deleted.",
        "Apagado, no guarda nada nuevo ni usa las recetas ni los consejos que se ha dado. Lo que le habías pedido se borra.",
    ),
    ("catalog", "Use what came with it", "Usar lo que trae de fábrica"),
    ("asked", "What you asked in the last two days", "Lo que has pedido en dos días"),
    ("asked_about", "It lets you go on where you left off.", "Sirve para seguir donde lo dejaste."),
    ("asked_nothing", "There is nothing kept.", "No hay nada guardado."),
    ("forget_all", "Forget it all", "Olvidar todo"),
    // Spending.
    ("spending_title", "What it spends on OpenAI", "Lo que gasta en OpenAI"),
    ("spending_about", "When it reaches the limit it stops acting and tells you.", "Al llegar al límite deja de actuar y te avisa."),
    ("spent_of", "of {limit}, by its own count since the beginning", "de {limit}, según su cuenta desde el principio"),
    ("spent_free", "with no limit, by its own count since the beginning", "sin límite, según su cuenta desde el principio"),
    ("limit", "Limit", "Límite"),
    ("limit_about", "In dollars. With 0 there is none.", "En dólares. Con 0 no hay ninguno."),
    (
        "limit_wrong",
        "Write an amount such as 1000 or 7.50, with nothing between the thousands.",
        "Escribe una cantidad como 1000 o 7,50, sin separar los miles.",
    ),
    ("key", "OpenAI API key", "Clave de OpenAI"),
    ("key_none", "It is missing: without it, nothing works.", "Falta: sin ella no funciona nada."),
    ("key_sealed", "Kept and encrypted on this computer.", "Guardada y cifrada en este equipo."),
    ("key_private", "Kept on this computer, only for your user.", "Guardada en este equipo, solo para tu usuario."),
    ("key_env", "It comes from OPENAI_API_KEY, a variable of your system.", "Viene de OPENAI_API_KEY, una variable de tu sistema."),
    ("key_test", "With the test model it is not used.", "Con el modelo de pruebas no se usa."),
    ("key_add", "Add the key", "Poner la clave"),
    ("key_change", "Change the key", "Cambiar la clave"),
    ("key_new", "New key", "Clave nueva"),
    (
        "key_about",
        "You get it at platform.openai.com, under “API keys”. It goes in and does not come out again: not even this window can read it.",
        "La consigues en platform.openai.com, en «API keys». Entra y no vuelve a salir: ni siquiera esta ventana puede leerla.",
    ),
    ("save", "Save", "Guardar"),
    ("cancel", "Cancel", "Cancelar"),
    ("checking", "Asking OpenAI…", "Preguntando a OpenAI…"),
    ("key_kept", "Kept. OpenAI accepts it.", "Guardada. OpenAI la acepta."),
    ("key_unchecked", "Kept, but it could not be checked with OpenAI.", "Guardada, pero no se ha podido comprobar con OpenAI."),
    ("key_refused", "OpenAI does not accept that key. Nothing has changed.", "OpenAI no acepta esa clave. No ha cambiado nada."),
    ("key_wrong", "That does not look like a key.", "Eso no parece una clave."),
    // General.
    ("general_title", "General", "General"),
    ("version", "Version {version}", "Versión {version}"),
    ("autostart", "Open when the computer starts", "Abrir al encender el ordenador"),
    ("autostart_about", "Without this window: only the capsule.", "Sin esta ventana: solo la cápsula."),
    (
        "autostart_alone",
        "Your desktop does not open programs by itself. Add this to its settings: {command}",
        "Tu escritorio no abre programas por su cuenta. Añade esto a su configuración: {command}",
    ),
    ("autostart_failed", "The system did not let it: {why}", "El sistema no ha dejado: {why}"),
    ("drop", "Drop", "Gota"),
    ("drop_about", "Its light says how the app is.", "Su luz dice cómo está la app."),
    ("drop_moving", "Moving", "Animada"),
    ("drop_still", "Still", "Quieta"),
    ("drop_hidden", "Hidden", "Oculta"),
    ("cursor", "A cursor of its own", "Un cursor propio"),
    ("cursor_about", "It flies to where it is going to click.", "Vuela hasta donde va a hacer clic."),
    ("steps", "Steps per task", "Pasos por tarea"),
    ("steps_about", "When it runs out of them, it stops.", "Cuando se le acaban, se para."),
    ("language", "Language of the app", "Idioma de la aplicación"),
    ("language_auto", "The one of the system", "El del sistema"),
    ("language_env", "It comes from SKYDIVE_LANG, a variable of your system.", "Viene de SKYDIVE_LANG, una variable de tu sistema."),
    // What happens with a change.
    ("saved", "Saved", "Guardado"),
    (
        "busy",
        "It is working. Press Esc or “Stop”, and then change it.",
        "Está trabajando. Pulsa Esc o «Parar» y entonces cámbialo.",
    ),
    (
        "not_yet",
        "This takes longer than usual. Until it changes, the app goes on as before.",
        "Esto tarda más de lo normal. Hasta que cambie, la app sigue como antes.",
    ),
    ("not_understood", "That is not valid.", "Eso no vale."),
    ("not_kept", "It could not be saved: {why}", "No se ha podido guardar: {why}"),
    ("failed", "It did not work. Try again.", "No ha funcionado. Prueba otra vez."),
    // The page without the app behind it.
    ("shut_title", "Open it from the app", "Ábrelo desde la app"),
    ("shut_about", "Click the capsule and choose “Settings…”.", "Haz clic en la cápsula y elige «Ajustes…»."),
    ("gone_title", "The app is closed", "La app está cerrada"),
    ("gone_about", "Open it to change its settings.", "Ábrela para cambiar sus ajustes."),
    ("moved_title", "The settings are in another window", "Los ajustes están en otra ventana"),
    ("moved_about", "You can close this one.", "Puedes cerrar esta."),
];

impl Locale {
    /// A text of the window of the settings.
    pub fn panel(self, key: &str) -> &'static str {
        let found = TEXTS.iter().find(|(k, ..)| *k == key);
        debug_assert!(found.is_some(), "the panel has no text {key}");
        found.map_or("", |(_, en, es)| self.text(en, es))
    }

    /// All of them, for the page.
    pub fn panel_texts(self) -> Value {
        TEXTS.iter().map(|(key, en, es)| (key.to_string(), Value::from(self.text(en, es)))).collect::<serde_json::Map<_, _>>().into()
    }

    /// Where a screen is («top left», «second from the right»), as a name for it. None if there is only one.
    pub fn place(self, place: &str) -> Option<String> {
        const SPANISH: [(&str, &str); 17] = [
            ("left", "Izquierda"),
            ("right", "Derecha"),
            ("top", "Arriba"),
            ("bottom", "Abajo"),
            ("middle", "Centro"),
            ("center", "Centro"),
            ("top left", "Arriba a la izquierda"),
            ("top middle", "Arriba en el centro"),
            ("top right", "Arriba a la derecha"),
            ("middle left", "Centro a la izquierda"),
            ("middle right", "Centro a la derecha"),
            ("bottom left", "Abajo a la izquierda"),
            ("bottom middle", "Abajo en el centro"),
            ("bottom right", "Abajo a la derecha"),
            ("second from the left", "Segunda por la izquierda"),
            ("third from the left", "Tercera por la izquierda"),
            ("fourth from the left", "Cuarta por la izquierda"),
        ];
        let mut letters = place.chars();
        let first = letters.next()?;
        match self {
            Self::Es => SPANISH.iter().find(|(en, _)| *en == place).map(|(_, es)| es.to_string()),
            Self::En => Some(first.to_uppercase().chain(letters).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../panel/page/page.js");
    /// The page also asks for the colours by the name they have in the settings.
    const SERVER: [&str; 2] = [include_str!("../panel/changes.rs"), include_str!("../core/pen.rs")];

    /// The holes of a text: `{key}`.
    fn holes(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(name, _)| name)).collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn both_languages_say_the_same() {
        for (i, (key, en, es)) in TEXTS.iter().enumerate() {
            assert!(!en.is_empty() && !es.is_empty(), "{key}");
            assert_eq!(holes(en), holes(es), "{key}");
            assert!(TEXTS[..i].iter().all(|(other, ..)| other != key), "twice: {key}");
            // The quotation marks of each language.
            assert!(!en.contains(['«', '»']) && !es.contains(['“', '”']), "{key}");
        }
        assert_eq!(Locale::Es.panel("pause"), "Pausar");
        assert_eq!(Locale::En.panel_texts()["saved"], "Saved");
    }

    /// What the page asks for is here, and nothing here is left over.
    #[test]
    fn the_page_and_the_texts_go_together() {
        // `t('key')`, and not the end of another name, such as `split('…')`.
        let calls = PAGE.match_indices("t('").filter(|(at, _)| !PAGE[..*at].ends_with(|c: char| c.is_alphanumeric()));
        let asked: Vec<&str> = calls.filter_map(|(at, call)| PAGE[at + call.len()..].split_once('\'').map(|(key, _)| key)).collect();
        assert!(asked.len() > 50, "{}", asked.len());
        for key in &asked {
            assert!(TEXTS.iter().any(|(k, ..)| k == key), "the page asks for {key}");
        }
        for (key, ..) in TEXTS {
            let quoted = [format!("'{key}'"), format!("\"{key}\"")];
            let used = quoted.iter().any(|q| PAGE.contains(q.as_str()) || SERVER.iter().any(|s| s.contains(q.as_str())));
            assert!(used, "nobody asks for {key}");
        }
    }

    #[test]
    fn a_screen_is_named_by_its_place() {
        assert_eq!(Locale::Es.place("bottom right").as_deref(), Some("Abajo a la derecha"));
        assert_eq!(Locale::En.place("second from the left").as_deref(), Some("Second from the left"));
        assert_eq!(Locale::Es.place(""), None);
        // One that is not in the table goes by its own name.
        assert_eq!(Locale::Es.place("third from the top"), None);
    }
}
