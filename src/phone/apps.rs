//! The apps by the names that people give them.

use super::known;
use super::link::App;

/// Those of Apple, as they are called in the languages that the phone is not in: whoever has it in English also says «Ajustes».
const OF_APPLE: &[(&str, &str)] = &[
    ("com.apple.Preferences", "settings|ajustes|configuracion|configuracoes|definicoes|reglages|einstellungen|impostazioni"),
    ("com.apple.reminders", "reminders|recordatorios|rappels|erinnerungen|lembretes|promemoria"),
    ("com.apple.mobilecal", "calendar|calendario|calendrier|kalender"),
    ("com.apple.MobileAddressBook", "contacts|contactos|contatos|contatti|kontakte"),
    ("com.apple.MobileSMS", "messages|mensajes|mensagens|messaggi|nachrichten"),
    ("com.apple.mobilephone", "phone|telefono|telephone|telefone|telefon"),
    ("com.apple.mobilemail", "mail|correo"),
    ("com.apple.Maps", "maps|mapas|plans|karten|mappe"),
    ("com.apple.DocumentsApp", "files|archivos|arquivos|ficheiros|fichiers|dateien|file"),
    ("com.apple.mobileslideshow", "photos|fotos|foto"),
    ("com.apple.camera", "camera|appareil photo|kamera|fotocamera"),
    ("com.apple.mobilenotes", "notes|notas|notizen|note"),
    ("com.apple.mobiletimer", "clock|reloj|horloge|uhr|relogio|orologio"),
    ("com.apple.weather", "weather|tiempo|clima|meteo|wetter|tempo"),
    ("com.apple.calculator", "calculator|calculadora|calculatrice|calculette|rechner|calcolatrice"),
    ("com.apple.Music", "music|musica|musique|musik"),
    ("com.apple.iBooks", "books|libros|livres|livros|libri|bucher"),
    ("com.apple.Health", "health|salud|sante|saude|salute"),
    ("com.apple.news", "news|noticias"),
    ("com.apple.stocks", "stocks|bolsa|bourse|borsa|aktien"),
    ("com.apple.VoiceMemos", "voice memos|notas de voz|dictaphone|gravador|memo vocali|sprachmemos"),
    ("com.apple.Translate", "translate|traducir|traduire|traduzir|traduci|ubersetzen"),
    ("com.apple.findmy", "find my|buscar|localiser|dov e|wo ist"),
    ("com.apple.Home", "home|casa|maison"),
    ("com.apple.mobilesafari", "safari"),
    ("com.apple.AppStore", "app store"),
    ("com.apple.facetime", "facetime"),
    ("com.apple.podcasts", "podcasts"),
];
/// Nobody can take it off an iPhone: a list without it is one that iOS did not tell whole.
const ALWAYS_THERE: &str = "com.apple.Preferences";

/// Its words, without capitals, accents or what goes between them: what is said and what the phone shows differ in those.
pub fn words(text: &str) -> Vec<String> {
    let plain: String = text.chars().flat_map(char::to_lowercase).map(fold).collect();
    plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

fn fold(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// The one that is called so: with that name, that identifier or the name that it has in another language and, if there is none,
/// the one whose name is the closest. If iOS did not say which ones there are, one of Apple can be there all the same.
pub fn find(name: &str, installed: &[App]) -> Option<App> {
    let asked = words(name);
    let best = installed.iter().filter_map(|app| Some((likeness(&asked, app)?, app))).reduce(|a, b| if b.0 > a.0 { b } else { a });
    let is_whole = || installed.iter().any(|app| app.id == ALWAYS_THERE);
    best.map(|(_, app)| app.clone()).or_else(|| called_so(&asked).filter(|_| !is_whole()))
}

/// The one that everybody calls so, whether it is there or not.
fn called_so(asked: &[String]) -> Option<App> {
    of_apple(asked).or_else(|| known::find(asked).map(|(id, name)| App { id: id.into(), name: name.into() }))
}

fn of_apple(asked: &[String]) -> Option<App> {
    let called = asked.join(" ");
    let (id, _) = OF_APPLE.iter().find(|(_, names)| names.split('|').any(|name| name == called))?;
    Some(App { id: (*id).into(), name: called })
}

fn likeness(asked: &[String], app: &App) -> Option<u32> {
    let called = words(&app.name);
    if asked.is_empty() || called.is_empty() {
        return None;
    }
    if called == asked || words(&app.id) == asked {
        Some(5)
    } else if called.concat() == asked.concat() {
        // «ToDo» is To Do, unless there is one that is called just so.
        Some(4)
    } else if called_so(asked).is_some_and(|its| its.id.eq_ignore_ascii_case(&app.id)) {
        Some(3)
    } else if known::is_also(asked, &app.id) {
        Some(1)
    } else if known::is_another(asked, &app.id) {
        None
    } else if called.starts_with(asked) || asked.starts_with(&called) {
        // «WhatsApp Messenger» is WhatsApp, and «Outlook» is Microsoft Outlook, but less so.
        Some(2)
    } else {
        asked.iter().all(|word| called.contains(word)).then_some(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str) -> Option<String> {
        let installed = [
            ("com.apple.Preferences", "Settings"),
            ("com.apple.mobiletimer", "Clock"),
            ("com.apple.Bridge", "Watch"),
            ("com.apple.mobilenotes", "Notes"),
            ("com.apple.VoiceMemos", "Voice Memos"),
            ("net.whatsapp.WhatsApp", "WhatsApp"),
            ("com.microsoft.Office.Outlook", "Microsoft Outlook"),
            ("com.google.Maps", "Google Maps"),
            ("com.apple.Maps", "Maps"),
            ("cat.notes", "Notes de classe"),
        ]
        .map(|(id, name)| App { id: id.into(), name: name.into() });
        find(name, &installed).map(|app| app.id)
    }

    #[test]
    fn an_app_is_found_by_what_people_call_it() {
        for (said, id) in [
            ("Settings", "com.apple.Preferences"),
            ("ajustes", "com.apple.Preferences"),
            ("Réglages", "com.apple.Preferences"),
            ("com.apple.Preferences", "com.apple.Preferences"),
            ("Reloj", "com.apple.mobiletimer"),
            ("notas de voz", "com.apple.VoiceMemos"),
            ("WhatsApp Messenger", "net.whatsapp.WhatsApp"),
            ("outlook", "com.microsoft.Office.Outlook"),
            ("Google Maps", "com.google.Maps"),
            ("Mapas", "com.apple.Maps"),
            ("maps", "com.apple.Maps"),
            ("Notas", "com.apple.mobilenotes"),
        ] {
            assert_eq!(found(said).as_deref(), Some(id), "{said}");
        }
    }

    #[test]
    fn one_of_apple_is_found_where_ios_does_not_say_which_ones_there_are() {
        let some = [App { id: "net.whatsapp.WhatsApp".into(), name: "WhatsApp".into() }];
        let id = |name: &str| find(name, &some).map(|app| app.id);
        assert_eq!(id("Ajustes").as_deref(), Some("com.apple.Preferences"));
        assert_eq!(id("whatsapp").as_deref(), Some("net.whatsapp.WhatsApp"));
        assert_eq!(id("Notability"), None, "nobody knows its identifier");
        assert_eq!(found("Camera"), None, "that list is whole, and it is not in it");
    }

    /// Only what goes between their words tells them apart.
    #[test]
    fn of_two_that_are_called_nearly_the_same_it_is_the_one_that_is_said() {
        let phone = [("com.example.todo", "ToDo"), ("com.microsoft.to-do", "To Do")].map(|(id, name)| App { id: id.into(), name: name.into() });
        for name in ["To Do", "ToDo"] {
            assert_eq!(find(name, &phone).map(|app| app.name).as_deref(), Some(name));
        }
        assert_eq!(find("To Do", &phone[..1]).map(|app| app.name).as_deref(), Some("ToDo"), "if there is only that one");
    }

    #[test]
    fn one_that_is_not_there_is_not_another() {
        for said in ["Spotify", "", "  ", "Clocks and maps", "Notability"] {
            assert_eq!(found(said), None, "{said}");
        }
    }
}
