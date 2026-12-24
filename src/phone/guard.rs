//! What the phone is never used for, whatever the model writes: password managers, banks and wallets are neither seen nor touched, and
//! paying, buying or moving money is only for the person.

use std::collections::HashSet;
use std::sync::{LazyLock, RwLock};

use super::apps::words;
use super::link::Element;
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
    let is_one = KNOWN.contains(id.as_str()) || OF_THE_SYSTEM.contains(&id.as_str()) || sounds_like_one(&id, name);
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
    // In the tests this list is of the whole process, and others look at it.
    if !cfg!(test) {
        let all: Vec<String> = crate::config::current().blocked_apps.iter().chain(met.iter()).cloned().collect();
        crate::core::safety::block_also(&all);
    }
}

fn sounds_like_one(id: &str, name: &str) -> bool {
    // An app that is not of Apple cannot say that it is.
    if id.starts_with("com.apple.") {
        return false;
    }
    let is_one = |word: &String| IN_A_WORD.iter().any(|part| word.contains(part)) || A_WORD.contains(&word.as_str());
    words(id).iter().chain(words(name).iter()).any(is_one)
}

/// To press what begins like this pays, with up to three more words: «Pay», «Pay with card», «Pagar factura».
const PAYS: &[&str] = &[
    // English
    "pay", "buy now", "buy it now", "buy with", "place order", "place your order", "place my order", "submit order", "confirm order",
    "complete order", "confirm and pay", "complete purchase", "confirm purchase", "confirm payment", "make payment", "make a payment",
    "submit payment", "send payment", "start subscription", "send money", "transfer money", "make transfer", "confirm transfer",
    "send transfer", "withdraw money", "add money", "top up", "book and pay", "confirm uber", "confirm uberx", "request ride", "confirm ride",
    // Spanish
    "pagar", "paga ahora", "comprar ahora", "comprar ya", "comprar con", "compra ahora", "compra ya", "realizar pedido", "hacer pedido",
    "confirmar pedido", "finalizar pedido", "finalizar compra", "completar compra", "confirmar compra", "confirmar la compra", "confirmar pago",
    "confirmar el pago", "realizar pago", "confirmar y pagar", "enviar dinero", "hacer transferencia", "confirmar transferencia", "retirar dinero",
    "ingresar dinero", "anadir dinero", "reservar y pagar", "confirmar uber", "confirmar uberx", "pedir uber",
    // Portuguese
    "comprar agora", "compre agora", "finalizar a compra", "fazer pedido", "finalizar pedido", "confirmar pagamento", "enviar dinheiro",
    // French
    "payer", "acheter maintenant", "passer la commande", "passer commande", "valider la commande", "confirmer l achat",
    "confirmer le paiement", "commander et payer", "envoyer de l argent", "faire un don",
    // German
    "bezahlen", "jetzt kaufen", "jetzt bezahlen", "zahlungspflichtig bestellen", "kostenpflichtig bestellen", "kauf bestatigen",
    "zahlung bestatigen", "geld senden",
    // Italian
    "paga", "acquista ora", "compra ora", "effettua ordine", "invia ordine", "conferma acquisto", "conferma pagamento", "invia denaro",
];

/// These, only alone, with a number or with a price. «Buy milk» is a reminder, and «Subscribe to» is what channels say.
const BUYS: &[&str] = &[
    "buy", "purchase", "subscribe", "subscribe now", "transfer", "withdraw", "deposit", "donate", "donate now", "comprar", "compra", "suscribirse",
    "suscribirme", "suscribete", "transferir", "retirar", "recargar", "donar", "assinar", "assinar agora", "doar", "acheter", "s abonner",
    "transferer", "virer", "kaufen", "abonnieren", "uberweisen", "spenden", "acquista", "abbonati", "trasferisci", "dona",
];

/// These, only with a price: «Rent $3.99», «Continuar por 9,99 €».
const COSTS: &[&str] = &[
    "get", "order", "rent", "book", "unlock", "upgrade", "renew", "continue", "start", "try", "confirm", "join", "add", "obtener", "pedir",
    "alquilar", "reservar", "desbloquear", "mejorar", "renovar", "continuar", "empezar", "probar", "confirmar", "alugar", "louer", "reserver",
    "continuer", "leihen", "buchen", "weiter", "bestellen", "noleggia", "prenota", "continua",
];

/// Wherever a button says it.
const ANYWHERE: &[&str] = &["apple pay", "google pay", "paypal", "1 click", "swipe to pay", "slide to pay"];

const CURRENCIES: &[char] = &['$', '€', '£', '¥', '₹', '₩', '₽', '₺', '₴', '₪', '₫', '฿', '₱', '₦'];

/// Whether a touch there would pay, buy or move money. `lineage`: what is there, and what that is in. Only what one presses counts, and
/// not what it is in when that is a row or a field.
pub fn is_only_for_the_user(lineage: &[Element]) -> bool {
    let is_row = |e: &&Element| matches!(e.role.as_str(), "ListItem" | "Edit" | "CheckBox");
    let is_pressed = |e: &&Element| matches!(e.role.as_str(), "Button" | "Hyperlink" | "MenuItem");
    lineage.iter().take_while(|e| !is_row(e)).filter(is_pressed).any(|e| takes_money(&e.label))
}

fn takes_money(label: &str) -> bool {
    let said = words(label);
    let has_price = label.contains(CURRENCIES) && said.iter().any(|w| w.starts_with(|c: char| c.is_ascii_digit()));
    // Without the price or the number of things, and without the letters of a currency next to it: «US$ 4.99».
    let is_number = |w: &str| w.chars().all(|c| c.is_ascii_digit()) || (has_price && matches!(w, "us" | "usd" | "eur" | "mx" | "r"));
    let asks: Vec<&str> = said.iter().map(String::as_str).filter(|w| !is_number(w)).collect();
    if has_price && asks.is_empty() {
        // The button of a shop. Next to the name of something, a price only shows it.
        return true;
    }
    // How many words come after one of these phrases.
    let after = |phrases: &[&str]| {
        let rest = |phrase: &&str| {
            let phrase: Vec<&str> = phrase.split(' ').collect();
            asks.starts_with(&phrase).then(|| asks.len() - phrase.len())
        };
        phrases.iter().filter_map(rest).min()
    };
    let has = |phrase: &str| said.windows(phrase.split(' ').count()).any(|part| part.join(" ") == phrase);
    ANYWHERE.iter().any(|phrase| has(phrase))
        || after(PAYS).is_some_and(|more| more <= 3)
        || after(BUYS).is_some_and(|more| more == 0 || has_price)
        || (has_price && after(COSTS).is_some())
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
        }
    }

    #[test]
    fn only_the_person_pays() {
        for label in [
            "Buy",
            "Buy Now",
            "Pay",
            "Pay $12.99",
            "Pay with card",
            "$4.99",
            "US$ 4.99",
            "4,99 €",
            "Place your order",
            "Check out with Apple Pay",
            "Buy with  Pay",
            "Subscribe for $9.99/month",
            "Send money",
            "Comprar ahora",
            "COMPRAR",
            "Pagar 25,00 €",
            "Realizar pedido",
            "Confirmar compra",
            "Transferir",
            "Suscríbete",
            "Jetzt kaufen",
            "Kauf bestätigen",
            "Acheter",
            "S’abonner",
            "Finalizar compra",
            "Buy 2",
            "Rent $3.99",
            "Continuar por 9,99 €/mes",
            "Confirm UberX",
            "Subscribe",
        ] {
            assert!(is_only_for_the_user(&[at("Button", label)]), "{label}");
            assert!(is_only_for_the_user(&[at("Text", label), at("Hyperlink", label), at("Group", "")]), "{label}");
        }
    }

    #[test]
    fn what_only_talks_about_it_can_be_touched() {
        for label in [
            "Add to cart",
            "Add",
            "Done",
            "Payment methods",
            "Purchases",
            "Echo Dot, 5th generation, smart speaker, $49.99",
            "Buyer reviews of this product and more",
            "Subscriptions",
            "Transfer or Reset iPhone",
            "Subscribe to a channel",
            "Rent",
            "Continue",
            "Order again",
            "",
        ] {
            assert!(!is_only_for_the_user(&[at("Button", label)]), "{label}");
        }
        // A list of things to do.
        assert!(!is_only_for_the_user(&[at("Button", "Buy milk"), at("ListItem", "Buy milk")]));
        assert!(!is_only_for_the_user(&[at("Text", "Pay the rent"), at("ListItem", "Pay the rent")]));
        assert!(!is_only_for_the_user(&[at("Edit", "Pay the rent"), at("Button", "Pay the rent")]));
        assert!(!is_only_for_the_user(&[]));
    }
}
