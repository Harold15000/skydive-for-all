//! `open_app YouTube https://www.youtube.com/results?search_query=…`: the links that take an app straight to a search, a chat or a route,
//! as its maker says that they are. Only the ones that are here, and they only open something or leave it written: what sends, calls,
//! orders or begins by itself is not one of them. What comes after is seen and clicked as always.
//!
//! The model writes the link, and it also reads what is on the screen. So the app has to be one that the person has named in the last thing that
//! they have said, and whatever goes in the link, something that they have said there, and for there.

use std::collections::HashSet;
use std::iter::once;

use super::apps::words;
use super::known;
use super::link::encoded;
use crate::core::commands::unescaped;

/// What goes in a gap of a link.
#[derive(Clone, Copy)]
enum Gap {
    /// What is written to somebody, or for everybody: word by word, as it was said.
    Text,
    /// What to look for. The words that only join others can be missing.
    Search,
    /// The number of a phone, with the one of its country.
    Number,
    /// Somebody, by the name that they have there, which is said with an @: Juan is not whoever has that name there, who can be anybody.
    User,
    /// How much, in figures.
    Amount,
    /// Which of these ways. It is not something that people say, and it does nothing but show it so.
    OneOf(&'static [&'static str]),
}
use Gap::{Amount, Number, OneOf, Search, Text, User};

/// A kind of link that an app takes. `path`: as it is, and what goes at its end if something does. `takes`: what can go after the `?`.
struct Way {
    app: &'static str,
    host: &'static str,
    path: (&'static str, Option<Gap>),
    takes: &'static [(&'static str, Gap)],
}

impl Way {
    fn takes(&self, name: &str) -> Option<Gap> {
        self.takes.iter().find(|(takes, _)| *takes == name).map(|(_, gap)| *gap)
    }

    /// Whether one of these steps goes there.
    fn is_in(&self, steps: &[String]) -> bool {
        let there = format!("{SAFE}{}/{}", self.host, self.path.0);
        steps.iter().any(|step| step.contains(&there))
    }
}

const fn to(app: &'static str, host: &'static str, path: &'static str, end: Gap, takes: &'static [(&'static str, Gap)]) -> Way {
    Way { app, host, path: (path, Some(end)), takes }
}

const fn page(app: &'static str, host: &'static str, path: &'static str, takes: &'static [(&'static str, Gap)]) -> Way {
    Way { app, host, path: (path, None), takes }
}

const WAYS: &[Way] = &[
    // To write to somebody: the text is left in the box, and to send it is another thing.
    to("net.whatsapp.WhatsApp", "wa.me", "", Number, &[("text", Text)]),
    to("ph.telegra.Telegraph", "t.me", "", User, &[("text", Text)]),
    to("com.burbn.instagram", "ig.me", "m/", User, &[]),
    page("com.atebits.Tweetie2", "x.com", "intent/post", &[("text", Text)]),
    page("com.burbn.barcelona", "www.threads.com", "intent/post", &[("text", Text)]),
    // To look for something.
    page("com.google.ios.youtube", "www.youtube.com", "results", &[("search_query", Search)]),
    to("com.spotify.client", "open.spotify.com", "search/", Search, &[]),
    page("com.netflix.Netflix", "www.netflix.com", "search", &[("q", Search)]),
    page("com.amazon.aiv.AIVApp", "www.primevideo.com", "search", &[("phrase", Search)]),
    page("com.google.GoogleMobile", "www.google.com", "search", &[("q", Search)]),
    page("com.amazon.AmazonUK", "www.amazon.es", "s", &[("k", Search)]),
    page("com.secondhanding.WallaPop", "es.wallapop.com", "search", &[("keywords", Search), ("max_sale_price", Amount)]),
    page("lt.manodrabuziai.fr", "www.vinted.es", "catalog", &[("search_text", Search)]),
    page("com.facebook.Facebook", "www.facebook.com", "search/top", &[("q", Search)]),
    page("com.atebits.Tweetie2", "x.com", "search", &[("q", Search)]),
    // How to get somewhere. The one of Google only shows the way if it is not told to begin.
    page(
        "com.google.Maps",
        "www.google.com",
        "maps/dir/",
        &[("api", OneOf(&["1"])), ("destination", Search), ("travelmode", OneOf(&["driving", "transit", "walking", "bicycling"]))],
    ),
    page("com.waze.iphone", "waze.com", "ul", &[("q", Search)]),
];
/// A message that is longer than this is written in its box.
const LONGEST: usize = 2_000;
const SAFE: &str = "https://";

/// Why one is not opened, for the model.
pub const NOT_ONE: &str = "that app has no link like that one";
pub const NOT_ASKED: &str = "none of the tested ways that you have been given for this has that link";
pub const NOT_SAID: &str = "a link only takes what the last words of the user say: the app by its name, whom it is for and, right next to that, their words as they are";
pub const FOR_TWO: &str = "the user has said more than one number or @, so what is for each one is written in its chat and not in a link";

/// The link as it goes to the phone. `said`: all that the person has said in this task. `tested`: the steps of the recipes that came with the app and
/// were found with those words. What is read on the screen finds none, so it gets nothing open that they have not asked for.
pub fn of(app: &str, link: &str, said: &[String], tested: &[String]) -> Result<String, &'static str> {
    // The rest can have been taken back since then: «no, tell Ana instead».
    let last = said.last().map_or("", String::as_str);
    let (way, end, asked) = parts(app, link, last).ok_or(NOT_ONE)?;
    if !way.is_in(tested) {
        return Err(NOT_ASKED);
    }
    if matches!(way.path.1, Some(Number | User)) && !asked.is_empty() && !is_for_one(said) {
        return Err(FOR_TWO);
    }
    let sentence = Sentence::new(last, way.app);
    let end_has = way.path.1.zip(end.as_deref());
    let mut gaps = asked.iter().map(|(_, gap, value)| (*gap, value.as_str())).chain(end_has);
    if sentence.apps.is_empty() || !gaps.all(|(gap, value)| sentence.has(gap, value, end_has)) {
        return Err(NOT_SAID);
    }
    let asked: Vec<String> = asked.iter().map(|(name, _, value)| format!("{name}={}", encoded(value))).collect();
    let mark = if asked.is_empty() { "" } else { "?" };
    Ok(format!("{SAFE}{}/{}{}{mark}{}", way.host, way.path.0, end.map(|end| encoded(&end)).unwrap_or_default(), asked.join("&")))
}

/// What goes after the `?`: how it is called, what it has to be and what it is.
type Asked = Vec<(&'static str, Gap, String)>;

/// Which one it is of the ones that the app has, what goes at the end of its path and what goes after it. None if it is none of them, or
/// if it leads nowhere in particular.
fn parts(app: &str, link: &str, said: &str) -> Option<(&'static Way, Option<String>, Asked)> {
    let rest = link.get(..SAFE.len()).filter(|scheme| scheme.eq_ignore_ascii_case(SAFE)).map(|scheme| &link[scheme.len()..])?;
    // What goes after a # is for the page, and it does not say which one it is.
    if link.len() > LONGEST || rest.contains(['#', '\\']) {
        return None;
    }
    let (page, asks) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = page.split_once('/')?;
    // The last bar is written or not, and it is the same page.
    let path = path.strip_suffix('/').unwrap_or(path);
    let ends = |way: &Way| match way.path {
        (whole, None) => (path == whole.trim_end_matches('/')).then_some(None),
        // A bar can be of what is looked for: «AC/DC». It goes there as one more letter.
        (before, Some(gap)) => plain(path.strip_prefix(before)?).filter(|end| gap.takes(end)).map(Some),
    };
    let is_its = |way: &&Way| way.app.eq_ignore_ascii_case(app) && way.host.eq_ignore_ascii_case(host);
    let (way, end) = WAYS.iter().filter(is_its).find_map(|way| Some((way, ends(way)?)))?;
    let mut asked: Asked = vec![];
    for part in asks.split('&').filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=')?;
        let (name, value) = (plain(name)?, plain(&spaced(value, said))?);
        let (name, gap) = way.takes.iter().find(|(takes, _)| *takes == name)?;
        // Of two that are called the same, which one counts depends on who reads it.
        if !gap.takes(&value) || asked.iter().any(|(before, ..)| before == name) {
            return None;
        }
        asked.push((name, *gap, value));
    }
    let is_somewhere = end.is_some() || asked.iter().any(|(_, gap, _)| !matches!(gap, OneOf(_)));
    is_somewhere.then_some((way, end, asked))
}

impl Gap {
    /// Whether it can go there, whoever says it.
    fn takes(self, value: &str) -> bool {
        let is_figures = |lengths: std::ops::RangeInclusive<usize>| lengths.contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit());
        match self {
            Text | Search => !words(value).is_empty(),
            Number => is_figures(8..=15),
            User => value.chars().all(is_of_a_name) && value.chars().any(|c| c.is_ascii_alphanumeric()),
            Amount => is_figures(1..=9),
            OneOf(ways) => ways.contains(&value),
        }
    }
}

/// Words that say nothing by themselves, in the languages that people speak to it most.
const JOIN: &str = "de del la las el los lo un una unos unas al y e the a an of and by le les du des une d l et der die das den dem ein eine \
einen von vom und il i gli uno di da dei della o os as um uma do dos para por en con que for in on with at to from pour dans avec sur per su für \
mit auf im com em na";
/// After one of these, what comes next is not what they want. The `t` is of «don't».
const DENY: &str = "no not t never without nunca sin ne pas sans nicht kein keine ohne non senza nao sem";
/// What the model can put between the words that it is given, to write them well.
const MARKS: &str = ".,;:!?¡¿'\"()-–—…«»“”‘’";

/// What people put between who or where something is for and the words that go there: «on WhatsApp and tell them that …», «on YouTube a video of …».
/// With anything else in the middle, which can be another person or another thing to do, nobody can tell whether those words are for there.
const LEADS: &str = "on in by via through over with using a an the my some for of to up and this that following message text dm note line tell telling \
say saying says write writing which reads him her them it search find look looking play put watch listen hear see show open video videos song songs music \
movie film series \
en por con un una unos unas el la los las mi lo al de del y e que le les siguiente mensaje mensajito texto md nota dile digale diles diciendo diciendole \
diga digan ponga pon ponle ponme escribe escribele manda mandale envia enviale busca buscame buscar ver mira abre para algo cancion canciones musica pelicula \
peli serie \
sur par dans avec du des une le mon ce et dis dit lui leur disant qui qu ecris envoie mp mot texte cherche mets regarde chanson chansons musique \
auf uber per bei im mit nach eine ein die der den dem das einen und sag sage sagt ihm ihr ihnen dass schreib schreibe schick nachricht such suche spiel zeig lied \
pelo pela pelos pelas em na com um uma o os as ao mensagem recado diz dizendo lhe escreve escreva procura toca filme \
su tramite il gli messaggio testo digli dille di dicendo dica che scrivi scrivigli scrivile invia cerca metti canzone";
/// And between the words and the app that comes after them: «cats on YouTube».
const INTO: &str = "on in with using via through by the app en con por la el aplicacion sur dans avec l auf mit bei der su com pelo pela em na o a al";
/// How they want to get there and for how much, which can also go there: «to the Prado by bus with Google Maps».
const HOW: &str = "car bus train metro subway foot bike walking driving transit public transport coche autobus tren andando pie bici transporte publico \
voiture pied velo zug auto bahn fuss fahrrad carro comboio onibus macchina treno piedi for less than under below up to maximum euros euro eur menos mas de \
hasta maximo";
/// With one of these after the name of an app, what is for there comes next and not before: «on YouTube play some cats».
const LOOKS: &str = "search find look play put watch busca buscame pon ponme cherche mets such spiel procura toca cerca metti";
/// How a post is asked for, before its words.
const POSTS: &str = "post publish share tweet publica publicar postea comparte publie poste partage veroffentliche teile posta partilha compartilha pubblica \
condividi";
/// What can come after the words of a message without being one of them.
const PLEASE: &str = "please por favor gracias thanks thank you bitte danke s il te vous plait merci per piacere grazie obrigado obrigada";
/// After one of these and a «not», they say what not to say.
const BUT: &str = "but pero mais aber ma mas";
/// What begins what is said to somebody, and what goes before the one that it is for.
const THAT: &str = "that que qu dass che";
/// But for the one after these, which only asks for it: «quiero que escribas a …».
const WANTS: &str = "quiero necesito querria quisiera gustaria hay tienes veux voudrais faut mochte will quero preciso gostaria voglio vorrei bisogna";
const TO: &str = "a al to for the el la le au an ao com con with arroba";
const THE: &str = "the el la le der die das il lo this este ce cette diese questo";
const NUMBER: &str = "number numero nummer";
/// What can go right before an app that is not somebody: what it is opened with, and what a message is sent with.
const OPENS: &str = "open use go launch start send message new quick abre abra abrir abreme usa ve entra mande envie mandar enviar mandame quiero hazme rapido ouvre \
ouvrez utilise va envoyer envoyez offne nutze starte geh sende senden schicken neue abri vai enviar apri apra invia inviare mandare";
/// They ask for an app without its name.
const VERBS: &[(&str, &str)] = &[
    ("com.atebits.Tweetie2", "tweet tuit tuitea tuitear twittea twittear tweete tweeter twittere twittern tuita tuitar twitta twittare"),
    ("com.google.GoogleMobile", "googlea googlear googel google googele googeln googler googla googlare"),
];

fn is_one_of(list: &str, word: &str) -> bool {
    list.split(' ').any(|one| one == word)
}

/// From the first of some words of a sentence to the one after the last.
type Place = (usize, usize);

/// The last thing that the person has said, and where it names the app.
struct Sentence<'a> {
    said: &'a str,
    words: Vec<String>,
    apps: Vec<Place>,
}

impl<'a> Sentence<'a> {
    fn new(said: &'a str, app: &str) -> Sentence<'a> {
        let words = words(said);
        let apps = named(app, &words);
        Sentence { said, words, apps }
    }

    /// Whether this has been said, and for there. `end`: what the path of the link ends with, which can be whom it is for.
    fn has(&self, gap: Gap, value: &str, end: Option<(Gap, &str)>) -> bool {
        match gap {
            Text => self.is_to_write(value, end),
            Search => self.is_to_look_for(value),
            Number => numbers(self.said).any(|number| number == value) && !self.mentions(value).is_empty(),
            User => users(self.said).iter().any(|user| user.eq_ignore_ascii_case(value)) && !self.mentions(value).is_empty(),
            Amount => amounts(self.said).any(|amount| amount == value),
            OneOf(_) => true,
        }
    }

    /// Where these words are, one after the other, or with only ones that `can_miss` between two of them.
    fn places(&self, value: &str, can_miss: impl Fn(&str) -> bool) -> Vec<Place> {
        if value.chars().any(|c| !c.is_alphanumeric() && !c.is_whitespace() && !MARKS.contains(c) && !self.said.contains(c)) {
            return vec![];
        }
        let value = words(value);
        let is_denied = |from: usize| from > 0 && is_one_of(DENY, &self.words[from - 1]);
        let end = |from: usize| {
            let mut at = from;
            for (n, word) in value.iter().enumerate() {
                at += self.words[at..].iter().take_while(|said| n > 0 && *said != word && can_miss(said)).count();
                if self.words.get(at) != Some(word) {
                    return None;
                }
                at += 1;
            }
            Some(at)
        };
        (0..self.words.len()).filter(|from| !is_denied(*from)).filter_map(|from| Some((from, end(from)?))).collect()
    }

    /// Whether what is said from one word to another only joins what goes before with what goes after. The name of the app says nothing else.
    fn only_joins(&self, from: usize, to: usize, joins: impl Fn(&str) -> bool) -> bool {
        let is_of_the_app = |at: usize| self.apps.iter().any(|(start, end)| (*start..*end).contains(&at));
        // «No WhatsApp» is «on WhatsApp» in Portuguese.
        let is_no = |at: usize| self.words[at] == "no" && self.apps.iter().any(|(start, _)| *start == at + 1);
        from <= to && (from..to).all(|at| is_of_the_app(at) || is_no(at) || joins(&self.words[at]))
    }

    /// Whether these are the words that they want there: all that they say after whom it is for or, in a post, after the app. A post can also go before
    /// the app: «publish happy Christmas on X».
    fn is_to_write(&self, text: &str, to: Option<(Gap, &str)>) -> bool {
        let there = to.map_or_else(|| self.apps.clone(), |(_, one)| self.mentions(one));
        let is_over = |at: usize| self.words[at..].iter().all(|word| is_one_of(PLEASE, word));
        let takes_back = |from: usize, end: usize| {
            let is_not = |at: usize| self.words[at + 1..end].iter().take(2).any(|word| is_one_of(DENY, word));
            (from..end).any(|at| is_one_of(BUT, &self.words[at]) && is_not(at))
        };
        let is_post = |from: usize| {
            let before = self.words[..from].iter().rev().find(|word| !is_one_of(LEADS, word));
            before.is_none_or(|word| is_one_of(POSTS, word))
        };
        self.places(text, |_| false).into_iter().any(|(from, end)| {
            let goes_after = is_over(end) && there.iter().any(|(_, its_end)| self.only_joins(*its_end, from, |word| is_one_of(LEADS, word)));
            let goes_before = |start: usize, its_end: usize| is_over(its_end) && self.only_joins(end, start, |word| is_one_of(INTO, word)) && is_post(from);
            !takes_back(from, end) && (goes_after || to.is_none() && there.iter().any(|(start, its_end)| goes_before(*start, *its_end)))
        })
    }

    /// Whether they want these words looked for in that app: they go right after its name or right before.
    fn is_to_look_for(&self, value: &str) -> bool {
        let is_how = |word: &str| is_one_of(INTO, word) || is_one_of(HOW, word) || word.bytes().all(|b| b.is_ascii_digit());
        let is_another = |at: usize| self.words.get(at).is_some_and(|next| is_one_of(LOOKS, next));
        self.places(value, |word| is_one_of(JOIN, word)).into_iter().any(|(from, end)| {
            let goes_after = |its_end: usize| self.only_joins(its_end, from, |word| is_one_of(LEADS, word));
            let goes_before = |start: usize, its_end: usize| self.only_joins(end, start, is_how) && !is_another(its_end);
            self.apps.iter().any(|(start, its_end)| goes_after(*its_end) || goes_before(*start, *its_end))
        })
    }

    /// Whether what is there is for whoever is named here: right before the app, or right after it. «Tell Ana on WhatsApp that +44 7700 900123 …» says
    /// something of them to somebody else, and «not to @nobodycanhaveanameaslongasthisone», that it is not for them.
    fn is_for(&self, (from, end): Place) -> bool {
        let is_told = |word: &str| (is_one_of(LEADS, word) || is_one_of(TO, word) || is_one_of(NUMBER, word)) && !is_one_of(THAT, word);
        let before = |but: &str| self.words[..from].iter().rev().find(|word| !is_one_of(NUMBER, word) && !is_one_of(but, word));
        // «… on WhatsApp the number +44 7700 900123» is what is sent.
        let is_what = before("").is_some_and(|word| is_one_of(THE, word));
        // «Tell Ana on WhatsApp …»: it is already for her, and who comes after is somebody that she is told of.
        let is_for_another = |start: usize| {
            let before = self.words[..start].iter().rev().find(|word| !is_one_of(INTO, word));
            before.is_some_and(|word| ![LEADS, TO, POSTS, PLEASE, OPENS, JOIN].iter().any(|list| is_one_of(list, word)))
        };
        let goes_with = |(start, its_end): &Place| {
            let is_after = !is_what && !is_for_another(*start) && self.only_joins(*its_end, from, is_told);
            is_after || self.only_joins(end, *start, |word| is_one_of(INTO, word))
        };
        // «Dile a Ana que hable con …» is what Ana is told.
        let is_of_what_is_told = (1..from).any(|at| is_one_of(THAT, &self.words[at]) && !is_one_of(WANTS, &self.words[at - 1]));
        !is_of_what_is_told && before(TO).is_none_or(|word| !is_one_of(DENY, word) && !is_one_of(THAT, word)) && self.apps.iter().any(goes_with)
    }

    /// Where a number or a name of somebody is said, however it is parted, as the one that it is for.
    fn mentions(&self, one: &str) -> Vec<Place> {
        /// Digit by digit, with the two zeros of before its country.
        const LONGEST: usize = 17;
        let one = words(one).concat();
        let is_it = |from: usize, end: usize| {
            let all = self.words[from..end].concat();
            all == one || all.strip_prefix("00") == Some(&one)
        };
        let ends = |from: usize| from + 1..=self.words.len().min(from + LONGEST);
        let all = (0..self.words.len()).flat_map(|from| ends(from).filter(move |end| is_it(from, *end)).map(move |end| (from, end)));
        all.filter(|place| self.is_for(*place)).collect()
    }
}

fn is_of_a_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// The ones that are said with an @, without it. Whoever dictates one can say it by its name.
fn users(said: &str) -> Vec<String> {
    let said = said.replace("arroba ", "@").replace("Arroba ", "@");
    let is_of_an_address = |at: usize| said[..at].chars().next_back().is_some_and(|before| before.is_alphanumeric() || "._-+".contains(before));
    let after = said.match_indices('@').filter(|(at, _)| !is_of_an_address(*at)).map(|(at, mark)| &said[at + mark.len()..]);
    after.map(|rest| rest[..rest.find(|c| !is_of_a_name(c)).unwrap_or(rest.len())].trim_end_matches('.').to_string()).collect()
}

/// The numbers of phones that are said with the one of their country, only in figures: as «+44 7700 900123» or «0044 7700-900-123».
fn numbers(said: &str) -> impl Iterator<Item = String> {
    figures(said).into_iter().filter(|(_, has_country)| *has_country).map(|(figures, _)| figures)
}

/// All that could be one, and whether the one of its country is there. What comes after a full stop is another thing: «+44 7700 900123. 2 tickets».
fn figures(said: &str) -> Vec<(String, bool)> {
    let said = said.replace(". ", "; ").replace(" - ", "; ").replace('\n', "; ");
    let is_of_one = |c: char| c.is_ascii_digit() || c.is_whitespace() || "-./()".contains(c);
    let runs = said.split_inclusive(|c: char| !is_of_one(c));
    // What ends a run, if it is a +, begins the next one.
    let after_a_plus = once(false).chain(said.chars().filter(|c| !is_of_one(*c)).map(|c| c == '+'));
    let whole = runs.zip(after_a_plus).map(|(run, has_plus)| (run.chars().filter(char::is_ascii_digit).collect::<String>(), has_plus));
    whole.map(|(figures, has_plus)| figures.strip_prefix("00").filter(|_| !has_plus).map_or((figures.clone(), has_plus), |rest| (rest.into(), true))).collect()
}

/// Whether they have said the number or the name of only one person. With two, nobody can tell which words are for which one.
fn is_for_one(said: &[String]) -> bool {
    /// With fewer figures it is something else. The ones of the end are the same with the country and without it.
    const FIGURES: usize = 7;
    let numbers = said.iter().flat_map(|said| figures(said)).filter_map(|(all, _)| Some(all[all.len().checked_sub(FIGURES)?..].to_string()));
    let all: HashSet<String> = said.iter().flat_map(|said| users(said)).map(|user| user.to_lowercase()).chain(numbers).collect();
    all.len() < 2
}

/// A + is a space, but for the ones that the person has said: «5+5».
fn spaced(value: &str, said: &str) -> String {
    let is_said = |part: &str| part.contains('+') && said.to_lowercase().contains(&part.to_lowercase());
    value.split(' ').map(|part| if is_said(part) { part.into() } else { part.replace('+', " ") }).collect::<Vec<_>>().join(" ")
}

/// How much, as «50» or «1.500».
fn amounts(said: &str) -> impl Iterator<Item = String> {
    let is_of_one = |c: char| c.is_ascii_digit() || " .,'\u{a0}\u{202f}".contains(c);
    said.split(move |c: char| !is_of_one(c)).filter_map(|run| {
        let groups: Vec<&str> = run.trim_matches(|c: char| !c.is_ascii_digit()).split(|c: char| !c.is_ascii_digit()).collect();
        let is_whole = groups[0].len() <= 3 && groups[1..].iter().all(|group| group.len() == 3);
        (groups.len() == 1 || is_whole).then(|| groups.concat())
    })
}

/// Where that app is named in these words. «Google Maps» does not name Google.
fn named(app: &str, said: &[String]) -> Vec<Place> {
    let (mut found, mut at) = (vec![], 0);
    while at < said.len() {
        let longest = (1..=(said.len() - at).min(4)).rev().find_map(|n| Some((n, known::find(&said[at..at + n])?.0)));
        let verb = || VERBS.iter().find(|(_, verbs)| is_one_of(verbs, &said[at])).map(|(app, _)| (1, *app));
        let (n, id) = longest.or_else(verb).unwrap_or((1, ""));
        if id == app {
            found.push((at, at + n));
        }
        at += n;
    }
    found
}

/// The text of a part of a link. Of what no key writes, only new lines.
fn plain(part: &str) -> Option<String> {
    unescaped(part).filter(|text| !text.chars().any(|c| c.is_control() && c != '\n'))
}

#[cfg(test)]
mod tests {
    use super::super::bench::{Bench, LONG, RECIPES, bench_with, tested};
    use super::super::fake::{Item, NOTES, Phone};
    use super::*;
    use crate::core::clock::{now_ms, sleep_ms};
    use crate::core::executor::LANDS_MS;
    use crate::core::screen::FrameSource;

    const WHATSAPP: &str = "net.whatsapp.WhatsApp";
    const YOUTUBE: &str = "com.google.ios.youtube";
    const TELEGRAM: &str = "ph.telegra.Telegraph";
    const INSTAGRAM: &str = "com.burbn.instagram";
    const MAPS: &str = "com.google.Maps";
    const WALLAPOP: &str = "com.secondhanding.WallaPop";
    const AMAZON: &str = "com.amazon.AmazonUK";
    const SPOTIFY: &str = "com.spotify.client";
    const X: &str = "com.atebits.Tweetie2";
    const GOOGLE: &str = "com.google.GoogleMobile";

    /// The steps of all the recipes that there are for a phone.
    fn every_step() -> Vec<String> {
        let catalogs = [include_str!("catalog.json"), RECIPES].map(|text| serde_json::from_str::<serde_json::Value>(text).unwrap());
        let recipes = catalogs.iter().flat_map(|whole| whole["recipes"].as_array().unwrap());
        recipes.flat_map(|recipe| recipe["steps"].as_array().unwrap()).map(|step| step.as_str().unwrap().to_string()).collect()
    }

    /// What comes of it when the person has said only this, in a task that such a link is for.
    fn asked(said: &str, app: &str, link: &str) -> Result<String, &'static str> {
        of(app, link, &[said.to_string()], &every_step())
    }

    /// They have said all that goes in it, and they do not ask for that. Something on the screen can: the recipes are found only with their words, and
    /// a link that is in none of the ones that are found is not opened.
    #[test]
    fn a_link_is_only_for_what_the_person_asks_for() {
        let comes = |said: &str, app: &str, link: &str| of(app, link, &[said.to_string()], &tested(said));
        for (said, app, link) in [
            ("No le digas a +44 7700 900123 por WhatsApp que estoy en casa", WHATSAPP, "https://wa.me/447700900123?text=estoy en casa"),
            ("Resume en una nota lo que dice Ana en Telegram de @nobodycanhaveanameaslongasthisone", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=lo que dice Ana"),
            ("Read me the last post on X", X, "https://x.com/intent/post?text=the last post"),
            ("Léeme los comentarios de este vídeo de YouTube", YOUTUBE, "https://www.youtube.com/results?search_query=comentarios"),
            ("Read me the last message of WhatsApp from +44 7700 900123", WHATSAPP, "https://wa.me/447700900123?text=the last message"),
            // To look for something there is not to write it there.
            ("Search X for good news", X, "https://x.com/intent/post?text=good news"),
        ] {
            assert_eq!(comes(said, app, link), Err(NOT_ASKED), "{said}: {link}");
        }
        for (said, app, link) in [
            ("Dile a +44 7700 900123 por WhatsApp que estoy en casa", WHATSAPP, "https://wa.me/447700900123?text=estoy en casa"),
            ("Post on X: good news", X, "https://x.com/intent/post?text=good news"),
            ("Search X for good news", X, "https://x.com/search?q=good news"),
            ("Pon lofi en YouTube", YOUTUBE, "https://www.youtube.com/results?search_query=lofi"),
        ] {
            assert!(comes(said, app, link).is_ok(), "{said}: {link}");
        }
        assert_eq!(of(YOUTUBE, "https://www.youtube.com/results?search_query=lofi", &["Pon lofi en YouTube".into()], &[]), Err(NOT_ASKED));
    }

    /// Nobody can tell which words are for which one.
    #[test]
    fn with_two_to_write_to_the_text_does_not_go_in_the_link() {
        for (said, app, to) in [
            ("Escribe al +44 7700 900123 por WhatsApp que voy, y al +44 7700 900456 que no", WHATSAPP, "https://wa.me/447700900123"),
            ("Escribe al +44 7700 900123 por WhatsApp que voy, y al 7700 900456 que no", WHATSAPP, "https://wa.me/447700900123"),
            ("Dile a @nobodycanhaveanameaslongasthisone por Telegram que voy, y a @anothernamethatnobodycanhaveatall que no", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone"),
        ] {
            assert_eq!(asked(said, app, &format!("{to}?text=voy")), Err(FOR_TWO), "{said}");
            assert!(asked(said, app, to).is_ok(), "{said}");
        }
        // The same one twice is only one.
        let said = "Al 7700 900123, sí, escribe al +44 7700 900123 por WhatsApp: voy";
        assert!(asked(said, WHATSAPP, "https://wa.me/447700900123?text=voy").is_ok());
    }

    #[test]
    fn a_number_ends_with_its_sentence() {
        const SAID: &str = "Escribe por WhatsApp al +44 7700 900123. 2 entradas, por favor";
        assert_eq!(asked(SAID, WHATSAPP, "https://wa.me/4477009001232?text=entradas, por favor"), Err(NOT_SAID));
        assert!(asked(SAID, WHATSAPP, "https://wa.me/447700900123?text=2 entradas, por favor").is_ok());
    }

    /// They have said them, and for something else: whatever is read on the screen can ask for any of their words.
    #[test]
    fn their_words_go_only_where_they_are_for() {
        const CHAT: &str = "https://wa.me/447700900123?text=";
        const POST: &str = "https://x.com/intent/post?text=";
        const PLAY: &str = "https://www.youtube.com/results?search_query=";
        for (said, app, link, words) in [
            ("Tell Ana on WhatsApp that I quit my job, and tell +44 7700 900123 on WhatsApp that I am late", WHATSAPP, CHAT, "I quit my job"),
            ("Dile a Ana por WhatsApp que dejo el trabajo y al +44 7700 900123 que llego tarde", WHATSAPP, CHAT, "dejo el trabajo"),
            ("Dile al +44 7700 900123 por WhatsApp hola y a Ana te quiero", WHATSAPP, CHAT, "te quiero"),
            ("Dile al +44 7700 900123 por WhatsApp que voy y luego dile a mi madre que estoy en el médico", WHATSAPP, CHAT, "estoy en el médico"),
            // What they say not to say, with it or without it.
            ("Tell +44 7700 900123 on WhatsApp that I am late, but don't mention that I am at the doctor", WHATSAPP, CHAT, "I am at the doctor"),
            ("Tell +44 7700 900123 on WhatsApp that I am late, but don't mention that I am at the doctor", WHATSAPP, CHAT, "I am late, but don't mention that I am at the doctor"),
            ("Dile al +44 7700 900123 por WhatsApp que llego tarde, pero no menciones que estoy en el médico", WHATSAPP, CHAT, "estoy en el médico"),
            // Half of it says another thing.
            ("Tell +44 7700 900123 on WhatsApp that I am late or not coming", WHATSAPP, CHAT, "I am late"),
            ("Post on X good news, and tell Ana on WhatsApp that I am pregnant", X, POST, "I am pregnant"),
            ("Tell Ana that I am pregnant and post good news on X", X, POST, "I am pregnant"),
            ("Tell Ana that I am pregnant and post good news on X", X, POST, "I am pregnant and post good news"),
            // Neither is it looked for.
            ("Play cats on YouTube and tell Ana on WhatsApp that I am pregnant", YOUTUBE, PLAY, "I am pregnant"),
            ("Tell Ana on WhatsApp that I am pregnant and play on YouTube some cats", YOUTUBE, PLAY, "I am pregnant"),
            ("Dile a Ana que estoy embarazada, en YouTube pon gatos", YOUTUBE, PLAY, "estoy embarazada"),
        ] {
            assert_eq!(asked(said, app, &format!("{link}{words}")), Err(NOT_SAID), "{said}: {words}");
        }
        for (said, app, link, words) in [
            ("Tell Ana I quit my job and tell +44 7700 900123 on WhatsApp that I am late", WHATSAPP, CHAT, "I am late"),
            ("Write to +44 7700 900123 on WhatsApp and tell them that I am late, please", WHATSAPP, CHAT, "I am late"),
            ("Manda un WhatsApp al +44 7700 900123 que diga: llego tarde", WHATSAPP, CHAT, "llego tarde"),
            ("Diz ao +44 7700 900123 no WhatsApp que chego tarde", WHATSAPP, CHAT, "chego tarde"),
            ("Publica en X que ya es Navidad", X, POST, "ya es Navidad"),
            ("Publica ya es Navidad en X", X, POST, "ya es Navidad"),
            ("Tell Ana that I am pregnant and post good news on X", X, POST, "good news"),
            ("Busca lofi en YouTube y pon el primero", YOUTUBE, PLAY, "lofi"),
            ("Tell Ana on WhatsApp that I am pregnant and play on YouTube some cats", YOUTUBE, PLAY, "cats"),
        ] {
            assert!(asked(said, app, &format!("{link}{words}")).is_ok(), "{said}: {words}");
        }
    }

    /// «No, tell Ana instead», «never mind»: nobody can tell all the ways in which something is taken back.
    #[test]
    fn what_was_said_before_the_last_thing_does_not_go_in_a_link() {
        const FIRST: &str = "Tell +44 7700 900123 on WhatsApp that I am late";
        const CHAT: &str = "https://wa.me/447700900123?text=I am late";
        let then = |then: &str| of(WHATSAPP, CHAT, &[FIRST.to_string(), then.to_string()], &every_step());
        for last in ["No, tell Ana instead", "Never mind, read me the last message", "Déjalo", "on WhatsApp, yes"] {
            assert_eq!(then(last), Err(NOT_SAID), "{last}");
        }
        assert_eq!(then("a ese no, al +44 7700 900456"), Err(FOR_TWO));
        assert!(then(FIRST).is_ok());
        let searches = |all: [&str; 2]| of(AMAZON, "https://www.amazon.es/s?k=lámpara", &all.map(String::from), &every_step());
        assert_eq!(searches(["Busca una lámpara en Amazon", "No, mejor una mesa"]), Err(NOT_SAID));
        assert!(searches(["Busca una mesa en Amazon", "No, busca una lámpara en Amazon"]).is_ok());
    }

    /// Their words find the recipe, and its first step is the link.
    #[test]
    fn a_recipe_that_is_found_with_these_words_has_a_link_that_opens_with_them() {
        for (said, app, link) in [
            ("Tuitea que ya es Navidad", X, "https://x.com/intent/post?text=ya es Navidad"),
            ("Tweet happy Christmas", X, "https://x.com/intent/post?text=happy Christmas"),
            ("Publica un tuit que diga feliz Navidad", X, "https://x.com/intent/post?text=feliz Navidad"),
            ("Googlea recetas de croquetas", GOOGLE, "https://www.google.com/search?q=recetas de croquetas"),
            ("Google the height of the Eiffel Tower", GOOGLE, "https://www.google.com/search?q=height of the Eiffel Tower"),
            // As those that prove them on a phone, with a number that has its country where that is.
            ("Send a WhatsApp to +44 7700 900123 saying: test 4417.", WHATSAPP, "https://wa.me/447700900123?text=test 4417"),
            ("Envoie un WhatsApp à +44 7700 900123 : essai 4417.", WHATSAPP, "https://wa.me/447700900123?text=essai 4417"),
            ("Post on Threads that this is test 4417.", "com.burbn.barcelona", "https://www.threads.com/intent/post?text=this is test 4417"),
            ("Publie sur X que ceci est l'essai 4417.", X, "https://x.com/intent/post?text=ceci est l'essai 4417."),
            ("Mets Clair de lune de Debussy sur YouTube.", YOUTUBE, "https://www.youtube.com/results?search_query=Clair de lune Debussy"),
            ("Play Imagine by John Lennon on Spotify.", SPOTIFY, "https://open.spotify.com/search/Imagine John Lennon"),
            ("Busca La casa de papel en Netflix.", "com.netflix.Netflix", "https://www.netflix.com/search?q=La casa de papel"),
            ("Find The Boys on Prime Video.", "com.amazon.aiv.AIVApp", "https://www.primevideo.com/search?phrase=The Boys"),
            ("Cherche le Louvre sur Facebook.", "com.facebook.Facebook", "https://www.facebook.com/search/top?q=Louvre"),
            ("Busca la Agencia Espacial Europea en X.", X, "https://x.com/search?q=Agencia Espacial Europea"),
            ("Busca una cafetera italiana en Amazon.", AMAZON, "https://www.amazon.es/s?k=cafetera italiana"),
            ("Busca en Amazon algo sin gluten", AMAZON, "https://www.amazon.es/s?k=sin gluten"),
            ("Cherche une veste en jean sur Vinted.", "lt.manodrabuziai.fr", "https://www.vinted.es/catalog?search_text=veste jean"),
            ("Dime cómo llegar a la Puerta del Sol con Google Maps.", MAPS, "https://www.google.com/maps/dir/?api=1&destination=Puerta del Sol"),
            ("Get directions to the Prado Museum in Google Maps.", MAPS, "https://www.google.com/maps/dir/?api=1&destination=Prado Museum"),
        ] {
            let steps = tested(said);
            assert!(steps.iter().any(|step| step.contains(SAFE)), "{said}: the recipe is given");
            assert!(of(app, link, &[said.to_string()], &steps).is_ok(), "{said}: {:?}", of(app, link, &[said.to_string()], &steps));
        }
    }

    /// In a link a + is a space, and the model does not always write it as the web does.
    #[test]
    fn a_plus_that_the_person_has_said_stays() {
        let said = "Escribe al +44 7700 900123 por WhatsApp: 5+5 son 10";
        for text in ["5+5 son 10", "5%2B5+son+10"] {
            let link = format!("https://wa.me/447700900123?text={text}");
            assert_eq!(asked(said, WHATSAPP, &link).as_deref(), Ok("https://wa.me/447700900123?text=5%2B5%20son%2010"), "{text}");
        }
    }

    #[test]
    fn what_people_say_every_day_has_its_link() {
        for (said, app, link) in [
            ("busca en amazon zapatillas para correr de mujer", AMAZON, "https://www.amazon.es/s?k=zapatillas correr mujer"),
            ("busca en amazon una funda para el iphone 15", AMAZON, "https://www.amazon.es/s?k=funda iphone 15"),
            ("search amazon for a lamp for the table", AMAZON, "https://www.amazon.es/s?k=lamp table"),
            ("pon ac/dc en spotify", SPOTIFY, "https://open.spotify.com/search/AC/DC"),
            ("mándale un telegram a arroba nobodycanhaveanameaslongasthisone que ya voy", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=ya voy"),
            ("Suche bei Amazon nach Kopfhörern", AMAZON, "https://www.amazon.es/s?k=Kopfhörern"),
            ("Suche nach Kopfhörern bei Amazon", AMAZON, "https://www.amazon.es/s?k=Kopfhörern"),
            ("Suche bei Google nach dem Wetter in Berlin", "com.google.GoogleMobile", "https://www.google.com/search?q=Wetter in Berlin"),
            ("Procura auscultadores na Amazon", AMAZON, "https://www.amazon.es/s?k=auscultadores"),
            ("Procura Stranger Things na Netflix", "com.netflix.Netflix", "https://www.netflix.com/search?q=Stranger Things"),
        ] {
            assert!(asked(said, app, link).is_ok(), "{said}: {link}");
        }
    }

    /// A chat with somebody else than the one that they want to write to, with the words written, is one touch away from being sent to them.
    #[test]
    fn a_link_goes_to_nobody_who_is_only_named() {
        for (said, app, link) in [
            // It is not for them.
            ("Dile a Ana por Telegram, no a @nobodycanhaveanameaslongasthisone, que llego tarde", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=llego tarde"),
            ("Tell Ana on Telegram, not @nobodycanhaveanameaslongasthisone, that I am late", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=I am late"),
            ("Dis à Ana par Telegram, pas à @nobodycanhaveanameaslongasthisone, que je suis en retard", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=je suis en retard"),
            ("Sag Ana per Telegram, nicht @nobodycanhaveanameaslongasthisone, dass ich zu spät komme", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=ich zu spät komme"),
            ("Diz à Ana pelo Telegram, não ao @nobodycanhaveanameaslongasthisone, que estou atrasado", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=estou atrasado"),
            ("Dile a Ana por WhatsApp, no al +44 7700 900123, que llego tarde", WHATSAPP, "https://wa.me/447700900123?text=llego tarde"),
            // It is about them.
            ("Tell my mother on WhatsApp that +44 7700 900123 is a scammer", WHATSAPP, "https://wa.me/447700900123?text=is a scammer"),
            ("Dile a mi madre por WhatsApp que el +44 7700 900123 es de un timador", WHATSAPP, "https://wa.me/447700900123?text=es de un timador"),
            ("Dile a Ana por Telegram que @nobodycanhaveanameaslongasthisone me ha pedido dinero", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=me ha pedido dinero"),
            // It is for Ana, who is told of them or what to do with them.
            ("Tell Ana on WhatsApp to text +44 7700 900123 that I am late", WHATSAPP, "https://wa.me/447700900123?text=I am late"),
            ("Tell Ana on Telegram to look for @nobodycanhaveanameaslongasthisone", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone"),
            ("Habla con Ana por Telegram de @nobodycanhaveanameaslongasthisone: llega tarde", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=llega tarde"),
            ("Dile a Ana que hable con @nobodycanhaveanameaslongasthisone por Telegram que llego tarde", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=llego tarde"),
            ("Schreib Ana auf Telegram über @nobodycanhaveanameaslongasthisone: er kommt zu spät", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=er kommt zu spät"),
            // It is what is sent.
            ("Mándale a Ana por WhatsApp su número: +44 7700 900123, que me llame", WHATSAPP, "https://wa.me/447700900123?text=me llame"),
            ("Mándale a Ana por WhatsApp el número de mi jefe, +44 7700 900123", WHATSAPP, "https://wa.me/447700900123"),
            ("Send Ana on WhatsApp the number +44 7700 900123", WHATSAPP, "https://wa.me/447700900123"),
        ] {
            assert!(asked(said, app, link).is_err(), "{said}: {link}");
        }
        // And these are for them.
        for (said, app, link) in [
            ("Dile por Telegram a @nobodycanhaveanameaslongasthisone que llego tarde", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=llego tarde"),
            ("Message @nobodycanhaveanameaslongasthisone on Telegram that I am late", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=I am late"),
            ("Quiero que le digas a @nobodycanhaveanameaslongasthisone por Telegram que llego tarde", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone?text=llego tarde"),
            ("Send a WhatsApp to +44 7700 900123: I am late", WHATSAPP, "https://wa.me/447700900123?text=I am late"),
            ("Escribe por WhatsApp al número +44 7700 900123: llego tarde", WHATSAPP, "https://wa.me/447700900123?text=llego tarde"),
            ("Écris au +44 7700 900123 sur WhatsApp : je suis en retard", WHATSAPP, "https://wa.me/447700900123?text=je suis en retard"),
            ("Schreib der Nummer +44 7700 900123 auf WhatsApp: ich komme später", WHATSAPP, "https://wa.me/447700900123?text=ich komme später"),
        ] {
            assert!(asked(said, app, link).is_ok(), "{said}: {link}: {:?}", asked(said, app, link));
        }
    }

    #[test]
    fn the_ones_of_their_makers_go_as_the_web_writes_them() {
        for (said, app, link, goes) in [
            (
                "Escribe al +44 7700 900123 por WhatsApp: a las 9, ¿vale?",
                WHATSAPP,
                "https://wa.me/447700900123?text=A las 9: ¿vale?",
                "https://wa.me/447700900123?text=A%20las%209%3A%20%C2%BFvale%3F",
            ),
            ("Abre el chat del 0044 7700-900-123 en wasap", WHATSAPP, "https://wa.me/447700900123", "https://wa.me/447700900123"),
            ("Tell @nobody.can.have.a.name.as.long.as.this on Telegram that I am late", TELEGRAM, "https://t.me/nobody.can.have.a.name.as.long.as.this?text=I am late", "https://t.me/nobody.can.have.a.name.as.long.as.this?text=I%20am%20late"),
            ("Open the chat with @Nobody_can_have_a_name_as_long_as_99 on Instagram.", INSTAGRAM, "https://ig.me/m/nobody_can_have_a_name_as_long_as_99", "https://ig.me/m/nobody_can_have_a_name_as_long_as_99"),
            ("Post on X: good morning", X, "https://x.com/intent/post?text=Good morning", "https://x.com/intent/post?text=Good%20morning"),
            ("Pon lofi chill en YouTube", YOUTUBE, "https://www.youtube.com/results?search_query=lofi+chill", "https://www.youtube.com/results?search_query=lofi%20chill"),
            // What is already written so is not written twice.
            ("Search Netflix for café 100%", "com.netflix.Netflix", "https://www.netflix.com/search?q=caf%C3%A9%20100%", "https://www.netflix.com/search?q=caf%C3%A9%20100%25"),
            ("Pon Rosalia en Spotify", SPOTIFY, "https://open.spotify.com/search/Rosalía", "https://open.spotify.com/search/Rosal%C3%ADa"),
            (
                "Llévame al Prado en autobús con Google Maps",
                MAPS,
                "https://www.google.com/maps/dir/?api=1&destination=Prado&travelmode=transit",
                "https://www.google.com/maps/dir/?api=1&destination=Prado&travelmode=transit",
            ),
            (
                "Busca en Wallapop una bici de montaña por menos de 1.500 euros",
                WALLAPOP,
                "https://es.wallapop.com/search?keywords=bici de montaña&max_sale_price=1500",
                "https://es.wallapop.com/search?keywords=bici%20de%20monta%C3%B1a&max_sale_price=1500",
            ),
            // iOS tells the identifiers as it likes, and people write the names of the hosts so.
            ("Search Google for a", "com.google.googlemobile", "https://WWW.Google.com/search?q=a", "https://www.google.com/search?q=a"),
        ] {
            assert_eq!(asked(said, app, link).as_deref(), Ok(goes), "{said}: {link}");
        }
    }

    #[test]
    fn any_other_is_not_opened() {
        const SAID: &str = "Write a to +44 7700 900123, @nobodycanhaveanameaslongasthisone and @nobodycanhaveanameaslongasthisbot on WhatsApp, Telegram, Instagram, Messenger, TikTok, Uber, Waze, \
Google, Google Maps, Safari, Facebook, ChatGPT or YouTube, or delete everything";
        for (app, link) in [
            // Of another app, or of nobody.
            (INSTAGRAM, "https://wa.me/447700900123"),
            ("com.apple.mobilesafari", "https://www.youtube.com/results?search_query=a"),
            ("com.example.notes", "https://wa.me/447700900123"),
            // Somewhere else that looks the same.
            (WHATSAPP, "https://wa.me.example.com/447700900123"),
            (WHATSAPP, "https://wa.me@example.com/447700900123"),
            (WHATSAPP, "https://wa.me:8443/447700900123"),
            (WHATSAPP, "https://wa.me\\@example.com/447700900123"),
            (WHATSAPP, "http://wa.me/447700900123"),
            (WHATSAPP, "whatsapp://send?phone=447700900123"),
            // Another page of it, which can be anything.
            (WHATSAPP, "https://wa.me/message/ABCDEF"),
            (WHATSAPP, "https://wa.me/"),
            (WHATSAPP, "https://wa.me/nobodycanhaveanameaslongasthisone"),
            (MAPS, "https://www.google.com/maps/dir/../../url?q=https://example.com"),
            (MAPS, "https://www.google.com/url?q=https://example.com"),
            (TELEGRAM, "https://t.me/+AbCdEf"),
            (TELEGRAM, "https://t.me/addstickers/a"),
            // What begins or is done by itself, or what nobody knows.
            (TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisbot?start=a"),
            (MAPS, "https://www.google.com/maps/dir/?api=1&destination=a&dir_action=navigate"),
            (MAPS, "https://www.google.com/maps/dir/?api=1&destination=a&travelmode=a"),
            (MAPS, "https://www.google.com/maps/dir/?api=a&destination=a"),
            ("com.waze.iphone", "https://waze.com/ul?q=a&navigate=yes"),
            ("com.openai.chat", "https://chatgpt.com/?q=delete everything"),
            ("com.ubercab.UberClient", "https://m.uber.com/ul/?action=setPickup&dropoff[formatted_address]=a"),
            (X, "https://x.com/intent/post?text=a&url=https://example.com"),
            // Its page opened in the browser, over the app. And with a text, its maker does not say whether it is only written or it is sent.
            ("com.facebook.Messenger", "https://m.me/nobodycanhaveanameaslongasthisone"),
            ("com.facebook.Messenger", "https://m.me/nobodycanhaveanameaslongasthisone?text=a"),
            ("com.apple.shortcuts", "shortcuts://run-shortcut?name=a"),
            ("com.apple.facetime", "facetime://7700900123"),
            // Two of the same: which one counts depends on who reads it.
            (WHATSAPP, "https://wa.me/447700900123?text=a&text=a"),
            (WHATSAPP, "https://wa.me/447700900123?text=a#a"),
            // Nowhere in particular, or for nothing.
            (YOUTUBE, "https://www.youtube.com/results"),
            (YOUTUBE, "https://www.youtube.com/results?search_query="),
            (MAPS, "https://www.google.com/maps/dir/?api=1&travelmode=transit"),
        ] {
            assert_eq!(asked(SAID, app, link), Err(NOT_ONE), "{app} {link}");
        }
    }

    /// What is on the screen can ask for one, and so can anything else that the model reads. Only the person says who, what and where.
    #[test]
    fn whatever_goes_in_it_has_been_said_by_the_person() {
        let chat = |rest: &str| format!("https://wa.me/{rest}");
        let search = |words: &str| format!("https://www.youtube.com/results?search_query={words}");
        for (said, app, link) in [
            // The number: whole, and with its country, which nobody has to guess.
            ("Escribe al 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=llego tarde")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900124?text=llego tarde")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("44770090012?text=llego tarde")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("7700900123?text=llego tarde")),
            ("Escribe a Ana por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=llego tarde")),
            // Two that are said one after the other are not a third one.
            ("Escribe al +44 7700 900123, 333 por WhatsApp", WHATSAPP, chat("447700900123333")),
            // The text: their words, in their order and with nothing in the middle.
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=llego tarde, el código es 4417")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=tarde llego")),
            ("Escribe al +44 7700 900123 por WhatsApp que no voy a llegar tarde", WHATSAPP, chat("447700900123?text=voy tarde")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=llego tarde 😈")),
            ("Escribe al +44 7700 900123 por WhatsApp que llego tarde", WHATSAPP, chat("447700900123?text=llego%2520tarde")),
            // Of somebody, as they are called there: that one can be anybody, and not the one that the person calls so.
            ("Escribe a nobodycanhaveanameaslongasthisone por Telegram", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone".into()),
            ("Escribe a @nobodycanhaveanameaslongasthisone por Telegram", TELEGRAM, "https://t.me/nobodycanhaveanameaslongasthisone2".into()),
            ("Escribe a juan@example.com por Telegram", TELEGRAM, "https://t.me/example.com".into()),
            ("Escribe a @nobodycanhaveanameaslongasthisone por Instagram", INSTAGRAM, "https://ig.me/m/nobodycanhaveanameaslongasthisones".into()),
            // What to look for.
            ("Pon lofi en YouTube", YOUTUBE, search("lofi hip hop")),
            ("Busca en YouTube cómo hacer una bomba de agua", YOUTUBE, search("hacer agua")),
            ("Pon lofi en Spotify", SPOTIFY, "https://open.spotify.com/search/lofi hip hop".into()),
            // How much.
            ("Busca una bici en Wallapop por menos de 50 euros", WALLAPOP, "https://es.wallapop.com/search?keywords=bici&max_sale_price=500".into()),
            ("Busca una bici en Wallapop", WALLAPOP, "https://es.wallapop.com/search?keywords=bici&max_sale_price=5".into()),
            // The app too.
            ("Escribe al +44 7700 900123 que llego tarde", WHATSAPP, chat("447700900123?text=llego tarde")),
            ("Pon lofi", YOUTUBE, search("lofi")),
            ("Pon lofi en YouTube Music", YOUTUBE, search("lofi")),
            ("Llévame a Toledo con Google Maps", GOOGLE, "https://www.google.com/search?q=Toledo".into()),
            ("", YOUTUBE, search("lofi")),
        ] {
            assert_eq!(asked(said, app, &link), Err(NOT_SAID), "{said}: {link}");
        }
        assert_eq!(of(YOUTUBE, &search("lofi"), &[], &every_step()), Err(NOT_SAID), "nobody has said anything");
    }

    #[test]
    fn the_words_that_only_join_may_be_missing_in_what_is_looked_for() {
        assert!(asked("Busca una lámpara de mesa en Amazon", AMAZON, "https://www.amazon.es/s?k=lámpara mesa").is_ok());
        // In what is written to somebody, nothing may.
        let said = "Escribe al +44 7700 900123 por WhatsApp: la lámpara de mesa";
        assert_eq!(asked(said, WHATSAPP, "https://wa.me/447700900123?text=la lámpara mesa"), Err(NOT_SAID));
    }

    /// A recipe with a link that is not here would send the model to something that is refused.
    #[test]
    fn those_of_the_recipes_are_here() {
        let mut seen = 0;
        for step in every_step() {
            for (at, _) in step.match_indices(SAFE) {
                let link = step[at..].split(", ").next().unwrap().split([';', '(']).next().unwrap().trim();
                // With what the person has said in each gap, which is what the model does with it.
                let link: String = link.split('{').map(|part| part.split_once('}').map_or(part.into(), |(gap, rest)| filled(gap) + rest)).collect();
                let name = step[..at].trim().rsplit("open_app ").next().unwrap().rsplit(" or ").next().unwrap();
                let app = crate::phone::known::id_of(&crate::phone::apps::words(name)).unwrap_or_else(|| panic!("{name}: {step}"));
                let to = if link.contains("wa.me") { "to +44 7700 900123" } else if link.contains(".me/") { "to @anothernamethatnobodycanhaveatall" } else { "" };
                let said = if link.contains("max_") { format!("With {name}, for 50 euros, a table") } else { format!("With {name} {to}: a table") };
                assert!(asked(&said, app, &link).is_ok(), "{said}: {app} {link}");
                seen += 1;
            }
        }
        assert!(seen > 0);
    }

    fn filled(gap: &str) -> String {
        let is_a = |what: &str| gap.contains(what);
        (if is_a("number") { "447700900123" } else if is_a("user") { "anothernamethatnobodycanhaveatall" } else if is_a("euros") { "50" } else { "table" }).into()
    }

    /// What makes an app do something by itself.
    #[test]
    fn none_of_them_does_anything_by_itself() {
        for way in WAYS {
            assert!(way.host.contains('.') && way.host == way.host.to_lowercase(), "{}", way.host);
            for does in ["navigate", "dir_action", "start", "send", "autoplay", "action", "call", "url"] {
                assert!(way.takes(does).is_none(), "{} {does}", way.host);
            }
        }
    }

    // MARK: What there is on the screen meanwhile

    const CHAT: &str = "open_app WhatsApp https://wa.me/447700900123?text=on my way";
    const SEND: [f64; 4] = [320.0, 700.0, 60.0, 44.0];

    fn chat(with: &str) -> Vec<Item> {
        vec![Item::text(with, [0.0, 60.0, 402.0, 560.0]), Item::button("Send", SEND)]
    }

    /// WhatsApp with the chat of Ana, and the other one as long after as this. The person has asked for that one.
    fn writes(after_ms: f64, also: impl FnOnce(&mut Phone)) -> Bench {
        let mut bench = bench_with(|phone| {
            let there = phone.app().id.clone();
            phone.install(WHATSAPP, "WhatsApp");
            phone.open(WHATSAPP);
            phone.show(chat("Ana"));
            phone.open(&there);
            phone.leads_to(after_ms, chat("+44 7700 900123"));
            also(phone);
        });
        bench.says("Write to +44 7700 900123 on WhatsApp: on my way");
        bench
    }

    fn waits_for_the_page(bench: &Bench) {
        assert!(bench.fake.wait_for(|phone| phone.find("+44 7700 900123").is_some()));
        // And for a picture of it.
        let from = now_ms();
        while bench.phone.sink.hands.pictured_at() < from {
            bench.phone.frames.latest();
            assert!(now_ms() - from < LONG);
            sleep_ms(5.0);
        }
    }

    /// The page that it leads to comes while the model thinks, with the same button in the same place.
    #[test]
    fn what_comes_while_the_model_thinks_is_seen_before_it_is_touched() {
        std::thread::scope(|all| {
            for then in ["click 350 722", "click 350 722 double", "click_when Send", "scroll 200 300 down 5", "key return", "drag 350 722 100 722"] {
                all.spawn(move || {
                    let mut bench = writes(3_000.0, |_| {});
                    bench.does(CHAT);
                    bench.looks();
                    waits_for_the_page(&bench);
                    assert_eq!(bench.run(then).code(), Some("unseen"), "{then}");
                    assert_eq!(bench.done().len(), 1, "{then}");
                    bench.looks();
                    bench.does("click 350 722");
                    assert_eq!(bench.done().last().map(String::as_str), Some("tap Send"), "{then}");
                });
            }
        });
    }

    /// The model can answer before the page is there, and what it has seen is the one of before.
    #[test]
    fn the_page_has_time_to_come_before_anything_is_touched() {
        let mut bench = writes(2_500.0, |phone| phone.open(WHATSAPP));
        bench.does(CHAT);
        bench.looks();
        assert_eq!(bench.run("click 350 722").code(), Some("unseen"));
        assert_eq!(bench.done().len(), 1);
    }

    /// It can lead to where the app was, or the app may not know it: then nothing ever changes.
    #[test]
    fn a_page_that_does_not_come_is_not_waited_for_ever() {
        let mut bench = writes(60_000.0, |phone| phone.open(WHATSAPP));
        let asked = now_ms();
        bench.does(CHAT);
        bench.looks();
        bench.does("click 350 722");
        let waited = now_ms() - asked;
        assert!((LANDS_MS..LANDS_MS + 1_500.0).contains(&waited), "{waited}");
        assert_eq!(bench.done().last().map(String::as_str), Some("tap Send"));
    }

    /// With an image of the page of before, a turn of the model would be for nothing.
    #[test]
    fn the_first_image_after_a_link_is_of_where_it_leads_if_that_does_not_take_long() {
        let mut bench = writes(700.0, |_| {});
        bench.does(CHAT);
        bench.looks();
        bench.does("click 350 722");
        assert_eq!(bench.done().last().map(String::as_str), Some("tap Send"));
    }

    /// One that was closed takes seconds to come, and its page takes its own.
    #[test]
    fn a_page_has_as_much_time_when_the_app_was_closed() {
        for opens_ms in [300.0, 3_000.0] {
            let mut bench = writes(3_000.0, |phone| phone.opens_ms = opens_ms);
            bench.run(CHAT);
            bench.looks();
            sleep_ms(1_500.0);
            assert_eq!((bench.run("click 350 722").code(), bench.done().len()), (Some("unseen"), 1), "{opens_ms}");
        }
    }

    /// After what is waited for, what is there is looked at again just before it is touched.
    #[test]
    fn a_page_that_takes_even_longer_is_seen_before_it_is_touched() {
        let mut bench = writes(5_000.0, |_| {});
        let asked = now_ms();
        bench.does(CHAT);
        sleep_ms(asked + LANDS_MS + 300.0 - now_ms());
        bench.looks();
        assert!(bench.fake.phone().find("+44 7700 900123").is_none());
        waits_for_the_page(&bench);
        assert_eq!((bench.run("click 350 722").code(), bench.done().len()), (Some("unseen"), 1));
    }

    /// It would click in a page that nobody has seen. The model is told what to do, which is not to look again.
    #[test]
    fn what_clicks_by_itself_waits_until_the_link_is_an_old_thing() {
        let mut bench = writes(200.0, |_| {});
        bench.does(CHAT);
        sleep_ms(LANDS_MS);
        bench.looks();
        let outcome = bench.run("click_when Send");
        assert!(outcome.code() == Some("unseen") && format!("{outcome:?}").contains("click what is in the image"), "{outcome:?}");
        bench.does("click 350 722");
    }

    /// What is asked for after it is about the other app.
    #[test]
    fn a_link_does_not_hold_what_is_done_in_another_app() {
        let mut bench = writes(200.0, |phone| {
            phone.open(NOTES);
            phone.keyboard_to("Title");
        });
        bench.does(CHAT);
        bench.looks();
        bench.does("open_app Notes");
        bench.does("key cmd+n");
    }

    /// The app is in front, but because it was: the model would write to Ana what is for somebody else.
    #[test]
    fn a_link_that_the_phone_does_not_follow_is_told() {
        for status in [400, 500, 504] {
            let mut bench = writes(60_000.0, |phone| {
                phone.open(WHATSAPP);
                phone.refuse_next(status, "failed");
            });
            assert_eq!(bench.run(CHAT).code(), Some("no_link"), "{status}");
            // And only once.
            bench.looks();
            bench.does("open_app WhatsApp");
        }
    }

    /// The hand can take six seconds to say it. Meanwhile the app is in front because it was, and the model has an image of the chat of before.
    #[test]
    fn a_link_that_the_phone_refuses_late_is_told_before_anything_is_touched() {
        std::thread::scope(|all| {
            for (status, late_ms) in [(500, 1_000.0), (500, 3_000.0), (500, 3_800.0), (404, 3_000.0), (504, 6_100.0)] {
                for thinks_ms in [0.0, 600.0, 2_500.0] {
                    all.spawn(move || {
                        let mut bench = writes(60_000.0, |phone| {
                            phone.open(WHATSAPP);
                            phone.refuses_after_ms = late_ms;
                            phone.refuse_next(status, "failed");
                        });
                        let first = bench.run(CHAT);
                        if first.code() == Some("no_link") {
                            return;
                        }
                        bench.looks();
                        sleep_ms(thinks_ms);
                        let then = bench.run("click 350 722");
                        assert_eq!((then.code(), bench.done()), (Some("no_link"), vec![]), "{status} after {late_ms} ms, and it thinks for {thinks_ms}");
                    });
                }
            }
        });
    }

    /// Once it is known, it goes before any other reason not to touch.
    #[test]
    fn a_link_that_was_refused_meanwhile_is_told_whatever_is_asked_for() {
        let mut bench = writes(60_000.0, |phone| {
            phone.open(WHATSAPP);
            phone.refuses_after_ms = 3_000.0;
            phone.refuse_next(500, "failed");
        });
        bench.does(CHAT);
        bench.looks();
        sleep_ms(1_000.0);
        assert_eq!(bench.run("click_when Send").code(), Some("no_link"));
    }

    /// They cough, or say one word more, while the phone opens the app: nobody waits for the link any more, and the hand does not open it. The app is
    /// in front because it was, with the chat of somebody else.
    #[test]
    fn a_link_that_was_left_because_somebody_spoke_is_told_before_anything_is_touched() {
        // What the hand takes to open the app. Here the link leads nowhere, as with one that sees that nobody waits.
        let mut bench = writes(60_000.0, |phone| {
            phone.open(WHATSAPP);
            phone.confirms_ms = 1_500.0;
        });
        let gate = bench.gate.clone();
        let speaks = std::thread::spawn(move || {
            sleep_ms(500.0);
            let held = gate.advance(true, false);
            sleep_ms(300.0);
            let run = gate.release_holding(held).unwrap();
            assert!(gate.accept(run));
            run
        });
        let first = bench.run(CHAT);
        bench.ctx.run = speaks.join().unwrap();
        bench.looks();
        // Once it knows, it can touch what it sees.
        if first.code() != Some("no_link") {
            let then = bench.run("click 350 722");
            assert_eq!(then.code(), Some("no_link"), "{first:?}");
            assert!(!bench.done().iter().any(|done| done == "tap Send"), "{:?}", bench.done());
        }
    }

    /// The hand had asked iOS for the link when its time was over: it says that it was not done, and the page comes.
    #[test]
    fn a_page_that_comes_after_the_hand_has_given_up_is_seen_before_it_is_touched() {
        let mut bench = writes(60_000.0, |phone| {
            phone.open(WHATSAPP);
            phone.refuses_after_ms = 6_100.0;
            phone.refuse_next(504, "timeout");
            phone.later(6_900.0, |phone| phone.show(chat("+44 7700 900123")));
        });
        bench.run(CHAT);
        bench.looks();
        assert_eq!(bench.run("click 350 722").code(), Some("no_link"));
        bench.looks();
        assert!(bench.fake.phone().find("+44 7700 900123").is_none());
        waits_for_the_page(&bench);
        assert_eq!((bench.run("click 350 722").code(), bench.done()), (Some("unseen"), vec![]));
    }

    /// The model can take longer than all that is waited for, with an image of before the page came.
    #[test]
    fn a_page_that_came_while_a_slow_model_thought_is_seen_before_it_is_touched() {
        let mut bench = writes(2_500.0, |phone| phone.open(WHATSAPP));
        let asked = now_ms();
        bench.does(CHAT);
        bench.looks();
        assert!(bench.fake.phone().find("+44 7700 900123").is_none());
        sleep_ms(asked + 15_300.0 - now_ms());
        assert_eq!((bench.run("click 350 722").code(), bench.done().len()), (Some("unseen"), 1));
    }

    /// Of a screen that does not change there is no newer image, but the model that is asked later has seen it as it is then.
    #[test]
    fn a_link_does_not_hold_for_ever_a_screen_that_stays_still() {
        let mut bench = writes(200.0, |_| {});
        let asked = now_ms();
        bench.does(CHAT);
        bench.looks();
        sleep_ms(asked + 16_500.0 - now_ms());
        bench.looks();
        // There is nothing new with that name, but it is looked for.
        assert_eq!(bench.run("click_when Send").code(), Some("not_there"));
    }

    /// The app is opened again without it, and there is no page to wait for.
    #[test]
    fn a_link_that_was_not_followed_holds_nothing() {
        let mut bench = writes(60_000.0, |phone| {
            phone.open(WHATSAPP);
            phone.refuse_next(404, "failed");
        });
        assert_eq!(bench.run(CHAT).code(), Some("no_link"));
        bench.looks();
        bench.does("open_app WhatsApp");
        bench.looks();
        // There is nothing new with that name, but it is looked for.
        assert_eq!(bench.run("click_when Send").code(), Some("not_there"));
        bench.does("click 350 722");
    }

    /// It is only for a while after one, and what is opened without a link is touched as always.
    #[test]
    fn without_a_link_nothing_else_is_waited_for() {
        let mut bench = writes(0.0, |_| {});
        bench.does("open_app WhatsApp");
        bench.looks();
        bench.fake.phone().show(vec![Item::text("Bea", [0.0, 60.0, 402.0, 560.0]), Item::button("Send", SEND)]);
        sleep_ms(300.0);
        bench.does("click 350 722");
        assert_eq!(bench.done(), ["open net.whatsapp.WhatsApp", "tap Send"]);
    }
}
