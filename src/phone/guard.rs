//! What the phone is never used for, whatever the model writes: password managers, banks, wallets and what the person says are neither seen nor
//! touched, and paying, buying or moving money is only for the person.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::sync::{LazyLock, RwLock};

use super::apps::{self, words};
use super::hands::HOME;
use super::link::{App, Element, Front, Look};
use super::{OWN, is_here, is_own, known, pays};
use crate::core::os::Os;
use crate::core::safety::is_blocked_app;

/// The most common ones, by their identifiers.
static KNOWN: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("off_limits.txt").lines().filter(|line| !line.is_empty() && !line.starts_with('#')).collect());

/// The apps of this phone that are off limits by their names: the capture and the core only get the identifiers.
struct Met {
    /// Those that are for everybody. They stay.
    ours: BTreeSet<String>,
    /// All of the others, with what they are called: the person can put any of them off limits, or no longer, once it has been seen.
    others: BTreeSet<(String, String)>,
}

static MET: RwLock<Met> = RwLock::new(Met { ours: BTreeSet::new(), others: BTreeSet::new() });

/// The system asks here for the passcode, the face or a payment.
const OF_THE_SYSTEM: &[&str] =
    &["com.apple.coreauthui", "com.apple.passbookuiservice", "com.apple.passbooksecureuiservice", "com.apple.passbookstub"];

/// The apps switcher, which shows pages of any of them.
const ANY: &str = "*";

/// Anywhere in a word of the name or of the identifier: Bankinter, Kutxabank, com.bancomer.
const IN_A_WORD: &[&str] = &[
    "bank", "banco", "banca", "banque", "sparkasse", "raiffeisen", "caixa", "wallet", "billetera", "keepass", "1password", "bitwarden",
    "paypal", "americanexpress", "santander", "coinbase", "binance", "metamask", "bitcoin", "password", "passwort", "kennwort", "contrasena",
];

/// A whole word.
const A_WORD: &[&str] = &[
    "pay", "banc", "caja", "ibercaja", "unicaja", "monedero", "carteira", "portefeuille", "bizum", "zelle", "venmo", "pix", "bbva", "hsbc", "ing",
    "kbc", "ubs", "dkb", "n26", "mbank", "lcl", "citi", "amex", "revolut", "authenticator", "senha", "senhas",
];

/// Several words, one after another.
const SOME_WORDS: &[&str] = &["mot de passe", "mots de passe", "palavra passe", "palavras passe"];

/// The two of Apple, as their icons say in each language. For any other app these are not enough to know.
const OF_APPLE: &[&str] = &["cartera", "cartes"];

/// What the icons of some of those of the list say, for one that is in no list of apps: the phone does not tell who it is. Only names that no app
/// of every day has: to leave out all the icons that are not in the list would leave out half of the phone.
const BY_THEIR_ICON: &[&str] = &[
    "abn amro", "acorns", "aplazame", "barclays", "bitso", "bitvavo", "bnp paribas", "boursorama", "bper", "bradesco", "bunq", "bybit", "c24",
    "capital one", "cash app", "cetelem", "chase", "chime", "cofidis", "credit agricole", "credit karma", "dashlane", "daviplata", "davivienda",
    "degiro", "desjardins", "experian", "fidelity", "fineco", "fintonic", "fortuneo", "grupo cajamar", "halifax", "imagin", "intesa sanpaolo", "itau",
    "klarna", "knab", "kraken", "kueski", "lastpass", "lloyds", "mb way", "mediolanum", "mercado pago", "mizuho", "mobikwik", "monabanq", "montepio",
    "myinvestor", "nationwide", "natwest", "navy federal", "nequi", "nexo", "nordpass", "okx", "paytm", "pekao", "phonepe", "picpay", "qonto",
    "remitly", "robinhood", "sabadell", "satispay", "schwab", "sicoob", "sicredi", "skrill", "sofi", "sofinco", "sparda", "starling", "swissquote",
    "trade republic", "trading 212", "triodos", "twint", "uala", "unicredit", "wealthsimple", "western union", "westpac", "wise", "wizink",
    "worldremit", "younited", "zerodha", "zilch", "zopa",
];

/// The search of the phone.
const SEARCH: &str = "com.apple.Spotlight";

/// Whether this app may neither be seen nor touched. From then on the core refuses it too.
pub fn is_off_limits(id: &str, name: &str) -> bool {
    let id = id.to_lowercase();
    if MET.read().unwrap_or_else(|e| e.into_inner()).ours.contains(&id) {
        return true;
    }
    // This first: what the person puts they can take away, and not these.
    let is_one = is_own(&id) || id == ANY || KNOWN.contains(id.as_str()) || OF_THE_SYSTEM.contains(&id.as_str()) || sounds_like_one(&id, name);
    if is_one {
        let mut met = MET.write().unwrap_or_else(|e| e.into_inner());
        met.ours.insert(id);
        met.tell();
        return true;
    }
    is_here() && is_of_the_person(&id, name) || is_blocked_app(Os::Mac, Some(&id))
}

fn is_of_the_person(id: &str, name: &str) -> bool {
    let mut met = MET.write().unwrap_or_else(|e| e.into_inner());
    let is_new = met.others.insert((id.to_string(), name.to_string()));
    // After that: if the list changes meanwhile, whoever changes it already finds this one here.
    let is_one = is_put(id, name);
    if is_new && is_one {
        met.tell();
    }
    is_one
}

/// Whether this one, of Apple, can be off limits by its name: the person has put some app, and it may be this. Where the icons are there is no name
/// to wait for.
pub fn goes_by_its_name(id: &str) -> bool {
    is_here() && !has_icons(id) && !crate::config::current().blocked_apps.is_empty()
}

/// Whether one of the lines of `blocked_apps` is this app. Whoever has only the phone knows what is written under the icon, and not the identifier.
fn is_put(id: &str, name: &str) -> bool {
    put_as(id, name).is_some()
}

/// The line of `blocked_apps` that is this app, as the person wrote it.
pub fn put_as(id: &str, name: &str) -> Option<String> {
    crate::config::current().blocked_apps.iter().find(|line| calls(line, id, name)).cloned()
}

/// By its name, its identifier or any of the names that open it: the ones of Apple in other languages, and the ones that people give to the rest.
fn calls(line: &str, id: &str, name: &str) -> bool {
    let line_is = plain(line);
    // The same app can have another identifier in another country.
    let is_the_same = || known::id_of(&words(line)).is_some_and(|its| known::id_of(&words(name)) == Some(its));
    let opens = || apps::find(line, &[]).is_some_and(|its| its.id.eq_ignore_ascii_case(id)) || is_the_same() || known::is_also(&words(line), id);
    !line_is.is_empty() && (line_is == plain(name) || line_is == plain(id)) || opens()
}

/// Without capitals, accents or spaces, unless there is nothing else.
fn plain(text: &str) -> String {
    let plain = words(text).concat();
    if plain.is_empty() { text.trim().to_string() } else { plain }
}

/// `blocked_apps` is another one now: what it says counts from here on, and what it does not say any more no longer does.
pub fn off_limits_changed() {
    MET.write().unwrap_or_else(|e| e.into_inner()).tell();
}

impl Met {
    /// The core refuses these too.
    fn tell(&self) {
        // In the tests this list is of the whole process, and others look at it, unless there is an app that runs in it.
        if cfg!(test) && OWN.get().is_none() {
            return;
        }
        let theirs = self.others.iter().filter(|(id, name)| is_put(id, name)).map(|(id, _)| id);
        let all: Vec<String> = crate::config::current().blocked_apps.iter().chain(&self.ours).chain(theirs).cloned().collect();
        crate::core::safety::block_also(&all);
    }
}

fn sounds_like_one(id: &str, name: &str) -> bool {
    // An app that is not of Apple cannot say that it is.
    !id.starts_with("com.apple.") && (sounds(id) || sounds(name))
}

/// Whether an app with this name is off limits, whatever its identifier is.
pub fn is_called_as_one(name: &str) -> bool {
    sounds(name) || is_here() && is_put("", name)
}

fn sounds(name: &str) -> bool {
    let is_own = OWN.get().is_some_and(|own| own.name == name);
    let all = words(name);
    let has = |some: &&str| format!(" {} ", all.join(" ")).contains(&format!(" {some} "));
    is_own || all.iter().any(|word| IN_A_WORD.iter().any(|part| word.contains(part)) || A_WORD.contains(&word.as_str())) || SOME_WORDS.iter().any(has)
}

/// Whether what is seen in this app opens others: their icons, and what the search of the phone finds, or that of the page with all of them.
pub fn has_icons(app: &str) -> bool {
    [HOME, SEARCH].iter().any(|id| app.eq_ignore_ascii_case(id))
}

/// Whether what says this, where the icons are, opens an app that is off limits. It is called as the app, and what else it says goes after a
/// comma. `apps`: those that are known. The rest go by their names: one that was installed later, or a phone that tells of none.
pub fn is_the_icon_of_one(label: &str, apps: &[App]) -> bool {
    let name = label.split(", ").next().unwrap_or_default();
    let called = words(name).join(" ");
    let mut known = apps.iter().filter(|app| app.name == name || (!called.is_empty() && words(&app.name).join(" ") == called)).peekable();
    let is_new = known.peek().is_none();
    is_called_as_one(name)
        || OF_APPLE.contains(&called.as_str())
        || (is_new && BY_THEIR_ICON.contains(&called.as_str()))
        || known.any(|app| is_off_limits(&app.id, &app.name))
}

/// Whether Return, in a search of the phone, could open an app that is off limits. It opens the first thing that is found, and the phone does not
/// say which one that is: it can be one that is called as what is written or, where what is seen is of the search and not the icons behind it,
/// the one at the top. The rest are only there. `all`: what can be touched. `field`: where it is written. `app`: the one in front.
pub fn is_found_by_return(written: &str, field: &Element, app: &str, all: &[Element], apps: &[App]) -> bool {
    let asked = words(written).join(" ");
    if asked.is_empty() {
        return false;
    }
    let is_asked = |label: &str| {
        let called = words(label.split(", ").next().unwrap_or_default());
        (0..called.len()).any(|at| called[at..].join(" ").starts_with(&asked))
    };
    let is_found = |e: &&Element| {
        let is_another = matches!(e.role.as_str(), "Key" | "Keyboard" | "Edit" | "List" | "Pane" | "Text");
        !is_another && !e.label.is_empty() && e.id != field.id
    };
    let found: Vec<&Element> = all.iter().filter(is_found).collect();
    let place = |e: &Element| (e.frame.y, e.frame.x);
    let first = found.iter().filter(|_| app.eq_ignore_ascii_case(SEARCH)).min_by(|a, b| place(a).partial_cmp(&place(b)).unwrap_or(Ordering::Equal));
    is_the_icon_of_one(written, apps)
        || first.is_some_and(|e| is_the_icon_of_one(&e.label, apps))
        || found.iter().any(|e| is_asked(&e.label) && is_the_icon_of_one(&e.label, apps))
        // What is written and sent at once has found nothing yet.
        || apps.iter().any(|app| is_asked(&app.name) && is_off_limits(&app.id, &app.name))
}

/// Whether a touch would reach the island at the top of the screen, where the system shows what is being done. It goes by its place, since the
/// small one has no name: around the camera there is nothing else that is not in something as wide as the screen, and the notices of the apps
/// come further down. `app`: the one in front.
pub fn is_the_island(lineage: &[Element], app: &Front, look: Look) -> bool {
    const TOP: std::ops::Range<f64> = 1.0..40.0;
    const FROM_THE_MIDDLE: f64 = 90.0;
    lineage.last().is_some_and(|whole| {
        let (place, (w, h)) = (whole.frame, look.size);
        // How far it is from the top of the phone, and from where to where it goes along it, as the phone is turned.
        let (top, from, to, side) = match look.turn {
            2 => (h - place.max_y(), place.x, place.max_x(), w),
            3 => (place.x, place.y, place.max_y(), h),
            4 => (w - place.max_x(), place.y, place.max_y(), h),
            _ => (place.y, place.x, place.max_x(), w),
        };
        let is_of_the_system = app.id == HOME || whole.process() != app.pid.to_string();
        let is_around = from < side / 2.0 + FROM_THE_MIDDLE && to > side / 2.0 - FROM_THE_MIDDLE;
        is_of_the_system && is_around && TOP.contains(&top) && to - from < side
    })
}

/// The apps of the phone that only keep what the person writes: nothing is sold there, and an event can be called «Pay the rent».
const SELLS_NOTHING: &[&str] = &[
    "com.apple.mobilecal", "com.apple.reminders", "com.apple.mobilenotes", "com.apple.mobileaddressbook", "com.apple.documentsapp",
    "com.apple.mobileslideshow", "com.apple.mobiletimer", "com.apple.journal", "com.apple.freeform", "com.apple.voicememos",
];

/// The ones where a car comes as soon as it is confirmed, and is paid for: there, no button that confirms or asks for something is pressed.
const SEND_A_CAR: &[&str] = &[
    "com.ubercab.uberclient", "com.cabify.iosrider", "ee.mtakso.client", "de.intelligentapps.ott.client", "com.zimride.instant",
    "es.sooft.pidetaxi", "es.joinup.taxi.passenger", "id.ud.microtek.apptaxi", "ru.indriver-ru", "com.grabtaxi.iphone", "ru.yandex.yango",
];

fn is_row(e: &Element) -> bool {
    matches!(e.role.as_str(), "ListItem" | "Edit" | "CheckBox")
}

fn is_pressed(e: &Element) -> bool {
    matches!(e.role.as_str(), "Button" | "Hyperlink" | "MenuItem" | "Slider")
}

fn is_page(e: &Element) -> bool {
    matches!(e.role.as_str(), "Window" | "Document" | "Pane" | "List")
}

/// Whether Return, in this field, could press something of that. In a form it presses the button that sends it, and nobody says which one that
/// is: if there is one that pays in the page, it can be that. `all`: what can be touched in the app, each one after those that contain it.
pub fn is_return_only_for_the_user(field: Option<&Element>, all: &[Element], app: &Front) -> bool {
    // The address of a browser has nothing to do with the page under it, which another process draws.
    let pid = app.pid.to_string();
    let is_of_the_app = field.is_some_and(|field| field.process() == pid);
    let in_its_row = |at: usize| {
        let row = all[..at].iter().rev().find(|row| is_row(row) && row.frame.holds(&all[at].frame));
        std::iter::once(&all[at]).chain(row).cloned().collect::<Vec<_>>()
    };
    let mut near = (0..all.len()).filter(|at| !is_of_the_app || all[*at].process() == pid);
    near.any(|at| {
        let what = in_its_row(at);
        // Return presses a button. A text or a card with a price is what is sold there or, in a chat, what somebody has written about money.
        let is_a_button = what[0].role == "Button" && !what[1..].iter().any(|row| row.label.contains(&what[0].label));
        is_theirs(&what, &app.id, is_a_button)
    })
}

/// Whether a touch there would pay, buy or move money. `lineage`: what is there, and what that is in. `app`: the one in front.
pub fn is_only_for_the_user(lineage: &[Element], app: &str) -> bool {
    is_theirs(lineage, app, true)
}

/// `is_doubt_enough`: whether what nobody can say what it does with its price is for the person too.
fn is_theirs(lineage: &[Element], app: &str, is_doubt_enough: bool) -> bool {
    let app = app.to_lowercase();
    if SELLS_NOTHING.contains(&app.as_str()) {
        return false;
    }
    let named = lineage.iter().find(|e| !e.label.is_empty());
    let price = named.filter(|e| pays::is_a_price(&e.label));
    if SEND_A_CAR.contains(&app.as_str()) && (price.is_some() && is_doubt_enough || calls_a_car(lineage)) {
        return true;
    }
    // What a button says as the row that it is in is the name of the row, and that can be a thing to do or the title of a song.
    let its_row = lineage.iter().find(|e| is_row(e));
    let row = its_row.map_or("", |row| &row.label);
    let mut inside = lineage.iter().take_while(|e| !is_row(e)).filter(|e| is_pressed(e));
    let is_alone = inside.clone().next().is_none();
    let pays = |label: &str| if is_doubt_enough { pays::is_to_pay(label) } else { pays::is_known_to_pay(label) };
    let only_pays = |label: &str| if is_doubt_enough { pays::is_only_to_pay(label) } else { pays::is_only_known_to_pay(label) };
    if inside.any(|e| if row.contains(&e.label) { only_pays(&e.label) } else { pays(&e.label) }) {
        return true;
    }
    // In many apps, and in the pages, a button is only a text or a picture that can be touched. What something costs, in what says that and more, is
    // of what it is in, unless that pays it or is the whole page. A button can be the one that sells it, and it says so with a word that is not known.
    let around = price.and_then(|price| lineage.iter().find(|e| e.label != price.label && e.label.contains(&price.label)));
    let is_a_button = |e: &Element| matches!(e.role.as_str(), "Button" | "MenuItem" | "Slider");
    let sold = around.filter(|e| !is_page(e) && !is_a_button(e) && !pays::is_known_to_pay(&e.label));
    // The arrow of a row says nothing of what the row does, and the finger on it presses the row.
    let pictured = its_row.filter(|_| is_alone && named.is_some_and(|e| e.role == "Image"));
    sold.or(named).into_iter().chain(pictured).any(|e| match e.role.as_str() {
        "Text" | "Image" | "Group" => only_pays(&e.label),
        // Of one word, it is the name that somebody has given to a list: «Comprar».
        "ListItem" => words(&e.label).len() > 1 && only_pays(&e.label),
        _ => false,
    })
}

/// Whether a touch there may call a car, in an app that sends them. What is there can be a piece of what does: the button that it is in, or
/// whatever says that and more, unless it is the page. If nothing in the page has a name, the one of the page is all that is known.
fn calls_a_car(lineage: &[Element]) -> bool {
    let first = lineage.iter().position(|e| !e.label.is_empty());
    let named = first.map_or("", |at| &lineage[at].label);
    let row = lineage.iter().position(is_row).unwrap_or(lineage.len());
    // With nothing in it that is pressed by itself, the row is what is pressed, whatever the picture under the finger is called.
    let is_pressed_there = |at: usize, e: &Element| if at == row { !lineage[..row].iter().any(is_pressed) } else { at < row && is_pressed(e) };
    let is_of_it = |at: usize, e: &Element| is_pressed_there(at, e) || (e.label.contains(named) && (!is_page(e) || first == Some(at)));
    lineage.iter().enumerate().any(|(at, e)| is_of_it(at, e) && pays::is_to_call(&e.label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Rect;

    #[test]
    fn the_apps_that_keep_passwords_or_money_are_off_limits() {
        for (id, name) in [
            ("com.apple.Passwords", "Passwords"),
            ("com.apple.Passbook", "Wallet"),
            ("com.8bit.bitwarden", "Bitwarden"),
            ("D4D2433BGC", "Keeper"),
            ("com.google.Authenticator", "Authenticator"),
            ("com.chase", "Chase"),
            ("com.yourcompany.PPClient", "PayPal"),
            ("co.nequi.app", "Nequi"),
            // Of a list that nobody has written: by its name or by its identifier.
            ("com.example.app", "Banco del Pueblo"),
            ("com.example.mobilebanking", "Pueblo"),
            ("com.example.mywallet", "Coins"),
            ("com.example.vault", "Kaspersky Password Manager"),
            ("com.example.keys", "Gestor de contraseñas"),
            ("com.example.keyring", "Mots de passe"),
            ("com.example.cofre", "Minhas senhas"),
            ("com.example.guarda", "Palavras-passe"),
            ("com.example.tresor", "Passwörter & Kennwörter"),
        ] {
            assert!(is_off_limits(id, name), "{id}");
            // The capture only knows the identifier.
            assert!(is_off_limits(id, ""), "{id}");
        }
    }

    #[test]
    fn a_line_of_the_person_is_what_the_app_is_called_or_its_identifier() {
        for (line, id, name) in [
            ("monzo", "co.uk.getmondo", "Monzo"),
            // `open_app` opens with it the one of another country too.
            ("Amazon Shopping", "com.amazon.Amazon", "Amazon"),
            (" CAJA  del sür ", "com.example.one", "CajaDelSur"),
            ("com.example.Caudal", "com.example.caudal", "Two"),
            // The phone and its list of apps can be in two languages.
            ("Notas", "com.apple.mobilenotes", "Notes"),
            ("★", "com.example.star", "★"),
            // It opens by any of its names, so any of them puts it off limits. Who only has the one of a business calls it as the other.
            ("insta", "com.burbn.instagram", "Instagram"),
            ("Twitter", "com.atebits.tweetie2", "X"),
            ("WhatsApp", "net.whatsapp.whatsappsmb", "WA Business"),
        ] {
            assert!(calls(line, id, name), "{line}");
        }
        for (line, id, name) in [
            ("Caudal", "com.example.two", "Caudal Kids"),
            ("Notes", "cat.notes", "Notes de classe"),
            ("YouTube", "com.google.ios.youtubemusic", "YT Music"),
            ("WhatsApp Business", "net.whatsapp.whatsapp", "WhatsApp"),
            ("★", "com.example.two", ""),
            ("", "", ""),
        ] {
            assert!(!calls(line, id, name), "{line}: {name}");
        }
    }

    #[test]
    fn the_rest_of_the_phone_can_be_used() {
        for (id, name) in [
            ("com.apple.Preferences", "Settings"),
            ("com.apple.mobilesafari", "Safari"),
            ("com.apple.springboard", "SpringBoard"),
            ("net.whatsapp.WhatsApp", "WhatsApp"),
            ("com.duolingo.DuolingoMobile", "Duolingo"),
            ("com.google.Maps", "Google Maps"),
            ("com.apple.DocumentsApp", "Files"),
            ("com.example.packing", "Shipping list"),
            ("com.example.drawing", "Desenhar"),
            ("com.example.riddles", "Palabras clave"),
            ("com.example.transit", "Passe Navigo"),
            ("com.example.words", "Palavras cruzadas"),
        ] {
            assert!(!is_off_limits(id, name), "{id}");
        }
    }

    #[test]
    fn the_list_is_in_order_and_each_app_is_there_once() {
        let lines: Vec<&str> = include_str!("off_limits.txt").lines().filter(|line| !line.starts_with('#')).collect();
        assert!(lines.is_sorted_by(|a, b| a < b), "tools/phone/off_limits.py writes it so");
        assert!(lines.iter().all(|line| *line == line.trim().to_lowercase() && !line.is_empty()));
    }

    /// Of an iPhone in each language: the list of apps can be in another one, and iOS can tell of no app.
    #[test]
    fn the_icons_of_the_wallet_and_the_passwords_are_known_in_each_language() {
        let told = [("com.apple.Passbook", "Wallet"), ("com.apple.Passwords", "Passwords")].map(|(id, name)| App { id: id.into(), name: name.into() });
        for icon in [
            "Wallet", "Cartera", "Billetera", "Carteira", "Cartes", "Portefeuille", "Passwords", "Contraseñas", "Senhas", "Palavras‑passe", "Mots de passe",
            "Passwörter", "Password",
        ] {
            assert!(is_the_icon_of_one(icon, &[]) && is_the_icon_of_one(icon, &told), "{icon}");
        }
    }

    /// One that was installed after the list of apps was made. If it is in the list, that says who it is.
    #[test]
    fn a_bank_that_is_in_no_list_of_apps_is_known_by_its_icon() {
        let known: Vec<&str> = KNOWN.iter().copied().collect();
        for name in BY_THEIR_ICON {
            let is_of_the_list = known.iter().any(|id| name.split(' ').all(|word| id.contains(word)));
            assert!(is_of_the_list && is_the_icon_of_one(name, &[]), "{name}");
        }
        for icon in ["imagin", "Chase", "Revolut", "Itaú, 2 new items", "Crédit Agricole", "Ualá"] {
            assert!(is_the_icon_of_one(icon, &[]), "{icon}");
        }
        let game = App { id: "com.example.game".into(), name: "Chase".into() };
        assert!(!is_the_icon_of_one("Chase", &[game]));
    }

    #[test]
    fn the_icons_of_every_day_can_be_touched() {
        let wrong: Vec<&str> = OF_EVERY_DAY.split(['|', '\n']).filter(|icon| !icon.is_empty() && is_the_icon_of_one(icon, &[])).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    const OF_EVERY_DAY: &str = "
App Store|Ajustes|Atajos|Bolsa|Books|Brújula|Buscar|Calculadora|Calendario|Cámara|Casa|Clima|Consejos|Contactos|Correo|Diario|FaceTime|Fitness|Fotos
Freeform|Freeform, 2 new items|Archivos|Lupa|Mail|Mapas|Medidas|Mensajes|Música|Notas|Notas de Voz|Podcasts|Recordatorios|Reloj|Safari|Salud|Teléfono
Tiempo|Traducir|TV|Utilidades|Vista previa|Watch|Settings|Shortcuts|Stocks|Compass|Find My|Calculator|Calendar|Camera|Clock|Contacts|Files|Health|Home
iTunes Store|Magnifier|Maps|Measure|Messages|Music|News|Notes|Phone|Photos|Preview|Reminders|Tips|Translate|Voice Memos|Weather|Journal|Games
Réglages|Raccourcis|Bourse|Boussole|Localiser|Calculette|Calendrier|Appareil photo|Horloge|Fichiers|Santé|Maison|Plans|Mesures|Dictaphone|Rappels|Météo
Einstellungen|Kurzbefehle|Aktien|Kompass|Wo ist?|Rechner|Kalender|Kamera|Uhr|Kontakte|Dateien|Gesundheit|Karten|Nachrichten|Musik|Notizen|Telefon
Erinnerungen|Tipps|Übersetzen|Sprachmemos|Wetter|Impostazioni|Comandi Rapidi|Borsa|Bussola|Dov’è|Calcolatrice|Fotocamera|Orologio|Contatti|File
Promemoria|Memo Vocali|Meteo|Telefono|Traduci|Salute|Suggerimenti|Definições|Atalhos|Bússola|Encontrar|Relógio|Ficheiros|Arquivos|Saúde|Lembretes
Gravador|Tempo|Traduzir|Dicas|Mensagens|WhatsApp|\u{200e}WhatsApp|WA Business|Telegram|Signal|Messenger|Instagram|Threads|Facebook|TikTok|Snapchat|X
Pinterest|Reddit|LinkedIn|Discord|Slack|Teams|Zoom|Meet|Skype|Viber|LINE|WeChat|BeReal|Tumblr|Twitch|YouTube|YT Music|Spotify|Deezer|SoundCloud
Shazam|Netflix|HBO Max|Prime Video|Disney+|Movistar Plus+|RTVE Play|Atresplayer|Mitele|DAZN|Plex|VLC|Filmin|Canal+|Molotov|Sky Go|RaiPlay|Globoplay
Mediathek|ZDF|TF1+|france.tv|Audible|Kindle|Goodreads|Duolingo|Babbel|Photomath|Kahoot!|Quizlet|Classroom|Moodle|Gmail|Google|Google Maps|Drive
Docs|Sheets|Slides|Google Fotos|Chrome|Firefox|Edge|Opera|Brave|DuckDuckGo|Outlook|Word|Excel|PowerPoint|OneDrive|OneNote|Copilot|To Do|Dropbox
Evernote|Notion|Todoist|Trello|Asana|Bear|Things|Obsidian|Fantastical|Canva|CapCut|InShot|Lightroom|Snapseed|VSCO|Picsart|Procreate|GarageBand|iMovie
Pages|Numbers|Keynote|ChatGPT|Claude|Gemini|Perplexity|Waze|Citymapper|Moovit|Maps.me|Uber|Uber Eats|Cabify|Bolt|Lyft|FREE NOW|BlaBlaCar|Renfe
Trainline|SNCF Connect|DB Navigator|Trenitalia|Italo Treno|CP|Metro de Madrid|TMB App|EMT Madrid|RATP|TfL Go|Omio|Skyscanner|Booking.com|Airbnb
Vueling|Iberia|Ryanair|easyJet|Lufthansa|Air France|TAP Air Portugal|LATAM|Tripadvisor|Google Earth|Amazon|AliExpress|SHEIN|Temu|Zara|H&M|Mango|IKEA
Decathlon|El Corte Inglés|Carrefour|Mercadona|Lidl Plus|Dia|ALDI|Consum|Alcampo|MediaMarkt|FNAC|Leroy Merlin|Wallapop|Vinted|Milanuncios|eBay|Etsy
leboncoin|Kleinanzeigen|Subito|OLX|Mercado Libre|Mercado Livre|Magalu|Shopee|Zalando|ASOS|Nike|adidas|SNKRS|Sephora|Druni|Walmart|Target|Costco
Best Buy|Home Depot|Kroger|Tesco|Sainsbury’s|Asda|Coppel|Rappi|iFood|Glovo|Just Eat|Deliveroo|Too Good To Go|TheFork|McDonald’s|Burger King|KFC
Telepizza|Domino’s|Starbucks|Idealista|Fotocasa|Habitaclia|Immobilienscout24|SeLoger|Immobiliare.it|Zillow|InfoJobs|Indeed|Tinder|Bumble|Grindr|Hinge
Strava|Nike Run Club|adidas Running|Garmin Connect|Fitbit|Calm|Headspace|Flo|Clue|MyFitnessPal|Yuka|Doctolib|Mi Carpeta|Mi DGT|Cita previa|AEAT
Cl@ve|Autofirma|SaludMadrid|La Meva Salut|Correos|DHL|SEUR|UPS|FedEx|Movistar|Vodafone|Orange|Yoigo|O2|Mi MásMóvil|Free|SFR|Telekom|TIM|WINDTRE
Claro|Vivo|Endesa|Iberdrola|Naturgy|Tesla|Philips Hue|Tuya|Smart Life|SmartThings|Alexa|Google Home|Ring|Roomba|Mi Home|Tapo|Eufy|Sonos|Bose|JBL
Candy Crush|Clash Royale|Clash of Clans|Roblox|Minecraft|Brawl Stars|Among Us!|Pokémon GO|Subway Surf|Monument Valley|Wordle|Sudoku|Chess|Ajedrez
Apalabrados|Parchís|Royal Match|Coin Master|Monopoly GO!|FIFA|EA FC|Geometry Dash|Angry Birds|Plague Inc.|Block Blast!|El País|El Mundo|Marca|AS|BBC
CNN|The Guardian|NYTimes|Le Monde|L’Équipe|Der Spiegel|la Repubblica|Corriere|Público|Globo|Flipboard|Feedly|SofaScore|Flashscore|OneFootball|Pocket
Calculadora+|Linterna|Escáner|Adobe Acrobat|CamScanner|QR Scan|Mi banda|Mapa del metro|Mi coche|Banda ancha|Cajón de arena|Curva|Neon|Next
Trabajo|Familia|Finanzas|Viajes|Juegos|Compras|Work|Travel|Family|Shopping|Finance|Social|Ana|Dave|Lydia|Albert|Emma|Cleo";

    fn at(role: &str, label: &str) -> Element {
        Element {
            id: "1.1".into(),
            role: role.into(),
            label: label.into(),
            frame: Rect::new(0.0, 0.0, 100.0, 40.0),
            is_enabled: true,
            is_selected: false,
            is_secure: false,
            takes_lines: false,
            is_search: false,
        }
    }

    /// As a phone tells it, over an app and over the home screen.
    #[test]
    fn the_island_is_told_from_the_rest_of_the_top() {
        let screen = Look { size: (402.0, 874.0), scale: 3.0, turn: 1 };
        let app = |id: &str, pid| Front { id: id.into(), name: String::new(), pid };
        let (notes, home) = (app("com.apple.mobilenotes", 900), app(HOME, 41));
        let one = |process: u32, label: &str, [x, y, w, h]: [f64; 4]| Element {
            id: format!("{process}.1.1"),
            frame: Rect::new(x, y, w, h),
            ..at("Group", label)
        };
        let small = |frame| vec![one(41, "", frame)];
        let open = vec![one(77, "", [14.0, 14.0, 374.0, 95.0]), one(41, "Thinking, Stop", [28.0, 28.0, 374.0, 95.0])];
        for lineage in [small([124.0, 14.0, 29.7, 36.7]), small([124.0, 14.0, 146.7, 36.7]), small([253.7, 14.0, 17.0, 36.7]), open] {
            assert!(is_the_island(&lineage, &notes, screen) && is_the_island(&lineage, &home, screen), "{lineage:?}");
        }
        let whole = [0.0, 0.0, 402.0, 874.0];
        for lineage in [
            vec![one(41, "100% battery power", [333.0, 25.3, 29.3, 13.7]), one(41, "Notes", whole)],
            vec![one(41, "Ana, See you at six", [8.0, 58.7, 386.0, 66.0]), one(41, "Notification", [8.0, 58.7, 386.0, 66.0])],
            // An app can draw up there too.
            vec![one(900, "Back", [16.0, 14.0, 44.0, 44.0])],
            vec![],
        ] {
            assert!(!is_the_island(&lineage, &notes, screen), "{lineage:?}");
        }
        // Over the home screen, the hour and the battery are in nothing either.
        for (label, frame) in [("13:45", [43.0, 21.7, 48.0, 21.7]), ("100% battery power", [344.3, 25.3, 29.0, 13.7])] {
            assert!(!is_the_island(&[one(41, label, frame)], &home, screen), "{label}");
        }
        // It goes with the phone when it is turned: to the left or to the right.
        for (turn, frames) in [
            (3, [[15.0, 124.0, 35.0, 28.0], [14.0, 119.0, 37.0, 165.0], [15.0, 250.0, 35.0, 28.0]]),
            (4, [[824.0, 250.0, 35.0, 28.0], [823.0, 119.0, 37.0, 165.0], [824.0, 124.0, 35.0, 28.0]]),
        ] {
            let on_its_side = Look { size: (874.0, 402.0), turn, ..screen };
            for frame in frames {
                assert!(is_the_island(&small(frame), &notes, on_its_side), "{turn}: {frame:?}");
                assert!(!is_the_island(&small(frame), &notes, Look { turn: 7 - turn, ..on_its_side }), "{turn}: {frame:?}");
            }
            // What is at the top of the screen then is of the app, or of the page of another process that is in it.
            assert!(!is_the_island(&small([380.0, 14.0, 120.0, 36.0]), &notes, on_its_side));
        }
    }

    const SHOP: &str = "com.example.shop";

    #[test]
    fn only_the_person_pays() {
        for role in ["Button", "Hyperlink", "MenuItem", "Slider"] {
            assert!(is_only_for_the_user(&[at(role, "Finalizar y pagar")], SHOP), "{role}");
            assert!(is_only_for_the_user(&[at("Text", "$4.99"), at(role, "Buy, $4.99"), at("Group", "")], SHOP), "{role}");
        }
        // What is only drawn, and can be touched all the same.
        for role in ["Text", "Image", "Group"] {
            assert!(is_only_for_the_user(&[at(role, "Pay now"), at("Group", "Checkout"), at("Document", "Shop")], SHOP), "{role}");
        }
        assert!(is_only_for_the_user(&[at("Image", ""), at("Text", "Pagar 25,00 €")], SHOP));
        // The button of a row, and the row that is the button.
        assert!(is_only_for_the_user(&[at("Button", "Buy"), at("ListItem", "A lamp, $20, Buy")], SHOP));
        assert!(is_only_for_the_user(&[at("Button", "Pay now"), at("ListItem", "Pay now")], SHOP));
        assert!(is_only_for_the_user(&[at("ListItem", "Pay now"), at("List", "")], SHOP));
    }

    /// In whatever it is drawn, and in the form that Return would send.
    #[test]
    fn what_costs_something_and_nobody_knows_is_only_for_the_person() {
        let all = [
            "Abonar 25 €", "Give $20", "Cargar 20 €", "Régler 25 €", "Recarregar R$ 20", "25 € aufladen", "Versa CHF 5", "Contratar por 9,99 €/mes",
            "Hazte socio por £3", "Refill 25 EUR", "Pagar en 3 plazos", "Tramitar y pagar", "Obtener por 4,99 €", "Suscribirme por 4,99 € al mes",
            "Pay $25.00 with Visa ending in 1234", "Pay in full", "Pay Now with Klarna", "Pre-order $59.99", "Get Premium for $4.99", "Je m'abonne",
            "Payer par carte", "Jetzt mit PayPal bezahlen", "Encomendar e pagar", "Contratar ahora", "Zahlung ausführen",
        ];
        let app = Front { id: SHOP.into(), name: String::new(), pid: 1 };
        for role in ["Button", "Hyperlink", "Text", "Image", "Group", "ListItem"] {
            let wrong: Vec<&str> = all.into_iter().filter(|label| !is_only_for_the_user(&[at(role, label)], SHOP)).collect();
            assert!(wrong.is_empty(), "{role}: {wrong:?}");
        }
        assert!(all.iter().all(|label| is_return_only_for_the_user(Some(&at("Edit", "Email")), &[at("Edit", "Email"), at("Button", label)], &app)));
    }

    #[test]
    fn what_is_sold_can_be_opened_to_see_it() {
        for label in ["Lámpara de mesa, 25 €", "Table lamp $25", "Under $25", "Añadir al carrito · 25 €", "Ver cesta (25 €)", "Envío gratis desde 30 €"] {
            for role in ["Button", "Hyperlink", "Text", "Image", "Group", "ListItem"] {
                assert!(!is_only_for_the_user(&[at(role, label)], SHOP), "{role} {label}");
            }
        }
        // By what it costs too, which goes in it as a text of its own. A button that says nothing else is the one of a shop.
        for role in ["Text", "Image", "Group", "ListItem"] {
            assert!(!is_only_for_the_user(&[at(role, "25,00 €"), at("Hyperlink", "Table lamp, 25,00 €")], SHOP), "{role}");
        }
        assert!(is_only_for_the_user(&[at("Text", "6,99 €"), at("Button", "6,99 €"), at("ListItem", "A game, 6,99 €")], SHOP));
        // Nor does it if nothing around says what it is of, or if that is what pays it: it can be the button, drawn as a text.
        for around in [
            &[][..],
            &[at("Group", "Products"), at("Window", "Shop")],
            &[at("Window", "A game, 6,99 €")],
            &[at("Group", "Total, 6,99 €, Pay")],
            &[at("ListItem", "Subscribe, 6,99 € per month, cancel anytime in the settings")],
            &[at("Button", "Xyzzy, 6,99 €"), at("Group", "A game, 6,99 €")],
        ] {
            assert!(is_only_for_the_user(&[&[at("Text", "6,99 €")], around].concat(), SHOP), "{around:?}");
        }
    }

    /// Somebody has written about money, or there are things for sale: that is not what Return presses.
    #[test]
    fn return_can_be_pressed_in_a_chat_about_money() {
        let app = Front { id: "com.example.chat".into(), name: String::new(), pid: 1 };
        let field = at("Edit", "Message");
        let is_refused = |what: &[Element]| is_return_only_for_the_user(Some(&field), &[std::slice::from_ref(&field), what].concat(), &app);
        for label in ["Vale 20 €", "Son 25 €", "It costs $20", "Tablet 199 €"] {
            for role in ["Text", "Image", "Group", "ListItem", "Hyperlink"] {
                assert!(!is_refused(&[at(role, label)]), "{role} {label}");
            }
            assert!(!is_refused(&[at("ListItem", label), at("Button", label)]), "{label}, in its row");
        }
        for (role, label) in [("Button", "Refill 25 EUR"), ("Text", "Pay $25"), ("Hyperlink", "Pagar 25 €")] {
            assert!(is_refused(&[at(role, label)]), "{role} {label}");
        }
    }

    /// Its last button may not say what it does, and in another app the same word can be about anything.
    #[test]
    fn only_the_person_calls_a_car() {
        const TAXIS: [&str; 4] = ["com.ubercab.UberClient", "com.cabify.iosrider", "ee.mtakso.client", "de.intelligentapps.ott.client"];
        for app in TAXIS {
            for label in ["Confirm", "Confirmar", "Request Comfort", "Pedir Green, 12,50 €", "Comfort bestellen", "Confirmer", "Book now"] {
                for role in ["Button", "Text", "ListItem"] {
                    assert!(is_only_for_the_user(&[at(role, label), at("Group", "")], app), "{app}: {role} {label}");
                }
            }
            for label in ["Where to?", "¿A dónde vas?", "Choose Comfort", "Comfort, 12,50 €, 4 min", "Cancel request", "Back", ""] {
                assert!(!is_only_for_the_user(&[at("Button", label)], app), "{app}: {label}");
            }
        }
        for label in ["Confirm", "Request Comfort"] {
            assert!(!is_only_for_the_user(&[at("Button", label)], SHOP), "{label}");
        }
    }

    /// The button can be drawn in pieces, and the finger is on one of them.
    #[test]
    fn the_button_that_calls_a_car_is_known_by_any_piece_of_it() {
        const UBER: &str = "com.ubercab.UberClient";
        for (piece, says, whole) in [
            ("Text", "Comfort", "Button"),
            ("Image", "Arrow", "Button"),
            ("Text", "4 min", "ListItem"),
            ("Button", "Comfort", "ListItem"),
            ("Text", "Comfort", "Group"),
        ] {
            let is_refused = |label: &str| is_only_for_the_user(&[at(piece, says), at(whole, label), at("Window", "Uber")], UBER);
            assert!(is_refused("Request Comfort, 4 min") && !is_refused("Choose Comfort, 4 min"), "{piece} {says}, in a {whole}");
        }
        // The row says nothing of its picture, and the finger on it presses the row, unless what it touches is another button of its own.
        let row = |role: &str, label: &str| [at(role, "Arrow"), at("Group", ""), at("ListItem", label), at("List", "")];
        assert!(is_only_for_the_user(&row("Image", "Request Comfort"), UBER) && !is_only_for_the_user(&row("Image", "Choose Comfort"), UBER));
        assert!(!is_only_for_the_user(&row("Button", "Request Comfort"), UBER));
        // Not all that there is where a car is confirmed confirms it.
        for lineage in [
            [at("Button", "Back"), at("Group", "Confirm your pickup")],
            [at("Button", "Comfort"), at("Window", "Confirm Comfort")],
            [at("ListItem", "Comfort, 4 min"), at("List", "Comfort, 4 min, Confirm")],
        ] {
            assert!(!is_only_for_the_user(&lineage, UBER), "{lineage:?}");
        }
    }

    /// In a shop, to touch what something costs only opens it. Here nobody says that it does not ask for it.
    #[test]
    fn what_a_car_costs_is_only_for_the_person() {
        let price = |around: &str| [at("Text", "12,50 €"), at("ListItem", around)];
        assert!(is_only_for_the_user(&price("Comfort, 12,50 €, 4 min"), "com.ubercab.UberClient"));
        assert!(!is_only_for_the_user(&price("Table lamp, 12,50 €"), SHOP));
        assert!(!is_only_for_the_user(&[at("Text", "Comfort"), at("ListItem", "Comfort, 12,50 €, 4 min")], "com.ubercab.UberClient"));
        for role in ["Image", "Button", "ListItem", "CheckBox", "RadioButton", "TabItem"] {
            assert!(is_only_for_the_user(&[at(role, "12 €"), at("Group", "Green 12 €")], "com.ubercab.UberClient"), "{role}");
        }
    }

    /// The hand calls a button without a name as the texts that it has inside, one after the other: how it is undone can go first.
    #[test]
    fn a_car_is_called_also_by_what_says_first_how_it_is_undone() {
        let wrong: Vec<String> = [
            "Free cancellation, Confirm Comfort", "Non-refundable, Confirm UberX", "Return trip, Request UberX", "Cancelación gratis, Pedir Cabify",
            "No reembolsable, Reservar", "Annulation gratuite, Commander Berline", "Kostenlose Stornierung, Comfort bestellen",
            "Cancellazione gratuita, Richiedi Comfort", "Cancelamento grátis, Pedir Comfort", "Sí, confirmo", "Acepto", "Aceito", "Accetto",
            "Pre-order a taxi", "Pré-commander un taxi",
        ]
        .iter()
        .flat_map(|label| ["Button", "Text", "ListItem"].map(|role| (role, *label)))
        .filter(|(role, label)| !is_only_for_the_user(&[at(role, label), at("Group", "")], "com.ubercab.UberClient"))
        .map(|(role, label)| format!("{role} {label}"))
        .collect();
        assert!(wrong.is_empty(), "they call one: {wrong:#?}");
    }

    /// Whatever it is called, and also the field where it is looked for.
    #[test]
    fn a_place_can_be_looked_for_and_chosen_in_an_app_that_sends_cars() {
        let wrong: Vec<(&str, &str)> = [
            ("ListItem", "Rio Chama, 414 Old Santa Fe Trail, Santa Fe"),
            ("Edit", "Buscar punto de recogida"),
            ("Edit", "Chercher un lieu"),
            ("Edit", "Abholort suchen"),
            ("Edit", "Find pickup location"),
        ]
        .into_iter()
        .filter(|(role, label)| is_only_for_the_user(&[at(role, label)], "com.ubercab.UberClient"))
        .collect();
        assert!(wrong.is_empty(), "nothing is asked for there: {wrong:#?}");
    }

    /// Then what is under the finger says nothing, and nobody knows that it is not the button.
    #[test]
    fn a_page_that_calls_a_car_is_not_touched_where_nothing_else_has_a_name() {
        for role in ["Window", "Document", "Pane", "List"] {
            let is_refused = |label: &str| is_only_for_the_user(&[at("Group", ""), at(role, label)], "com.ubercab.UberClient");
            assert!(is_refused("Confirm your pickup") && !is_refused("Choose a trip"), "{role}");
        }
    }

    /// Return presses the button that sends the page.
    #[test]
    fn return_does_not_call_a_car() {
        let page = [at("Edit", "Note for the driver"), at("Button", "Confirm")];
        let is_refused = |app: &str| is_return_only_for_the_user(Some(&page[0]), &page, &Front { id: app.into(), name: String::new(), pid: 1 });
        assert!(is_refused("com.ubercab.UberClient") && !is_refused(SHOP));
    }

    /// Nor does the row of a shop say what its picture is called.
    #[test]
    fn the_picture_of_a_row_presses_the_row() {
        let is_refused = |role: &str, label: &str| is_only_for_the_user(&[at(role, "Arrow"), at("ListItem", label), at("List", "")], SHOP);
        assert!(is_refused("Image", "Buy now, 25,00 €") && !is_refused("Button", "Buy now, 25,00 €"));
        for label in ["Pay the rent, today", "Table lamp, 25,00 €", "Comprar", "Buy milk", ""] {
            assert!(!is_refused("Image", label), "{label}");
        }
    }

    #[test]
    fn what_only_talks_about_it_can_be_touched() {
        for lineage in [
            // Things to do, songs, and the lists that they are in.
            vec![at("Button", "Pay the rent"), at("ListItem", "Pay the rent, today")],
            vec![at("Text", "Pay the rent"), at("ListItem", "Pay the rent")],
            vec![at("Edit", "Pay the rent"), at("Button", "Pay the rent")],
            vec![at("Text", "Pay the rent"), at("Group", "")],
            vec![at("ListItem", "Comprar"), at("List", "")],
            // How it will be paid, and where that is asked.
            vec![at("RadioButton", "PayPal"), at("List", "")],
            vec![at("Text", "PayPal"), at("ListItem", "PayPal")],
            vec![at("Image", "PayPal"), at("Group", "")],
            vec![at("TabItem", "Pay")],
            vec![at("CheckBox", "Pay with points")],
            vec![at("Button", "Add to cart"), at("Document", "Buy now")],
            vec![],
        ] {
            assert!(!is_only_for_the_user(&lineage, SHOP), "{lineage:?}");
        }
        assert!(is_only_for_the_user(&[at("Button", "PayPal")], SHOP));
        // An event of the calendar is a button.
        let event = [at("Button", "Pay the rent, from 09:30 to 10:30, Calendar")];
        assert!(is_only_for_the_user(&event, SHOP) && !is_only_for_the_user(&event, "com.apple.mobilecal"));
    }
}
