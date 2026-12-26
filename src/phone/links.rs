//! `open_app YouTube https://www.youtube.com/results?search_query=…`: the links that take an app straight to a search, a chat or a route,
//! as its maker says that they are. Only the ones that are here, and they only open something or leave it written: what sends, calls,
//! orders or begins by itself is not one of them. What comes after is seen and clicked as always.
//!
//! The model writes the link, and it also reads what is on the screen. So the app has to be one that the person has named, and whatever
//! goes in the link, something that they have said.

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
pub const NOT_SAID: &str = "that link has something that the user has not said, or is of an app that they have not named";

/// The link as it goes to the phone. `said`: all that the person has said in this task.
pub fn of(app: &str, link: &str, said: &[String]) -> Result<String, &'static str> {
    let (way, end, asked) = parts(app, link).ok_or(NOT_ONE)?;
    let end_has = way.path.1.zip(end.as_deref());
    let mut gaps = asked.iter().map(|(_, gap, value)| (*gap, value.as_str())).chain(end_has);
    if !is_named(way.app, said) || !gaps.all(|(gap, value)| gap.is_said(value, said)) {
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
fn parts(app: &str, link: &str) -> Option<(&'static Way, Option<String>, Asked)> {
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
        (before, Some(gap)) => plain(path.strip_prefix(before)?).filter(|end| !path[before.len()..].contains('/') && gap.takes(end)).map(Some),
    };
    let is_its = |way: &&Way| way.app.eq_ignore_ascii_case(app) && way.host.eq_ignore_ascii_case(host);
    let (way, end) = WAYS.iter().filter(is_its).find_map(|way| Some((way, ends(way)?)))?;
    let mut asked: Asked = vec![];
    for part in asks.split('&').filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=')?;
        let (name, value) = (plain(name)?, plain(&value.replace('+', " "))?);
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

    fn is_said(self, value: &str, said: &[String]) -> bool {
        said.iter().any(|said| match self {
            Text => is_in(value, said, |_| false),
            Search => is_in(value, said, |word| JOIN.split(' ').any(|joins| joins == word)),
            Number => numbers(said).any(|number| number == value),
            User => users(said).any(|user| user.eq_ignore_ascii_case(value)),
            Amount => amounts(said).any(|amount| amount == value),
            OneOf(_) => true,
        })
    }
}

/// Words that say nothing by themselves, in the languages that people speak to it most.
const JOIN: &str = "de del la las el los lo un una unos unas al y e the a an of and by le les du des une d l et der die das den dem ein eine \
einen von vom und il i gli uno di da dei della o os as um uma do dos";
/// After one of these, what comes next is not what they want. The `t` is of «don't».
const DENY: &str = "no not t never without nunca sin ne pas sans nicht kein keine ohne non senza nao sem";
/// What the model can put between the words that it is given, to write them well.
const MARKS: &str = ".,;:!?¡¿'\"()-–—…«»“”‘’";

/// Whether `said` has these words, one after the other, or with only ones that `can_miss` between two of them.
fn is_in(value: &str, said: &str, can_miss: impl Fn(&str) -> bool) -> bool {
    if value.chars().any(|c| !c.is_alphanumeric() && !c.is_whitespace() && !MARKS.contains(c) && !said.contains(c)) {
        return false;
    }
    let (value, said) = (words(value), words(said));
    let goes_from = |at: usize| {
        let mut rest = said[at..].iter();
        value.iter().enumerate().all(|(n, word)| rest.find(|said| *said == word || n == 0 || !can_miss(said)) == Some(word))
    };
    let is_denied = |at: usize| at > 0 && DENY.split(' ').any(|word| word == said[at - 1]);
    (0..said.len()).any(|at| said[at] == value[0] && !is_denied(at) && goes_from(at))
}

fn is_of_a_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// The ones that are said with an @, without it.
fn users(said: &str) -> impl Iterator<Item = &str> {
    let is_of_an_address = |at: usize| said[..at].chars().next_back().is_some_and(|before| before.is_alphanumeric() || "._-+".contains(before));
    said.match_indices('@').filter(move |(at, _)| !is_of_an_address(*at)).map(|(at, mark)| {
        let rest = &said[at + mark.len()..];
        rest[..rest.find(|c| !is_of_a_name(c)).unwrap_or(rest.len())].trim_end_matches('.')
    })
}

/// The numbers of phones that are said with the one of their country, only in figures: as «+44 7700 900123» or «0044 7700-900-123».
fn numbers(said: &str) -> impl Iterator<Item = String> {
    let is_of_one = |c: char| c.is_ascii_digit() || c.is_whitespace() || "-./()".contains(c);
    let runs = said.split_inclusive(move |c: char| !is_of_one(c));
    // What ends a run, if it is a +, begins the next one.
    let after_a_plus = once(false).chain(said.chars().filter(move |c| !is_of_one(*c)).map(|c| c == '+'));
    runs.zip(after_a_plus).filter_map(|(run, has_plus)| {
        let figures: String = run.chars().filter(char::is_ascii_digit).collect();
        if has_plus { Some(figures) } else { figures.strip_prefix("00").map(str::to_string) }
    })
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

/// Whether the person has named that app. «Google Maps» does not name Google.
fn is_named(app: &str, said: &[String]) -> bool {
    said.iter().map(|said| words(said)).any(|said| {
        let mut rest = said.as_slice();
        while !rest.is_empty() {
            let longest = (1..=rest.len().min(4)).rev().find_map(|n| Some((n, known::find(&rest[..n])?.0)));
            if longest.is_some_and(|(_, id)| id == app) {
                return true;
            }
            rest = &rest[longest.map_or(1, |(n, _)| n)..];
        }
        false
    })
}

/// The text of a part of a link. Of what no key writes, only new lines.
fn plain(part: &str) -> Option<String> {
    unescaped(part).filter(|text| !text.chars().any(|c| c.is_control() && c != '\n'))
}

#[cfg(test)]
mod tests {
    use super::super::bench::{Bench, LONG, bench_with};
    use super::super::fake::{Item, Phone};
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

    /// What comes of it when the person has said only this.
    fn asked(said: &str, app: &str, link: &str) -> Result<String, &'static str> {
        of(app, link, &[said.to_string()])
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
        assert_eq!(of(YOUTUBE, &search("lofi"), &[]), Err(NOT_SAID), "nobody has said anything");
    }

    #[test]
    fn it_can_be_said_little_by_little_and_the_words_that_only_join_may_be_missing() {
        let said = ["Busca una lámpara de mesa".to_string(), "en Amazon, que sea barata".to_string()];
        assert!(of(AMAZON, "https://www.amazon.es/s?k=lámpara mesa", &said).is_ok());
        assert_eq!(of(AMAZON, "https://www.amazon.es/s?k=lámpara de mesa que sea barata", &said), Err(NOT_SAID), "from two sentences");
        // In what is written to somebody, nothing may.
        let said = "Escribe al +44 7700 900123 por WhatsApp: la lámpara de mesa";
        assert_eq!(asked(said, WHATSAPP, "https://wa.me/447700900123?text=la lámpara mesa"), Err(NOT_SAID));
    }

    /// A recipe with a link that is not here would send the model to something that is refused.
    #[test]
    fn those_of_the_recipes_are_here() {
        let mut seen = 0;
        for text in [include_str!("catalog.json"), include_str!("../../tools/catalog/phone/pending.json")] {
            let whole: serde_json::Value = serde_json::from_str(text).unwrap();
            for step in whole["recipes"].as_array().unwrap().iter().flat_map(|recipe| recipe["steps"].as_array().unwrap()) {
                let step = step.as_str().unwrap();
                for (at, _) in step.match_indices(SAFE) {
                    let link = step[at..].split(", ").next().unwrap().split([';', '(']).next().unwrap().trim();
                    // With what the person has said in each gap, which is what the model does with it.
                    let link: String = link.split('{').map(|part| part.split_once('}').map_or(part.into(), |(gap, rest)| filled(gap) + rest)).collect();
                    let name = step[..at].trim().rsplit("open_app ").next().unwrap().rsplit(" or ").next().unwrap();
                    let app = crate::phone::known::id_of(&crate::phone::apps::words(name)).unwrap_or_else(|| panic!("{name}: {step}"));
                    let said = format!("With {name}: +44 7700 900123, @anothernamethatnobodycanhaveatall, a table, 50 euros");
                    assert!(asked(&said, app, &link).is_ok(), "{said}: {app} {link}");
                    seen += 1;
                }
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
