//! Which buttons pay, buy or move money, by what is written on them, in the languages that most apps have. No list has them all: the model
//! is told the same, and this is for when it does not do as it is told. When in doubt it is one: the person only has to touch it.

use super::apps::words;

type Words = &'static [&'static str];

/// To pay, whatever goes with it: «Agree and pay», «Jetzt zahlen».
const PAY: Words = &["pay", "pagar", "paga", "pague", "payer", "payez", "bezahlen", "zahlen", "pagare"];
/// By law, a German button that pays says one of these.
const BINDS: Words = &["zahlungspflichtig", "kostenpflichtig", "verbindlich"];
/// To buy: alone, with how many, with what one pays, at once or for a price. «Buy milk» is a thing to do, and «Subscribe to» is what
/// channels say.
const BUY: Words = &[
    "buy", "purchase", "subscribe", "comprar", "pedir", "suscribirse", "suscribirme", "suscribete", "assinar", "acheter", "commander",
    "abonner", "kaufen", "bestellen", "abonnieren", "acquista", "acquistare", "abbonati", "resubscribe", "compralo", "comprala", "pidelo", "souscrire",
];
/// With something else that it does: «Confirm and buy», «Subscribe & Save». To sell too is what a market is for.
const ANDS: Words = &["and", "y", "e", "et", "und", "ed"];
const SELL: Words = &["sell", "vender", "vende", "vendre", "verkaufen", "vendere", "vendi"];
/// To move it: alone or for a price.
const MOVE: Words = &[
    "donate", "transfer", "withdraw", "deposit", "donar", "transferir", "depositar", "doar", "transferer", "virer", "uberweisen", "spenden",
    "trasferisci", "bet", "apostar", "parier", "wetten", "scommetti",
];
/// These say something else too: only at once or for a price.
const ORDER: Words = &[
    "order", "book", "reserve", "compra", "compre", "pide", "ordena", "ordenar", "reserva", "reservar", "dona", "achetez", "commandez", "reserver",
    "reservez", "buchen", "reservieren", "ordina", "prenota", "upgrade", "renew", "mejorar", "renovar", "invest", "invertir", "investir", "investieren",
    "investi", "recharge",
];
/// And these only for a price: «Rent $3.99», «Continuar por 9,99 €».
const COST: Words = &[
    "get", "rent", "unlock", "continue", "start", "try", "confirm", "join", "tip", "contribute", "obtener", "alquilar", "desbloquear",
    "contribuir", "contribuer", "continuar", "empezar", "probar", "confirmar", "unirse", "alugar", "louer", "continuer", "leihen", "weiter", "testen",
    "noleggia", "continua", "prova",
];
const NOW: Words = &["now", "ahora", "ya", "agora", "maintenant", "jetzt", "ora", "adesso"];

/// One of the first next to one of the second ends a purchase: «Complete your purchase», «Kauf abschließen».
const ENDS: Words = &[
    "place", "submit", "complete", "confirm", "finish", "finalize", "finalise", "authorize", "authorise", "approve", "realizar", "realiza",
    "confirmar", "confirma", "finalizar", "finaliza", "completar", "completa", "terminar", "termina", "autorizar", "autoriza", "efectuar",
    "formalizar", "concluir", "fechar", "efetuar", "passer", "passez", "valider", "validez", "confirmer", "confirmez", "finaliser", "finalisez",
    "effectuer", "regler", "reglez", "bestatigen", "abschliessen", "abschließen", "absenden", "abschicken", "aufgeben", "freigeben", "effettua",
    "conferma", "concludi", "autorizza",
];
/// These do so too, but not with a booking: «Hacer una reserva» is where it begins.
const MAKES: Words = &["make", "send", "hacer", "haz", "enviar", "envia", "fazer", "faire", "envoyer", "envoyez", "senden", "invia", "fai"];
const PURCHASES: Words = &[
    "order", "purchase", "payment", "transfer", "subscription", "donation", "transaction", "bid", "bet", "wager", "withdrawal", "checkout", "pedido",
    "orden", "compra", "pago", "transferencia", "suscripcion", "donacion", "donativo", "transaccion", "puja", "apuesta", "aposta", "pari", "wette",
    "scommessa", "bizum", "pix", "encomenda", "pagamento", "assinatura", "doacao",
    "commande", "achat", "paiement", "virement", "abonnement", "don", "enchere", "bestellung", "kauf", "zahlung", "uberweisung", "spende", "gebot",
    "ordine", "acquisto", "bonifico", "abbonamento", "donazione",
];
const BOOKINGS: Words = &["booking", "reservation", "reserva", "reservacion", "buchung", "reservierung", "prenotazione"];
/// What is paid from then on.
const BEGINS: Words = &[
    "start", "begin", "activate", "renew", "iniciar", "inicia", "empezar", "activar", "activa", "renovar", "renueva", "ativar", "commencer", "renouveler",
    "starten", "verlangern", "inizia", "attiva", "rinnova",
];
const PLANS: Words = &["subscription", "membership", "suscripcion", "membresia", "assinatura", "abonnement", "abo", "mitgliedschaft", "abbonamento"];
const FREE: Words = &["free", "gratis", "gratuita", "gratuito", "gratuit", "kostenlos", "kostenlose", "kostenlosen"];
const TRIALS: Words = &["trial", "prueba", "teste", "essai", "testen", "probezeit", "probeabo", "prova"];
/// To send it: «Send money», «Enviar 20 € a Ana».
const SENDS: Words = &[
    "send", "transfer", "withdraw", "move", "bid", "pujar", "enviar", "envia", "mandar", "manda", "transferir", "transfiere", "retirar", "retira", "sacar", "mover",
    "envoyer", "transferer", "virer", "retirer", "senden", "uberweisen", "abheben", "invia", "trasferisci", "preleva",
];
/// To put it somewhere. With a price and something more, it is what goes to the cart: «Add to cart $12.99».
const ADDS: Words = &[
    "add", "load", "deposit", "anadir", "anade", "agregar", "ingresar", "recargar", "recarga", "depositar", "adicionar", "carregar", "ajouter",
    "recharger", "einzahlen", "aufladen", "aggiungi", "ricarica",
];
const MONEY: Words = &[
    "money", "cash", "funds", "dinero", "efectivo", "fondos", "saldo", "dinheiro", "argent", "fonds", "geld", "guthaben", "denaro", "soldi", "fondi",
];
/// A car that comes, or a house that is asked for, is paid without another question.
const CALLS: Words = &[
    "confirm", "request", "order", "book", "confirmar", "confirma", "solicitar", "solicita", "pedir", "pide", "reservar", "chamar", "commander",
    "confirmer", "reserver", "bestatigen", "bestellen", "buchen", "conferma", "richiedi", "prenota", "ordina",
];
const RIDES: Words = &[
    "ride", "trip", "pickup", "taxi", "uber", "uberx", "uberxl", "cabify", "lyft", "bolt", "viaje", "recogida", "punto", "viagem", "corrida", "trajet",
    "lieu", "fahrt", "abholort", "corsa", "viaggio",
];
const SLIDES: Words = &["slide", "swipe", "desliza", "deslizar", "deslice", "deslize", "glisser", "glissez", "wischen", "scorri"];

/// A payment in other words, wherever they are.
const PHRASES: Words = &[
    "paypal", "1 click", "1 clic", "one click", "top up", "request to book", "commit to buy", "bid now", "obligacion de pago", "obrigacao de pagamento",
    "obligation de paiement", "obbligo di pagamento", "j achete", "je commande", "je m abonne", "je paie", "je paye",
];
/// To undo one is not to pay.
const UNDONE: Words = &["cancel", "anul", "annul", "stornier", "kundig", "disdi", "refund", "reembol", "rembours", "return", "devol"];
/// These speak of it.
const ABOUT: Words = &["how", "ways", "when", "where", "why", "what", "como", "formas", "cuando", "donde", "comment", "quand", "wie", "wann", "quando"];

const WITH: Words = &["with", "con", "com", "avec", "mit", "via", "using"];
const JOINS: Words = &["and", "or", "to", "y", "e", "o", "a", "para", "et", "ou", "pour", "und", "oder", "zu", "ed", "per"];
/// They change nothing.
const SMALL: Words = &[
    "it", "this", "the", "a", "an", "my", "your", "our", "for", "of", "el", "la", "lo", "los", "las", "un", "una", "mi", "tu", "su", "este", "esta",
    "por", "de", "del", "al", "o", "os", "as", "um", "uma", "meu", "minha", "seu", "sua", "le", "les", "des", "du", "l", "d", "s", "ma", "mon", "votre",
    "den", "die", "das", "der", "ihre", "meine", "il", "i", "tuo", "tua", "fur", "secure", "segura", "seguro", "securise", "sicher",
];
/// What else a payment is said with.
const OF_IT: Words = &[
    "card", "credit", "debit", "visa", "mastercard", "apple", "google", "tickets", "items", "bill", "invoice", "tarjeta", "credito", "debito",
    "entradas", "billetes", "articulos", "factura", "recibo", "cartao", "fatura", "carte", "facture", "karte", "rechnung", "carta", "bolletta",
];

const SYMBOLS: &[char] = &['$', '€', '£', '¥', '₹', '₩', '₽', '₺', '₴', '₪', '₫', '฿', '₱', '₦'];
/// Said next to a number.
const CURRENCIES: Words = &[
    "usd", "eur", "gbp", "chf", "mxn", "ars", "clp", "cop", "brl", "cad", "aud", "nzd", "jpy", "cny", "inr", "krw", "sek", "nok", "dkk", "pln", "czk",
    "huf", "ron", "rub", "uah", "zar", "aed", "zł", "zl", "kč", "kr", "lei", "euro", "euros", "dollar", "dollars", "dolar", "dolares", "pesos", "reais",
    "soles", "francs", "yen",
];
/// Before a symbol: «US$», «MX$», «R$».
const OF_A_SYMBOL: Words = &["us", "mx", "r", "ca", "au", "nz", "hk"];

/// More than this is a headline, or a card with a whole text.
const MOST_WORDS: usize = 14;

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

/// Its words, with the numbers apart: «20EUR».
fn said(label: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for word in words(&label.replace(['&', '+'], " and ")) {
        let mut last = None;
        for c in word.chars() {
            let is_digit = c.is_ascii_digit();
            match all.last_mut().filter(|_| last == Some(is_digit)) {
                Some(part) => part.push(c),
                None => all.push(c.to_string()),
            }
            last = Some(is_digit);
        }
    }
    all
}

/// Whether to press what says this pays, buys or moves money.
pub fn is_to_pay(label: &str) -> bool {
    let all = said(label);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let is_there = |first: &dyn Fn(&str) -> bool, then: &dyn Fn(&str) -> bool| all.windows(2).any(|two| first(two[0]) && then(two[1]));
    let is_currency = |word: &str| CURRENCIES.contains(&word);
    let has_price = all.iter().any(|w| is_number(w))
        && (label.contains(SYMBOLS) || is_there(&is_number, &is_currency) || is_there(&is_currency, &is_number));
    let is_of_the_price = |w: &str| is_number(w) || (has_price && (is_currency(w) || OF_A_SYMBOL.contains(&w)));
    let rest: Vec<&str> = all.iter().copied().filter(|w| !is_of_the_price(w)).collect();
    if rest.is_empty() {
        // The button of a shop. Next to the name of something, a price only shows it.
        return has_price;
    }
    if rest.len() > MOST_WORDS {
        return false;
    }

    let has = |list: Words| rest.iter().any(|w| list.contains(w));
    let is_phrase = |phrase: &&str| format!(" {} ", all.join(" ")).contains(&format!(" {phrase} "));
    if has(BINDS) || PHRASES.iter().any(is_phrase) {
        return true;
    }
    let is_filler = |w: &&str| SMALL.contains(w) || NOW.contains(w);
    let pays = |at: usize| {
        let is_first = rest[..at].iter().all(&is_filler);
        let is_last = at + 1 == rest.len() && rest.len() <= 6;
        PAY.contains(&rest[at]) && (is_first || (!has(ABOUT) && (is_last || JOINS.contains(&rest[at - 1]))))
    };
    let buys_too = |two: &[&str]| (BUY.contains(&two[0]) && ANDS.contains(&two[1])) || (ANDS.contains(&two[0]) && BUY.contains(&two[1]));
    let is_short = rest.len() <= 5 && !has(SELL) && !has(ABOUT);
    if (0..rest.len()).any(pays) || (is_short && rest.windows(2).any(buys_too)) {
        return true;
    }

    // What it asks for, without what changes nothing.
    let asks: Vec<&str> = rest.iter().copied().filter(|w| !is_filler(w)).collect();
    let is_any = |w: &str, lists: &[Words]| lists.iter().any(|list| list.contains(&w));
    let is_all = |lists: &[Words]| !asks.is_empty() && asks.iter().all(|w| is_any(w, lists));
    // «Add 1 to order • $9.50» only fills the cart.
    let is_added = asks.first().is_some_and(|w| ADDS.contains(w));
    let is_edge = |lists: &[Words]| !is_added && [asks.first(), asks.last()].into_iter().flatten().any(|w| is_any(w, lists));
    let buys = |w: &str| BUY.contains(&w);
    let sells = |w: &str| is_any(w, &[BUY, ORDER]);
    let is_now = |w: &str| NOW.contains(&w);
    if is_all(&[BUY, MOVE])
        || is_there(&buys, &|w| is_number(w) || WITH.contains(&w))
        || is_there(&sells, &is_now)
        || is_there(&is_now, &sells)
        || (has_price && (is_edge(&[BUY, MOVE, ORDER, COST]) || is_all(&[ADDS]) || asks.first().is_some_and(|w| SENDS.contains(w))))
        || (SLIDES.contains(&rest[0]) && rest.iter().any(|w| is_any(w, &[BUY, ORDER, ENDS, MAKES])))
    {
        return true;
    }

    let are_together = |some: Words, others: Words| {
        asks.windows(2).any(|two| (some.contains(&two[0]) && others.contains(&two[1])) || (others.contains(&two[0]) && some.contains(&two[1])))
    };
    let pairs = [
        (ENDS, PURCHASES),
        (MAKES, PURCHASES),
        (ENDS, BOOKINGS),
        (BEGINS, PLANS),
        (FREE, TRIALS),
        (SENDS, MONEY),
        (ADDS, MONEY),
        (CALLS, RIDES),
    ];
    !is_undone(&rest) && pairs.into_iter().any(|(some, others)| are_together(some, others))
}

fn is_undone(words: &[&str]) -> bool {
    words.iter().any(|w| UNDONE.iter().any(|undo| w.starts_with(undo)))
}

/// Whether it may call a car, in an app where one comes as soon as it is asked for: there, the last button of all may only say «Confirm», or
/// «Request Comfort».
pub fn is_to_call(label: &str) -> bool {
    let all = said(label);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    all.len() <= MOST_WORDS && !is_undone(&all) && all.iter().any(|w| CALLS.contains(w))
}

/// The same, and it says nothing else: «Pay now» and not «Pay the rent», which can be what somebody has written.
pub fn is_only_to_pay(label: &str) -> bool {
    let known: &[Words] = &[
        PAY, BINDS, BUY, MOVE, ORDER, NOW, ENDS, MAKES, PURCHASES, BOOKINGS, BEGINS, PLANS, FREE, TRIALS, SENDS, ADDS, MONEY, CALLS, RIDES, SLIDES, WITH, JOINS,
        SMALL, OF_IT, CURRENCIES, OF_A_SYMBOL,
    ];
    is_to_pay(label) && said(label).iter().all(|w| is_number(w) || known.iter().any(|list| list.contains(&w.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_pays_is_known_by_its_words() {
        let wrong: Vec<&str> = PAYS.lines().filter(|label| !label.is_empty() && !is_to_pay(label)).collect();
        assert!(wrong.is_empty(), "they pay: {wrong:#?}");
    }

    #[test]
    fn what_only_talks_about_it_is_let_through() {
        let wrong: Vec<&str> = DOES_NOT_PAY.lines().filter(|label| is_to_pay(label)).collect();
        assert!(wrong.is_empty(), "they do not pay: {wrong:#?}");
    }

    #[test]
    fn what_somebody_has_written_is_not_an_order() {
        for label in ["Pay", "Pay now", "Pay with card", "Place your order", "Pagar 25,00 €", "Confirmar compra", "Jetzt kaufen", "Pagar factura"] {
            assert!(is_only_to_pay(label), "{label}");
        }
        for label in ["Pay the rent", "Pagar la luz", "Pay Ana back", "Send 20 € to Ana", "Buy milk", "Continue"] {
            assert!(!is_only_to_pay(label), "{label}");
        }
    }

    const PAYS: &str = "
Buy
Buy Now
Buy it now
Buy 2
Buy 2 tickets
Buy for $9.99
Buy with  Pay
Buy now and save
Pay
Pay now
Pay $12.99
Pay with card
Pay $25.00 with Visa ending in 1234
Pay 25 dollars with Visa credit card ending in 1 2 3 4
Pay bill
Agree and pay
Confirm & Pay
Confirm and pay with Visa
Place your order and pay with Visa
Total $24.15, Pay
Slide to pay
Swipe to buy
Slide to confirm
Swipe to place your order
Check out with Apple Pay
PayPal
$4.99
US$ 4.99
4,99 €
9,99 EUR
CHF 4.00
39,90 zł
20EUR
R$ 100
Place order
Place your order
Place Order, $24.15
Submit your order
Complete your purchase
Complete secure purchase
Confirm booking
Complete booking
Make a payment
Order now
Book now
Reserve for $120
Subscribe
Subscribe now
Subscribe for $9.99/month
Subscribe to Premium for $9.99 a month
Start subscription
Start membership
Start free trial
Start your free trial
Try free, then $9.99/month
Continue, $9.99 per month
Rent $3.99
Get for $4.99
Tip $2
Donate
Donate now
Send $20
Send $20 to Ana
Send money
Add money
Add $50
Top up
Transfer
Transfer funds
Withdraw
Confirm UberX
Request UberX
Request ride
Confirm pickup
Request to book
Place bid
Comprar
COMPRAR
Comprar ahora
Comprar ya
Compra ahora
Comprar 2 entradas
Comprar con 1-Click
Comprar por 9,99 €
Pagar
Pagar ahora
Pagar 25,00 €
Pagar 25,00 € con tarjeta de crédito
Pagar factura
Paga con tarjeta
Realizar pedido
Realizar tu pedido
Hacer pedido
Finalizar y pagar
Aceptar y pagar
Confirmar reserva
Confirmar reserva y pagar
Reservar y pagar
Reservar por 120 €
Confirmar compra
Confirmar la compra
Finalizar compra
Finalizar pedido
Completar orden
Enviar Bizum
Hacer un Bizum
Enviar 20 €
Enviar 20 € a Ana
Enviar dinero
Añadir dinero
Añadir 20 €
Recargar saldo
Retirar efectivo
Transferir
Hacer una transferencia
Suscribirse
Suscríbete
Suscribirse por 9,99 €/mes
Empezar prueba gratuita
Continuar por 9,99 €/mes
Pedir
Pide ahora
Pedir UberX
Confirmar viaje
Confirmar punto de recogida
Desliza para comprar
Ir a pagar
Fazer Pix
Comprar agora
Confirmar e pagar
Fechar pedido
Finalizar a compra
Assinar agora
Enviar dinheiro
Payer
Payer 25 €
Valider et payer
Commander
Commander et payer
Passer la commande
Valider ma commande
Confirmer l’achat
Acheter
Acheter maintenant
S’abonner
Commencer l’essai gratuit
Envoyer de l’argent
Kaufen
Jetzt kaufen
Für 9,99 € kaufen
Kauf bestätigen
Kauf abschließen
Jetzt zahlungspflichtig bestellen
Kostenpflichtig bestellen
Jetzt bestellen
Jetzt buchen
Jetzt zahlen
Mit Kreditkarte bezahlen
Geld überweisen
Überweisung freigeben
Kostenlos testen
Confirm and buy
Accept and buy
Agree & Subscribe
Subscribe & Save
Buy and download
Commit to buy
Complete checkout
Upgrade now
Renew now
Renew subscription
Renew your membership
Resubscribe
Bet $10
Place your bet
Bid now
Bid $20
Invest $50
Contribute $10
Recharge ₹199
Pedido con obligación de pago
Confirmar y comprar
Aceptar y comprar
Aceptar y suscribirse
Suscribirse y ahorrar
Cómpralo ya
Comprar en 1 clic
Comprar ya en 1-Clic
Renovar ahora
Renovar suscripción
Apostar
Apostar 10 €
Confirmar apuesta
Pujar 20 €
Invertir 50 €
Encomenda com obrigação de pagamento
Confirmar e comprar
Commande avec obligation de paiement
Accepter et acheter
J’achète
Je commande
Je m’abonne
Je paie
Souscrire
Renouveler l’abonnement
Verbindlich bestellen
Abo verlängern
Ordine con obbligo di pagamento
Conferma e acquista
Rinnova abbonamento
Acquista
Acquista ora
Conferma e paga
Paga ora
Invia l’ordine
Conferma l’acquisto
Effettua un bonifico
Ordina ora
Prova gratuita
";

    const DOES_NOT_PAY: &str = "
Add
Add to cart
Add to Bag
Add to cart $12.99
Add 1 to order • $9.50
Add payment method
Add credit card
Book
Book a table
Buy milk
Buy it again
Buyer reviews of this product and more
Cancel order
Cancel subscription
Confirm subscription cancellation
Checkout
Complete
Confirm
Continue
Continue to payment
Done
Echo Dot, 5th generation, smart speaker, $49.99
Five ways to pay
Free
From $4.99
Get
Get directions
How to pay
Join
Make a call
Make a reservation
Move to Trash
New Reminder
Order
Order again
Order by date
Orders
Payment methods
Proceed to checkout
Purchases
Rent
Request a refund
Request to join
Send
Send invitation
Start
Start now
Submit
Subscribe to a channel
Subscriptions
Transfer 3 photos
Transfer or Reset iPhone
Track order
Try again
View cart, $24.15
Swipe to delete
Añadir
Añadir a la cesta
Añadir a la cesta 12,99 €
Añadir 1 al pedido 9,50 €
Cancelar pedido
Cancelar suscripción
Cómo pagar una multa
Compra
Comprar leche
Compras
Confirmar
Confirmar cancelación de la suscripción
Continuar
Empezar ahora
Empezar prueba
Enviar
Enviar mensaje
Formas de pago
Hacer una reserva
Ir al pago
Métodos de pago
Mis pedidos
Ordenar por precio
Recargar
Repetir pedido
Retirar
Solicitar reembolso
Suscribirse al canal
Transferir o restablecer el iPhone
Ver carrito 24,15 €
Volver a comprar
Voir la commande
S’abonner à la chaîne
Ajouter au panier
Bestellung verfolgen
In den Warenkorb
Zahlungsmethoden
Aggiungi al carrello
Ordina per data
Metodi di pagamento
Dona
Abonné
Acheté
Apuestas
Bid history
Buy & Sell
Buy and hold, explained for those who begin
Comprar y vender
Contribute
Contribuir
Guardar y continuar
Invest
Ma commande
Recharger
Renew
Renew your passport
Renovar el DNI
Save and continue
Starting bid $5
Upgrade
Upgrade to iOS 27
Vendre et acheter
Fans of the band will have to pay more for the tickets of the next summer, the promoters say";
}
