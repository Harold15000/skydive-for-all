//! What the phone is never used for, whatever the model writes: password managers, banks and wallets are neither seen nor touched, and
//! paying, buying or moving money is only for the person.

use std::collections::HashSet;
use std::sync::{LazyLock, RwLock};

use super::apps::words;
use super::hands::HOME;
use super::link::{Element, Front, Look};
use super::{OWN, is_own, pays};
use crate::core::os::Os;
use crate::core::safety::is_blocked_app;

/// The most common ones, by their identifiers.
static KNOWN: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("off_limits.txt").lines().filter(|line| !line.is_empty() && !line.starts_with('#')).collect());

/// Those of this phone that went by their names: the capture only gets the identifier.
static MET: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// The system asks here for the passcode, the face or a payment.
const OF_THE_SYSTEM: &[&str] =
    &["com.apple.coreauthui", "com.apple.passbookuiservice", "com.apple.passbooksecureuiservice", "com.apple.passbookstub"];

/// The apps switcher, which shows pages of any of them.
const ANY: &str = "*";

/// Anywhere in a word of the name or of the identifier: Bankinter, Kutxabank, com.bancomer.
const IN_A_WORD: &[&str] = &[
    "bank", "banco", "banca", "banque", "sparkasse", "raiffeisen", "caixa", "wallet", "billetera", "keepass", "1password", "bitwarden",
    "paypal", "americanexpress", "santander", "coinbase", "binance", "metamask", "bitcoin",
];

/// A whole word.
const A_WORD: &[&str] = &[
    "pay", "banc", "caja", "ibercaja", "unicaja", "monedero", "carteira", "portefeuille", "bizum", "zelle", "venmo", "pix", "bbva", "hsbc", "ing",
    "kbc", "ubs", "dkb", "n26", "mbank", "lcl", "citi", "amex", "revolut", "authenticator",
];

/// Whether this app may neither be seen nor touched. From then on the core refuses it too.
pub fn is_off_limits(id: &str, name: &str) -> bool {
    let id = id.to_lowercase();
    if is_blocked_app(Os::Mac, Some(&id)) || is_met(&id) {
        return true;
    }
    let is_one = is_own(&id) || id == ANY || KNOWN.contains(id.as_str()) || OF_THE_SYSTEM.contains(&id.as_str()) || sounds_like_one(&id, name);
    if is_one {
        meet(id);
    }
    is_one
}

fn is_met(id: &str) -> bool {
    MET.read().unwrap_or_else(|e| e.into_inner()).iter().any(|its| its == id)
}

fn meet(id: String) {
    let mut met = MET.write().unwrap_or_else(|e| e.into_inner());
    if met.contains(&id) {
        return;
    }
    met.push(id);
    // In the tests this list is of the whole process, and others look at it, unless there is an app that runs in it.
    if !cfg!(test) || OWN.get().is_some() {
        let all: Vec<String> = crate::config::current().blocked_apps.iter().chain(met.iter()).cloned().collect();
        crate::core::safety::block_also(&all);
    }
}

fn sounds_like_one(id: &str, name: &str) -> bool {
    // An app that is not of Apple cannot say that it is.
    !id.starts_with("com.apple.") && (is_called_as_one(id) || is_called_as_one(name))
}

/// Whether an app with this name is off limits, whatever its identifier is.
pub fn is_called_as_one(name: &str) -> bool {
    let is_own = OWN.get().is_some_and(|own| own.name == name);
    is_own || words(name).iter().any(|word| IN_A_WORD.iter().any(|part| word.contains(part)) || A_WORD.contains(&word.as_str()))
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
    near.any(|at| is_only_for_the_user(&in_its_row(at), &app.id))
}

/// Whether a touch there would pay, buy or move money. `lineage`: what is there, and what that is in. `app`: the one in front.
pub fn is_only_for_the_user(lineage: &[Element], app: &str) -> bool {
    let app = app.to_lowercase();
    if SELLS_NOTHING.contains(&app.as_str()) {
        return false;
    }
    let is_pressed = |e: &&Element| matches!(e.role.as_str(), "Button" | "Hyperlink" | "MenuItem" | "Slider");
    // What a button says as the row that it is in is the name of the row, and that can be a thing to do or the title of a song.
    let row = lineage.iter().find(|e| is_row(e)).map_or("", |row| &row.label);
    let mut inside = lineage.iter().take_while(|e| !is_row(e)).filter(is_pressed);
    if inside.any(|e| if row.contains(&e.label) { pays::is_only_to_pay(&e.label) } else { pays::is_to_pay(&e.label) }) {
        return true;
    }
    // In many apps, and in the pages, a button is only a text or a picture that can be touched.
    let named = lineage.iter().find(|e| !e.label.is_empty());
    named.is_some_and(|e| match e.role.as_str() {
        _ if SEND_A_CAR.contains(&app.as_str()) && pays::is_to_call(&e.label) => true,
        "Text" | "Image" | "Group" => pays::is_only_to_pay(&e.label),
        // Of one word, it is the name that somebody has given to a list: «Comprar».
        "ListItem" => words(&e.label).len() > 1 && pays::is_only_to_pay(&e.label),
        _ => false,
    })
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
        ] {
            assert!(is_off_limits(id, name), "{id}");
            // The capture only knows the identifier.
            assert!(is_off_limits(id, ""), "{id}");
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
            vec![at("TabItem", "Pay")],
            vec![at("CheckBox", "Pay with points")],
            vec![at("Button", "Add to cart"), at("Document", "Buy now")],
            vec![],
        ] {
            assert!(!is_only_for_the_user(&lineage, SHOP), "{lineage:?}");
        }
        // An event of the calendar is a button.
        let event = [at("Button", "Pay the rent, from 09:30 to 10:30, Calendar")];
        assert!(is_only_for_the_user(&event, SHOP) && !is_only_for_the_user(&event, "com.apple.mobilecal"));
    }
}
