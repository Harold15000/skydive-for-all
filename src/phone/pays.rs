//! Which buttons pay, buy or move money, by what is written on them, in the languages that most apps have. No list has them all: the model
//! is told the same, and this is for when it does not do as it is told. When in doubt it is one: the person only has to touch it.

use super::apps::words;

type Words = &'static [&'static str];

/// To pay, whatever goes with it: «Agree and pay», «Jetzt zahlen».
const PAY: Words = &["pay", "pagar", "paga", "pague", "payer", "payez", "bezahlen", "zahlen", "pagare", "prepay"];
/// By law, a German button that pays says one of these.
const BINDS: Words = &["zahlungspflichtig", "kostenpflichtig", "verbindlich"];
/// To buy: alone, with how many, with what one pays, at once or for a price. «Buy milk» is a thing to do, and «Subscribe to» is what
/// channels say.
const BUY: Words = &[
    "buy", "purchase", "subscribe", "comprar", "pedir", "suscribirse", "suscribirme", "suscribete", "assinar", "acheter", "commander", "abonner",
    "kaufen", "bestellen", "abonnieren", "acquista", "acquistare", "abbonati", "resubscribe", "compralo", "comprala", "pidelo", "pedilo", "souscrire",
    "preorder", "abonar", "adquirir", "encomendar", "subscrever", "precommander", "vorbestellen", "preordina",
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
    "reservez", "buchen", "reservieren", "ordina", "prenota", "pedi", "upgrade", "renew", "mejorar", "renovar", "invest", "invertir", "investir",
    "investieren", "investi", "recharge", "give", "hire", "contratar", "contrata", "adquiere", "abona", "assine", "contrate", "regler", "reglez",
    "mieten",
];
/// And these only for a price: «Rent $3.99», «Continuar por 9,99 €».
const COST: Words = &[
    "get", "rent", "unlock", "continue", "start", "try", "confirm", "join", "tip", "contribute", "obtener", "alquilar", "desbloquear", "contribuir",
    "contribuer", "continuar", "empezar", "probar", "confirmar", "unirse", "alugar", "louer", "continuer", "leihen", "ausleihen", "weiter", "testen",
    "noleggia", "continua", "prova", "extend", "settle", "accept", "approve", "authorize", "authorise", "sponsor", "pledge", "aceptar", "autorizar",
    "confirma", "financiar", "liquidar", "saldar", "aportar", "aporta", "apadrinar", "apadrina", "colaborar", "colabora", "ampliar", "prorrogar",
    "aceitar", "apoiar", "donner", "donnez", "passer", "passez", "devenir", "devenez", "accepter", "valider", "validez", "confirmer", "confirmez",
    "obtenir", "prolonger", "financer", "souscrivez", "bestatigen", "freigeben", "begleichen", "verlangern", "losen", "finanzieren", "iscriviti",
    "conferma", "autorizza", "accetta", "ottieni", "versa", "salda", "sostieni", "finanzia", "refill", "boost", "checkout", "become", "hazte",
    "extender", "prolongar", "desbloquea", "debloquer", "debloquez", "freischalten", "entsperren", "sblocca", "diventa", "seja",
];
const NOW: Words = &["now", "ahora", "ya", "agora", "ja", "maintenant", "jetzt", "ora", "adesso", "subito"];

/// One of the first next to one of the second ends a purchase: «Complete your purchase», «Kauf abschließen».
const ENDS: Words = &[
    "place", "submit", "complete", "confirm", "finish", "finalize", "finalise", "authorize", "authorise", "approve", "realizar", "realiza",
    "confirmar", "confirma", "finalizar", "finaliza", "completar", "completa", "terminar", "termina", "autorizar", "autoriza", "efectuar",
    "formalizar", "concluir", "fechar", "efetuar", "passer", "passez", "valider", "validez", "confirmer", "confirmez", "finaliser", "finalisez",
    "effectuer", "regler", "reglez", "regle", "bestatigen", "abschliessen", "abschließen", "absenden", "abschicken", "aufgeben", "abgeben",
    "freigeben", "ausfuhren", "effettua", "conferma", "concludi", "autorizza",
];
/// These do so too, but not with a booking: «Hacer una reserva» is where it begins.
const MAKES: Words = &["make", "send", "hacer", "haz", "enviar", "envia", "fazer", "faire", "envoyer", "envoyez", "senden", "invia", "fai"];
const PURCHASES: Words = &[
    "order", "purchase", "payment", "transfer", "subscription", "donation", "transaction", "bid", "bet", "wager", "withdrawal", "checkout", "pedido",
    "orden", "compra", "pago", "transferencia", "suscripcion", "donacion", "donativo", "transaccion", "puja", "apuesta", "aposta", "pari", "wette",
    "scommessa", "bizum", "pix", "encomenda", "pagamento", "assinatura", "doacao", "commande", "achat", "paiement", "virement", "abonnement", "don",
    "enchere", "bestellung", "kauf", "zahlung", "uberweisung", "spende", "gebot", "ordine", "acquisto", "bonifico", "abbonamento", "donazione", "abo",
];
const BOOKINGS: Words = &["booking", "reservation", "reserva", "reservacion", "buchung", "reservierung", "prenotazione"];
/// What is paid from then on.
const BEGINS: Words = &[
    "start", "begin", "activate", "renew", "iniciar", "inicia", "empezar", "activar", "activa", "renovar", "renueva", "ativar", "commencer",
    "renouveler", "starten", "verlangern", "inizia", "attiva", "rinnova",
];
const PLANS: Words = &["subscription", "membership", "suscripcion", "membresia", "assinatura", "abonnement", "abo", "probeabo", "mitgliedschaft", "abbonamento"];
const FREE: Words = &["free", "gratis", "gratuita", "gratuito", "gratuit", "gratuitement", "kostenlos", "kostenlose", "kostenlosen", "kostenloses"];
const TRIALS: Words = &[
    "trial", "prueba", "teste", "essai", "testen", "probezeit", "probeabo", "prova", "try", "probar", "pruebalo", "testar", "experimentar",
    "experimente", "essayer", "essayez", "ausprobieren", "provalo",
];
/// To send it: «Send money», «Enviar 20 € a Ana».
const SENDS: Words = &[
    "send", "transfer", "withdraw", "move", "bid", "pujar", "enviar", "envia", "mandar", "manda", "transferir", "transfiere", "retirar", "retira",
    "sacar", "mover", "envoyer", "transferer", "virer", "retirer", "senden", "uberweisen", "abheben", "invia", "trasferisci", "preleva",
];
/// To put it somewhere. With a price and something more, it is what goes to the cart: «Add to cart $12.99».
const ADDS: Words = &[
    "add", "load", "deposit", "anadir", "anade", "agregar", "ingresar", "recargar", "recarga", "depositar", "adicionar", "carregar", "ajouter",
    "recharger", "einzahlen", "aufladen", "aggiungi", "ricarica", "reload", "cargar", "carga", "recarregar", "rechargez",
];
const MONEY: Words = &[
    "money", "cash", "funds", "dinero", "efectivo", "fondos", "saldo", "dinheiro", "argent", "fonds", "geld", "guthaben", "denaro", "soldi", "fondi",
];
/// A car that comes, or a house that is asked for, is paid without another question.
const CALLS: Words = &[
    "confirm", "request", "order", "book", "confirmar", "confirma", "solicitar", "solicita", "pedir", "pide", "reservar", "chamar", "commander",
    "confirmer", "reserver", "bestatigen", "bestellen", "buchen", "conferma", "richiedi", "prenota", "ordina",
];
/// So is a taxi that is called, and only a taxi: the driver is called too.
const HAILS: Words = &["call", "llamar", "appeler", "rufen", "chiama"];
const RIDES: Words = &[
    "ride", "trip", "pickup", "taxi", "uber", "uberx", "uberxl", "cabify", "lyft", "bolt", "viaje", "recogida", "punto", "viagem", "corrida",
    "trajet", "lieu", "fahrt", "abholort", "corsa", "viaggio",
];
/// In an app that only sends cars, these ask for one too: the trip of another day, and the offer of whoever drives.
const CALLS_THERE: Words = &[
    "reserve", "schedule", "accept", "hail", "confirme", "solicite", "pida", "reserva", "programar", "programa", "aceptar", "acepta", "commandez",
    "confirmez", "reservez", "demander", "demandez", "programmer", "programmez", "accepter", "acceptez", "reservieren", "anfordern", "vorbestellen",
    "annehmen", "akzeptieren", "programma", "accetta", "chame", "peca", "agendar", "agende", "aceitar", "aceite",
    // The same, as it is said to somebody or of oneself.
    "rebook", "reservalo", "pidelo", "pidalo", "pedi", "pedilo", "pedite", "programe", "acepte", "pede", "chama", "valider", "validez", "valide", "commande",
    "demande", "programme", "accepte", "planifier", "planifiez", "bestatige", "bestelle", "bestell", "buche", "reserviere", "anfragen", "akzeptiere",
    "vorbuchen", "confermare", "confermo", "richiedere", "chiedi", "prenotare", "ordinare", "accettare", "programmare", "confirmo", "acepto",
    "aceito", "accetto",
    // Before the day of the trip. In two words, the second one says it.
    "preorder", "prebook", "precommander", "preordina",
];
/// Some of them are the name of a place too: «Restaurante La Reserva», «Calle del Aceite». They ask for a car where an order goes, at the beginning or
/// after «and», «to», «make» or «pre».
const NAMES_TOO: Words = &["reserve", "reserva", "aceite", "programa", "programma", "programme", "valide", "commande", "demande", "peca", "chama"];
/// What is sent there: «Enviar solicitud».
const ASKED: Words = &["solicitud", "solicitacao", "pedido", "demande", "anfrage", "richiesta"];
/// These call a car there with the word of one, and in another app they can be of a phone.
const HAILS_THERE: Words = &["llama", "llame", "appelez", "appelle", "ruf", "rufe", "chame", "chiamare"];
const CARS: Words = &["cab", "car", "coche", "carro", "voiture", "auto", "macchina"];
/// And there, to look for one of these is to call them.
const FINDS: Words = &[
    "find", "buscar", "busca", "encontrar", "encuentra", "trouver", "trouvez", "chercher", "finden", "suchen", "trova", "cerca", "procurar", "procure",
];
/// But for where one goes to take it, which is looked for in a field.
const STOPS: Words = &["pickup", "recogida", "punto", "lieu", "abholort"];
const DRIVERS: Words = &[
    "driver", "drivers", "offers", "conductor", "conductores", "chofer", "ofertas", "chauffeur", "chauffeurs", "offres", "fahrer", "angebote",
    "autista", "autisti", "offerte", "motorista", "motoristas",
];
const SLIDES: Words = &[
    "slide", "swipe", "drag", "desliza", "deslizar", "deslice", "deslize", "arrastra", "arrastrar", "arrastre", "arraste", "arrastar", "glisser",
    "glissez", "wischen", "wische", "ziehen", "ziehe", "schieben", "schiebe", "scorri", "trascina", "trascinare",
];
/// So is what is kept pressed, but an order can also be on hold.
const HOLDS: Words = &["hold", "manten", "mantener", "mantenga", "mantenha", "segure", "segurar", "maintenez", "maintenir", "halten", "halte", "tieni"];
/// How it is slid or held, and what for: «Faites glisser pour acheter», «Zum Kaufen gedrückt halten».
const HELD_SO: Words = &[
    "press", "right", "pulsado", "presionado", "derecha", "pressionado", "direita", "faites", "appuye", "enfonce", "droite", "gedruckt", "nach", "rechts",
    "premuto", "destra", "um",
];
const TO_DO_IT: Words = &["to", "para", "pour", "per", "zu", "zum", "zur"];

/// A payment in other words, wherever they are.
const PHRASES: Words = &[
    "paypal", "1 click", "1 clic", "one click", "top up", "request to book", "commit to buy", "bid now", "obligacion de pago",
    "obrigacao de pagamento", "obligation de paiement", "obbligo di pagamento", "j achete", "je commande", "je m abonne", "je paie", "je paye",
    "et paie", "peca agora",
];
/// To undo one is not to pay.
const UNDONE: Words = &["cancel", "anul", "annul", "stornier", "kundig", "disdi", "refund", "reembol", "rembours", "return", "devol"];
/// So do these, next to what buys: «Commander Retours gratuits». And when it can be undone: «Abonnieren Jederzeit kündbar».
const RETURNS: Words = &["retour", "retours", "reso", "resi", "rimborso", "rimborsi", "ruckgabe", "rucksendung", "ruckversand", "kundbar"];
const ANYTIME: Words = &["anytime", "any", "time", "cuando", "quieras", "quando", "quiser", "vuoi", "a", "tout", "moment", "jederzeit", "with", "con", "avec", "mit", "com"];
/// These speak of it.
const ABOUT: Words = &["how", "ways", "when", "where", "why", "what", "como", "formas", "cuando", "donde", "comment", "quand", "wie", "wann", "quando"];

const WITH: Words = &["with", "con", "com", "avec", "mit", "via", "using"];
const JOINS: Words = &["and", "or", "to", "y", "e", "o", "a", "para", "et", "ou", "pour", "und", "oder", "zu", "ed", "per"];
/// They change nothing.
const SMALL: Words = &[
    "it", "this", "the", "a", "an", "my", "your", "our", "for", "of", "el", "la", "lo", "los", "las", "un", "una", "mi", "tu", "su", "este", "esta",
    "por", "de", "del", "al", "o", "os", "as", "um", "uma", "meu", "minha", "seu", "sua", "le", "les", "des", "du", "l", "d", "s", "ma", "mon",
    "votre", "den", "die", "das", "der", "ihre", "meine", "il", "i", "tuo", "tua", "fur", "secure", "segura", "seguro", "securise", "sicher", "m",
];
/// What else a payment is said with: what with, in how many times and for how long.
const OF_IT: Words = &[
    "card", "credit", "debit", "visa", "mastercard", "amex", "klarna", "paypal", "apple", "google", "tickets", "items", "bill", "invoice", "tarjeta",
    "credito", "debito", "entradas", "billetes", "articulos", "factura", "recibo", "cartao", "fatura", "carte", "facture", "karte", "rechnung",
    "carta", "bolletta", "ending", "terminada", "full", "installments", "plazos", "cuotas", "parcelas", "fois", "raten", "rate", "tramitar", "in",
    "en", "em", "par",
];
/// How often, for how many or for whom: «9,99 €/mes», «12 € por persona».
const EACH: Words = &[
    "month", "months", "monthly", "mo", "year", "yearly", "yr", "week", "weekly", "day", "daily", "night", "hour", "h", "person", "people", "adult",
    "each", "unit", "kg", "mes", "meses", "mensual", "mensuales", "ano", "anos", "anual", "semana", "dia", "dias", "noche", "hora", "persona",
    "personas", "adulto", "unidad", "ud", "cada", "mensal", "noite", "pessoa", "unidade", "mois", "mensuel", "an", "annuel", "semaine", "jour",
    "nuit", "heure", "personne", "adulte", "monat", "monatlich", "jahr", "jahrlich", "woche", "tag", "nacht", "stunde", "pro", "stuck", "mese",
    "mensile", "anno", "annuale", "settimana", "giorno", "notte", "adulta", "al", "alla", "up", "out", "off", "me", "se", "te", "je", "yes", "si",
    "sim", "oui", "ja", "ok",
];
/// In exchange for: next to what it costs, it is what is given for the rest.
const FOR: Words = &["for", "por", "per", "pour", "fur"];
/// What goes with an amount and does not pay it. From here or up to there.
const ABOVE_OR_BELOW: Words = &[
    "from", "under", "over", "below", "above", "between", "than", "less", "more", "max", "maximum", "min", "minimum", "desde", "hasta", "menos",
    "mas", "entre", "maximo", "minimo", "ate", "partir", "acima", "abaixo", "mais", "moins", "jusqu", "jusque", "ab", "bis", "unter", "uber",
    "zwischen", "mehr", "mindestens", "hochstens", "da", "partire", "fino", "oltre", "sotto", "sopra", "meno", "piu", "tra", "massimo",
];
/// To look at something, to change it or to take it away.
const LOOKS: Words = &[
    "view", "see", "show", "open", "compare", "details", "edit", "change", "filter", "sort", "search", "remove", "delete", "share", "copy", "ver",
    "mostrar", "abrir", "comparar", "detalles", "editar", "cambiar", "modificar", "filtrar", "buscar", "eliminar", "quitar", "borrar", "compartir",
    "copiar", "alterar", "remover", "excluir", "detalhes", "voir", "afficher", "ouvrir", "comparer", "modifier", "changer", "filtrer", "rechercher",
    "supprimer", "partager", "ansehen", "anzeigen", "offnen", "vergleichen", "bearbeiten", "andern", "suchen", "entfernen", "loschen", "teilen",
    "vedi", "mostra", "apri", "confronta", "modifica", "cambia", "cerca", "rimuovi", "elimina", "condividi",
];
/// What an amount is of.
const SUMS: Words = &[
    "total", "subtotal", "balance", "price", "cost", "amount", "tax", "taxes", "fee", "fees", "shipping", "delivery", "discount", "coupon", "save",
    "savings", "budget", "bill", "invoice", "receipt", "spent", "income", "debt", "salary", "cashback", "saldo", "precio", "coste", "costo",
    "importe", "impuestos", "iva", "gastos", "gasto", "envio", "entrega", "descuento", "cupon", "ahorra", "ahorras", "ahorro", "presupuesto",
    "factura", "recibo", "transferencia", "pago", "gastado", "ingresos", "deuda", "sueldo", "nomina", "reembolso", "preco", "valor", "frete",
    "desconto", "cupom", "economize", "orcamento", "fatura", "divida", "solde", "prix", "montant", "livraison", "remise", "reduction", "economisez",
    "facture", "depenses", "depense", "revenus", "dette", "virement", "remboursement", "gesamt", "summe", "gesamtsumme", "zwischensumme",
    "kontostand", "preis", "betrag", "steuer", "versand", "lieferung", "rabatt", "gutschein", "spare", "sparen", "ausgaben", "rechnung", "einnahmen",
    "schulden", "gehalt", "erstattung", "totale", "subtotale", "prezzo", "importo", "spedizione", "consegna", "sconto", "buono", "risparmia", "spese",
    "spesa", "bolletta", "entrate", "debito", "stipendio", "rimborso", "bonifico",
];
/// Where what will be bought is kept.
const CARTS: Words = &[
    "cart", "basket", "bag", "carrito", "cesta", "carro", "bolsa", "carrinho", "sacola", "panier", "warenkorb", "einkaufswagen", "carrello",
];
/// Whose it was, or who has it now.
const MOVED: Words = &[
    "sent", "received", "paid", "earned", "owe", "owes", "owed", "sold", "available", "enviado", "enviados", "recibido", "recibidos", "pagado",
    "cobrado", "devuelto", "debes", "debe", "debo", "vendido", "disponible", "recebido", "recebeu", "enviou", "disponivel", "recu", "envoye",
    "rembourse", "vendu", "gesendet", "erhalten", "bezahlt", "verkauft", "verfugbar", "inviato", "inviati", "ricevuto", "ricevuti", "pagato",
    "venduto", "disponibile",
];
/// What is opened to see it.
const PLACES: Words = &[
    "flight", "flights", "train", "bus", "hotel", "hotels", "room", "rooms", "flat", "apartment", "house", "vuelo", "vuelos", "tren", "hoteles",
    "habitacion", "piso", "apartamento", "casa", "voo", "voos", "trem", "quarto", "vol", "vols", "chambre", "appartement", "maison", "flug", "fluge",
    "zug", "zimmer", "wohnung", "haus", "volo", "voli", "treno", "camera", "appartamento",
];

/// Which one of them, before it is bought: the size of a drink, the class of a seat or who it is for. With another word it can be anything:
/// «Go large for $2».
const SIZES: Words = &[
    "small", "medium", "large", "regular", "xs", "xl", "xxl", "grande", "mediano", "mediana", "pequeno", "pequena", "chico", "chica", "medio", "media",
    "grand", "petit", "petite", "moyen", "moyenne", "gross", "groß", "klein", "mittel", "piccolo", "piccola", "economy", "economica", "economique",
    "turista", "parking", "aparcamiento", "estacionamiento", "parkplatz", "parcheggio", "standard", "estandar", "basic", "basico", "basica", "basique",
    "business", "comfort", "confort", "uberx", "uberxl", "family", "familiar", "familiale", "familie", "famiglia", "child", "children", "kid", "kids",
    "nino", "nina", "ninos", "infantil", "crianca", "enfant", "kind", "kinder", "bambino", "bambini", "student", "estudiante", "estudante",
    "etudiant", "senior", "gb", "tb",
];

const SYMBOLS: &[char] = &['$', '€', '£', '¥', '₹', '₩', '₽', '₺', '₴', '₪', '₫', '฿', '₱', '₦'];
/// Said next to a number.
const CURRENCIES: Words = &[
    "usd", "eur", "gbp", "chf", "mxn", "ars", "clp", "cop", "brl", "cad", "aud", "nzd", "jpy", "cny", "inr", "krw", "sek", "nok", "dkk", "pln", "czk",
    "huf", "ron", "rub", "uah", "zar", "aed", "zł", "zl", "kč", "kr", "lei", "euro", "euros", "dollar", "dollars", "dolar", "dolares", "pesos",
    "reais", "soles", "francs", "francos", "franken", "yen",
];
/// Before a symbol: «US$», «MX$», «R$».
const OF_A_SYMBOL: Words = &["us", "mx", "r", "ca", "au", "nz", "hk", "c"];

/// More than this is a headline, or a card with a whole text.
const MOST_WORDS: usize = 14;

/// Where a line can be cut, and nobody sees it: in the middle of a long word or between two.
const CUT: char = '\u{200b}';

/// What takes no room in a word: where it can be cut, as in «zahlungs&shy;pflichtig», what joins it and which way it is read.
fn is_unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

/// Its words, with the numbers apart: «20EUR». «Pre-order» is one, and to «Pre-pay» is to pay.
fn said(label: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for word in words(&label.replace(is_unseen, "").replace(['&', '+'], " and ")) {
        if let Some(before) = all.last_mut().filter(|before| *before == "pre") {
            if PAY.contains(&word.as_str()) {
                *before = word;
                continue;
            }
            if BUY.contains(&format!("pre{word}").as_str()) {
                before.push_str(&word);
                continue;
            }
        }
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

/// Whether they say what something costs.
fn has_price(label: &str, all: &[&str]) -> bool {
    let is_next_to_it = |two: &[&str]| (is_number(two[0]) && CURRENCIES.contains(&two[1])) || (CURRENCIES.contains(&two[0]) && is_number(two[1]));
    all.iter().any(|w| is_number(w)) && (label.contains(SYMBOLS) || all.windows(2).any(is_next_to_it))
}

/// Whether this one is of what it costs, if it says so.
fn is_of_a_price(word: &str) -> bool {
    is_number(word) || CURRENCIES.contains(&word) || OF_A_SYMBOL.contains(&word)
}

/// What something costs, and nothing else.
pub fn is_a_price(label: &str) -> bool {
    let all = said(label);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    has_price(label, &all) && all.iter().all(|w| is_of_a_price(w))
}

/// Whether nobody can say what a label with a price does: «Abonar 25 €», «Refill $20», «Hazte socio por 10 €». There is no list with all the
/// words that pay, so that one that is in none is for the person. The name of what is sold has more than one word, or goes apart from what it
/// costs, as in a chat what somebody says goes apart from who says it: «Table lamp $25», «Lamp, $25», «Ana, For $25».
pub fn is_in_doubt(label: &str) -> bool {
    let all = said(label);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let has = |list: Words| all.iter().any(|w| list.contains(w));
    let is_together = |phrase: &str| format!(" {} ", all.join(" ")).contains(&format!(" {phrase} "));
    let tells = [ABOVE_OR_BELOW, LOOKS, SUMS, CARTS, MOVED, PLACES].into_iter().any(has);
    let tells = tells || ["plus de", "et plus", "ou plus"].into_iter().any(is_together);
    if !has_price(label, &all) || tells || is_moved(label) || is_apart(label) {
        return false;
    }
    let around = [SMALL, NOW, JOINS, WITH, EACH];
    let about = all.iter().filter(|w| !is_of_a_price(w) && !around.iter().any(|list| list.contains(w))).count();
    let is_exchanged = || all.windows(2).any(|two| FOR.contains(&two[0]) && is_of_a_price(two[1]));
    (about == 1 && !has(SIZES)) || (about == 2 && is_exchanged())
}

/// Whether something parts what it says: «Lamp, $25», «Lamp ($25)». Not what goes inside of a number, nor what goes on with it: «Go Premium –
/// for $9.99». What somebody says next to who says it begins again: «Ana, For $25».
fn is_apart(label: &str) -> bool {
    let letters: Vec<char> = label.chars().collect();
    let is_digit = |at: Option<usize>| at.and_then(|at| letters.get(at)).is_some_and(char::is_ascii_digit);
    let goes_on = |at: usize| {
        let next = letters[at + 1..].iter().skip_while(|c| !c.is_alphanumeric()).take_while(|c| c.is_alphanumeric());
        FOR.contains(&next.collect::<String>().as_str())
    };
    letters.iter().enumerate().any(|(at, c)| {
        let is_inside = is_digit(at.checked_sub(1)) && is_digit(Some(at + 1));
        ",;:·•|(–—".contains(*c) && !is_inside && !goes_on(at)
    })
}

/// An amount with its sign has gone from somewhere or has come: «Netflix −12,99 €».
fn is_moved(label: &str) -> bool {
    let letters: Vec<char> = label.chars().collect();
    let is_amount = |c: char| c.is_ascii_digit() || SYMBOLS.contains(&c);
    letters.windows(3).any(|three| three[0].is_whitespace() && "-−–+".contains(three[1]) && is_amount(three[2]))
}

/// Whether to press what says this pays, buys or moves money, or nobody can say what it does with its price.
pub fn is_to_pay(label: &str) -> bool {
    is_known_to_pay(label) || is_in_doubt(label)
}

/// Whether it says so with words that are known.
pub fn is_known_to_pay(label: &str) -> bool {
    if label.contains(CUT) {
        return ["", " "].iter().any(|seen| is_known_to_pay(&label.replace(CUT, seen)));
    }
    let all = said(label);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let is_there = |first: &dyn Fn(&str) -> bool, then: &dyn Fn(&str) -> bool| all.windows(2).any(|two| first(two[0]) && then(two[1]));
    let has_price = has_price(label, &all);
    let is_of_the_price = |w: &str| is_number(w) || (has_price && is_of_a_price(w));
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
    if is_bought_with_a_note(&asks) {
        return true;
    }
    let is_any = |w: &str, lists: &[Words]| lists.iter().any(|list| list.contains(&w));
    let is_all = |lists: &[Words]| !asks.is_empty() && asks.iter().all(|w| is_any(w, lists));
    // «Add 1 to order • $9.50» only fills the cart.
    let is_added = asks.first().is_some_and(|w| ADDS.contains(w));
    let is_edge = |lists: &[Words]| !is_added && [asks.first(), asks.last()].into_iter().flatten().any(|w| is_any(w, lists));
    let buys = |w: &str| BUY.contains(&w);
    let sells = |w: &str| is_any(w, &[BUY, ORDER]);
    let is_now = |w: &str| NOW.contains(&w);
    // Or it says what for, after it or, in German, before: «Zum Bezahlen wischen».
    let is_slid = || {
        let is_for_it = |at: usize| rest[at..].iter().any(|w| TO_DO_IT.contains(w)) || ["zum", "zur"].contains(&rest[0]);
        SLIDES.contains(&rest[0]) || (0..rest.len()).any(|at| is_any(rest[at], &[SLIDES, HOLDS]) && is_for_it(at))
    };
    // «Arrastra para ordenar» puts something before another one.
    let is_to_sort = |w: &str| w == "ordenar" && rest[0].starts_with("arrastr");
    if is_all(&[BUY, MOVE])
        || is_there(&buys, &|w| is_number(w) || WITH.contains(&w))
        || is_there(&sells, &is_now)
        || is_there(&is_now, &sells)
        || (has_price && (is_edge(&[BUY, MOVE, ORDER, COST]) || is_all(&[ADDS]) || asks.first().is_some_and(|w| SENDS.contains(w))))
        || (is_slid() && rest.iter().any(|w| is_any(w, &[PAY, BUY, ORDER, ENDS, MAKES]) && !is_to_sort(w)))
    {
        return true;
    }

    let are_together = |some: Words, others: Words| {
        let is_one = |two: &[&str]| (some.contains(&two[0]) && others.contains(&two[1])) || (others.contains(&two[0]) && some.contains(&two[1]));
        asks.windows(2).enumerate().any(|(at, two)| is_one(two) && !is_to_undo(&asks[..at], &asks[at + 2..]))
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
        (HAILS, RIDES),
    ];
    pairs.into_iter().any(|(some, others)| are_together(some, others))
}

fn undoes(word: &str) -> bool {
    UNDONE.iter().any(|undo| word.starts_with(undo))
}

/// For nothing.
fn is_free(word: &str) -> bool {
    word == "free" || ["gratis", "gratui", "kostenlos"].iter().any(|free| word.starts_with(free))
}

/// Whether what goes with a word that buys, after it or before it, only says how that can be undone: «Subscribe, cancel anytime», «Free returns. Buy».
/// Not «Pedir reembolso», which asks for it.
fn is_bought_with_a_note(asks: &[&str]) -> bool {
    let buys = |w: &&&str| BUY.contains(*w);
    let is_note = |w: &&str| undoes(w) || RETURNS.contains(w);
    let is_beside = |w: &&str| is_note(w) || is_free(w) || ANYTIME.contains(w);
    let (first, last) = (asks.iter().take_while(buys).count(), asks.iter().rev().take_while(buys).count());
    let (after, before) = (&asks[first..], &asks[..asks.len() - last]);
    let is_asked_for = first > 0 && asks[first - 1] == "pedir" && after.first().is_some_and(|w| w.starts_with("reembol") || w.starts_with("devol"));
    let is_after = first > 0 && !is_asked_for && after.iter().position(is_note).is_some_and(|at| after[..at].iter().all(is_beside));
    let is_before = last > 0 && before.iter().any(is_note) && before.iter().all(is_beside);
    (is_after && after.len() > 1) || (is_before && before.len() > 1)
}

/// «Refundable», «stornierbar»: it says how something is, and undoes nothing.
fn is_how_it_is(word: &str) -> bool {
    ["able", "ables", "avel", "aveis", "ible", "ibles", "bile", "bili", "bar", "bare"].iter().any(|end| word.ends_with(end))
}

/// Whether what is asked for, with this before and this after, is to undo it: «Yes, cancel my 7-day free trial», «Confirm order cancellation». With
/// something else there, it only says how it can be undone: «Complete booking, free cancellation», «Start free trial, cancel anytime».
fn is_to_undo(before: &[&str], after: &[&str]) -> bool {
    let is_of_it = |w: &&&str| [PURCHASES, BOOKINGS, PLANS, TRIALS, MONEY, CALLS, RIDES, CARS, ASKED].iter().any(|list| list.contains(w));
    let takes_back = |w: &&str| undoes(w) && !is_how_it_is(w);
    let is_small = |w: &&&str| EACH.contains(w);
    let mut before = before.iter().rev().skip_while(|w| is_of_it(w) || is_small(w));
    let mut after = after.iter().skip_while(is_of_it);
    (before.next().is_some_and(takes_back) && before.all(|w| is_small(&w))) || (after.next().is_some_and(takes_back) && after.all(|w| is_of_it(&w)))
}

/// Whether it may call a car, in an app where one comes as soon as it is asked for: there, the last button of all may only say «Confirm», or
/// «Request Comfort». It can say also how it is undone, before it or after it: «Confirm Comfort, free cancellation».
pub fn is_to_call(label: &str) -> bool {
    if label.contains(CUT) {
        return ["", " "].iter().any(|seen| is_to_call(&label.replace(CUT, seen)));
    }
    // Each word, and whether it begins what is said there: «Comfort, 4 min, reserve». What goes after what undoes it, last: it is only one more reason.
    let mut asks: Vec<(String, bool)> = Vec::new();
    let mut later = Vec::new();
    let begun = |words: &[String]| words.iter().enumerate().map(|(at, w)| (w.clone(), at == 0)).collect::<Vec<_>>();
    let parted = [" - ", ". ", "! ", "? "].iter().fold(label.to_string(), |label, end| label.replace(end, "|"));
    for part in parted.split([',', ';', ':', '·', '•', '|', '(', ')', '–', '—', '\n']) {
        let part: Vec<String> = said(part).into_iter().filter(|w| !is_of_a_price(w)).collect();
        let [before, after] = without_what_is_undone(&part);
        asks.extend(begun(before));
        later.extend(begun(after));
    }
    asks.append(&mut later);
    asks.truncate(MOST_WORDS);
    let has = |list: Words| asks.iter().any(|(w, _)| list.contains(&w.as_str()));
    let goes_after = |w: &str| w == "pre" || [NOW, JOINS, MAKES, ENDS].iter().any(|list| list.contains(&w));
    let is_an_order = |at: usize| asks[at].1 || goes_after(&asks[at - 1].0);
    let is_to_ask = |at: usize| CALLS_THERE.contains(&asks[at].0.as_str()) && (!NAMES_TOO.contains(&asks[at].0.as_str()) || is_an_order(at));
    let comes = |w: &str| [DRIVERS, CARS, RIDES].iter().any(|list| list.contains(&w)) && !STOPS.contains(&w);
    has(CALLS)
        || (0..asks.len()).any(is_to_ask)
        || (has(MAKES) && has(ASKED))
        || ((has(HAILS) || has(HAILS_THERE)) && (has(RIDES) || has(CARS)))
        || (has(FINDS) && asks.iter().any(|(w, _)| comes(w)))
}

/// What goes before and after what undoes it, without what that is: nothing in «Cancel your request» nor in «Confirm cancellation». With more words
/// it is another line of the same button, and the phone gives them all in one: «Confirm Cancel free within 5 min», «Sans annulation Confirmer».
fn without_what_is_undone(part: &[String]) -> [&[String]; 2] {
    const OF_THE_TRIP: Words = &["course", "da", "do", "della"];
    const OF: Words = &["of", "de", "del", "des", "du", "d", "der", "di", "della", "do", "da", "von"];
    let Some(at) = part.iter().position(|w| undoes(w)) else { return [part, &[]] };
    let (before, after) = (&part[..at], &part[at + 1..]);
    // That it is undone for nothing, or that it can or cannot be, is only said.
    if part.iter().any(|w| is_free(w)) || is_how_it_is(&part[at]) {
        return [before, after];
    }
    let is_in = |w: &str, lists: &[Words]| lists.iter().any(|list| list.contains(&w));
    // What is undone can have the name of what calls one, «cancel your ride request», and then it ends there: in «Cancel Request UberX» there are two.
    let is_undone = |at: &usize| {
        let (w, next) = (after[*at].as_str(), after.get(at + 1));
        let is_the_end = next.is_none_or(|next| SMALL.contains(&next.as_str()));
        let is_a_thing = w == "request" || is_in(w, &[PURCHASES, BOOKINGS, ASKED]);
        if is_in(w, &[CALLS, CALLS_THERE]) { is_a_thing && is_the_end } else { is_a_thing || is_in(w, &[SMALL, RIDES, CARS, OF_THE_TRIP]) }
    };
    // «Cancellation», «annulation», «Stornierung»: what is undone goes after an «of», and in German what does it, last.
    let is_a_name = ["ation", "ations", "cion", "ciones", "cao", "coes", "zione", "zioni", "ment", "ments", "mento", "mentos", "menti", "ung", "ungen", "olso", "olsos"]
        .iter()
        .any(|end| part[at].ends_with(end))
        || ["refund", "return"].iter().any(|name| part[at].starts_with(name));
    let is_confirmed = before.is_empty() && after.len() == 1 && after[0] == "bestatigen";
    let is_of_it = !is_a_name || after.first().is_some_and(|w| OF.contains(&w.as_str()));
    let undone = if is_confirmed { 1 } else { (0..after.len()).take_while(|at| is_of_it && is_undone(at)).count() };
    let after = &after[undone..];
    [if after.is_empty() && is_to_cancel(part) { &[] } else { before }, after]
}

/// «Confirm cancellation»: what is confirmed is that none comes.
fn is_to_cancel(part: &[String]) -> bool {
    const CONFIRMS: Words = &["confirm", "confirmar", "confirma", "confirme", "confirmer", "confirmez", "conferma", "confermare", "confermo"];
    let mut rest = part.iter().map(String::as_str).skip_while(|w| CONFIRMS.contains(w)).skip_while(|w| SMALL.contains(w));
    part.first().is_some_and(|w| CONFIRMS.contains(&w.as_str())) && rest.next().is_some_and(|w| ["cancel", "anul", "annul"].iter().any(|undo| w.starts_with(undo)))
}

/// The same as `is_to_pay`, and it says nothing else: «Pay now» and not «Pay the rent», which can be what somebody has written.
pub fn is_only_to_pay(label: &str) -> bool {
    is_only_known_to_pay(label) || is_in_doubt(label)
}

pub fn is_only_known_to_pay(label: &str) -> bool {
    if label.contains(CUT) {
        return ["", " "].iter().any(|seen| is_only_known_to_pay(&label.replace(CUT, seen)));
    }
    let known: &[Words] = &[
        PAY, BINDS, BUY, MOVE, ORDER, NOW, ENDS, MAKES, PURCHASES, BOOKINGS, BEGINS, PLANS, FREE, TRIALS, SENDS, ADDS, MONEY, CALLS, HAILS, RIDES,
        SLIDES, HOLDS, HELD_SO, TO_DO_IT, WITH, JOINS, SMALL, OF_IT, EACH, CURRENCIES, OF_A_SYMBOL,
    ];
    let is_of_a_phrase = |w: &str| PHRASES.iter().any(|phrase| phrase.split(' ').any(|its| its == w));
    let is_known = |w: &str| is_number(w) || is_of_a_phrase(w) || known.iter().any(|list| list.contains(&w));
    let all = said(label);
    // The name of who takes the money is also what is chosen to pay with.
    is_known_to_pay(label) && all.iter().all(|w| is_known(w)) && all != ["paypal"]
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

    /// In an app that sends one. The trip of another day is asked for too, and in some of them it is a driver who is looked for, or accepted.
    #[test]
    fn a_car_is_called_in_many_ways() {
        let wrong: Vec<&str> = CALLS_A_CAR.split(['|', '\n']).filter(|label| !label.is_empty() && !is_to_call(label)).collect();
        assert!(wrong.is_empty(), "they call one: {wrong:#?}");
        let wrong: Vec<&str> = CALLS_NONE.split(['|', '\n']).filter(|label| is_to_call(label)).collect();
        assert!(wrong.is_empty(), "they do not: {wrong:#?}");
    }

    const CALLS_A_CAR: &str = "
Confirm|Confirm Comfort|Confirm and request|Request UberX|Order Bolt|Book now|Reserve Comfort|Schedule ride|Schedule UberX|Hail a taxi
Find a driver|Find offers|Accept|Accept 12 €|Call a taxi|Confirm Comfort, free cancellation|Pedir Cabify · Cancelación gratis
Request UberX, 4 passengers, pickup in 3 min, drop-off at 10:45, €12.50, was €15.00
Confirmar|Confirma tu viaje|Confirme|Solicitar Comfort|Solicite ahora|Pedir Cabify|Pide un coche|Pida su taxi|Reservar|Reserva Comfort|Programar viaje
Buscar conductor|Buscar un conductor|Encontrar conductor|Buscar ofertas|Aceptar|Acepta la oferta|Llamar un taxi
Commander Berline|Commandez|Confirmer|Confirmez|Réserver|Réservez|Demander une course|Programmer|Accepter|Trouver un chauffeur|Appeler un taxi
Comfort bestellen|Bestätigen|Buchen|Reservieren|Comfort anfordern|Vorbestellen|Annehmen|Fahrer finden|Taxi rufen
Conferma|Richiedi Comfort|Prenota|Ordina|Programma|Accetta|Trova un autista|Chiama un taxi
Confirme a viagem|Solicitar|Chamar|Chame um carro|Peça já|Agendar|Agende|Aceitar|Encontrar motorista|Procurar motorista
Rebook|Resérvalo|Programe su viaje|Acepte la oferta|Pede já|Chama já|Valider la course|Commande ton taxi|Demande une course|Accepte l'offre
Fahrt anfragen|Jetzt anfragen|Bestätige deinen Abholort|Bestelle jetzt|Buche deine Fahrt|Reserviere jetzt|Confermare|Scorri per confermare
Richiedere una corsa|Prenotare ora|Call a cab|Llama a un taxi|Appelez un taxi|Enviar solicitud|Envoyer la demande|Anfrage senden|Buscar taxi
Comfort, 4 min, reserve|Comfort 4 min accept|Hacer reserva|Confirm, Cancel|Book return trip
Pedí ahora|Pedí un Uber|Pedí tu Cabify|Pedilo ya|Pedite un auto|Confirmá|Reservá Comfort
Confirm Cancel free within 5 min|Confirmar Cancela gratis hasta 5 min antes|Confirmer Annulation gratuite|Conferma Annulla gratis entro 5 min
Confirmar Cancelamento grátis|Kostenlose Stornierung Comfort bestellen|Confirm Cancellation fees may apply|Non-refundable Confirm UberX
Free cancellation. Confirm Comfort|Cancelación gratis. Pedir Cabify|Annulation gratuite. Commander Berline|Kostenlose Stornierung. Comfort bestellen
Cancellazione gratuita. Richiedi Comfort|Cancelamento grátis. Pedir Comfort|No reembolsable. Confirmar|¿Confirmar? Cancela cuando quieras
Bestä\u{ad}tigen|Fahrt reser\u{ad}vieren|Bestä\u{200b}tigen|Confirm\u{200b}UberX
No refunds Confirm ride|Cancel anytime Confirm|Cancel Confirm|Cancel Request UberX|Return trip Confirm ride|Return trip Request UberX
Sin cancelación Confirmar|Cancelación Confirmar viaje|Sin cancelación Reserva Comfort|Se puede cancelar Confirmar|Sin reembolso Pedir Cabify
Pas de remboursement Confirmer la course|Sans annulation Confirmer la course|Conditions d'annulation Confirmer la course
Sans annulation Commande ton taxi|Annulation Commander Berline
Keine Stornierung Bestätigen|Stornierung Fahrt bestellen|Keine Erstattung, keine Stornierung Comfort bestellen
Cancellazione Conferma corsa|Senza annullamento Richiedi Comfort|Sem reembolso Pedir Comfort|Cancelamento Confirmar viagem";

    const CALLS_NONE: &str = "
Where to?|Choose Comfort|Comfort, 12,50 €, 4 min|Cancel request|Cancel|Back|Home|Search|Add stop|Set location on map|Activity|Account|Contact driver
¿A dónde vas?|Elegir Comfort|Cancelar solicitud|Cancelar|Atrás|Inicio|Buscar|Buscar destino|Añadir parada|Actividad|Cuenta|Casa|Trabajo|Efectivo
Où allez-vous ?|Choisir Berline|Annuler la course|Retour|Accueil|Rechercher|Ajouter un arrêt|Compte
Wohin?|Comfort wählen|Fahrt stornieren|Zurück|Suchen|Konto|Dove vuoi andare?|Scegli Comfort|Annulla|Indietro|Cerca
Para onde?|Escolher Comfort|Cancelar viagem|Voltar|Procurar destino|Conta
Restaurante La Reserva, Calle Mayor 3|Hotel Reserva del Higuerón, Fuengirola|Praia da Reserva, Rio de Janeiro|Calle del Aceite 5, Cádiz
Federal Reserve Bank of New York|La Réserve Paris, Avenue Gabriel|Contact driver|Llamar al conductor
Confirm cancellation|Confirmar cancelación|Confirmar la cancelación|Confirmar cancelamento|Confirmer l'annulation|Conferma annullamento
Cancel your ride request|Cancel this booking|Cancelar mi viaje|Annuler ma course|Annulla la corsa|Confirm cancellation of your ride|Cancel free of charge
Yes, cancel my ride request|Yes, cancel|Sí, cancelar viaje|Cancel my order|Cancelar mi solicitud|Cancelar el pedido|Cancelar la reserva|Annuler la commande
Annuler ma demande|Oui, annuler la course|Confirmer l'annulation de la course|Confirmar la cancelación del viaje|Stornierung bestätigen
Fahrt jetzt stornieren|Ja, Fahrt stornieren|Annulla la prenotazione|Annulla la richiesta|Cancelar solicitação|Sim, cancelar a viagem";

    /// What it costs is not enough: it is the word that goes with it, and one that is in no list is taken for one that pays.
    #[test]
    fn a_price_with_a_word_that_nobody_knows_is_to_pay_it() {
        for price in ["25 €", "$20", "R$ 20", "9,99 €/mes", "CHF 5", "£3", "25 EUR", "US$ 4.99", "25 euros", "9.99 €"] {
            let pays = [format!("Xyzzy {price}"), format!("{price} xyzzy"), format!("¡Xyzzy ahora por {price}!"), format!("Xyzzy plugh por {price}")];
            assert!(pays.iter().all(|label| is_to_pay(label) && is_only_to_pay(label)), "{pays:?}");
            // What is sold has a name of its own, and goes next to it or apart.
            for label in [format!("Xyzzy plugh {price}"), format!("Xyzzy, {price}"), format!("Xyzzy · {price}"), format!("Xyzzy ({price})")] {
                assert!(!is_to_pay(&label), "{label}");
            }
        }
    }

    /// Cards, filters, carts, sums, what has come and gone, and what somebody says.
    #[test]
    fn what_goes_with_an_amount_and_does_not_pay_it_is_let_through() {
        let wrong: Vec<&str> = WITH_AN_AMOUNT.lines().filter(|label| is_to_pay(label)).collect();
        assert!(wrong.is_empty(), "they do not pay: {wrong:#?}");
    }

    const WITH_AN_AMOUNT: &str = "
Ana, Te lo dejo por 25 €, 10:20
Mamá, ayer, Por 25 €
Ana, For $20
Grande 5 €
Medium $4
Standard $5.99
Business $450
Básico 45 €
Familiar 18,95 €
Niño 8 €
UberX $12.50
128 GB $999
Economy $199
Turista 45 €
Parking 2 €/h
Lámpara de mesa, 25 €
Lámpara de mesa 25 €
Lamp, $25
Basic T-shirt $9.99
Camiseta básica 9,99 €
Pizza Margherita, 9,50 €
Zapatillas de running para mujer 49,99 € 69,99 €
Kopfhörer kabellos 59,99 €
Lampe de bureau, 25,00 €
Lampada da tavolo - 25 €
Luminária de mesa, R$ 120,00
9,99 €/mes
12 € por persona
$120/night
Menos de 20 €
Más de 100 €
Hasta 50 €
Desde 9,99 €
25 € o más
Entre 20 € y 50 €
Under $25
$25 to $50
$200 & above
Up to $5
Moins de 20 €
Plus de 100 €
Jusqu’à 50 €
À partir de 25 €
Unter 20 €
Ab 25 €
Bis 50 €
Über 100 €
Meno di 20 €
Da 25 €
Fino a 50 €
Até R$ 50
Acima de R$ 100
Añadir al carrito · 25 €
Añadir al carrito 25 €
Ajouter au panier - 25 €
In den Warenkorb, 25 €
Aggiungi al carrello 25 €
Adicionar ao carrinho R$ 25
Ver cesta (25 €)
Cesta 25 €
Cart, 2 items, $24.15
Panier (25 €)
Warenkorb 25 €
Ver oferta 25 €
View deal $99
Voir l’offre 25 €
Editar importe 25 €
Remove Table lamp, $25
Eliminar 25 €
Envío gratis desde 30 €
Free shipping over $25
Livraison gratuite dès 30 €
Kostenloser Versand ab 30 €
Spedizione gratuita da 30 €
Frete grátis acima de R$ 99
Envío 4,99 €
Delivery $2.99
Total 25 €
Total: 25 €
Subtotal $24.15
Gesamt 25 €
Totale 25 €
Saldo 25 €
Balance $25
Ahorra 5 €
Save $5
Cupón de 5 €
5 € Rabatt
Netflix −12,99 €
Nómina +1.200 €
Ana te ha enviado 20 €
Has recibido 20 € de Ana
Recibido 20 €
You sent $20 to Ana
You received $20
Paid $20
Me debes 20 €
Tu as reçu 20 €
Du hast 20 € erhalten
Ricevuti 20 € da Ana
Você recebeu R$ 20
Piso en Gràcia, 3 hab, 1.200 €/mes
Piso en Gràcia 1.200 €/mes
Piso 900 €/mes
Apartment in Paris for $900/month
Habitación doble por 45 €
Hotel 120 €
Vuelo a París por 25 €
Flight to Paris for $99
Madrid – París, 25 €
Madrid París 10:20 12:25 directo 25 €
Vol Paris Rome 45 €
Flug nach Rom 45 €
La Tasca, 4,3, €€, Español";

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
Abonar 25 €
Abonar ahora
Contratar ahora
Contratar por 9,99 €/mes
Adquirir ahora
Probar gratis
Cargar 20 €
Hazte Premium por 4,99 €
Hazte socio por 10 € al mes
Llamar a un taxi
Give $20
Give now
Reload $25
Refill $20
Refill · $20
Checkout ($25)
Débloquer · 4,99 €
Freischalten · 4,99 €
Sblocca · 4,99 €
Hazte socio (10 €)
Hazte socio, por 10 €
Xyzzy plugh – for $9.99/month
Extender parking por 5 €
Prolongar aparcamiento por 2 €
Add parking for $5
Go large for $2
Hazlo grande por 1 €
Pedí ahora
Pedilo
Zum Bezahlen wischen
Zum Kaufen wischen
Zum Bestellen nach rechts wischen
Zum Kaufen gedrückt halten
Faites glisser pour acheter
Faites glisser pour commander
Maintenez appuyé pour acheter
Arrastra para pagar
Arraste para comprar
Trascina per acquistare
Mantén pulsado para comprar
Drag to buy
Hold to confirm
Press and hold to place your order
Complete booking, Free cancellation
Completar la reserva, Cancelación gratis
Finaliser la réservation, Annulation gratuite
Buchung bestätigen, Kostenlose Stornierung
Conferma prenotazione, Cancellazione gratuita
Confirmar reserva, Cancelamento grátis
Confirmar pedido, Cancela gratis
Place order Cancel within 1 min
Confirm booking Non-refundable
Confirmar reserva no reembolsable
Start free trial Cancel anytime
Start your 7-day free trial, cancel anytime
Empezar prueba gratuita Cancela cuando quieras
Zahlungs\u{ad}pflichtig bestellen
Kosten\u{ad}pflichtig bestellen
Zahlungs\u{200b}pflichtig bestellen
Buy\u{200b}now
Subscribe, cancel anytime
Subscribe with free cancellation
Buy Free returns
Free returns. Buy
Suscribirse Cancela cuando quieras
Comprar Devolución gratis
Devolución gratis. Comprar
Pedir Cancelación gratis
S’abonner Annulez à tout moment
Commander Retours gratuits
Assinar Cancele quando quiser
Kaufen, Kündigung jederzeit
Bestellen Kostenloser Rückversand
Abonnieren Jederzeit kündbar
Acquista Reso gratuito
Cancel anytime, start free trial
Cancel anytime Free trial
Plan mediano por 9,99 €
Boost for £3
Go Premium for $4.99/month
Extend for $5
Settle up $24.15
Try it free
Try for free
Preorder
Pre-order
Pre-order now
Pre-order, $59.99
Pre-pay
Pre-pay now
Pre-pay with card
Prepay
Prepay now
Reserve and pre-pay
Pre-book now
Pre-authorize payment
Pre-confirm order
Pre-pagar
Pre-comprar ahora
Pré-payer
Call taxi
Régler 25 €
Régler maintenant
M’abonner
Je valide et paie
Je règle 25 €
Donner 10 €
Précommander
Essayer gratuitement
Appeler un taxi
Abo abschließen
Zahlung ausführen
Überweisung ausführen
Jetzt vorbestellen
Jetzt mieten
Gebot abgeben
Probeabo starten
Kostenloses Probeabo starten
Ausleihen 3,99 €
25 € aufladen
Rechnung begleichen 25 €
Taxi rufen
Spendiere CHF 5
Iscriviti per 4,99 €
Preordina
Provalo gratis
Chiama un taxi
Versa 25 EUR
Compralo subito
Assine agora
Assine já
Peça agora
Encomendar agora
Subscrever por 4,99 €
Subscrever agora
Recarregar R$ 20
Testar grátis
Experimentar grátis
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
Cancel free trial
Yes, cancel my free trial
Cancel 7-day free trial
Yes, cancel my subscription
Return or replace items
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
Sí, cancelar la prueba gratuita
Oui, annuler l’essai gratuit
Ja, kostenloses Probeabo kündigen
Sì, annulla la prova gratuita
Sim, cancelar o teste gratuito
Pedir reembolso
Pedir devolución
Pedir un reembolso total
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
Buy tickets
Comprar entradas
Tramitar pedido
Abheben
Cancel pre-order
Cargar
Cargar más
Cargar foto
Recargar página
Reload page
Carregar mais
Try again
Try now
Get started
Give feedback
Extend session
Sacar foto
Mandar mensaje
Contratar personal
Régler l’alarme
Donner son avis
Regler
Ausführen
Befehl ausführen
Abo verwalten
Abo kündigen
Sitzung verlängern
Ver oferta completa
Iscriviti alla newsletter
Prova di nuovo
Assine aqui
Llamar al conductor
Call driver
Iscriviti
Iscriviti con Google
Cancel your free trial
Cancel free trial
Cancelar prueba gratuita
Annuler l’essai gratuit
Cancel my booking
Cancel your ride request
Cancel money transfer
Confirm order cancellation
Confirm booking cancellation
Confirm order return
Submit return request
Confirmar cancelación del pedido
Finalizar pedido de devolución
Confirmar pedido de cancelamento
Confirmer l’annulation de la commande
Bestellung stornieren
Stornierung bestätigen
Conferma annullamento ordine
Order on hold
Hold my place in the queue
Drag to reorder
Desliza para borrar
Arrastra para ordenar
Zum Löschen wischen
Faites glisser pour supprimer
Provare
Abos
Fans of the band will have to pay more for the tickets of the next summer, the promoters say";
}
