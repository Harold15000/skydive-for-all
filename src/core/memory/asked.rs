//! Whether what somebody says asks for a recipe of the catalog. One out of place is worse than none, so it is strict.
//!
//! A recipe has phrases, the ways to ask for it, and a request asks for it if one of them is in it:
//! - Its words are said one after another; the small ones do not count. `send|write` is either of them, and `new|` can be
//!   there or not.
//! - `{name}` is something, whatever it is, and `…` something or nothing. After a `.` at the end, there is nothing else.
//! - `=on|by` is one of these small words, which has to be right there, and `{=name}` only what somebody can be called. Without
//!   them «write an essay on Instagram» and «tell Ana that I saw it on Instagram» would be ways to write to somebody there.
//! - It begins where an order begins: with the request, after a comma or after an «and». Further inside it is usually what
//!   somebody dictates, or another task. Only one that begins with `…` can be anywhere, and with `{name}`, after something:
//!   `{event} and add … Google Calendar` is «I see the dentist on Monday, add it to Google Calendar».
//! - Its first word is a verb, in any of its forms, unless there is an article before it: `the page as a PDF`.
//! - In that order there is none of the words that the recipe has in `not`: they say that it is another task. With a `…`
//!   before them, there are none in the whole request. With a `…` after them, there are none before what somebody is told, which
//!   can be anything: «tell Ana on WhatsApp the door is to the left».
//! - Nowhere in it do they ask not to do it, or not yet: «write to Ana with Gmail, but don't send it». Nor something in its
//!   place: «instead of a WhatsApp, …». Nor to write it down for later: «put on my to-do list to write to Ana with Gmail».
//! - It is not done yet: «I created a Google Doc, open it». Nor do they take it back: «send a WhatsApp to Ana, no wait, …».
//! - It is not in what they dictate, which is all that follows a colon: «write to Ana with Gmail: play this on YouTube».
//! - What sends or publishes something is asked for now, and all of it: not «post tomorrow on X that we open», nor «write to Ana on
//!   WhatsApp that I'm late, but I'll send it myself». What is dictated can say so: «write to Ana that I'll do it tomorrow myself».

use std::collections::HashSet;
use std::sync::LazyLock;

/// Small words, courtesies and ways to begin, of the six languages. Nobody has to say them, and an order begins after them.
const SMALL: &[&str] = &[
    // English
    "a", "an", "the", "this", "that", "these", "those", "some", "any", "to", "of", "on", "in", "at", "by", "for", "with", "from",
    "into", "via", "through", "tramite", "as", "so", "or", "it", "its", "i", "me", "my", "you", "your", "we", "us", "our", "their", "him", "her", "them", "all",
    "here", "there", "now", "just", "also", "please", "can", "could", "would", "will", "want", "need", "have", "like", "let", "lets",
    "do", "not", "don", "dont", "hey", "hi", "hello", "ok", "okay", "ll", "d", "m", "s", "t", "ve", "re", "first", "help", "try", "go",
    "ahead", "thanks", "thank", "up", "uh", "erm", "hmm", "eh", "ah", "oh", "well", "maybe", "quickly", "moment", "sec", "wanna", "gotta",
    // Spanish
    "el", "la", "lo", "los", "las", "un", "una", "uno", "unos", "unas", "de", "del", "al", "en", "con", "por", "para", "que", "se", "le",
    "les", "te", "mi", "mis", "tu", "tus", "su", "sus", "nos", "os", "ya", "si", "no", "este", "esta", "esto", "ese", "esa", "eso", "estos",
    "estas", "aqui", "ahi", "alli", "ahora", "favor", "porfa", "porfavor", "puedes", "puede", "podrias", "podria", "quiero", "quisiera",
    "querria", "necesito", "gustaria", "hace", "falta", "mismo", "tengo", "hay", "vamos", "ve", "vete", "dame", "oye", "hola", "vale", "venga", "bueno", "ayudame",
    "ayudas", "tambien", "primero", "gracias", "o", "u", "pues", "entonces", "necesitaria", "momento", "momentito", "ratito",
    "desde", "apetece",
    // French
    "une", "des", "du", "au", "aux", "ce", "cet", "cette", "ces", "l", "j", "n", "c", "qu", "je", "il", "elle", "vous", "ne",
    "nous", "moi", "toi", "lui", "ma", "mes", "mon", "ta", "ton", "tes", "sa", "ses", "leur", "dans", "sur", "sous", "avec", "pour",
    "par", "chez", "vers", "est", "ai", "ou", "plait", "stp", "svp", "peux", "pourrais", "pouvez", "pourriez", "veux", "voudrais",
    "aimerais", "faut", "besoin", "aide", "aides", "va", "vas", "maintenant", "alors", "aussi", "abord", "salut", "bonjour", "merci",
    "euh", "bah", "bon", "hein", "aurais", "aurait", "faudrait", "depuis",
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
    "aiutami", "dai", "li", "adesso", "ora", "anche", "prima", "favore", "ciao", "grazie", "allora", "dunque", "beh", "servirebbe", "avrei", "momentino",
];

/// The small words that are also the name of something, when they are all that is said of it: «play Hello on YouTube».
const NAMES: &[&str] = &[
    "hello", "hey", "help", "gotta", "wanna", "maybe", "moment", "hola", "apetece", "vale", "venga", "gracias", "salut", "bonjour", "merci", "hallo", "danke",
    "ola", "obrigado", "obrigada", "ciao", "dai", "grazie", "allora", "via", "through",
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
    (" one drive", " onedrive"),
    (" pen drive", " pendrive"),
    (" tik tok", " tiktok"),
    (" chat gpt", " chatgpt"),
    (" linked in", " linkedin"),
    (" facebook messenger", " messenger"),
];

/// Who does not know something does not say what not to do: «it went dark, I don't know how». Nor what to do.
const UNKNOWN: &[&str] = &[
    " i don't know", " i don’t know", " i dont know", " i do not know", " je ne sais pas", " je sais pas", " ich weiß nicht", " ich weiss nicht", " nao sei",
];

/// Who asks for a favour says what it is after it.
const FAVOURS: &[&str] = &[
    " do me a favor and ", " do me a favour and ", " do me a favor ", " do me a favour ", " hazme el favor de ", " hagame el favor de ", " me haces el favor de ",
    " hazme un favor ", " me hace un favor ", " fais moi plaisir ", " fais moi le plaisir de ", " rends moi service ", " tu mir einen gefallen ", " tu mir den gefallen ",
    " me faz um favor ", " faz me um favor ", " me faz o favor de ", " fammi un favore ", " fammi il favore di ", " fammi il piacere di ",
    " mi faresti il piacere di ", " mi fai il favore di ",
];

/// The ones that turn an order around.
const NO: &[&str] = &[
    "not", "don", "dont", "no", "ne", "n", "nicht", "nao", "non", "pas", "never", "nunca", "jamas", "jamais", "nie", "niemals",
];

/// The ones that go after what they turn around, or at the end with the verb: «stell Chrome nicht auf Dunkelmodus».
const NICHT: &[&str] = &["nicht", "nichts", "kein", "keine", "keinen", "keinem", "keiner", "nie", "niemals"];

/// The end of a German verb, after its «nicht»: «schick sie nicht ab».
const APART: &[&str] = &["ab", "an", "auf", "aus", "ein", "los", "raus", "rein", "weg"];

/// What goes before the thing that they do not want.
const INSTEAD: &[&[&str]] = &[
    &["instead", "of"], &["rather", "than"], &["en", "vez", "de"], &["en", "lugar", "de"], &["em", "vez", "de"], &["ao", "inves", "de"],
    &["au", "lieu"], &["plutot", "que"], &["statt"], &["anstatt"], &["invece", "di"], &["al", "posto", "di"],
];

/// How somebody takes back what they have just asked for: «send a WhatsApp to Ana, no wait, do it on Telegram».
const TAKEN_BACK: &[&[&str]] = &[
    &["no", "wait"], &["no", "better"], &["no", "actually"], &["actually", "no"], &["scratch", "that"], &["on", "second", "thought"],
    &["no", "espera"], &["no", "mejor"], &["bueno", "no"], &["nao", "espera"], &["nao", "melhor"], &["no", "aspetta"], &["no", "meglio"],
    &["non", "attends"], &["non", "plutot"], &["nein", "warte"], &["nein", "lieber"], &["no", "make", "that"],
];

/// The same, when there is nothing else in what they say then: «cancela», but not «cancela la cita».
const GIVEN_UP: &[&[&str]] = &[
    &["cancel"], &["cancel", "it"], &["cancel", "that"], &["stop"], &["stop", "stop"], &["wait"], &["wait", "wait"], &["hold", "on"], &["hang", "on"],
    &["nevermind"], &["never", "mind"], &["forget", "it"], &["forget", "that"], &["forget", "about", "it"], &["forget", "about", "that"], &["leave", "it"],
    &["don", "t"], &["actually", "don", "t"], &["don", "t", "do", "anything"], &["let", "s", "not"], &["maybe", "not"], &["i", "d", "rather", "not"],
    &["on", "second", "thoughts"], &["on", "second", "thought", "no"], &["i", "changed", "my", "mind"], &["i", "ve", "changed", "my", "mind"],
    &["i", "take", "that", "back"], &["delete", "that"], &["undo", "that"], &["oh", "no"], &["no", "no"], &["no", "no", "no"], // English
    &["cancela"], &["cancelalo"], &["para"], &["para", "para"], &["espera"], &["espera", "espera"], &["quieto"], &["dejalo"], &["deja", "eso"],
    &["olvidalo"], &["olvida", "eso"], &["mejor", "no"], &["ya", "no"], &["al", "final", "no"], &["ay", "no"], &["uy", "no"], &["perdon", "no"],
    &["da", "igual"], &["no", "lo", "hagas"], &["no", "hagas", "nada"], &["borra", "eso"], &["quita", "eso"], &["retira", "lo", "dicho"],
    &["he", "cambiado", "de", "idea"], &["he", "cambiado", "de", "opinion"], &["cambie", "de", "idea"], &["cambie", "de", "opinion"],
    &["me", "lo", "he", "pensado", "mejor"], &["me", "he", "arrepentido"], &["me", "arrepenti"], // Spanish
    &["annule"], &["annule", "ca"], &["oublie"], &["oublie", "ca"], &["laisse"], &["laisse", "tomber"], &["finalement", "non"], &["en", "fait", "non"],
    &["reflexion", "faite", "non"], &["attends"], &["attends", "attends"], &["arrete"], &["oh", "non"], &["ah", "non"], &["non", "non"],
    &["non", "non", "non"], &["vaut", "mieux", "pas"], &["peut", "etre", "pas"], &["fais", "rien"], &["ne", "fais", "rien"], &["efface", "ca"],
    &["supprime", "ca"], &["enleve", "ca"], &["j", "ai", "change", "d", "avis"], &["je", "retire", "ce", "que", "j", "ai", "dit"], // French
    &["vergiss", "es"], &["vergiss", "das"], &["lass", "es"], &["lass", "das"], &["ach", "lass"], &["ach", "nein"], &["oh", "nein"], &["nein", "nein"],
    &["nein", "nein", "nein"], &["doch", "nicht"], &["lieber", "nicht"], &["besser", "nicht"], &["vielleicht", "nicht"], &["warte"], &["warte", "mal"],
    &["stopp"], &["halt"], &["brich", "ab"], &["abbrechen"], &["mach", "nichts"], &["losch", "das"], &["mach", "das", "weg"],
    &["ich", "nehm", "das", "zuruck"], &["ich", "nehme", "das", "zuruck"], &["ich", "hab", "s", "mir", "anders", "uberlegt"],
    &["ich", "habe", "es", "mir", "anders", "uberlegt"], // German
    &["esquece"], &["esquece", "isso"], &["afinal", "nao"], &["pensando", "bem", "nao"], &["deixa"], &["deixa", "pra", "la"], &["deixa", "estar"], &["melhor", "nao"],
    &["talvez", "nao"], &["ai", "nao"], &["ah", "nao"], &["nao", "nao"], &["nao", "nao", "nao"], &["espera", "ai"], &["pare"], &["cancela", "isso"],
    &["apaga", "isso"], &["tira", "isso"], &["nao", "facas", "nada"], &["mudei", "de", "ideia"], &["mudei", "de", "ideias"], &["retiro", "o", "que", "disse"], // Portuguese
    &["annulla"], &["annulla", "tutto"], &["cancella"], &["aspetta"], &["aspetta", "aspetta"], &["fermo"], &["ferma"], &["lascia"], &["lascia", "stare"],
    &["lascia", "perdere"], &["dimentica"], &["anzi", "no"], &["ripensandoci", "no"], &["ah", "no"], &["forse", "no"], &["meglio", "di", "no"],
    &["non", "fare", "niente"], &["toglilo"], &["come", "non", "detto"], &["ho", "cambiato", "idea"], &["ritiro", "quello", "che", "ho", "detto"], // Italian
];

/// The same way, that it is not for now. It may be for later.
const PUT_OFF: &[&[&str]] = &[
    &["not", "yet"], &["not", "now"], &["todavia", "no"], &["aun", "no"], &["ahora", "no"], &["mas", "tarde"], &["pas", "encore"], &["pas", "maintenant"],
    &["noch", "nicht"], &["nicht", "jetzt"], &["jetzt", "nicht"], &["ainda", "nao"], &["agora", "nao"], &["non", "ancora"], &["non", "adesso"],
];

/// When something is to be sent, if it is not now. `#` is a number, and `*lo` any word that ends so.
const ANOTHER_TIME: &[&str] = &[
    "yesterday", "last night", "ayer", "anoche", "hier", "gestern", "ontem", "ieri",
    // English
    "tomorrow", "tonight", "later", "this evening|afternoon|weekend", "on|next|by monday|tuesday|wednesday|thursday|friday|saturday|sunday",
    "next week|month|year", "at|around|by|after|before #", "at half|quarter past|to", "at one|noon|midnight|night|lunchtime",
    "in a|an|one|half|# half|an|minute|minutes|hour|hours|day|days|week|weeks|while|bit",
    "first thing tomorrow|in|on|next|monday|tuesday|wednesday|thursday|friday|saturday|sunday",
    // Spanish
    "manana", "mas tarde", "esta noche|tarde", "a la una", "a las #", "a mediodia|medianoche", "al mediodia", "dentro de", "a eso de",
    "en un|una|media|# minuto|minutos|hora|horas|rato|ratito|dia|dias|semana|semanas|cuarto", "el lunes|martes|miercoles|jueves|viernes|sabado|domingo",
    "la semana que", "la proxima semana", "el mes que", "el proximo",
    // French
    "demain", "ce soir|midi|week", "cet apres|aprem", "plus tard", "tout a l heure", "a|vers une|# heure|heures", "a|vers #h", "a midi|minuit",
    "dans un|une|# minute|minutes|heure|heures|jour|jours|semaine|semaines|moment", "dans une demi", "dans un|trois quart|quarts", "lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche", "la semaine prochaine",
    // German
    "morgen", "ubermorgen", "heute abend|nacht|nachmittag|mittag", "spater", "um eins|mitternacht|halb|viertel|#", "gegen #",
    "in einer|einem|# minute|minuten|stunde|stunden|tag|tagen|woche|wochen", "in einer halben", "in ein paar", "am montag|dienstag|mittwoch|donnerstag|freitag|samstag|sonntag|abend|wochenende",
    "nachste woche",
    // Portuguese
    "amanha", "hoje a noite|tarde", "logo a|mais", "mais tarde|logo", "a uma hora|da|e", "as #", "ao meio dia", "a meia noite", "daqui a",
    "em uma|um|meia|# minuto|minutos|hora|horas|dia|dias|semana|semanas", "na segunda|terca|quarta|quinta|sexta", "no sabado|domingo",
    "na proxima semana",
    // Italian
    "domani", "dopodomani", "stasera", "stanotte", "questa sera|notte", "piu tardi", "all una", "alle #", "a mezzogiorno|mezzanotte",
    "tra|fra un|una|mezz|# ora|ore|minuto|minuti|giorno|giorni|settimana|settimane|po|quarto", "lunedi|martedi|mercoledi|giovedi|venerdi|sabato|domenica",
    "la prossima settimana",
];

/// After one of these, a time says of when something is: «the menu for tomorrow», «les horaires de lundi».
const OF_WHEN: &[&str] = &["of", "from", "for", "de", "del", "d", "du", "pour", "para", "do", "da", "di", "per", "von", "vom", "fur"];

/// What there can be in one that is only when, besides the numbers: «tomorrow morning at eight», «el lunes a primera hora».
const OF_A_TIME: &[&str] = &[
    "yesterday", "last", "ayer", "anoche", "hier", "gestern", "ontem", "ieri",
    "tomorrow", "tonight", "later", "this", "evening", "afternoon", "morning", "weekend", "on", "next", "by", "in", "the", "monday", "tuesday", "wednesday", "thursday", "friday",
    "saturday", "sunday", "week", "month", "year", "at", "around", "after", "before", "noon", "midnight", "night", "lunchtime", "lunch", "an", "a", "half", "minute", "minutes", "hour", "hours",
    "day", "days", "weeks", "while", "bit", "o", "clock", "am", "pm", "m", "sharp", "first", "thing", "past", "quarter", "to", "please", // English
    "manana", "mas", "tarde", "esta", "noche", "la", "las", "los", "de", "del", "por", "al", "mediodia", "medianoche", "dentro", "en", "un", "una", "media", "minuto", "minutos",
    "hora", "horas", "rato", "ratito", "dia", "dias", "semana", "semanas", "el", "lunes", "martes", "miercoles", "jueves", "viernes", "sabado", "domingo", "que", "viene", "proxima", "proximo",
    "primera", "y", "cuarto", "punto", "favor", "mes", "madrugada", // Spanish
    "demain", "ce", "soir", "midi", "cet", "apres", "aprem", "plus", "tard", "tout", "l", "heure", "heures", "matin", "minuit", "dans", "jour", "jours", "semaine", "semaines", "moment", "lundi",
    "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche", "prochaine", "prochain", "premiere", "et", "demie", "demi", "du", "vers", "une", "quart", "quarts", "d", "trois", // French
    "morgen", "ubermorgen", "heute", "abend", "nacht", "nachmittag", "mittag", "spater", "um", "eins", "mitternacht", "halb", "gegen", "einer", "einem", "ein", "paar", "halben", "stunde", "stunden", "tag", "tagen",
    "woche", "wochen", "am", "montag", "dienstag", "mittwoch", "donnerstag", "freitag", "samstag", "sonntag", "wochenende", "nachste", "uhr", "fruh", "vormittag", "nach", "bitte", "viertel", "minuten", // German
    "amanha", "hoje", "logo", "mais", "ao", "meio", "meia", "noite", "daqui", "em", "uma", "na", "no", "segunda", "terca", "quarta", "quinta", "sexta", "as", "feira", "manha", "pela", "tarde", "primeira", // Portuguese
    "domani", "dopodomani", "stasera", "stanotte", "questa", "sera", "notte", "piu", "tardi", "all", "alle", "mezzogiorno", "mezzanotte", "tra", "fra", "mezz", "ora", "ore", "minuti", "giorno",
    "giorni", "settimana", "settimane", "po", "lunedi", "martedi", "mercoledi", "giovedi", "venerdi", "sabato", "domenica", "prossima", "prima", "mattina", "mattino", "mattinata", "pomeriggio", "di", "del", "un", "e", "quarto", // Italian
];

/// Or only once something happens. The ones that ask somebody when, or if, are not here: «ask Ana on WhatsApp when she comes». Nor the
/// courtesies: «if you can», «quand tu peux».
const ONCE: &[&str] = &[
    "when|once|until|till|after|if|unless i|we", "until|till you", "as soon as", // English
    "cuando yo|te|llegue|acabe|termine|salga|pueda|sea", "en cuanto", "hasta que", // Spanish
    "quand je|j|on|nous", "des que", "une fois que", "jusqu a", "si je|j", // French
    "wenn ich|wir|es", "sobald", // German
    "quando eu|for|chegar|acabar|sair", "assim que", "logo que", "se eu", "ate que|eu", // Portuguese
    "quando io|te|arrivo|finisco|torno|esco", "quando ti dico|avviso|faccio|do", "appena", "finche", "se io", // Italian
];

/// After a «but», or where they add something else, these say so too: «but not until six», «aber erst um acht», «pero luego».
const NOT_NOW: &[&str] = &[
    "wait", "hold", "not until|before|yet|now|till", "when|once|until|till|after|if|unless|as", // English
    "espera|esperate", "todavia|aun no", "no hasta|antes|ahora", "cuando|si|hasta|luego|despues|tras", // Spanish
    "attends", "pas avant|encore|tout|maintenant", "quand|si|apres|lorsque|une", // French
    "warte", "noch nicht", "nicht vor|jetzt|sofort", "wenn|falls|sobald|nach|nachher|dann|danach|bis", // German
    "ainda nao", "nao antes|ja|agora", "quando|se|depois|assim|logo", // Portuguese
    "aspetta", "non ancora|prima|subito|adesso", "quando|appena|dopo|poi", // Italian
];

/// What is done last with anything that is sent, whatever it was asked for with: «publica en X que …, mándalo a las ocho».
const SEND: &[&str] = &["send", "manda", "envia", "sube", "envoie", "schick", "sende", "invia"];

/// What somebody does to send it, when they say that it is them.
const PRESS: &[&str] = &[
    "press", "hit", "click", "tap", "push", "pulso", "aprieto", "doy", "appuie", "clique", "drucke", "druck", "klicke", "klick", "carrego", "clico",
    "aperto", "premo", "clicco",
];

/// The same, if what they send goes with it: «yo lo mando», but not «yo te mando la foto».
const I_SEND: &[&str] = &["mando", "envio", "subo", "publico", "invio", "pubblico", "posto"];

/// Who is asked something can be asked when, or if, one of these does it. Not when they say that they will tell when.
const ASK: &[&str] = &["ask", "pregunta", "demande", "frag", "pergunta", "chiedi"];
const ASKED_WHEN: &[&str] = &["when", "if", "cuando", "si", "quand", "quando", "se"];
const WHOSE_TIME: &[&str] = &["i", "we", "te", "je", "j", "on", "nous", "eu", "io", "ti"];
const TELLS_YOU: &[&str] = &["tell", "say", "diga", "avise", "pida", "dis", "dise", "disser", "dico", "avviso"];

/// Before when it is to be done: «but only after lunch».
const ONLY: &[&str] = &["only", "just", "solo", "solamente", "seulement", "uniquement", "erst", "nur", "so", "apenas", "somente", "soltanto"];

/// Who wants to see it first, or to do the last of it.
const THEIRS: &[&str] = &[
    // English
    "myself", "i ll|will press|hit|click|tap|push|send|post|publish|tweet|do|text|message|finish", "i m posting|sending|texting",
    "let me post|send|press|publish|tweet|text|message|read|see|check|review|look|edit|approve|do|hit|click|tap", "i want to read|see|check|review",
    "i d like to read|see|check|review", "i want to send|post|publish it", "show me", "show it|them to", "don|not t|to hit|press|click|tap|push",
    "wait for my|me", "leave it|them ready|written|there|open|unsent", "have|get|keep it ready", "a draft", "ask|tell me before|first",
    "check with me", "read it|them back|to", "first ask|tell|read|show me", "run it by|past me", "tell me how it looks|sounds|reads", "just|only write|type it",
    "press|hit|push|tap the button", "don t send|post|publish|tweet it|this|that|yet",
    // Spanish
    "yo mismo|misma", "lo|la|le|los|las *o|doy yo", "*r lo|la hago|mando|envio|publico yo", "yo lo|la|le|los|las *o|doy",
    "dejalo|dejala|dejamelo|dejamela escrito|escrita|puesto|puesta|listo|lista|preparado|preparada|ahi|abierto|sin", "dejame *r|*rlo|*rla",
    "quiero verlo|verla|leerlo|leerla|revisarlo|revisarla|repasarlo|repasarla", "lo|la quiero leer|revisar|repasar",
    "ensename|ensenamelo|ensenamela|muestrame|muestramelo|muestramela|leemelo|leemela", "no pulses|aprietes", "no le des", "sin darle|pulsar|tocar",
    "espera a que", "un borrador", "preguntame|consultame|avisame antes|primero", "antes|primero preguntame|consultame|avisame|dime|leemelo|leemela",
    "dime como queda|suena", "dime que tal queda|suena", "me lo|la lees|ensenas", "solo escribelo|escribela|redactalo", "el boton lo",
    "no lo|la mandes|envies|subas|publiques|cuelgues|mande|envie|suba|publique", "lo|la repase|revise|relea",
    // French
    "moi meme", "laisse moi", "montre le|la|moi", "c est moi qui", "n appuie|clique", "attends que|mon|ma", "un brouillon", "demande moi avant|d",
    "dis moi avant", "dis moi d abord", "dis moi ce que tu en", "dis moi ce que ca donne", "relis|lis le|la moi", "je l|le|la envoie|publie|poste moi", "le bouton c", "ecris|redige le|la seulement|juste",
    "j appuie", "appuie sur rien", "laisse le|la la|pret|prete|ecrit|ecrite|juste", "je veux verifier", "ne l envoie|envoyez", "l envoie pas",
    "envoie le|la pas", "ne le publie|publiez|poste|postez", "je veux le|la lire|relire|verifier",
    // German
    "selbst|selber", "lass mich", "lass es|ihn|sie|das mich", "zeig es|ihn|sie|das|mir", "druck|drucke|klick|klicke|tippe nicht", "warte auf|bis",
    "ohne es|sie|ihn|das", "nicht ab|abschicken|abzuschicken|senden|posten", "einen|ein|als entwurf", "frag mich vorher|erst|zuerst|noch|bevor|vor", "frag mich bitte|lieber|aber vorher|erst|zuerst",
    "schick|schicke|sende|poste es|sie|ihn|das nicht|noch", "sag mir erst|vorher|zuerst", "lies|les sie|es|ihn mir",
    "knopf|absenden|abschicken|senden drucke|druck|tu|tue|mach|mache ich", "schreib|schreibe es|sie|ihn nur",
    // Portuguese
    "eu mesmo|mesma|proprio|propria", "eu e|est que", "deixa que eu", "quero ser eu", "quero ler|reler", "quero ver antes|primeiro|isso", "quero ver como fica", "quero ve lo|la antes|primeiro", "quero le|rele lo|la", "deixa me|eu",
    "deixa o|a pronto|pronta|escrito|escrita", "deixa ai|so|pronto|pronta|escrito|escrita", "le me|mo|ma primeiro|antes", "mostra mo|ma|me",
    "me mostra|mostre", "nao carregues|cliques|aperte|aperta|clique", "um rascunho", "espera que|eu", "pergunta me antes|primeiro",
    "me pergunta antes|primeiro", "primeiro diz|mostra|pergunta|le me|ma|mo", "antes diz|mostra|pergunta me|ma|mo", "diz me primeiro", "diz me como fica",
    "carrego|mando|envio|publico|posto|aperto eu", "so escreve|escreva", "nao o|a mandes|envies|publiques|mande|envie|publique",
    "nao mandes|envies|publiques", "escreve|escreva so",
    // Italian
    "io stesso|stessa", "lo|la|li|le *o io", "fammelo|fammela|fammi vedere|leggere|controllare", "mostramelo|mostramela|mostrami",
    "non premere|cliccare|toccare|schiacciare", "aspetta il|la|che", "una bozza", "lascialo|lasciala pronto|pronta|scritto|scritta|li",
    "chiedimi prima", "prima chiedimi|dimmi|leggimelo|leggimela|leggimi", "dimmi prima", "dimmi come viene|suona", "dimmi come ti sembra", "leggimelo|leggimela",
    "scrivilo|scrivila soltanto|solo|e", "premo|mando|invio|pubblico io", "non mandarlo|mandarla|inviarlo|inviarla|pubblicarlo",
    "non lo|la mandare|inviare|pubblicare", "lascialo|lasciala solo|soltanto", "lascia che lo|la", "lo|la voglio leggere|controllare",
    "voglio controllarlo|leggerlo|rileggerlo",
];

/// Before the verb, or with it, these say that nobody is asking for it: it is a question, or what others do.
/// Not what only one of the languages says so: «devo mandare una mail» is to have it sent. `!` is any word but these.
const NOT_AN_ORDER: &[&str] = &[
    // English
    "do|does|did|should|shall|must|may i|we|he|she|they|you|anyone|anybody|people", "can|could|will|would he|she|they|anyone|anybody|everyone|people",
    "who|whose|why", "what does|do|did|has|have|is", "text|message|dm|post|tweet from",
    // Spanish
    "que|quien|quienes|donde|cuanto|cuantos publica|publican|pregunta|preguntan|manda|mandan|escribe|escriben|dice|dicen|cuenta|cuentan",
    "por que", "se publica|publican|manda|mandan|escribe", "me|nos pregunta|preguntan|escribe|escriben|dice|dicen|ha|han",
    "me|nos manda|envia !un|una|unos|unas|el|la|este|esta|ese|esa|a|al|y|o|por|mensaje|mensajito|dm|md|privado",
    // French
    "que|qui publie|publient|demande|demandent|dit|disent|envoie|envoient", "pourquoi", "est ce que|qu je|on|il|elle", "dois je", "doit|peut on",
    // German
    "darf|durfen|soll|sollen|sollte|sollten", "muss|kann man", "!ich|wir|du will|wollte|hat|wird !ich|wir|du", "wer|warum|wieso|weshalb", "bevor",
    "mir|mich|uns auf|per|uber|bei|in whatsapp|instagram|insta|ig|messenger|facebook", "mir|mich|uns jeder|jemand|alle",
    // Portuguese
    "que|quem publica|publicam|posta|postam|diz|dizem|manda|mandam|escreve|pergunta", "pode|podia se", "me|nos pergunta|diz", "me|nos escreve|manda a|o !mensagem|mensagenzinha|msg|dm|direct|recado|e",
    // Italian
    "che|chi|cosa pubblica|pubblicano|posta|chiede|chiedono|scrive|scrivono|manda|mandano|dice|dicono", "mi|ci chiede|chiedono|scrive|scrivono|dice|dicono", "perche",
];

/// Next to it, these say that it was sent already, or that it is only to be written down: «…, y no contesta», «notiere: …». Not what there is
/// to do after it: «…, y mira si contesta».
const NEXT_TO_IT: &[&str] = &[
    "he|she|they|still hasn|haven|didn|doesn|don t answered|replied|answer|reply", "still no answer|reply", "no answer|reply", "delete it", // English
    "no contesta|contesto|responde|respondio", "no me|ha|han contesta|contesto|contestado|responde|respondio|respondido", "no me ha contestado|respondido",
    "borralo|borrala", // Spanish
    "il|elle ne repond", "il|elle n a pas repondu", "il|elle ne m a pas repondu", "pas de reponse", "supprime le|la", // French
    "er|sie antwortet nicht", "er|sie hat nicht|nie geantwortet", "losch|losche es|ihn|sie", "notier|notiere", "trag ein|in|das|es", "hor auf", // German
    "nao respondeu|responde", "ele|ela nao respondeu|responde", "apaga o|a", // Portuguese
    "non risponde", "non mi|ha risponde|risposto", "non mi ha risposto", "cancellalo|cancellala", // Italian
];

/// Hours, and how many of something.
const NUMBERS: &[&str] = &[
    "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho",
    "nueve", "diez", "once", "doce", "deux", "trois", "quatre", "cinq", "sept", "huit", "neuf", "dix", "onze", "douze", "zwei", "drei", "vier", "funf",
    "sechs", "sieben", "acht", "neun", "zehn", "elf", "zwolf", "dois", "duas", "quatro", "sete", "oito", "nove", "dez", "doze", "due", "tre", "quattro",
    "cinque", "sei", "sette", "otto", "dieci", "undici", "dodici",
];

/// Before one of these, «nicht» only says how much: «nicht zu teuer», «nicht so laut».
const HOW_MUCH: &[&str] = &["zu", "so", "nur", "allzu"];

/// «Stop», in Spanish and in Portuguese, where an order begins. Anywhere else it is «for».
const STOP: &str = "para";

/// The small words that can be in what somebody is called, or be said with it: «the guy from the garage», «la madre de Ana»,
/// «Onkel Dieter mal».
const OF_A_NAME: &[&str] = &[
    "the", "a", "of", "from", "my", "our", "your", "el", "la", "lo", "los", "las", "un", "una", "de", "del", "mi", "mis", "tu", "tus", "du", "des",
    "d", "l", "mon", "ma", "mes", "der", "die", "das", "den", "dem", "von", "vom", "mein", "meine", "meinen", "meinem", "meiner", "o", "os", "as", "do",
    "da", "dos", "meu", "minha", "meus", "minhas", "gli", "di", "dello", "della", "dei", "mio", "mia", "miei", "mie",
    "please", "quickly", "now", "ahora", "porfa", "stp", "svp", "maintenant", "mal", "bitte", "doch", "kurz", "schnell", "jetzt", "agora", "adesso",
    "subito",
];

/// The ones that count and cannot be in it: with them begins what somebody is asked.
const ASKED_OF_THEM: &[&str] = &[
    "if", "whether", "how", "what", "when", "where", "who", "why", "which", "como", "cuando", "donde", "quien", "cual", "cuanto", "cuanta", "comment",
    "quand", "qui", "quoi", "pourquoi", "quel", "quelle", "combien", "ob", "wie", "was", "wann", "wo", "wer", "warum", "welche", "quando", "onde", "quem",
    "qual", "quanto", "quanta", "come", "cosa", "dove", "chi", "perche", "quale",
];

/// Before the name of who is told something.
const TO: &[&str] = &["to", "a", "al", "an", "au", "aux", "ao", "aos", "pra", "pro", "para", "ad", "all", "allo", "alla", "agli", "alle", "ai"];

/// How many words that count can be in it.
const MOST_OF_A_NAME: usize = 3;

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
    "in meine Notizen", "in die Notizen", "auf meine Liste", "auf die Liste", "auf meine To do Liste", "erinnere mich", "erinner mich",
    "nas notas", "nas minhas notas", "no bloco de notas", "à minha lista", "na minha lista", "lembra me", "me lembra", "me lembre",
    "nelle note", "nelle mie note", "alla mia lista", "nella mia lista", "ricordami",
];

/// These say so if they come before it, or after a comma and are not of something else: «I have to create a folder, make me a note».
const A_NOTE: &[&str] = &["make me a note", "hazme una nota", "fais moi une note", "mach mir eine Notiz", "faz me uma nota", "fammi una nota"];

/// After it, before what there is to do.
const LATER: &[&str] = &["de", "para", "que", "d", "pour", "di", "per", "a"];

/// Before one of these, «no» is Portuguese: on YouTube, and not without it. Also where the messages of an app are.
const PLACES: &[&str] = &[
    "whatsapp", "youtube", "gmail", "google", "drive", "meet", "netflix", "chrome", "edge", "browser", "navegador", "telegram", "instagram",
    "insta", "ig", "walla", "messenger", "facebook", "twitter", "x", "threads", "wallapop", "spotify", "prime", "hbo", "disney", "tiktok",
    "pinterest", "linkedin", "reddit", "amazon", "vinted", "temu", "chatgpt", "gemini", "claude", "maps", "waze", "glovo", "direct", "dm", "privado",
];

/// After «a ver», one of these says what somebody wants to see.
const SEEN: &[&str] = &[
    " qu", " si ", " cua", " cuá", " el ", " la ", " los ", " las ", " un ", " una ", " unos ", " unas ", " algún ", " alguna ", " algo ", " vídeo", " video",
];

/// What only Portuguese has, of the six languages. There, «no» before one of those is always «on».
const PORTUGUESE: &[&str] = &[
    "um", "uma", "uns", "umas", "ao", "aos", "num", "numa", "pra", "voce", "meu", "minha", "isso", "isto", "poe", "mensagem", "mensagens", "escreve",
    "diz", "dizer",
];

/// And what it does not have, and the ones that say «no» for «not» do.
const NOT_PORTUGUESE: &[&str] = &[
    "una", "el", "los", "las", "del", "al", "en", "y", "the", "to", "it", "is", "are", "that", "please", "and", "di", "che", "il", "gli",
];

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

/// An order also begins after one of these. The last two are «more» too, in Portuguese and in Spanish, if they are not the first word.
const BUT: &[&str] = &["but", "pero", "aber", "mais", "mas"];

/// Before a colon, one of these says that an order follows: «a ver: …», «do two things: …». With none, what follows is dictated.
const LISTEN: &[&str] = &[
    "look", "listen", "thing", "things", "following", "next", // English
    "ver", "mira", "escucha", "cosa", "cosas", "siguiente", // Spanish
    "regarde", "ecoute", "chose", "choses", "suivant", // French
    "pass", "hor", "sache", "sachen", "dinge", "folgendes", // German
    "olha", "escuta", "coisa", "coisas", "seguinte", "ascolta", "senti", "cose", "seguente", // Portuguese and Italian
];

/// Who does it, right before the verb: «we tweet every Friday», «je publie», «ich poste».
const FIRST_PERSON: &[&str] = &["i", "we", "they", "yo", "je", "j", "ich", "wir", "eu", "io"];

/// What somebody is asked goes after one of these.
const WHETHER: &[&str] = &["if", "whether", "si", "ob", "se"];

/// How a verb ends when it is already done, or when somebody says that it will be: «mandaste», «created», «enviado», «aggiunto».
const DONE: &[&str] = &["ed", "aste", "iste", "ado", "ido", "to", "ron", "ei", "ou", "it"];

/// After a word that ends in one of these there is a mark, since without its accent «mandé» is «mande», and «créé» is «crée».
const ACCENTED: &[char] = &['é', 'ó', 'ò'];
const MARK: char = 'ʼ';

/// What somebody dictates goes after one of these.
const SAYING: &[&str] = &[
    "that", "saying", "says", "say", "telling", "asking", "ask", "text", "about", // English
    "que", "diciendo", "diciendole", "dice", "diga", "preguntando", "pidiendo", "pidiendole", "pedir", "texto", "sobre", // Spanish
    "disant", "dit", "demandant", "demander", "texte", "dass", "ob", // French and German
    "dizendo", "diz", "perguntando", "pedindo", "che", "dicendo", "chiedendo", "chiedere", "testo", // Portuguese and Italian
];

/// What was said, word by word.
#[derive(Default)]
pub struct Said {
    /// All the words: whole, in lowercase and without accents.
    all: Vec<String>,
    /// Where the ones that count are: not the small ones.
    counted: Vec<usize>,
    /// Where each order begins: its first word, small or not, and which of the counted ones is its verb.
    orders: Vec<(usize, usize)>,
    /// Where each one that asks not to do something begins.
    against: Vec<usize>,
    /// Where the words with an accent at the end are, as in «mandé».
    accented: Vec<usize>,
    /// Where they take back what they said before.
    back: Vec<usize>,
    /// Where they say that it is not for now.
    put_off: Vec<usize>,
    /// Where each German «not» is, if it is not in what is dictated.
    nicht: Vec<usize>,
    /// Where something else begins.
    ends: Vec<usize>,
    /// Where what they want written begins, after a colon: there are no orders in it.
    dictated: Option<usize>,
    is_portuguese: bool,
}

impl Said {
    pub fn new(text: &str) -> Said {
        static IS_SMALL: LazyLock<HashSet<&str>> = LazyLock::new(|| SMALL.iter().copied().collect());
        let is_portuguese = text.contains(['ã', 'õ', 'Ã', 'Õ']);
        // Without their accents, the Portuguese verb is a small word, «it is» joins two orders and «no sé» is «no se».
        // And with no dots «über», which is one of the small ones in German, is a car.
        let text = format!(" {}", text.to_lowercase()).replace("pôr", "põe").replace(" é ", " est ").replace(" è ", " est ");
        let text = text.replace(" uber", " appuber");
        // «A ver, ponle…» only draws the attention to it, and «a ver qué hay…» or «a ver un vídeo…» wants to see something.
        let is_seen = |rest: &str| !rest.starts_with(' ') || SEEN.iter().any(|what| rest.starts_with(what));
        let text = text.strip_prefix(" a ver").filter(|rest| !is_seen(rest)).map_or(text.clone(), str::to_string);
        let text = text.replace("'è ", " est ").replace("’è ", " est ").replace(" no sé ", " know ").replace(" non so ", " know ");
        // A word with its accents apart is the same one.
        let plain = marked(&text).chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(fold).collect::<String>();
        let text: Vec<char> = named(&plain).chars().collect();
        let mut said = Said { is_portuguese, ..Said::default() };
        // Where the order that has no verb yet begins.
        let mut fresh = Some(0);
        let mut next = 0;
        for piece in text.split_inclusive(|c| !c.is_alphanumeric()) {
            next += piece.len();
            let mut word: String = piece.iter().filter(|c| c.is_alphanumeric()).collect();
            let place = said.all.len();
            if word.ends_with(MARK) {
                word.pop();
                said.accented.push(place);
            }
            if !word.is_empty() {
                let is_but = BUT.contains(&word.as_str()) && (fresh == Some(place) || !["mais", "mas"].contains(&word.as_str()));
                if AND.contains(&word.as_str()) {
                    said.ends.push(place);
                    fresh = said.dictated.is_none().then_some(place + 1);
                } else if !IS_SMALL.contains(word.as_str()) || (word == STOP && fresh == Some(place)) {
                    if is_but {
                        fresh = said.dictated.is_none().then_some(place + 1);
                    } else if let Some(first) = fresh.take() {
                        let is_no = |word: &String| NO.contains(&word.as_str());
                        let before = &said.all[first..];
                        let is_on = PLACES.contains(&word.as_str()) && before.last().is_some_and(|w| w == "no");
                        if is_no(&word) || before[..before.len() - usize::from(is_on)].iter().any(is_no) {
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
            let place = said.all.len();
            if last.is_some_and(|c| ".,;!?…\n".contains(*c)) || piece.last().is_some_and(|c| "¿¡".contains(*c)) {
                said.ends.push(place);
                fresh = said.dictated.is_none().then_some(place);
            } else if last == Some(&':') {
                let is_order = said.all[said.begins(place)..].iter().any(|w| LISTEN.contains(&w.as_str()));
                said.ends.push(place);
                if is_order {
                    fresh = said.dictated.is_none().then_some(place);
                } else if !said.counted.is_empty() {
                    said.dictated.get_or_insert(place);
                }
            }
        }
        // An English «um…» is how somebody begins.
        said.is_portuguese |= said.all.iter().enumerate().any(|(at, w)| PORTUGUESE.contains(&w.as_str()) && (at > 0 || w != "um"));
        said.against.extend((0..said.all.len()).filter(|&at| INSTEAD.iter().any(|n| starts(&said.all[at..], n))));
        let turns = |&at: &usize| {
            let is_how_much = said.all.get(at + 1).is_some_and(|w| HOW_MUCH.contains(&w.as_str()));
            NICHT.contains(&said.all[at].as_str()) && !is_how_much && !said.all[said.begins(at)..at].iter().any(|w| SAYING.contains(&w.as_str()))
        };
        said.nicht = (0..said.all.len()).filter(turns).collect();
        let is_all = |at: usize, n: &[&str]| starts(&said.all[at..], n) && (at + n.len() == said.all.len() || said.ends.contains(&(at + n.len())));
        let is_back = |at: usize| TAKEN_BACK.iter().any(|n| starts(&said.all[at..], n)) || GIVEN_UP.iter().any(|n| is_all(at, n));
        let added: Vec<usize> = (0..said.all.len()).filter(|&at| said.is_added(at)).collect();
        let back = added.iter().copied().filter(|&at| is_back(at)).collect();
        let put_off = added.into_iter().filter(|&at| PUT_OFF.iter().any(|n| is_all(at, n))).collect();
        (said.back, said.put_off) = (back, put_off);
        said
    }

    /// What was said up to this place, where something else begins.
    fn until(&self, end: usize) -> Said {
        let first = |places: &[usize]| places.iter().copied().filter(|&place| place < end).collect::<Vec<_>>();
        let counted = first(&self.counted);
        Said {
            all: self.all[..end].to_vec(),
            orders: self.orders.iter().copied().filter(|order| order.1 < counted.len()).collect(),
            against: first(&self.against),
            accented: first(&self.accented),
            back: first(&self.back),
            put_off: first(&self.put_off),
            nicht: first(&self.nicht),
            ends: first(&self.ends),
            dictated: self.dictated.filter(|&place| place < end),
            is_portuguese: self.is_portuguese,
            counted,
        }
    }

    /// The same, as if they had not said when: «not yet» after it does not take it back, and with no comma an order can also begin after a time,
    /// «a las ocho publica en X que…», or anywhere after a «when»: «cuando llegue publica en X que…».
    fn at_any_time(&self) -> Said {
        let mut said = self.until(self.all.len());
        said.put_off.clear();
        let nth = |place: usize| self.counted.partition_point(|&at| at < place);
        let begin = match self.all.iter().position(|word| !is_of_a_time(word)) {
            Some(first) if is_time(&self.all) => nth(first)..nth(first) + 1,
            _ if is_once(&self.all) => 0..nth(self.ends.iter().copied().find(|&end| end > 0).unwrap_or(self.all.len())),
            _ => 0..0,
        };
        let begin = begin.filter(|nth| !self.orders.iter().any(|order| order.1 == *nth));
        said.orders.extend(begin.filter_map(|nth| Some((*self.counted.get(nth)?, nth))));
        said.orders.sort_unstable();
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

    /// Where the order that has the word in this place begins.
    fn begins(&self, place: usize) -> usize {
        self.ends[..self.ends.partition_point(|&end| end <= place)].last().map_or(0, |&end| end)
    }

    /// Whether the words that count from this one up to another can be what somebody is called.
    fn is_name(&self, first: usize, next: usize) -> bool {
        let (from, to) = (self.counted[first], self.counted[next - 1]);
        let is_of_it = |place: usize| {
            let word = &self.all[place].as_str();
            if self.counted.binary_search(&place).is_ok() { !ASKED_OF_THEM.contains(word) } else { OF_A_NAME.contains(word) }
        };
        next - first <= MOST_OF_A_NAME && self.is_together(from + 1..=to) && (from..=to).all(is_of_it)
    }

    /// Whether a German «not» turns around what is said from one place to another: it is between them or, in the same order,
    /// anywhere before the first one, right after the last one or at the end.
    fn is_turned(&self, first: usize, last: usize) -> bool {
        let next = self.counted.get(self.counted.partition_point(|&place| place <= last)).copied().unwrap_or(self.all.len());
        // «Schick die WhatsApp an Ana nicht ab», but not «schick Ana eine WhatsApp ich komme heute nicht».
        let is_last = |at: usize| {
            let end = self.ends.iter().copied().find(|&end| end > at).unwrap_or(self.all.len());
            let is_rest = matches!(&self.all[at + 1..end], [] | [_]) && self.all[at + 1..end].iter().all(|w| APART.contains(&w.as_str()));
            is_rest && !self.all[last..at].iter().any(|w| ["ich", "er", "wir"].contains(&w.as_str()))
        };
        self.nicht.iter().any(|&at| {
            if at < first {
                self.is_together(at + 1..=first)
            } else {
                at < last || (self.is_together(last + 1..=at) && (at <= next || is_last(at)))
            }
        })
    }

    /// Whether something else begins in this place, or after the «but» that goes before it.
    fn is_added(&self, at: usize) -> bool {
        self.begins(at) == at || at.checked_sub(1).is_some_and(|it| self.is_but(it))
    }

    fn is_but(&self, at: usize) -> bool {
        // «Más tarde», «mais tarde».
        let is_later = self.all.get(at + 1).is_some_and(|next| next == "tarde");
        (BUT.contains(&self.all[at].as_str()) && !is_later) || self.all[at] == "ma"
    }

    /// Whether they take back what they asked for up to this place, or say that it is not for now. What they dictate after a colon can say
    /// anything.
    fn is_taken_back(&self, last: usize) -> bool {
        self.back.iter().chain(&self.put_off).any(|&at| at > last && self.dictated.is_none_or(|place| at < place))
    }

    /// Whether what goes from one place to another, which sends something, is not for now or not for the app to do it all. In the order
    /// itself, anything that says so does. Past what somebody is told, only what they add: «…, but I'll send it myself».
    fn is_left(&self, first: usize, last: usize, verbs: &HashSet<String>) -> bool {
        static ALL: LazyLock<[Vec<Few>; 4]> =
            LazyLock::new(|| [NOT_NOW, THEIRS, NOT_AN_ORDER, NEXT_TO_IT].map(|some| some.iter().map(|few| Few::new(few)).collect()));
        let [not_now, theirs, no_order, next_to_it] = &*ALL;
        let says = |what: &[Few], at: usize| what.iter().any(|few| few.begins(&self.all[at..]));
        let is_one = |some: &[&str], at: usize| self.all.get(at).is_some_and(|word| some.contains(&word.as_str()));
        let is_verb = |at: usize| self.all.get(at).is_some_and(|word| verbs.iter().any(|verb| same_verb(verb, word)));
        // «Tomorrow at eight», but not «tomorrow I'm not coming».
        let is_only_time = |at: usize, to: usize| {
            let is_wished = at > 0 && is_one(&["guten"], at - 1);
            is_time(&self.all[at..]) && self.all[at..to].iter().all(|word| is_of_a_time(word)) && !is_wished
        };
        let mut starts: Vec<usize> = (0..self.all.len()).filter(|&at| at == 0 || self.is_but(at)).chain(self.ends.iter().copied()).collect();
        starts.sort_unstable();
        starts.dedup();
        let end = |at: usize| starts.iter().copied().find(|&start| start > at).unwrap_or(self.all.len());

        // Where what somebody is told begins: at the word that says so, if there is one, and if not it can be right after the last word.
        let told = (first + 1..end(last)).find(|&at| (is_one(SAYING, at) && !is_verb(at)) || self.dictated == Some(at)).unwrap_or(last + 1);
        // «Open X and I'll post it», in the languages where it is said as an order: «ouvre X et je publie».
        let is_by_them = |at: usize| is_one(FIRST_PERSON, at) && is_verb(at + 1) && (self.begins(at) == at || is_one(AND, at - 1));
        let is_of_it = |at: usize| (at > 0 && is_one(OF_WHEN, at - 1)) || is_one(&["s"], at + 1);
        // «Ask Ana on WhatsApp when we are meeting», but not «… when I get home if she is coming», nor «… when I tell you».
        let asks = (first..=last).find(|&at| ASK.iter().any(|verb| same_verb(verb, &self.all[at])));
        let is_asked = |at: usize, to: usize| {
            // Not the «se» of «quand on se voit».
            let is_whether = |at: usize| is_one(WHETHER, at) && !is_one(&["on"], at - 1);
            // «Ask Ana if we know what time it starts» asks one thing, and «… when I get home what she wants» another one.
            let is_asked_then = !is_one(WHETHER, at);
            let is_what = |at: usize| is_one(ASKED_OF_THEM, at) || is_one(&["what", "que", "qu"], at);
            let is_more = |at: usize| is_whether(at) || is_one(TELLS_YOU, at) || (is_asked_then && is_what(at));
            asks.is_some_and(|it| it < at) && is_one(ASKED_WHEN, at) && is_one(WHOSE_TIME, at + 1) && !(at + 1..=to).any(is_more)
        };
        let is_in = |at: usize| {
            let is_later = (is_time(&self.all[at..]) && !is_of_it(at)) || (is_once(&self.all[at..]) && !is_asked(at, last + 1));
            is_later || says(theirs, at) || (at <= first && says(no_order, at)) || is_by_them(at)
        };
        if (self.begins(first)..told.min(last + 1)).any(is_in) {
            return true;
        }
        // «…, and text Ana tomorrow at eight», but not «…, and text Ana I'm coming tomorrow at eight».
        let up_to = if told > last + 1 { told } else { end(last) };
        let is_counted = |at: usize| self.counted.binary_search(&at).is_ok();
        let is_named_next = is_verb(last) && !is_one(PLACES, last);
        let is_next = |&at: &usize| at < told || at == last + 1 || (is_named_next && (last + 1..at).all(is_counted));
        // «Text Ana on WhatsApp I'll do it myself»: with nothing else to write, it is that. Not «I'll press send», nor «yo mismo lo envío».
        let is_sending = |at: usize| {
            // Not «I'll send it to you», nor «yo le doy las llaves».
            let is_with_it = is_one(&["it", "es", "ihn"], at + 1) && !(is_one(&["to"], at + 2) && is_one(&["you"], at + 3));
            let is_after_it = at > 0 && is_one(&["lo", "la", "los", "las", "l"], at - 1);
            let is_alone = |at: usize| at >= up_to || is_one(&["a", "al"], at) || is_time(&self.all[at..]) || is_once(&self.all[at..]);
            let is_press = is_one(PRESS, at) && (self.all[at] != "doy" || is_alone(at + 1));
            is_press || ((is_verb(at) || is_sent(&self.all[at]) || is_one(I_SEND, at)) && (is_with_it || is_after_it))
        };
        let is_written = |at: usize| at == told && is_one(FIRST_PERSON, at) && !(at..up_to.min(at + 4)).any(is_sending);
        let is_theirs = |at: usize| (says(theirs, at) && !is_written(at)) || (is_once(&self.all[at..]) && !is_asked(at, up_to));
        if (last + 1..up_to).take_while(is_next).any(|at| is_only_time(at, up_to) || is_theirs(at)) {
            return true;
        }

        // What they say before it, and what they add.
        starts.iter().filter(|&&at| self.dictated.is_none_or(|place| at < place) && !(self.begins(first)..=last).contains(&at)).any(|&at| {
            let end = end(at);
            let from = (at..end).find(|&it| !self.is_but(it) && !is_one(AND, it)).unwrap_or(end);
            let is_after = at > last;
            if from == end {
                // «…, pero luego».
                return is_after && end > at && self.is_but(at - 1);
            }
            if is_one(SAYING, from) && !says(theirs, from) {
                return false;
            }
            // «Send it to her at eight», of what they have already said. Not «tell them I want somebody round tomorrow».
            let is_it = is_verb(from) || is_sent(&self.all[from]) || is_one(&["do", "hazlo", "fais", "mach", "faz", "fallo"], from);
            let next = self.counted.iter().copied().find(|&it| it > from).unwrap_or(end);
            let up_to = (from..end).find(|&it| (it > from && is_one(SAYING, it)) || is_one(WHETHER, it)).unwrap_or(end);
            let only = from + usize::from(is_one(ONLY, from));
            let is_limit = only < end && (only > from || (at..from).any(|it| self.is_but(it)));
            let is_for = is_one(&["for", "para", "pour", "fur", "per"], from) && is_only_time(from + 1, end);
            is_only_time(from, end)
                || is_for
                || is_once(&self.all[from..])
                || says(next_to_it, from)
                || (from..up_to).any(|it| says(theirs, it))
                || is_after && is_limit && (is_time(&self.all[only..]) || is_once(&self.all[only..]) || says(not_now, only))
                || is_after && is_it && (from + 1..up_to.min(next + 1)).any(|it| is_only_time(it, end) || is_once(&self.all[it..]))
        })
    }

    /// Whether the verb in this place says that it is done, or that somebody does it, and asks for nothing: «mandé», «I put».
    fn is_told(&self, place: usize, word: &str) -> bool {
        let said = &self.all[place];
        let before = place.checked_sub(1).map_or("", |before| &self.all[before]);
        let is_accented = self.accented.contains(&place) && (word.ends_with(['a', 'e']) || said.ends_with('o'));
        // «Escribí» is also «write», in Argentina; «le escribí» is not, nor the Portuguese «escrevi».
        let is_first = said.ends_with('i') && word.ends_with('e') && (["le", "les", "te", "lo", "la", "ya"].contains(&before) || said.ends_with("crevi"));
        let is_done = said != word && said != "poned" && DONE.iter().any(|end| said.ends_with(end));
        is_accented || is_first || is_done || (before == "i" && self.begins(place) + 1 == place)
    }

    /// Whether the word in this place is a Portuguese «on», before an app. If nothing else says that it is Portuguese, it is not when
    /// they have asked for something and that is all that they add: «write to Ana, no Instagram».
    fn is_on(&self, at: usize) -> bool {
        let is_app = self.all[at] == "no" && self.all.get(at + 1).is_some_and(|w| PLACES.contains(&w.as_str()));
        let is_after = self.ends.binary_search(&at).is_ok() || at.checked_sub(1).is_some_and(|it| ["but", "pero", "ma"].contains(&self.all[it].as_str()));
        let next = self.counted.partition_point(|&place| place <= at + 1);
        let is_all = self.counted.get(next).is_none_or(|&next| !self.is_together(at + 1..=next));
        is_app && (self.is_portuguese || !(is_after && is_all && self.counted.first().is_some_and(|&first| first < at)))
    }

    /// Whether the «no» in this place is of what somebody is told, which can say anything: «dile que no se lo diga a nadie». In German it does
    /// not have to go right after the «that». In what they add past the `last` word of the order, only if it begins so: «…, y que no se lo
    /// diga a nadie», but not «…, prefiero que no lo mandes».
    fn is_told_not(&self, at: usize, last: usize) -> bool {
        let says = |word: &String| SAYING.contains(&word.as_str()) || ["qu", "de", "di", "we", "they"].contains(&word.as_str());
        let start = self.begins(at);
        if start > last && !self.all[start..at].iter().find(|word| !AND.contains(&word.as_str())).is_some_and(says) {
            return false;
        }
        if NICHT.contains(&self.all[at].as_str()) {
            return (self.begins(at)..at).rev().take_while(|&it| !self.is_but(it)).any(|it| says(&self.all[it]));
        }
        let before = |at: usize| self.counted[..self.counted.partition_point(|&place| place < at)].last().copied();
        let is_told = |at: usize| {
            let after = before(at).map_or(0, |place| place + 1).max(self.begins(at));
            self.all[after..at].iter().any(says)
        };
        // «Qu'elle ne l'envoie pas».
        is_told(at) || (["pas", "jamais"].contains(&self.all[at].as_str()) && before(at).is_some_and(is_told))
    }

    /// Whether, in any place of it, they ask not to do one of these things, or not yet. What somebody is told not to do counts too, since with
    /// no comma nobody knows who it is said to, unless it is known where the order ends (`last`).
    fn refuses(&self, verbs: &HashSet<String>, last: Option<usize>) -> bool {
        let is_verb = |place: usize| verbs.iter().any(|v| same_verb(v, &self.all[place]));
        (0..self.all.len()).any(|at| {
            let words = &self.all[at..];
            let is_no = NO.contains(&words[0].as_str()) && !self.is_on(at);
            if !is_no && !NOT_YET.iter().any(|n| starts(words, n)) {
                return false;
            }
            // «Tell Ana on WhatsApp not to tell anyone», «… asking her not to come», but not «…, make sure not to send it».
            let is_theirs = || match &self.all[..at] {
                [.., tell, who] if ["tell", "telling", "ask", "asking"].contains(&tell.as_str()) => !["you", "yourself", "it", "please"].contains(&who.as_str()),
                before => before.last().is_some_and(|word| word != "gmail" && PLACES.contains(&word.as_str())),
            };
            let is_not_to = is_no && starts(words, &["not", "to"]) && self.is_together(at..=at);
            if (is_not_to && is_theirs()) || (is_no && last.is_some_and(|last| self.is_told_not(at, last))) {
                return false;
            }
            // «Schick sie nicht ab», «envoie pas».
            let goes_after = ["pas", "jamais"].contains(&words[0].as_str()) || self.nicht.contains(&at);
            let next = self.counted.partition_point(|&place| place <= at);
            // «Play Don't Look Back in Anger», «tell mum on WhatsApp don't send the parcel», but not «write to Ana on Instagram don't send it».
            let is_first = |place: usize| self.orders.iter().any(|order| self.counted[order.1] == place);
            let is_another = || {
                let Some([the, what, ..]) = self.counted.get(next).map(|&next| &self.all[next + 1..]) else { return false };
                ["the", "a", "an", "any"].contains(&the.as_str()) && !["message", "text", "email", "mail", "post", "tweet", "dm", "whatsapp"].contains(&what.as_str())
            };
            // Nor «Gmail don't send the email to Ana», with no pause after the name of the app.
            let is_app = |place: usize| PLACES.contains(&self.all[place].as_str());
            let is_title = |place: usize| is_verb(place) && ((is_first(place) && !is_app(place)) || (self.all[place] != "gmail" && is_another()));
            if is_no && !goes_after && at > 0 && self.is_together(at..=at) && is_title(at - 1) {
                return false;
            }
            let before = self.counted[..next].iter().rfind(|&&place| place < at && goes_after);
            let is_dictated = |it: usize| self.all[it..at].iter().any(|w| SAYING.contains(&w.as_str()));
            // «Écris à Julie sur Gmail de ne pas venir».
            self.counted.get(next).is_some_and(|&next| self.is_together(at + 1..=next) && is_verb(next))
                || before.is_some_and(|&it| self.is_together(it + 1..=at) && is_verb(it) && !is_app(it) && !is_dictated(it))
        })
    }

    /// Whether what is asked for from one place to another is only to be written down.
    fn is_noted(&self, first: usize, last: usize) -> bool {
        static NOTES: LazyLock<[Vec<Not>; 2]> = LazyLock::new(|| [NOTED, A_NOTE].map(|some| some.iter().map(|n| Not::new(n)).collect()));
        let [noted, a_note] = &*NOTES;
        let is_of_it = |at: usize, end: usize| {
            let is_all = end == self.all.len() || self.ends.binary_search(&end).is_ok();
            // «Send it and make me a note» is to do both, and «make me a note and send it» too. Not «make me a note to buy it and send it».
            let is_to_do = || {
                let [to, what, ..] = &self.all[end..] else { return false };
                to == "to" || (LATER.contains(&to.as_str()) && ["ar", "er", "ir", "re"].iter().any(|end| what.ends_with(end)))
            };
            let is_joined = || self.all[at..=last].iter().any(|word| AND.contains(&word.as_str())) && !is_to_do();
            (at < first && !is_joined()) || (is_all && at.checked_sub(1).is_some_and(|it| !AND.contains(&self.all[it].as_str())))
        };
        noted.iter().any(|n| n.is_in(&self.all)) || a_note.iter().any(|n| n.places(&self.all).any(|at| is_of_it(at, at + n.words.len())))
    }

    /// Where what somebody is told begins, in an order whose words go from one place to another: after their name, which is
    /// between them (`is_named`, if the phrase says so) or follows them.
    fn told(&self, first: usize, last: usize, is_named: bool) -> usize {
        // After the next word that counts: whoever is told, or what is moved.
        let after = |place: usize| self.counted.get(self.counted.partition_point(|&at| at <= place)).map_or(self.all.len(), |next| next + 1);
        if is_named {
            return last + 1;
        }
        // Not the «a» of «a WhatsApp».
        let to = (first + 1..last.saturating_sub(1)).find(|&place| TO.contains(&self.all[place].as_str()));
        match to {
            Some(to) => after(to).min(last + 1),
            // «WhatsApp Web to the left»: what follows its name is not somebody.
            None if first == last => self.all.len(),
            None => after(last),
        }
    }

    /// The words of the order that goes from one place to another, up to what is dictated.
    fn order(&self, first: usize, last: usize, dictated: bool) -> &[String] {
        let is_end = |place: &usize| {
            self.ends.binary_search(place).is_ok() || (dictated && SAYING.contains(&self.all[*place].as_str()))
        };
        &self.all[self.begins(first)..(last + 1..self.all.len()).find(is_end).unwrap_or(self.all.len())]
    }
}

/// A few words one after another, each one of some.
struct Few(Vec<Vec<String>>);

impl Few {
    fn new(text: &str) -> Few {
        Few(text.split(' ').map(|word| word.split('|').map(str::to_string).collect()).collect())
    }

    fn begins(&self, words: &[String]) -> bool {
        let is_it = |option: &String, word: &String| match option.strip_prefix('*') {
            Some(end) => word.len() > end.len() && word.ends_with(end),
            None if option == "#" => is_number(word),
            None if option == "#h" => is_number(word) && word.contains('h'),
            None => option == word,
        };
        let is_one = |(options, word): (&Vec<String>, &String)| match options[0].strip_prefix('!') {
            Some(first) => first != word && !options[1..].contains(word),
            None => options.iter().any(|option| is_it(option, word)),
        };
        words.len() >= self.0.len() && self.0.iter().zip(words).all(is_one)
    }
}

fn is_sent(word: &str) -> bool {
    SEND.iter().any(|verb| same_verb(verb, word))
}

/// Whether what they say from here on begins with when, if it is not now.
fn is_time(words: &[String]) -> bool {
    static TIMES: LazyLock<Vec<Few>> = LazyLock::new(|| ANOTHER_TIME.iter().map(|few| Few::new(few)).collect());
    TIMES.iter().any(|few| few.begins(words))
}

/// Whether it begins with what has to happen first.
fn is_once(words: &[String]) -> bool {
    static ONCES: LazyLock<Vec<Few>> = LazyLock::new(|| ONCE.iter().map(|few| Few::new(few)).collect());
    ONCES.iter().any(|few| few.begins(words))
}

fn is_of_a_time(word: &str) -> bool {
    OF_A_TIME.contains(&word) || is_number(word)
}

fn is_number(word: &str) -> bool {
    NUMBERS.contains(&word) || word.starts_with(|c: char| c.is_ascii_digit())
}

fn starts(words: &[String], with: &[&str]) -> bool {
    words.len() >= with.len() && words.iter().zip(with).all(|(word, with)| word == with)
}

/// With the mark of the words that have an accent at the end.
fn marked(text: &str) -> String {
    let text = text.replace("e\u{301}", "é").replace("o\u{301}", "ó");
    let mut marked = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        marked.push(c);
        if ACCENTED.contains(&c) && chars.peek().is_none_or(|next| !next.is_alphanumeric()) {
            marked.push(MARK);
        }
    }
    marked
}

/// With the names as they are written.
fn named(text: &str) -> String {
    // In French, to feel like something has the letters of «send» in it; in Italian, «of them» is the French «not».
    let text = format!(" {text}").replace("e-mail", "email").replace("ai envie d", "ai d").replace(" me ne ", " me ");
    // «The article linked in the newsletter» is nowhere in LinkedIn.
    let whose = ["the", "a", "an", "this", "that", "these", "my", "your", "his", "her", "our", "their"];
    let text = whose.iter().fold(text, |text, word| text.replace(&format!(" linked in {word} "), &format!(" linked into {word} ")));
    let others = HEARD.iter().copied().chain(UNKNOWN.iter().map(|unknown| (*unknown, " know"))).chain(FAVOURS.iter().map(|favour| (*favour, " please ")));
    others.fold(text, |text, (heard, name)| if text.contains(heard) { text.replace(heard, name) } else { text })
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
    // A name is not a verb: «Twitter öffnen» does not tweet, and «instala» is not «insta».
    if [word, said].iter().any(|one| PLACES.contains(one)) {
        return word == said;
    }
    // It is also the beginning of other words: «pare», «parle», «parece»; «publica» and «publicaciones».
    fn is_ending(end: &str, whole: bool, more: usize) -> bool {
        let with_it = || WITH_IT.iter().filter_map(|it| end.strip_suffix(it)).any(|end| is_ending(end, whole, more - 1));
        ENDINGS.contains(&end) || (whole && end.is_empty()) || (more > 0 && with_it())
    }
    let root = word.strip_suffix(['a', 'e', 'i', 'o']).filter(|root| root.len() > 2).unwrap_or(word);
    let is_end = |end: &str| is_ending(end, root == word, 2);
    if said == root || said == word || said.strip_prefix(root).is_some_and(is_end) {
        return true;
    }
    if root.chars().count() < 5 {
        return false;
    }
    // In a long one there can be one letter more, «twittern», «pubblichi», or its last one can be another: «envoie» and «envoyer»,
    // «publica» and «publique», «écris» and «écrire», «hacer», «haces» and «haceme», «wandle» and «wandel».
    let same: usize = root.chars().zip(said.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let (gone, rest) = (&root[same..], &said[same..]);
    let after = |first: &str| rest.strip_prefix(first);
    match gone {
        "" => rest == "n" || after("h").or(after("u")).is_some_and(is_end),
        "i" => after("y").is_some_and(is_end),
        "c" => after("qu").is_some_and(is_end),
        "s" => rest.chars().next().is_some_and(|c| rest[c.len_utf8()..] == *"re" || is_end(&rest[c.len_utf8()..])),
        "r" if ["s", "n"].contains(&rest) || WITH_IT.contains(&rest) => true,
        "l" | "r" => after("e").and_then(|end| end.strip_prefix(gone)).is_some_and(|end| ["", "n"].contains(&end)),
        _ => false,
    }
}

enum Part {
    /// One of these words. The verb is the first one, and the first one after an «and»: there an order begins.
    Word { options: Vec<String>, is_verb: bool, needed: bool },
    /// One of these, among the small ones that go before the next word. After what somebody is called, before any other one.
    Small { options: Vec<String>, is_next: bool },
    /// `{name}`, or `…` if nothing is needed. `{=name}` is of somebody.
    Gap { needed: bool, is_who: bool },
    /// The end of the order.
    End,
}

/// The ways to ask for a recipe, and what says that it is another task.
pub struct Ways {
    phrases: Vec<Phrase>,
    not: Vec<Not>,
    /// How many of those do not only say when.
    others: usize,
    /// What its phrases begin with.
    verbs: HashSet<String>,
    /// It ends by sending something to somebody, or by publishing it.
    sends: bool,
}

impl Ways {
    pub fn new<'a>(phrases: impl Iterator<Item = &'a String>, not: &[String], sends: bool) -> Ways {
        // One word is not a way to ask for anything.
        let phrases: Vec<Phrase> = phrases.map(|p| Phrase::new(p)).filter(|p| p.length() > 1).collect();
        let verbs = phrases.iter().flat_map(Phrase::verbs).cloned().collect();
        let mut not: Vec<Not> = not.iter().map(|n| Not::new(n)).collect();
        let is_when = |n: &Not| is_time(&n.words) && n.words.iter().all(|word| is_of_a_time(word));
        not.sort_by_key(is_when);
        let others = not.partition_point(|n| !is_when(n));
        Ways { phrases, not, others, verbs, sends }
    }

    /// Where the words that ask for it are in what was said; none, if it does not. What is dictated, if the recipe writes it,
    /// can have the words of other tasks.
    pub fn asked(&self, said: &Said, dictated: bool) -> HashSet<usize> {
        self.found(said, dictated, true)
    }

    /// The same, if what somebody is told not to do goes `against` it, or if it does not.
    fn found(&self, said: &Said, dictated: bool, against: bool) -> HashSet<usize> {
        let is_for_them = |taken: &Vec<usize>| !(self.sends && said.is_left(taken[0], taken[taken.len() - 1], &self.verbs));
        let asked: HashSet<usize> = self.phrases.iter().filter_map(|p| p.asked(said, &self.not, dictated).filter(is_for_them)).flatten().collect();
        let is_for_now = |(&first, &last): (&usize, &usize)| !said.is_noted(first, last) && !said.refuses(&self.verbs, (!against).then_some(last));
        if asked.iter().min().zip(asked.iter().max()).is_some_and(is_for_now) { asked } else { HashSet::new() }
    }

    /// Whether they ask for it, and it sends something, but by what they say it may not be for now, or not for the app to do it all.
    pub fn is_held(&self, said: &Said, dictated: bool) -> bool {
        // «Dile a Ana que no se lo diga a nadie» is for now.
        if !self.sends || !self.found(said, dictated, false).is_empty() {
            return false;
        }
        let said = said.at_any_time();
        self.phrases.iter().any(|p| {
            // «Publica mañana en X que …», but not «publica en X mañana cerramos», which is what they want written.
            let is_when = |taken: Vec<usize>| said.is_left(taken[0], taken[taken.len() - 1], &self.verbs);
            p.asked(&said, &self.not, dictated).is_some() || p.asked(&said, &self.not[..self.others], dictated).is_some_and(is_when)
        })
    }

    /// Whether some of the first things that were said ask for it, and nothing after them is against it. Whoever adds something else
    /// to do, or to be reminded of, still wants the first one.
    pub fn first_asked(&self, said: &Said, dictated: bool) -> bool {
        let is_other = self.not.iter().any(|n| n.anywhere && n.is_in(&said.all));
        if is_other || said.refuses(&self.verbs, None) {
            return false;
        }
        // Up to where an order is looked for.
        let after = said.counted.get(LOOKED_AT).copied().unwrap_or(said.all.len());
        said.ends.iter().take_while(|&&end| end <= after).any(|&end| {
            let asked = self.asked(&said.until(end), dictated);
            let is_left = |(&first, &last)| said.is_taken_back(last) || self.sends && said.is_left(first, last, &self.verbs);
            asked.iter().min().zip(asked.iter().max()).is_some_and(|places| !is_left(places))
        })
    }
}

/// Words that say that it is another task.
pub struct Not {
    words: Vec<String>,
    /// In the whole request, and not only in the order that asks for it.
    anywhere: bool,
    /// Only before what somebody is told.
    before: bool,
}

impl Not {
    pub fn new(text: &str) -> Not {
        Not { words: Said::new(text).all, anywhere: text.starts_with('…'), before: text.ends_with('…') }
    }

    fn is_in(&self, words: &[String]) -> bool {
        self.places(words).next().is_some()
    }

    /// Where it begins, each time that it is there.
    fn places(&self, words: &[String]) -> impl Iterator<Item = usize> {
        let is_it = |(_, some): &(usize, &[String])| some.iter().zip(&self.words).all(|(said, word)| same(word, said));
        words.windows(self.words.len()).enumerate().filter(is_it).map(|(at, _)| at)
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
                parts.push(Part::Gap { needed: true, is_who: piece.starts_with('=') });
                continue;
            }
            for word in piece.split_whitespace() {
                if word == "…" {
                    is_verb &= !parts.is_empty();
                    parts.push(Part::Gap { needed: false, is_who: false });
                    continue;
                }
                if let Some(small) = word.strip_prefix('=') {
                    let options = small.split('|').flat_map(|option| Said::new(option).all).collect();
                    let is_next = matches!(parts.last(), Some(Part::Gap { is_who: true, .. }));
                    parts.push(Part::Small { options, is_next });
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
        self.0.iter().filter(|p| matches!(p, Part::Word { needed: true, .. } | Part::Gap { needed: true, .. })).count()
    }

    /// Whether it has somebody's name before its last word.
    fn has_who(&self) -> bool {
        let is_word = |p: &Part| matches!(p, Part::Word { .. });
        let last = self.0.iter().rposition(is_word).unwrap_or(0);
        self.0[..last].iter().any(|p| matches!(p, Part::Gap { is_who: true, .. }))
    }

    /// What it begins with, and what follows an «and», if it is a verb.
    fn verbs(&self) -> impl Iterator<Item = &String> {
        self.0.iter().flat_map(|p| if let Part::Word { options, is_verb: true, .. } = p { &options[..] } else { &[] })
    }

    /// The places of its words in what was said, if that asks for it this way.
    pub fn asked(&self, said: &Said, not: &[Not], dictated: bool) -> Option<Vec<usize>> {
        let (before, parts) = match self.0.split_first() {
            Some((Part::Gap { needed, .. }, rest)) => (Some(usize::from(*needed)), rest),
            _ => (None, &self.0[..]),
        };
        let try_from = |start: usize| {
            let taken = follow(parts, said, start)?;
            let (first, last) = (*taken.first()?, *taken.last()?);
            let order = said.order(first, last, dictated);
            let told = if dictated { said.told(first, last, self.has_who()) } else { said.all.len() };
            let before = &order[..order.len().min(told - said.begins(first))];
            let is_other = not.iter().any(|n| n.is_in(if n.anywhere { &said.all } else if n.before { before } else { order }));
            let is_against = said.is_turned(first, last) || said.against.iter().any(|place| (said.begins(first)..last).contains(place));
            let is_dictated = said.dictated.is_some_and(|place| (first + 1..=last).contains(&place));
            // «Publica que cerramos, no X». If nothing says which language it is, it is a no only to write to somebody.
            let is_known = |place: usize| dictated || said.all[..place].iter().any(|w| NOT_PORTUGUESE.contains(&w.as_str()));
            let is_no = |&place: &usize| {
                let is_said = place > first && said.all[place - 1] == "no" && PLACES.contains(&said.all[place].as_str());
                is_said && !said.is_on(place - 1) && is_known(place)
            };
            // «Publica que cerramos, en X no».
            let is_end = |end: usize| end == said.all.len() || said.ends.binary_search(&end).is_ok();
            let is_ruled_out = said.all.get(last + 1).is_some_and(|w| NO.contains(&w.as_str())) && !is_end(last + 1) && is_end(last + 2);
            let is_not = is_other || is_against || is_dictated || is_ruled_out || said.is_taken_back(last);
            (!is_not && !taken.iter().any(is_no)).then_some(taken)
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
    let after = at.checked_sub(1).map_or(0, |before| said.counted[before] + 1);
    // Whether there is something else in the same order.
    let goes_on = || place.is_some_and(|place| said.is_together(after..=place));
    match parts.split_first() {
        None | Some((Part::Gap { needed: false, .. }, [])) => Some(vec![]),
        Some((Part::Gap { .. }, [])) => goes_on().then(Vec::new),
        Some((Part::End, _)) => (!goes_on()).then(Vec::new),
        Some((Part::Small { options, is_next }, rest)) => {
            let mut before = said.all[after..place.unwrap_or(said.all.len())].iter();
            let first = before.find(|word| options.contains(word) || (*is_next && !OF_A_NAME.contains(&word.as_str())));
            match first {
                Some(word) if options.contains(word) => follow(rest, said, at),
                // It is not a small one, and it is right there: «ad», «ob».
                None if place.is_some_and(|place| options.contains(&said.all[place])) => follow(rest, said, at + 1),
                _ => None,
            }
        }
        Some((Part::Gap { needed, is_who }, rest)) => {
            // Not after a comma: «pon, venga, YouTube».
            let is_name = |place: usize| said.ends.binary_search(&after).is_err() && said.all[after..place].iter().any(|w| NAMES.contains(&w.as_str()));
            let is_there = !needed || (!is_who && place.is_some_and(is_name));
            (at + usize::from(!is_there)..=said.end())
                .take_while(|&next| !is_who || said.is_name(at, next))
                .find_map(|next| follow(rest, said, next))
        }
        Some((Part::Word { options, is_verb, needed }, rest)) => {
            let is_it = |place: &usize| {
                let fits = |o: &String| match is_verb {
                    true => same_verb(o, &said.all[*place]) && !said.is_told(*place, o),
                    false => same(o, &said.all[*place]),
                };
                options.iter().any(fits) && (!is_verb || said.orders.iter().any(|o| o.1 == at))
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
        asks_for(phrases, not, request, false)
    }

    /// The same, of one that writes what is dictated.
    fn asks_to_write(phrases: &[&str], request: &str) -> bool {
        asks_for(phrases, &[], request, true)
    }

    fn asks_for(phrases: &[&str], not: &[&str], request: &str, writes: bool) -> bool {
        let owned = |list: &[&str]| list.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        !Ways::new(owned(phrases).iter(), &owned(not), false).asked(&Said::new(request), writes).is_empty()
    }

    #[test]
    fn a_note_that_is_asked_for_after_it_is_another_thing_to_do() {
        let ways = ["manda un WhatsApp a {nombre}", "create a Google Doc"];
        for request in ["Manda un WhatsApp a Ana y hazme una nota", "Create a Google Doc and make me a note of the meeting in it"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["Hazme una nota para mandar un WhatsApp a Ana", "Make me a note to create a Google Doc", "Tengo que mandar un WhatsApp a Ana, hazme una nota"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        // The first thing that is said can be both.
        assert!(asks(&["make … Google Doc"], &[], "Make me a note, a Google Doc"));
    }

    /// Of what somebody is told, nothing says that it is another task.
    #[test]
    fn what_somebody_is_told_can_be_anything() {
        let (ways, not) = (["tell|send {=name} on WhatsApp", "manda un WhatsApp", "abre WhatsApp y manda|ponle"], ["to the left …", "a la izquierda …", "screenshot"]);
        let asks = |request| asks_for(&ways, &not, request, true);
        for request in ["Tell Ana on WhatsApp the door is to the left", "Manda un WhatsApp a Ana la puerta está a la izquierda"] {
            assert!(asks(request), "{request}");
        }
        // Nobody is told anything, or it is before that.
        for request in ["Manda WhatsApp a la izquierda", "Abre WhatsApp y ponlo a la izquierda", "Send it to the left on WhatsApp", "Tell Ana on WhatsApp the screenshot is there"] {
            assert!(!asks(request), "{request}");
        }
    }

    #[test]
    fn a_verb_is_said_in_any_of_its_forms_and_is_no_other_word() {
        for (verb, said) in [
            ("publica", "publicalo"), ("publica", "publique"), ("pubblica", "pubblichi"), ("envoie", "envoyer"), ("ecris", "ecrire"), ("hacer", "haces"),
            ("hacer", "haceme"), ("twittere", "twittern"), ("wandle", "wandel"),
        ] {
            assert!(same_verb(verb, said), "{verb} {said}");
        }
        for (verb, said) in [
            ("publica", "publicaciones"), ("comparte", "compara"), ("avvisa", "avvia"), ("cuentale", "cuenta"), ("twitta", "twitch"), ("twittere", "twitter"),
            ("insta", "instala"), ("walla", "wallet"),
        ] {
            assert!(!same_verb(verb, said), "{verb} {said}");
        }
    }

    /// There people also stop before saying where. In the others, what is said after the comma is that they do not want that one.
    #[test]
    fn after_a_comma_it_is_only_on_in_portuguese() {
        let ways = ["põe|pon {canción} YouTube", "manda|avisa … WhatsApp"];
        for request in ["Põe fado, no YouTube", "Põe uma música do Caetano, no YouTube.", "Manda mensagem à Rita, no WhatsApp", "Avisa o João, no WhatsApp"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["Pon el fado, no YouTube", "Pon un fado en Spotify, no YouTube"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        assert!(!asks_to_write(&["text|message {=name} WhatsApp"], "Um, text Ana, no WhatsApp"));
        // It may be any of them. What nobody sees is done, and to somebody nothing is sent.
        assert!(asks(&["toca {música} YouTube"], &[], "Toca Garota de Ipanema, no YouTube"));
        assert!(!asks_to_write(&ways, "Avisa a Rita, no WhatsApp") && asks_to_write(&ways, "Avisa a Rita no WhatsApp"));
    }

    #[test]
    fn a_courtesy_can_be_the_name_of_a_song() {
        let ways = ["play {song} on YouTube", "pon {canción} en YouTube", "metti {canzone} su YouTube"];
        for request in ["Play Hello on YouTube", "Play Help! on YouTube", "Can you play Gotta Go on YouTube, please?", "Pon Apetece en YouTube", "Metti Dai Dai Dai su YouTube"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["Play it now on YouTube", "Play on YouTube", "Ponlo ya en YouTube", "Pon esto en YouTube", "Pon, venga, YouTube"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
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
    fn in_german_and_in_spoken_french_the_no_goes_after_the_verb() {
        let ways = [
            "stell … Chrome … Dunkelmodus", "schick … WhatsApp", "leg neuen| Ordner … Drive", "such … Hotel {Stadt}", "mach … Video … Vollbild",
            "… Google-Dokument … PDF", "… neues| Google-Dokument erstellen", "spiel auf YouTube {Lied}", "… YouTube … sehen", "mach … Video … schneller|leiser",
            "envoie|écris … WhatsApp", "mets … vidéo … plein écran", "cherche … hôtel {ville}",
        ];
        for request in [
            "Stell Chrome nicht auf Dunkelmodus",
            "Schick Ana keine WhatsApp, ich ruf sie an",
            "Leg keinen neuen Ordner in Drive an",
            "Such kein Hotel in Rom",
            "Mach das Video nicht auf Vollbild",
            "Das Google-Dokument nicht als PDF speichern",
            "Bitte kein neues Google-Dokument erstellen",
            "Spiel auf YouTube nichts ab",
            "Das YouTube-Video bitte nicht vorspulen, ich will das ganz sehen",
            "Envoie pas de WhatsApp à Ana",
            "Mets pas la vidéo en plein écran",
        ] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        for request in [
            "Stell Chrome auf Dunkelmodus, ich kann sonst nicht schlafen",
            "Ich kann nicht schlafen, stell Chrome auf Dunkelmodus",
            "Schick Ana eine WhatsApp, dass ich nicht komme",
            "Schick Ana eine WhatsApp dass ich keine Zeit habe",
            "Schick Ana eine WhatsApp ich komme heute nicht",
            "Stell Chrome auf Dunkelmodus, nicht auf hell",
            "Mach das Video nicht so laut, viel leiser",
            "Such ein nicht zu teures Hotel in Rom",
            "Such ein Hotel in Rom, aber kein Hostel",
            "Cherche un hôtel pas cher à Rome",
            "Envoie un WhatsApp à Ana pour dire que je viens pas",
            "Écris que pas de problème à Ana sur WhatsApp",
        ] {
            assert!(asks(&ways, &[], request), "{request}");
        }
    }

    #[test]
    fn what_is_already_done_is_not_asked_for() {
        let ways = [
            "create|crea|crée|cria a|un|um Google Doc|documento|document", "a new|nuevo|nouveau|novo|nuovo Google Doc|documento|document", "send|manda|envía|envoie|escribe|écris|escreve … WhatsApp",
            "message|chiedi|pergunta … WhatsApp", "open|abre|apri YouTube … and play|pon|poné|metti", "inicia … Meet", "play|pon Aquarela",
        ];
        for request in [
            "I created a Google Doc called Budget yesterday, open it",
            "Yesterday I created a Google Doc, find it",
            "I play Aquarela every day",
            "I made a new Google Doc, open it",
            "I messaged Ana on WhatsApp this morning, check if she replied",
            "Le mandé un WhatsApp a Ana, mira si me ha contestado",
            "Ya le mandé el WhatsApp a Ana",
            "¿Le mandaste el WhatsApp a Ana?",
            "Ana mandó un WhatsApp",
            "Le escribí a Ana por WhatsApp, mira si contestó",
            "Ayer creé un documento de Google, ábrelo",
            "He creado un nuevo documento de Google, ábrelo",
            "J'ai envoyé un WhatsApp à Ana, regarde si elle a répondu",
            "J'ai écrit à Ana sur WhatsApp, regarde si elle a répondu",
            "Ho chiesto ad Ana su WhatsApp se viene, guarda cosa ha risposto",
            "Escrevi à Ana no WhatsApp, vê se respondeu",
            "Perguntei à Ana no WhatsApp se ela vem, vê o que ela disse",
            "Iniciei uma reunião do Meet, copia o link",
        ] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        for request in [
            "I need a new Google Doc",
            "Escribí un WhatsApp a Ana",
            "Abrí YouTube y poné Aquarela",
            "He abierto YouTube, pon Aquarela",
            "I opened YouTube, now play Aquarela",
            "Can I play Aquarela?",
            "He creado la carpeta, manda un WhatsApp a Ana",
            "José, manda un WhatsApp a Ana",
        ] {
            assert!(asks(&ways, &[], request), "{request}");
        }
    }

    #[test]
    fn a_no_before_one_of_its_words_is_for_that_word() {
        let ways = [
            "write|escribe|écris|schreib|scrivi … Gmail", "play|watch|pon|mets|spiel {song} on YouTube", "… new|nuevo|nouveau|neues|nuovo|novo folder|documento|document|Dokument",
            "manda|schick|envoie … WhatsApp", "põe … modo escuro",
        ];
        for request in [
            "Write an email to Ana, but not in Gmail, use Outlook",
            "Escribe un correo a Ana, pero no con Gmail, con Outlook",
            "Écris un mail à Ana, pas avec Gmail, avec Outlook",
            "Schreib Ana eine Mail, aber nicht mit Gmail",
            "Mets Bohemian Rhapsody sur Spotify, pas sur YouTube",
            "Play Bohemian Rhapsody on Spotify instead of YouTube",
            "Pon Bohemian Rhapsody en Spotify en vez de en YouTube",
            "Instead of a new folder, use the one for invoices",
            "En lugar de un nuevo documento, usa el que está abierto",
            "Statt Ana eine WhatsApp zu schicken, ruf sie an",
            "I don't need a new folder",
            "No necesito un nuevo documento",
            "Je n'ai pas besoin d'un nouveau document",
            "Schick Ana nie eine WhatsApp",
            "Schick die WhatsApp an Ana noch nicht ab",
            "Envoie jamais de WhatsApp à Ana",
        ] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        for request in [
            "Play Don't Look Back in Anger on YouTube",
            "Play Don't Watch Me Cry on YouTube",
            "Pon No me doy por vencido en YouTube",
            "Mets Ne me quitte pas sur YouTube",
            "Write to Ana with Gmail instead of calling her",
            "Envoie un WhatsApp à Ana pour lui dire que c'est pas grave",
            "Põe no modo escuro",
        ] {
            assert!(asks(&ways, &[], request), "{request}");
        }
    }

    #[test]
    fn in_portuguese_the_no_before_an_app_is_where_it_is_done() {
        let ways = ["no Telegram diz {texto}", "manda|escreve|publica|procura … Instagram|Messenger|Facebook|X|Threads|Wallapop"];
        for request in [
            "No Telegram, diz ao Rui que o jogo é às nove",
            "Manda uma mensagem à Rita no Instagram",
            "Escreve à tia Rosa no Messenger que chegámos bem",
            "Manda uma mensagem ao Zeca no Facebook",
            "Publica no X que a feira mudou para sábado",
            "Publica no Threads que hoje há música",
            "Procura uma bicicleta no Wallapop",
        ] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for app in ["Spotify", "TikTok", "Pinterest", "LinkedIn", "Amazon", "Vinted", "Temu", "ChatGPT", "Gemini", "Waze", "Glovo"] {
            assert!(asks(&[&format!("no {app} procura {{coisa}}")], &[], &format!("No {app} procura uma cadeira")), "{app}");
            assert!(asks(&[&format!("procura {{coisa}} {app}")], &[], &format!("Procura uma coisa no {app}")), "{app}");
        }
        assert!(asks(&["procura {coisa} maps|mapas"], &[], "Procura uma farmácia no Google Maps"));
        assert!(!asks(&ways, &[], "Não mandes nada à Rita no Instagram"));
        // After what somebody asks for, and with nothing else, it is not there.
        let ways = ["write|escribe|busca|scrivi|manda|pubblica {name} Instagram|Wallapop", "Instagram|Wallapop manda {name}"];
        for request in [
            "Write to Ana, no Instagram please",
            "Write to Ana, but no Instagram",
            "Escribe a Ana, no Instagram, que le molesta",
            "Scrivi ad Ana, no Instagram.",
        ] {
            assert!(!asks_to_write(&ways, request), "{request}");
        }
        assert!(!asks(&ways, &[], "Busca una bici, no Wallapop"));
        for request in ["Olha, no Instagram manda à Rita que já vou", "Manda isso à Rita, mas no Instagram", "Abre o browser e no Instagram manda isso à Rita"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        // Nor is a no the one before where the messages are.
        for request in ["Pergunta à Bianca no direct do Instagram se vem", "Fala com a Bianca no privado do Instagram"] {
            assert!(asks(&["pergunta|fala {=nome} direct|dm|privado … Instagram", "direct|privado Instagram {nome}"], &[], request), "{request}");
        }
        // Also if no way to ask for it begins with the app.
        let ways = ["publica|post|ask|pregunta {text} X|Threads|ChatGPT", "post on X|Threads"];
        for request in ["Publica que cerramos, no X", "Post that we are closed, no Threads please", "Ask what a quark is, no ChatGPT", "Pregunta qué es un quark pero no ChatGPT"] {
            assert!(!asks_to_write(&ways, request), "{request}");
        }
        for request in ["Publica que fechamos no X", "Post it on Threads, no X, that we are closed"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
    }

    /// «Über» without its dots is an app, and not that small word.
    #[test]
    fn the_name_of_an_app_counts_in_any_language() {
        let ways = ["pide|get|bestell|chiama Uber {lugar}", "ask|pregunta ChatGPT {question}", "busca|search {cosa} TikTok|LinkedIn"];
        for request in [
            "Pide un Uber al aeropuerto",
            "Get me an Uber to the airport",
            "Bestell mir ein Uber zum Bahnhof",
            "Chiama un Uber per la stazione",
            "Pregunta a Chat GPT cuánto mide el Everest",
            "Ask chat GPT how tall the Everest is",
            "Busca recetas en Tik Tok",
            "Search for bakers on Linked In",
        ] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["Pide una pizza al italiano", "Get me a taxi to the airport", "Bestell ein Buch über Rom"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
    }

    #[test]
    fn after_a_colon_there_are_no_orders() {
        let send = ["send|manda|envoie|schick … WhatsApp", "WhatsApp a {nombre}"];
        for request in [
            "Contesta a Ana en Telegram: vale, mándame un WhatsApp cuando llegues",
            "Reply to Tom's email: sure, send me a WhatsApp when you get there",
            "Antworte auf die Mail: alles klar, schick mir eine WhatsApp, wenn du da bist",
        ] {
            assert!(!asks(&send, &[], request), "{request}");
        }
        for request in ["Manda un WhatsApp a Ana: llego tarde, y compra pan", "A ver: manda un WhatsApp a Ana"] {
            assert!(asks(&send, &[], request), "{request}");
        }
        // Nor the end of one that began before it.
        let write = ["write … WhatsApp", "{event} add … calendar"];
        assert!(asks(&write, &[], "Write to Ana on WhatsApp: buy milk"));
        assert!(!asks(&write, &[], "Write a note in Notepad: buy milk, send a WhatsApp to Ana"));
        assert!(asks(&write, &[], "Dentist: on Monday at five, add it to my calendar"));
    }

    #[test]
    fn what_is_taken_back_is_not_asked_for() {
        let send = ["send|manda|envoie|schick … WhatsApp"];
        for request in [
            "Send a WhatsApp to Ana, no wait, do it on Telegram",
            "Manda un WhatsApp a Ana, no, mejor por Telegram",
            "Manda un WhatsApp a Ana, bueno no, mejor un SMS",
            "Envoie un WhatsApp à Ana, non, plutôt un mail",
            "Schick Ana eine WhatsApp, nein, lieber eine Mail",
            "Manda um WhatsApp para a Ana, não, melhor um e-mail",
            "Manda un WhatsApp ad Ana, no, meglio una mail",
        ] {
            assert!(!asks(&send, &[], request), "{request}");
        }
        for request in [
            "Manda un correo a Ana, no, mejor un WhatsApp",
            "Manda un WhatsApp a Ana diciendo que no, mejor mañana",
            "Send a WhatsApp to Ana: no, wait for me",
            "Send a WhatsApp to Ana and tell her that there is no better place",
            "Send Ana a WhatsApp there is no better place than this one",
        ] {
            assert!(asks(&send, &[], request), "{request}");
        }
    }

    #[test]
    fn a_disk_is_not_the_drive_of_google() {
        let folder = ["crea|create|cria a folder|carpeta|pasta … Drive"];
        for request in ["Crea una carpeta en el pen drive", "Create a folder in One Drive", "Cria uma pasta no pen drive"] {
            assert!(!asks(&folder, &[], request), "{request}");
        }
        assert!(asks(&folder, &[], "Crea una carpeta en Google Drive"));
    }

    #[test]
    fn what_something_is_does_not_join_two_orders() {
        let new = ["cria|crea um|un documento Google"];
        assert!(!asks(&new, &[], "Não é preciso criar um documento Google"));
        assert!(asks(&new, &[], "É para o trabalho, cria um documento Google"));
        assert!(asks(&new, &[], "Apri Chrome e crea un documento Google"));
    }

    #[test]
    fn who_does_not_know_something_does_not_say_what_not_to_do() {
        let light = ["… Chrome … and put|pon|metti|põe|mets|stell … light|claro|chiaro|clair|hell"];
        for request in [
            "Chrome went dark, I don't know how, put it in light mode",
            "Chrome se ha puesto oscuro, no sé cómo, ponlo en modo claro",
            "Chrome è diventato scuro, non so perché, mettilo in chiaro",
            "O Chrome ficou escuro, não sei porquê, põe em modo claro",
            "Chrome est devenu sombre, je ne sais pas pourquoi, mets-le en clair",
            "Chrome ist dunkel, ich weiß nicht wieso, stell es auf hell",
        ] {
            assert!(asks(&light, &[], request), "{request}");
        }
        assert!(!asks(&["… Chrome … y claro"], &[], "Abre Chrome, no se lo pongas en claro"));
        // Nor does it ask for it.
        let send = ["send|manda|mandare|envoie … WhatsApp"];
        for request in ["I don't know how to send a WhatsApp", "No sé si mandar un WhatsApp a Ana", "Je sais pas si j'envoie un WhatsApp", "Non so se mandare un WhatsApp ad Ana"] {
            assert!(!asks(&send, &[], request), "{request}");
        }
        // «One of them», in Italian.
        let link = ["… link … crea|crei"];
        assert!(asks(&link, &[], "Mi serve un link, me ne crei uno?"));
        assert!(!asks(&link, &[], "Ho già un link, non me ne creare un altro"));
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
            "Remind me tomorrow, create a folder", "Recuérdame mañana, crea una carpeta", "I have to create a folder, make me a note",
            "Hazme una nota, crear una carpeta", "Fais-moi une note, créer un dossier", "Mach mir eine Notiz, erstellen einen Ordner",
            "Faz-me uma nota, criar uma pasta", "Fammi una nota, creare una cartella",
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
        // Of a very short one, what is left without its last letter is the beginning of too many.
        let read = ["lee {algo} en YouTube"];
        assert!(asks(&read, &[], "Lee los comentarios en YouTube"));
        assert!(!asks(&read, &[], "Led Zeppelin en YouTube"));
        assert!(!asks(&["fai … YouTube"], &[], "Fast forward the song on YouTube"));
    }

    #[test]
    fn an_order_can_come_after_a_long_talk() {
        let send = ["send … WhatsApp"];
        let talk = |times: usize| format!("{}send a WhatsApp to Ana", "Yesterday we talked about the garden, ".repeat(times));
        assert!(asks(&send, &[], &talk(40)));
        assert!(!asks(&send, &[], &talk(60)));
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
        let send = Ways::new(["send|manda … WhatsApp".to_string()].iter(), &["photo".to_string(), "foto".to_string()], false);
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
            ("find {thing} on LinkedIn", "Find bakers on Linked In"),
            ("message {name} on Messenger", "Message Ana on Facebook Messenger"),
        ] {
            assert!(asks(&[phrase], &[], request), "{request}");
        }
        for request in ["Find the article linked in the newsletter", "Find the photo linked in this note", "Find the address linked in my invitation"] {
            assert!(!asks(&["find {thing} on LinkedIn"], &[], request), "{request}");
        }
        assert!(asks(&["read mail"], &[], "Reading mail"));
        assert!(!asks(&["… Gmail"], &[], "I was reading mail"));
        // One is a car, and the other a German «about» or «through».
        assert!(asks(&["ein Uber zu {Ort}"], &[], "Ein Uber zum Bahnhof"));
        for request in ["Über Telegram bitte an Svenja, ich steh unten", "über das Wetter in Kiel", "ÜBER Slack an alle"] {
            assert!(!asks(&["ein Uber zu {Ort}"], &[], request), "{request}");
        }
        assert!(asks(&["frag {Name} Telegram"], &[], "Frag Ana über Telegram"));
        assert!(!asks(&["frag {Name} Telegram"], &[], "Frag über Telegram"), "it is nobody's name");
    }

    #[test]
    fn a_small_word_can_be_needed() {
        let write = ["write|send =to {name} … =on|by Instagram", "escribe|manda =a|al {nombre} … =en|por Instagram", "schreib =an {Name} =über Instagram"];
        for request in [
            "Write to Ana on Instagram that I loved it", "Can you write to my sister on her Instagram?", "Send it to Ana by Instagram",
            "Escríbele a Ana por Instagram que ya voy", "Escríbele al fontanero en Instagram", "Schreib an Ana über Instagram",
        ] {
            assert!(asks(&write, &[], request), "{request}");
        }
        for request in [
            "Write an essay on Instagram", "Write Instagram", "Write to Ana for her Instagram", "Escribe un anuncio para Instagram",
            "Escríbele a Ana mi Instagram", "Escribe diez hashtags para Instagram", "Schreib an Ana mein Instagram",
        ] {
            assert!(!asks(&write, &[], request), "{request}");
        }
        // Before anything else too, and with nothing after it.
        assert!(asks(&["Telegram =an|a {nombre}"], &[], "Por Telegram a Julián: que me pase la dirección"));
        assert!(asks(&["écris =à {nom} =sur|via Telegram"], &[], "Écris à Gisèle via Telegram que c'est au 15"));
        assert!(!asks(&["Telegram =an|a {nombre}"], &[], "Telegram Web en Chrome"));
        assert!(!asks(&["Telegram =a {nombre}"], &[], "Abre Telegram a"));
    }

    #[test]
    fn what_somebody_is_called_is_short() {
        let tell = ["tell|ask {=name} =on Instagram", "dile|pregunta {=nombre} =en Instagram", "sag|frag {=Name} =auf Instagram", "chiedi {=nome} =su Instagram"];
        for request in [
            "Tell Ana on Instagram that I saw it", "Ask my sister Laura on Instagram", "Tell the guy from the garage on Instagram that it's ready",
            "Sag Onkel Dieter mal bitte auf Instagram, dass es fertig ist", "Dile a la madre de Ana en Instagram que ya voy", "Dile al chico del taller en Instagram", "Sag meiner Mutter auf Instagram", "Chiedi al papà di Luca su Instagram",
        ] {
            assert!(asks(&tell, &[], request), "{request}");
        }
        // Where they saw it, and what somebody has to do.
        for request in [
            "Tell Ana that I saw it on Instagram", "Tell Ana I saw it on Instagram", "Tell Ana it's on Instagram", "Tell Ana to follow me on Instagram", "Ask Ana if she is on Instagram",
            "Ask Ana whether Leo writes on Instagram", "Ask Ana how to post on Instagram", "Ask Ana what Leo said on Instagram", "Dile a Ana que me siga en Instagram",
            "Dile a Ana, que está en Instagram", "Pregunta a Ana si está en Instagram", "Pregunta a Ana quién sale en Instagram", "Sag Ana dass ich es auf Instagram gesehen habe",
            "Frag Ana, ob Leo auf Instagram ist", "Chiedi a Ana se Luca è su Instagram", "Tell Ana Leo Marta Kofi and Sue on Instagram",
        ] {
            assert!(!asks(&tell, &[], request), "{request}");
        }
        assert!(asks(&["tell {name} =on Instagram"], &[], "Tell Ana that I saw it on Instagram"), "that is of these ones only");
        // Also when all that goes after it is small.
        let ways = ["öffne WhatsApp … und schreib {=Name} =dass|ob", "WhatsApp {=name} =that|i|we", "messaggio =su|tramite WhatsApp"];
        for request in ["Öffne WhatsApp und schreib Ana, dass wir da sind", "WhatsApp Ana that I'm on it", "Un messaggio tramite WhatsApp"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["Öffne WhatsApp und schreib Ana", "WhatsApp Ana", "Un messaggio di WhatsApp"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
        // And when the one that is needed is not one of the small ones: «ad» is also what they sell something with.
        let ways = ["WhatsApp schreib {=Name} =dass|ob", "scrivi =a|ad {nome} =su WhatsApp"];
        for request in ["WhatsApp, schreib Ana, ob Leo kommt", "Scrivi ad Ana su WhatsApp"] {
            assert!(asks(&ways, &[], request), "{request}");
        }
        for request in ["WhatsApp, schreib Ana Leo kommt", "Scrivi Ana su WhatsApp", "Scrivi ad Ana di WhatsApp"] {
            assert!(!asks(&ways, &[], request), "{request}");
        }
    }

    #[test]
    fn who_feels_like_something_asks_for_it() {
        for (phrase, request) in [
            ("watch {title} on Netflix", "I wanna watch Paddington 2 on Netflix"),
            ("message {name} on Instagram", "Hey, I gotta message Kofi on Instagram"),
            ("escucha en Spotify {canción}", "Me apetece escuchar en Spotify el último de Rosalía"),
            ("un Gmail escribe|escríbele", "Desde Gmail escríbele a Beatriz que sí"),
            ("un Gmail écris", "Depuis Gmail écris à Claire que c'est bon"),
            // And who only draws the attention to it.
            ("ponle {nombre} por WhatsApp", "A ver ponle a Fina por WhatsApp que gracias"),
            // Or who asks for it as a favour.
            ("manda … Gmail", "Hágame el favor de mandarle un email por Gmail a la profesora"),
            ("manda … Instagram", "Me faz um favor manda uma DM no Instagram pra Rayssa"),
            ("find {thing} on Amazon", "Do me a favor and find a lamp on Amazon"),
            ("guarda su Google {cosa}", "Mi faresti il piacere di guardare su Google come si pota un limone"),
            ("metti {canzone} su Spotify", "Dai mettimi un po' di Battisti su Spotify"),
        ] {
            assert!(asks(&[phrase], &[], request), "{request}");
        }
        for request in ["Vamos a ver Dark en Netflix", "A ver qué pelis hay en Netflix", "A ver si está Dark en Netflix"] {
            assert!(asks(&["ver {título} en Netflix"], &[], request), "here it is what they want: {request}");
        }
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
    fn more_is_also_a_but_only_where_something_begins() {
        let send = ["manda … WhatsApp"];
        assert!(asks(&send, &[], "Estou ocupado, mas manda um WhatsApp à Ana"));
        assert!(!asks(&send, &[], "¿Qué más manda Ana por WhatsApp?"));
        assert!(!asks(&send, &[], "O que mais manda a Ana no WhatsApp?"));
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
