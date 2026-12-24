//! The apps by the names that people give them.

use super::link::App;

/// Those of Apple, as they are called in the languages that the phone is not in: whoever has it in English also says «Ajustes».
const OF_APPLE: &[(&str, &str)] = &[
    ("com.apple.preferences", "settings|ajustes|configuracion|configuracoes|definicoes|reglages|einstellungen|impostazioni"),
    ("com.apple.reminders", "reminders|recordatorios|rappels|erinnerungen|lembretes|promemoria"),
    ("com.apple.mobilecal", "calendar|calendario|calendrier|kalender"),
    ("com.apple.mobileaddressbook", "contacts|contactos|contatos|contatti|kontakte"),
    ("com.apple.mobilesms", "messages|mensajes|mensagens|messaggi|nachrichten"),
    ("com.apple.mobilephone", "phone|telefono|telephone|telefone|telefon"),
    ("com.apple.mobilemail", "mail|correo"),
    ("com.apple.maps", "maps|mapas|plans|karten|mappe"),
    ("com.apple.documentsapp", "files|archivos|arquivos|ficheiros|fichiers|dateien|file"),
    ("com.apple.mobileslideshow", "photos|fotos|foto"),
    ("com.apple.camera", "camera|appareil photo|kamera|fotocamera"),
    ("com.apple.mobilenotes", "notes|notas|notizen|note"),
    ("com.apple.mobiletimer", "clock|reloj|horloge|uhr|relogio|orologio"),
    ("com.apple.weather", "weather|tiempo|clima|meteo|wetter|tempo"),
    ("com.apple.calculator", "calculator|calculadora|calculatrice|calculette|rechner|calcolatrice"),
    ("com.apple.music", "music|musica|musique|musik"),
    ("com.apple.ibooks", "books|libros|livres|livros|libri|bucher"),
    ("com.apple.health", "health|salud|sante|saude|salute"),
    ("com.apple.news", "news|noticias"),
    ("com.apple.stocks", "stocks|bolsa|bourse|borsa|aktien"),
    ("com.apple.voicememos", "voice memos|notas de voz|dictaphone|gravador|memo vocali|sprachmemos"),
    ("com.apple.translate", "translate|traducir|traduire|traduzir|traduci|ubersetzen"),
    ("com.apple.findmy", "find my|buscar|localiser|dov e|wo ist"),
    ("com.apple.home", "home|casa|maison"),
];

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
/// the one whose name is the closest.
pub fn find(name: &str, installed: &[App]) -> Option<App> {
    let asked = words(name);
    let best = installed.iter().filter_map(|app| Some((likeness(&asked, app)?, app))).reduce(|a, b| if b.0 > a.0 { b } else { a });
    best.map(|(_, app)| app.clone())
}

fn likeness(asked: &[String], app: &App) -> Option<u32> {
    let called = words(&app.name);
    if asked.is_empty() || called.is_empty() {
        return None;
    }
    let id = app.id.to_lowercase();
    let abroad = || OF_APPLE.iter().filter(|(its, _)| *its == id).any(|(_, names)| names.split('|').any(|n| n == asked.join(" ")));
    if called == asked || words(&id) == asked {
        Some(4)
    } else if abroad() {
        Some(3)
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
            ("cat.notes", "Notes de la Laia"),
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
    fn one_that_is_not_there_is_not_another() {
        for said in ["Spotify", "", "  ", "Clocks and maps", "Notability"] {
            assert_eq!(found(said), None, "{said}");
        }
    }
}
