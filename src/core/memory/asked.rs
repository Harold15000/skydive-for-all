//! Whether what somebody says asks for a recipe of the catalog. One out of place is worse than none, so it is strict.
//!
//! A recipe has phrases, the ways to ask for it, and a request asks for it if one of them is in it:
//! - Its words are said one after another; the small ones do not count. `send|write` is either of them, and `new|` can be
//!   there or not.
//! - `{name}` is something, whatever it is, and `…` something or nothing. After a `.` at the end, there is nothing else.
//! - It begins where an order begins: with the request, after a comma or after an «and». Further inside it is usually what
//!   somebody dictates, or another task. Only one that begins with `…` can be anywhere, and with `{name}`, after something:
//!   `{event} and add … Google Calendar` is «I see the dentist on Monday, add it to Google Calendar».
//! - Its first word is a verb, in any of its forms, unless there is an article before it: `the page as a PDF`.
//! - In that order there is none of the words that the recipe has in `not`: they say that it is another task. With a `…`
//!   before them, there are none in the whole request.
//! - Nowhere in it do they ask not to do it, or not yet: «write to Ana with Gmail, but don't send it». Nor to write it down
//!   for later: «put on my to-do list to write to Ana with Gmail».

use std::collections::HashSet;
use std::sync::LazyLock;

/// Small words, courtesies and ways to begin, of the six languages. Nobody has to say them, and an order begins after them.
const SMALL: &[&str] = &[
    // English
    "a", "an", "the", "this", "that", "these", "those", "some", "any", "to", "of", "on", "in", "at", "by", "for", "with", "from",
    "into", "as", "so", "or", "it", "its", "i", "me", "my", "you", "your", "we", "us", "our", "their", "him", "her", "them", "all",
    "here", "there", "now", "just", "also", "please", "can", "could", "would", "will", "want", "need", "have", "like", "let", "lets",
    "do", "not", "don", "dont", "hey", "hi", "hello", "ok", "okay", "ll", "d", "m", "s", "t", "ve", "re", "first", "help", "try", "go",
    "ahead", "thanks", "thank", "up", "uh", "erm", "hmm", "eh", "ah", "oh", "well", "maybe", "quickly", "moment", "sec",
    // Spanish
    "el", "la", "lo", "los", "las", "un", "una", "uno", "unos", "unas", "de", "del", "al", "en", "con", "por", "para", "que", "se", "le",
    "les", "te", "mi", "mis", "tu", "tus", "su", "sus", "nos", "os", "ya", "si", "no", "este", "esta", "esto", "ese", "esa", "eso", "estos",
    "estas", "aqui", "ahi", "alli", "ahora", "favor", "porfa", "porfavor", "puedes", "puede", "podrias", "podria", "quiero", "quisiera",
    "querria", "necesito", "gustaria", "hace", "falta", "mismo", "tengo", "hay", "vamos", "ve", "vete", "dame", "oye", "hola", "vale", "venga", "bueno", "ayudame",
    "ayudas", "tambien", "primero", "gracias", "o", "u", "pues", "entonces", "necesitaria", "momento", "momentito", "ratito",
    // French
    "une", "des", "du", "au", "aux", "ce", "cet", "cette", "ces", "l", "j", "n", "c", "qu", "je", "il", "elle", "vous", "ne",
    "nous", "moi", "toi", "lui", "ma", "mes", "mon", "ta", "ton", "tes", "sa", "ses", "leur", "dans", "sur", "sous", "avec", "pour",
    "par", "chez", "vers", "est", "ai", "ou", "plait", "stp", "svp", "peux", "pourrais", "pouvez", "pourriez", "veux", "voudrais",
    "aimerais", "faut", "besoin", "aide", "aides", "va", "vas", "maintenant", "alors", "aussi", "abord", "salut", "bonjour", "merci",
    "euh", "bah", "bon", "hein", "aurais", "aurait", "faudrait",
    // German
    "der", "die", "das", "den", "dem", "ein", "eine", "einen", "einem", "einer", "dies", "diese", "dieses", "diesen", "diesem", "dieser",
    "ich", "er", "es", "sie", "wir", "ihr", "uns", "mich", "mir", "dich", "dir", "mein", "meine", "meinen", "meinem", "meiner", "im", "am",
    "auf", "aus", "bei", "mit", "nach", "von", "vom", "zu", "zum", "zur", "fur", "uber", "um", "dass", "mal", "bitte", "kannst", "konntest",
    "konnen", "konnten", "wurdest", "wurde", "mochte", "gern", "gerne", "hatte", "brauche", "geh", "hilf", "sofort", "dafur", "dazu", "jetzt", "auch",
    "zuerst", "doch", "hallo", "danke", "kurz", "schnell", "nicht", "ahm", "ah", "tja", "na", "nen", "ner", "hatt", "brauch", "brauchte",
    "grad", "gerade", "einfach", "noch",
    // Portuguese
    "ao", "aos", "da", "das", "dos", "na", "nas", "num", "numa", "em", "um", "uma", "uns", "umas", "com", "pra", "nao",
    "pro", "pelo", "pela", "pelos", "pelas", "eu", "voce", "meu", "minha", "meus", "minhas", "seu", "sua", "isso", "isto", "essa", "esse",
    "desta", "deste", "nesta", "neste", "dessa", "desse", "nessa", "nesse", "pode", "podes", "podia", "podias", "poderia", "consegue",
    "consegues", "quero", "queria", "gostaria", "preciso", "ajuda", "ajudas", "vai", "agora", "oi", "ola", "primeiro", "obrigado", "obrigada",
    "bom", "entao", "precisava", "momentinho",
    // Italian
    "gli", "di", "dello", "della", "dei", "degli", "delle", "allo", "alla", "agli", "alle", "dal", "dallo", "dalla",
    "nel", "nello", "nella", "nei", "nelle", "sul", "sullo", "sulla", "sui", "per", "che", "mio", "mia", "miei", "mie", "ci", "ti", "non",
    "questo", "questa", "questi", "queste", "ho", "subito", "puoi", "puo", "potresti", "vorrei", "voglio", "devo", "bisogno", "serve", "fammi", "aiuti",
    "aiutami", "adesso", "ora", "anche", "prima", "favore", "ciao", "grazie", "allora", "dunque", "beh", "servirebbe", "avrei", "momentino",
];

/// Names as some hear them or say them, with the space before them. Whose they are says nothing.
const HEARD: &[(&str, &str)] = &[
    (" what's app", " whatsapp"),
    (" what’s app", " whatsapp"),
    (" whats app", " whatsapp"),
    (" you tube", " youtube"),
    (" yutub", " youtube"),
    (" g mail", " gmail"),
    (" g-mail", " gmail"),
    (" google mail", " gmail"),
    (" google dock", " google doc"),
    (" google meat", " meet"),
    (" google meet", " meet"),
    (" google drive", " drive"),
];

/// The ones that turn an order around.
const NO: &[&str] = &["not", "don", "dont", "no", "ne", "n", "nicht", "nao", "non"];

/// «Stop», in Spanish and in Portuguese, where an order begins. Anywhere else it is «for».
const STOP: &str = "para";

/// What says that something is not to be done yet, or that something else is done without it.
const NOT_YET: &[&[&str]] = &[
    &["without"], &["before"], &["sin"], &["antes", "de"], &["antes", "que"], &["sans"], &["avant", "de"], &["avant", "que"],
    &["ohne"], &["bevor"], &["sem"], &["senza"], &["prima", "di"], &["prima", "che"],
];

/// Where something is written down, or how somebody asks to be told later: what they say with it is not for now.
const NOTED: &[&str] = &[
    "on my to do list", "on the to do list", "to my to do list", "on my list", "in my notes", "in the notes", "remind me",
    "en las notas", "en mis notas", "en el bloc de notas", "a mi lista", "en mi lista", "recuérdame",
    "dans mes notes", "dans les notes", "à ma liste", "sur ma liste", "dans ma liste", "rappelle moi",
    "in meine Notizen", "in die Notizen", "auf meine Liste", "auf die Liste", "auf meine To do Liste", "erinnere mich",
    "nas notas", "nas minhas notas", "no bloco de notas", "à minha lista", "na minha lista", "lembra me", "me lembra", "me lembre",
    "nelle note", "nelle mie note", "alla mia lista", "nella mia lista", "ricordami",
];

/// Before one of these, «no» is Portuguese: on YouTube, and not without it.
const PLACES: &[&str] = &["whatsapp", "youtube", "gmail", "google", "drive", "meet", "netflix", "chrome", "edge", "browser", "navegador"];

/// How a verb ends when somebody asks for something, in the six languages. Not as in «creo», which asks for nothing.
const ENDINGS: &[&str] = &[
    "a", "e", "i", "s", "t", "st", "as", "es", "an", "en", "ad", "ed", "id", "am", "em", "et", "ez", "ar", "er", "ir", "are", "ere", "ire",
    "ate", "ete", "ite", "ons", "iamo", "ing", "ando", "endo", "iendo",
];

/// What is written together with it: «mándaselo», «mandagli».
const WITH_IT: &[&str] = &[
    "me", "te", "se", "le", "la", "lo", "les", "las", "los", "nos", "os", "mi", "ti", "si", "ci", "vi", "li", "gli", "glie",
];

/// How many of the words that count are looked at to find an order. A `…` can be any number of them, and with two in the same
/// phrase the time would grow with the cube of what somebody dictates.
const LOOKED_AT: usize = 200;

/// What joins two orders.
const AND: &[&str] = &["and", "then", "y", "luego", "despues", "et", "puis", "ensuite", "und", "dann", "danach", "e", "ed", "poi", "depois"];

/// What somebody dictates goes after one of these.
const SAYING: &[&str] = &[
    "that", "saying", "says", "say", "telling", "asking", "text", "about", // English
    "que", "diciendo", "diciendole", "dice", "diga", "preguntando", "texto", "sobre", "disant", "dit", "texte", // Spanish and French
    "dass", "ob", "dizendo", "diz", "perguntando", "che", "dicendo", "chiedendo", "testo", // German, Portuguese and Italian
];

/// What was said, word by word.
pub struct Said {
    /// All the words: whole, in lowercase and without accents.
    all: Vec<String>,
    /// Where the ones that count are: not the small ones.
    counted: Vec<usize>,
    /// Where each order begins: its first word, small or not, and which of the counted ones is its verb.
    orders: Vec<(usize, usize)>,
    /// Where each one that asks not to do something begins.
    against: Vec<usize>,
    /// Where something else begins.
    ends: Vec<usize>,
}

impl Said {
    pub fn new(text: &str) -> Said {
        static IS_SMALL: LazyLock<HashSet<&str>> = LazyLock::new(|| SMALL.iter().copied().collect());
        // The Portuguese verb is a small word without its accent.
        let text = text.to_lowercase().replace("pôr", "põe");
        // A word with its accents apart is the same one.
        let plain = text.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(fold);
        let text: Vec<char> = named(&plain.collect::<String>()).chars().collect();
        let mut said = Said { all: vec![], counted: vec![], orders: vec![], against: vec![], ends: vec![] };
        // Where the order that has no verb yet begins.
        let mut fresh = Some(0);
        let mut next = 0;
        for piece in text.split_inclusive(|c| !c.is_alphanumeric()) {
            next += piece.len();
            let word: String = piece.iter().filter(|c| c.is_alphanumeric()).collect();
            if !word.is_empty() {
                let place = said.all.len();
                if AND.contains(&word.as_str()) {
                    said.ends.push(place);
                    fresh = Some(place + 1);
                } else if !IS_SMALL.contains(word.as_str()) || (word == STOP && fresh == Some(place)) {
                    if let Some(first) = fresh.take() {
                        let before = &said.all[first..];
                        let is_on = PLACES.contains(&word.as_str()) && before.last().is_some_and(|w| w == "no");
                        if before[..before.len() - usize::from(is_on)].iter().any(|w| NO.contains(&w.as_str())) {
                            said.against.push(first);
                        } else {
                            said.orders.push((first, said.counted.len()));
                        }
                    }
                    said.counted.push(place);
                }
                said.all.push(word);
            }
            // Not the comma of «1,5» nor the point of «example.com».
            let last = piece.last().filter(|_| text.get(next).is_none_or(|c| c.is_whitespace()));
            if last.is_some_and(|c| ".,;!?…\n".contains(*c)) || piece.last().is_some_and(|c| "¿¡".contains(*c)) {
                said.ends.push(said.all.len());
                fresh = Some(said.all.len());
            } else if last == Some(&':') {
                said.ends.push(said.all.len());
            }
        }
        said
    }

    /// The words that count.
    fn words(&self) -> impl Iterator<Item = &str> {
        self.counted.iter().map(|&place| self.all[place].as_str())
    }

    /// The last of them in which an order is looked for.
    fn end(&self) -> usize {
        self.counted.len().min(LOOKED_AT)
    }

    /// Whether nothing else begins after the word that is in one place, up to the one in another, or in the first one.
    fn is_together(&self, places: std::ops::RangeInclusive<usize>) -> bool {
        self.ends.get(self.ends.partition_point(|end| end < places.start())).is_none_or(|end| !places.contains(end))
    }

    /// Whether, in any place of it, they ask not to do one of these things, or not yet.
    fn refuses(&self, verbs: &HashSet<String>) -> bool {
        let is_verb = |place: usize| verbs.iter().any(|v| same_verb(v, &self.all[place]));
        (0..self.all.len()).any(|at| {
            let words = &self.all[at..];
            let is_on = words[0] == "no" && words.get(1).is_some_and(|w| PLACES.contains(&w.as_str()));
            let is_no = NO.contains(&words[0].as_str()) && !is_on;
            if !is_no && !NOT_YET.iter().any(|n| words.iter().zip(*n).filter(|(w, n)| w == n).count() == n.len()) {
                return false;
            }
            let next = self.counted.partition_point(|&place| place <= at);
            // «Schick sie nicht ab».
            let before = self.counted[..next].iter().rfind(|&&place| place < at && words[0] == "nicht");
            self.counted.get(next).is_some_and(|&next| self.is_together(at + 1..=next) && is_verb(next))
                || before.is_some_and(|&it| self.is_together(it + 1..=at) && is_verb(it))
        })
    }

    /// The words of the order that goes from one place to another, up to what is dictated.
    fn order(&self, first: usize, last: usize, dictated: bool) -> &[String] {
        let from = self.ends[..self.ends.partition_point(|&end| end <= first)].last().map_or(0, |&end| end);
        let is_end = |place: &usize| {
            self.ends.binary_search(place).is_ok() || (dictated && SAYING.contains(&self.all[*place].as_str()))
        };
        &self.all[from..(last + 1..self.all.len()).find(is_end).unwrap_or(self.all.len())]
    }
}

/// With the names as they are written.
fn named(text: &str) -> String {
    // In French, to feel like something has the letters of «send» in it.
    let text = format!(" {text}").replace("e-mail", "email").replace("ai envie d", "ai d");
    HEARD.iter().fold(text, |text, (heard, name)| if text.contains(heard) { text.replace(heard, name) } else { text })
}

fn fold(c: char) -> char {
    match c {
        'ã' => 'a',
        'õ' => 'o',
        _ => super::fold(c),
    }
}

/// The word of a phrase, or its plural if it is not a single letter.
fn same(word: &str, said: &str) -> bool {
    let ends: &[&str] = if word.len() > 1 { &["", "s", "es", "n", "en", "e"] } else { &[""] };
    said.strip_prefix(word).is_some_and(|end| ends.contains(&end))
}

/// The verb of a phrase in any of its forms: «manda», «mándale», «mandar», «mande»; «abre» and «abrir».
fn same_verb(word: &str, said: &str) -> bool {
    if word.as_bytes().first() != said.as_bytes().first() || (said == STOP && word != STOP) {
        return false;
    }
    let root = word.strip_suffix(['a', 'e', 'i', 'o']).filter(|root| root.len() > 2).unwrap_or(word);
    let length = root.chars().count();
    if length > 4 {
        // Its last letter can change: «envoie» and «envoyer».
        return root.chars().zip(said.chars()).take_while(|(a, b)| a == b).count() >= length - 1;
    }
    // A short one is also the beginning of other words: «pare», «parle», «parece».
    fn is_ending(end: &str, whole: bool, more: usize) -> bool {
        let with_it = || WITH_IT.iter().filter_map(|it| end.strip_suffix(it)).any(|end| is_ending(end, whole, more - 1));
        ENDINGS.contains(&end) || (whole && end.is_empty()) || (more > 0 && with_it())
    }
    said == root || said == word || said.strip_prefix(root).is_some_and(|end| is_ending(end, root == word, 2))
}

enum Part {
    /// One of these words. The verb is the first one, and the first one after an «and»: there an order begins.
    Word { options: Vec<String>, is_verb: bool, needed: bool },
    /// `{name}`, or `…` if nothing is needed.
    Gap { needed: bool },
    /// The end of the order.
    End,
}

/// The ways to ask for a recipe, and what says that it is another task.
pub struct Ways {
    phrases: Vec<Phrase>,
    not: Vec<Not>,
    /// What its phrases begin with.
    verbs: HashSet<String>,
}

impl Ways {
    pub fn new<'a>(phrases: impl Iterator<Item = &'a String>, not: &[String]) -> Ways {
        // One word is not a way to ask for anything.
        let phrases: Vec<Phrase> = phrases.map(|p| Phrase::new(p)).filter(|p| p.length() > 1).collect();
        let verbs = phrases.iter().flat_map(Phrase::verbs).cloned().collect();
        Ways { phrases, not: not.iter().map(|n| Not::new(n)).collect(), verbs }
    }

    /// Where the words that ask for it are in what was said; none, if it does not. What is dictated, if the recipe writes it,
    /// can have the words of other tasks.
    pub fn asked(&self, said: &Said, dictated: bool) -> HashSet<usize> {
        let asked: HashSet<usize> = self.phrases.iter().filter_map(|p| p.asked(said, &self.not, dictated)).flatten().collect();
        static NOTES: LazyLock<Vec<Not>> = LazyLock::new(|| NOTED.iter().map(|n| Not::new(n)).collect());
        let is_for_now = || !said.refuses(&self.verbs) && !NOTES.iter().any(|n| n.is_in(&said.all));
        if !asked.is_empty() && is_for_now() { asked } else { HashSet::new() }
    }
}

/// Words that say that it is another task.
pub struct Not {
    words: Vec<String>,
    /// In the whole request, and not only in the order that asks for it.
    anywhere: bool,
}

impl Not {
    pub fn new(text: &str) -> Not {
        Not { words: Said::new(text).all, anywhere: text.starts_with('…') }
    }

    fn is_in(&self, words: &[String]) -> bool {
        words.windows(self.words.len()).any(|some| some.iter().zip(&self.words).all(|(said, word)| same(word, said)))
    }
}

/// A way to ask for a recipe.
pub struct Phrase(Vec<Part>);

impl Phrase {
    pub fn new(text: &str) -> Phrase {
        let mut parts = vec![];
        let mut is_verb = true;
        for (i, piece) in named(&text.to_lowercase()).split(['{', '}']).enumerate() {
            if i % 2 == 1 {
                is_verb &= !parts.is_empty();
                parts.push(Part::Gap { needed: true });
                continue;
            }
            for word in piece.split_whitespace() {
                if word == "…" {
                    is_verb &= !parts.is_empty();
                    parts.push(Part::Gap { needed: false });
                    continue;
                }
                if AND.contains(&word) {
                    is_verb = true;
                    continue;
                }
                if word == "." {
                    parts.push(Part::End);
                    continue;
                }
                // None, if it is a small one; two, in «Google-Dokument».
                let words = word.split('|').map(Said::new);
                let mut found: Vec<String> = words.flat_map(|said| said.words().map(str::to_string).collect::<Vec<_>>()).collect();
                found.retain(|w| is_verb || w != STOP);
                is_verb &= !found.is_empty();
                let needed = word.split('|').all(|option| !option.is_empty());
                let together = if word.contains('|') { found.len().max(1) } else { 1 };
                for options in found.chunks(together) {
                    parts.push(Part::Word { options: options.to_vec(), is_verb: std::mem::take(&mut is_verb), needed });
                }
            }
        }
        Phrase(parts)
    }

    /// How many words it needs, and names.
    pub fn length(&self) -> usize {
        self.0.iter().filter(|p| matches!(p, Part::Word { needed: true, .. } | Part::Gap { needed: true })).count()
    }

    /// What it begins with, and what follows an «and», if it is a verb.
    fn verbs(&self) -> impl Iterator<Item = &String> {
        self.0.iter().flat_map(|p| if let Part::Word { options, is_verb: true, .. } = p { &options[..] } else { &[] })
    }

    /// The places of its words in what was said, if that asks for it this way.
    pub fn asked(&self, said: &Said, not: &[Not], dictated: bool) -> Option<Vec<usize>> {
        let (before, parts) = match self.0.split_first() {
            Some((Part::Gap { needed }, rest)) => (Some(usize::from(*needed)), rest),
            _ => (None, &self.0[..]),
        };
        let try_from = |start: usize| {
            let taken = follow(parts, said, start)?;
            let (first, last) = (*taken.first()?, *taken.last()?);
            let order = said.order(first, last, dictated);
            let is_other = not.iter().any(|n| n.is_in(if n.anywhere { &said.all } else { order }));
            (!is_other && !said.against.iter().any(|place| (first..last).contains(place))).then_some(taken)
        };
        match before {
            Some(before) => (before..said.end()).find_map(try_from),
            None => said.orders.iter().take_while(|o| o.1 < said.end()).find_map(|o| try_from(o.1)),
        }
    }
}

/// Where the words of these parts are, from this one of the counted on.
fn follow(parts: &[Part], said: &Said, at: usize) -> Option<Vec<usize>> {
    let place = said.counted.get(at).copied();
    // Whether there is something else in the same order.
    let goes_on = || {
        let before = at.checked_sub(1).map_or(0, |before| said.counted[before] + 1);
        place.is_some_and(|place| said.is_together(before..=place))
    };
    match parts.split_first() {
        None | Some((Part::Gap { needed: false }, [])) => Some(vec![]),
        Some((Part::Gap { .. }, [])) => goes_on().then(Vec::new),
        Some((Part::End, _)) => (!goes_on()).then(Vec::new),
        Some((Part::Gap { needed }, rest)) => {
            (at + usize::from(*needed)..said.end()).find_map(|next| follow(rest, said, next))
        }
        Some((Part::Word { options, is_verb, needed }, rest)) => {
            let is_it = |place: &usize| {
                let fits = if *is_verb { same_verb } else { same };
                options.iter().any(|o| fits(o, &said.all[*place])) && (!is_verb || said.orders.iter().any(|o| o.1 == at))
            };
            let with_it = place.filter(is_it).and_then(|place| {
                let mut taken = follow(rest, said, at + 1)?;
                taken.insert(0, place);
                Some(taken)
            });
            with_it.or_else(|| if *needed { None } else { follow(rest, said, at) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether this request asks for a recipe with these phrases.
    fn asks(phrases: &[&str], not: &[&str], request: &str) -> bool {
        let owned = |list: &[&str]| list.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        !Ways::new(owned(phrases).iter(), &owned(not)).asked(&Said::new(request), false).is_empty()
    }

    #[test]
    fn the_words_go_one_after_another_from_where_an_order_begins() {
        let one = ["manda un WhatsApp a {nombre}"];
        for request in [
            "Manda un WhatsApp a Ana",
            "¿Puedes mandarle un WhatsApp a Ana, por favor?",
            "Oye, mándale un whatsapp a Ana diciendo que ya voy",
            "Abre el correo y manda un WhatsApp a Ana",
            "Quiero que le mandes un WhatsApp a Ana",
        ] {
            assert!(asks(&one, &[], request), "{request}");
        }
        for request in [
            "¿Qué me ha mandado Ana por WhatsApp?",
            "Abre la foto que me mandaron por WhatsApp",
            "Escribe en la nota que Luis manda un WhatsApp cada día",
            "Manda un correo por WhatsApp",
            "WhatsApp",
            "",
        ] {
            assert!(!asks(&one, &[], request), "{request}");
        }
    }

    #[test]
    fn a_name_is_something_and_the_dots_also_nothing() {
        let play = ["play {song} on YouTube"];
        assert!(asks(&play, &[], "Play Billie Jean by Michael Jackson on YouTube"));
        assert!(asks(&play, &[], "Play Simon and Garfunkel on YouTube"));
        assert!(!asks(&play, &[], "Play YouTube"));
        let send = ["send … WhatsApp"];
        assert!(asks(&send, &[], "Send a WhatsApp to Ana"));
        assert!(asks(&send, &[], "Send Ana a quick WhatsApp"));
        assert!(!asks(&send, &[], "Read me the WhatsApp that I have to send to Ana"));
        // At the end, something in the same order.
        let play = ["pon en YouTube {canción}"];
        assert!(asks(&play, &[], "Pon en YouTube Bohemian Rhapsody"));
        assert!(!asks(&play, &[], "Pon YouTube, por favor"));
        assert!(!asks(&play, &[], "Pon YouTube y baja el volumen"));
        // The verb of a German sentence is at its end.
        let send = ["… WhatsApp schicken"];
        assert!(asks(&send, &[], "Kannst du Ana eine WhatsApp schicken"));
        assert!(asks(&send, &[], "WhatsApp schicken an Ana"));
        assert!(!asks(&send, &[], "Kannst du mir die Fotos aus WhatsApp in eine Mail schicken"));
    }

    #[test]
    fn it_can_have_several_words_for_the_same_and_the_verbs_change() {
        let write = ["write|send … email|mail with Gmail"];
        assert!(asks(&write, &[], "Write a long e-mail with Gmail"));
        assert!(asks(&write, &[], "send Ana a mail with Gmail"));
        assert!(!asks(&write, &[], "read Ana's mail with Gmail"));
        assert_eq!(Phrase::new(write[0]).length(), 3);
        // The one that begins, and the one after an «and».
        let open = ["abre WhatsApp y manda|escribe un mensaje a {nombre}"];
        assert!(asks(&open, &[], "Quiero que abras WhatsApp y le escribas un mensaje a Ana"));
        assert!(asks(&open, &[], "Abre WhatsApp, mándale un mensaje a Ana"));
        assert!(!asks(&open, &[], "Abre WhatsApp y léeme el mensaje que me mandó Ana"));
        assert!(!asks(&["pon un mensaje"], &[], "pon la mensajería"));
        // The longer it is, the more of it has to be there.
        assert!(asks(&["WhatsApp {name} and tell"], &[], "WhatsApp Mum and tell her that we are fine"));
        assert!(!asks(&["WhatsApp {name} and tell"], &[], "Whats in the news? Tell Ana"));
        // After an article, it is a noun: only itself and its plural.
        assert!(asks(&["the page … PDF"], &[], "I want these pages as a PDF"));
        assert!(asks(&["the page … PDF"], &[], "Page as PDF"));
        assert!(!asks(&["the page … PDF"], &[], "Paga la factura en PDF"));
        assert!(!asks(&["the page … PDF"], &[], "Open the page and the PDF"));
        let and = ["… WhatsApp y manda|escribe"];
        assert!(asks(&and, &[], "Ve a WhatsApp y mándale un mensaje a Ana"));
        assert!(!asks(&and, &[], "Léeme el WhatsApp que me mandó Ana"));
    }

    #[test]
    fn a_word_can_be_there_or_not() {
        let folder = ["create|make new| folder in Drive"];
        for request in ["Create a folder in Drive", "Make a new folder in Drive"] {
            assert!(asks(&folder, &[], request), "{request}");
        }
        assert!(!asks(&folder, &[], "Create a big folder in Drive"));
        assert!(asks(&["new| Google Doc"], &[], "A Google Doc, please"));
        // The small ones do not count here either.
        assert!(asks(&["create a folder on|in the desktop"], &[], "Create a folder on the desktop"));
        // Also when it could be the next one.
        assert!(asks(&["pause YouTube| video|YouTube"], &[], "Pause YouTube"));
        assert!(asks(&["pause YouTube| video|YouTube"], &[], "Pause the YouTube video"));
        assert_eq!(Phrase::new(folder[0]).length(), 3);
        assert_eq!(Phrase::new("hotel … en {ciudad}").length(), 2);
    }

    #[test]
    fn whole_words_and_their_plurals() {
        assert!(asks(&["busca un hotel en {ciudad}"], &[], "Busca hoteles en Roma"));
        assert!(asks(&["pausa el vídeo"], &[], "pausa el video"));
        assert!(asks(&["inicia uma reunião"], &[], "Inicia uma reuniao"));
        assert!(asks(&["pausa el vídeo"], &[], "pausa el vi\u{301}deo"));
        assert!(!asks(&["pausa el vídeo"], &[], "pausa la videollamada"));
        assert!(!asks(&["mute WhatsApp"], &[], "mute whats playing"));
        // A letter has no plural: «l'hôtel» and «les hôtels».
        assert!(asks(&["trouve … hôtel"], &["l'hôtel"], "Trouve les hôtels de Lyon"));
        assert!(!asks(&["trouve … hôtel"], &["l'hôtel"], "Trouve l'adresse de l'hôtel"));
        // «Pôr» is a verb and «por» is not.
        assert!(asks(&["põe o vídeo mais devagar"], &[], "Podes pôr o vídeo mais devagar?"));
        assert!(asks(&["procura um hotel"], &[], "Por favor, procura um hotel"));
        // A shorter one is another word, maybe in another language.
        assert!(!asks(&["… Meet starten"], &[], "What time does my Meet start"));
    }

    #[test]
    fn what_somebody_asks_not_to_do_is_not_an_order() {
        let send = ["send … WhatsApp", "manda un WhatsApp", "envia um WhatsApp", "envoie un WhatsApp"];
        for request in ["Don't send the WhatsApp", "Do not send Ana a WhatsApp", "No mandes el WhatsApp", "Não envies o WhatsApp"] {
            assert!(!asks(&send, &[], request), "{request}");
        }
        assert!(asks(&send, &[], "No, manda un WhatsApp"));
        // «In the», in Portuguese.
        assert!(asks(&["… Drive … cria uma pasta"], &[], "No Drive, cria uma pasta"));
        for (phrase, request) in [
            ("um Drive cria uma pasta", "No Google Drive cria-me uma pasta"),
            ("WhatsApp e manda", "No WhatsApp, manda mensagem pra Ana"),
            ("um YouTube põe", "No YouTube põe Aquarela"),
        ] {
            assert!(asks(&[phrase], &[], request), "{request}");
        }
        assert!(!asks(&["un nuevo documento"], &[], "No quiero un nuevo documento"));
        assert!(!asks(&["un nuevo documento"], &[], "No nuevo documento"));
    }

    #[test]
    fn a_word_that_says_it_is_another_task_leaves_it_out() {
        let make = ["make|write a Google Doc", "a new Google Doc"];
        let not = ["the google doc", "photo", "the new"];
        assert!(!asks(&make, &not, "Write in the Google Doc that we are late"));
        assert!(asks(&make, &not, "I need a new Google Doc"));
        assert!(!asks(&make, &not, "The new Google Doc has a mistake"));
        // Anywhere in that order, and not in the others.
        let send = ["send … WhatsApp"];
        assert!(!asks(&send, &not, "Send the photos to Ana on WhatsApp"));
        assert!(!asks(&send, &not, "Send a WhatsApp to Ana with the photos"));
        assert!(asks(&send, &not, "Send a WhatsApp to Ana and open the photos"));
        assert!(asks(&send, &not, "Open the photos, then send a WhatsApp to Ana"));
        assert!(!asks(&["… WhatsApp schicken"], &["fotos"], "Kannst du Ana die Fotos per WhatsApp schicken"));
    }

    #[test]
    fn what_is_not_to_be_done_or_not_yet_is_not_asked_for() {
        let send = [
            "write|send … WhatsApp", "escribe|envía|manda … WhatsApp", "écris|envoie … WhatsApp", "schreib|schick|sende … WhatsApp",
            "escreve|envia|manda … WhatsApp", "scrivi|invia|manda … WhatsApp", "um WhatsApp manda",
        ];
        for request in [
            "Write a WhatsApp to Ana but don't send it",
            "Write a WhatsApp to Ana saying that I am late, but do not send it yet",
            "Write a WhatsApp to Ana without sending it",
            "Write a WhatsApp to Ana and let me read it before you send it",
            "Escribe un WhatsApp a Ana que llego tarde pero no lo envíes",
            "Escribe un WhatsApp a Ana sin enviarlo",
            "Escribe un WhatsApp a Ana y enséñamelo antes de mandarlo",
            "Écris un WhatsApp à Ana mais ne l'envoie pas",
            "Écris un WhatsApp à Ana sans l'envoyer",
            "Schreib eine WhatsApp an Ana, aber schick sie noch nicht",
            "Schreib eine WhatsApp an Ana, aber schick sie nicht ab",
            "Schreib eine WhatsApp an Ana, ohne sie zu senden",
            "Escreve um WhatsApp à Ana mas não o envies",
            "Scrivi un WhatsApp ad Ana ma non inviarlo",
            "Scrivi un WhatsApp ad Ana senza mandarlo",
        ] {
            assert!(!asks(&send, &[], request), "{request}");
        }
        for request in [
            "No, manda un WhatsApp a Ana",
            "Manda un WhatsApp a Ana diciendo que no voy",
            "Manda un WhatsApp a Ana antes de comer",
            "Send a WhatsApp to Ana saying that I am not coming",
            "Schick eine WhatsApp an Ana, dass ich nicht komme",
            "No WhatsApp manda uma mensagem à Ana",
        ] {
            assert!(asks(&send, &[], request), "{request}");
        }
    }

    #[test]
    fn a_way_to_ask_does_not_go_over_what_they_do_not_want() {
        let dark = ["leave|deja|pon … Chrome … dark|oscuro"];
        for request in ["Deja Chrome como está, no me lo pongas en oscuro", "Leave Chrome as it is and don't make it dark"] {
            assert!(!asks(&dark, &[], request), "{request}");
        }
        for request in ["Pon Chrome, si no lo está ya, en oscuro", "No me gusta tanta luz, pon Chrome en oscuro"] {
            assert!(asks(&dark, &[], request), "{request}");
        }
    }

    #[test]
    fn what_is_to_be_written_down_is_not_asked_for() {
        let folder = ["create|crea|hacer|créer|erstellen|criar|creare a folder|carpeta|dossier|Ordner|pasta|cartella"];
        for request in [
            "Put this on my to-do list, create a folder", "Apunta en las notas, hacer una carpeta", "Ajoute à ma liste de choses à faire, créer un dossier",
            "Schreib auf meine Liste, erstellen einen Ordner", "Anota no bloco de notas, criar uma pasta", "Scrivi nelle note, creare una cartella",
            "Remind me tomorrow, create a folder", "Recuérdame mañana, crea una carpeta",
        ] {
            assert!(!asks(&folder, &[], request), "{request}");
        }
        for request in ["Create a folder for my notes", "Crea una carpeta con la lista de la compra"] {
            assert!(asks(&folder, &[], request), "{request}");
        }
    }

    #[test]
    fn a_word_that_only_begins_as_a_long_verb_is_another_one() {
        for (verb, forms, others) in [
            ("demande", "demande demander demandez demandes", "demain demi"),
            ("envoie", "envoie envoyer envoyez envoies", "envie environ"),
            ("envia", "envia enviar envie envía enviarle", "envidia"),
        ] {
            for word in forms.split(' ') {
                assert!(asks(&[&format!("{verb} YouTube")], &[], &format!("{word} YouTube")), "{word}");
            }
            for word in others.split(' ') {
                assert!(!asks(&[&format!("{verb} YouTube")], &[], &format!("{word} YouTube")), "{word}");
            }
        }
        assert!(!asks(&["envia … WhatsApp"], &[], "J'ai envie de lire mes messages WhatsApp"));
        assert!(asks(&["envoie … WhatsApp"], &[], "J'ai envie d'envoyer un WhatsApp à Ana"));
    }

    #[test]
    fn with_the_dots_before_it_a_word_counts_in_the_whole_request() {
        let (write, not) = (["write … email … Gmail"], ["… draft", "photo"]);
        assert!(!asks(&write, &not, "Write an email to Ana with Gmail and leave it as a draft"));
        assert!(!asks(&write, &not, "Open the drafts, then write an email to Ana with Gmail"));
        assert!(asks(&write, &not, "Write an email to Ana with Gmail and open the photos"));
    }

    #[test]
    fn what_is_dictated_can_say_anything() {
        let send = Ways::new(["send|manda … WhatsApp".to_string()].iter(), &["photo".to_string(), "foto".to_string()]);
        let asked = |request: &str, dictated: bool| !send.asked(&Said::new(request), dictated).is_empty();
        for request in [
            "Send a WhatsApp to Ana saying that I have the photos",
            "Send a WhatsApp to Ana: I have the photos",
            "Manda a Ana un WhatsApp que diga que me pase las fotos",
        ] {
            assert!(asked(request, true), "{request}");
        }
        assert!(!asked("Send a WhatsApp to Ana with the photos saying that they are mine", true));
        // A recipe that types nothing has nothing dictated.
        assert!(!asked("Send a WhatsApp to Ana that has the photos", false));
    }

    #[test]
    fn a_name_can_be_heard_as_other_words() {
        for (phrase, request) in [
            ("send … WhatsApp", "Send my mum a what's app saying that we landed"),
            ("send … WhatsApp", "Send a Whats App to Ana"),
            ("play {song} on YouTube", "Play Billie Jean on You Tube"),
            ("write … Gmail", "Write to Ana with G Mail"),
            ("schreib … Gmail", "Schreib Anna mit Google Mail"),
            ("start a Google Doc", "Start a Google dock called Notes"),
            ("start a Meet", "Start a Google meat"),
            // Whose they are does not say which one.
            ("en Drive crea una carpeta", "En Google Drive crea una carpeta"),
            ("un Meet nuevo", "Un Google Meet nuevo"),
            // Nor in the phrase.
            ("start a Google Meet", "Start a Meet"),
            ("start a Google Meet", "Start a Google Meet"),
        ] {
            assert!(asks(&[phrase], &[], request), "{request}");
        }
        assert!(asks(&["read mail"], &[], "Reading mail"));
        assert!(!asks(&["… Gmail"], &[], "I was reading mail"));
    }

    #[test]
    fn to_stop_something_is_not_for_something() {
        let stop = ["pausa|para vídeo YouTube| ."];
        for request in ["Para el vídeo", "Oye, para el vídeo de YouTube, por favor", "Para o vídeo um momento", "Abre YouTube y para el vídeo"] {
            assert!(asks(&stop, &[], request), "{request}");
        }
        for request in ["Busca música para el vídeo", "Para el vídeo de la boda necesito música", "Para YouTube", "Para Ana, el vídeo"] {
            // Nor with another form of the same verb, if the phrase does not say how it ends.
            assert!(!asks(&[stop[0], "pare|parar vídeo"], &[], request), "{request}");
        }
        // Inside a phrase it is «for», which can be said or not.
        assert!(asks(&["manda un WhatsApp para {nombre}"], &[], "Manda un WhatsApp a Ana"));
        assert!(asks(&["abre YouTube y para vídeo"], &[], "Abre YouTube y para el vídeo"));
    }

    #[test]
    fn what_begins_as_a_verb_can_be_another_word() {
        for (verb, forms, others) in [
            ("pare", "pare paren parad parar páralo pararlo páramelo parando", "parle parlami parece parte parque parliamo"),
            ("crea", "crea cree crear créame creando creare", "crema credenciales crédito creative creo creator"),
            ("cria", "cria crie criar criando", "crisis cristiano cricket"),
            ("abre", "abre abra abrir ábreme abrid", "abril abrigo"),
            ("sube", "sube suba subir súbele súbeselo", "subtitles subasta"),
            ("joue", "joue jouer jouez jouons", "journal jour"),
            ("pon", "pon ponme ponlo ponérmelo poner poned pone", "pondera pontífice"),
            ("mach", "mach mache machen machst macht", "machine macho"),
            ("manda", "manda mándale mándaselo mandarle mandami mandagli mande", "mandril mandarina"),
            ("make", "make makes making", "makeup"),
            ("send", "send sends sending", "sendero"),
        ] {
            for word in forms.split(' ') {
                assert!(asks(&[&format!("{verb} YouTube")], &[], &format!("{word} YouTube")), "{word}");
            }
            for word in others.split(' ') {
                assert!(!asks(&[&format!("{verb} YouTube")], &[], &format!("{word} YouTube")), "{word}");
            }
        }
    }

    #[test]
    fn what_is_said_while_thinking_does_not_begin_an_order() {
        let send = ["manda un WhatsApp", "envoie un WhatsApp", "schick eine WhatsApp", "the page … PDF"];
        for request in [
            "Eh… manda un WhatsApp a Ana",
            "Pues manda un WhatsApp a Ana",
            "Euh, j'aurais besoin d'envoyer un WhatsApp à Ana",
            "Ähm also schick Anna nen kurzen… schick ne WhatsApp an Anna",
            "Um, well, the page I have open, I'd like a PDF of it",
        ] {
            assert!(asks(&send, &[], request), "{request}");
        }
    }

    #[test]
    fn what_a_phrase_needs_can_be_said_before_it() {
        let add = ["{evento} y apunta|pon … Google Calendar"];
        for request in [
            "Tengo dentista el lunes a las cinco, apúntalo en Google Calendar",
            "El viernes cena Marta. ¿Me lo puedes poner en el Google Calendar?",
        ] {
            assert!(asks(&add, &[], request), "{request}");
        }
        for request in ["Pon Google Calendar", "Oye, pon Google Calendar", "Tengo dentista el lunes y lo puse en Google Calendar"] {
            assert!(!asks(&add, &[], request), "{request}");
        }
    }

    #[test]
    fn a_number_or_an_address_does_not_begin_an_order() {
        assert!(!asks(&["pausa el vídeo"], &[], "write to tom@example.com pausa el vídeo"));
        assert!(asks(&["pon … velocidad {número}"], &[], "Pon el vídeo a velocidad 1,5"));
        assert_eq!(Said::new("a la velocidad 1,5. Pausa").orders, [(0, 0), (5, 3)]);
    }
}
