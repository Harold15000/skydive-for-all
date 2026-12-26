//! The recipes that come with the app, so that it does the usual tasks well before it has learned anything.
//!
//! - `catalog.json`, in the folder of this file, goes inside the executable and is updated with the app. What happened on
//!   this computer with each of its recipes goes to another `catalog.json`, in the data folder.
//! - They are hints, like the learned ones, and they only take the places that what the user learned leaves.
//! - One is in the catalog only if it was seen to work with the real model, and better than without it:
//!   `tools/catalog/README.md` says how that is tested.

use std::collections::{BTreeMap, HashSet};
use std::hash::{BuildHasher, RandomState};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::asked::{Said, Ways};
use super::{Learned, Recipe, terms};
use crate::core::os::Os;

/// A recipe as the file has it.
#[derive(Deserialize)]
struct Written {
    id: String,
    /// The numbers it had before: whoever forgot one of them forgot this one.
    #[serde(default)]
    replaces: Vec<String>,
    /// `windows`, `mac`, `linux`; empty, all of them.
    #[serde(default)]
    systems: Vec<String>,
    /// It is for many tasks: the keys of a player, the menus of a page.
    #[serde(default)]
    many: bool,
    /// What it does goes out to somebody, and cannot be called back: only for whoever wants it now, and wants the app to do all of it.
    #[serde(default)]
    sends: bool,
    when: String,
    /// The ways to ask for it, by language; `asked.rs` says how they are written.
    #[serde(default)]
    said: BTreeMap<String, Vec<String>>,
    /// What says that it is another task.
    #[serde(default)]
    not: Vec<String>,
    #[serde(default)]
    app: String,
    /// `mod+` is the key of the shortcuts: Cmd on a Mac, Ctrl elsewhere.
    steps: Vec<String>,
    #[serde(default)]
    avoid: Vec<String>,
}

pub struct Entry {
    /// With the id that it has until the app closes. What each number is for is public, and the ids go to the log.
    recipe: Recipe,
    number: String,
    replaces: Vec<String>,
    many: bool,
    said: BTreeMap<String, Vec<String>>,
    /// The words of its «when», and all the ones that are used to ask for it.
    when: HashSet<String>,
    words: HashSet<String>,
    ways: Ways,
    /// Another when its steps change.
    version: String,
}

/// The catalog, as it is on one system.
#[derive(Default)]
pub struct Catalog {
    entries: Vec<Entry>,
}

/// The catalog that goes with this version.
const OF_THE_APP: &str = include_str!("catalog.json");

impl Catalog {
    /// The one of the app. `SKYDIVE_CATALOG` puts another file in its place: that is how new recipes are tested.
    pub fn of_the_app(os: Os) -> Catalog {
        let other = std::env::var_os("SKYDIVE_CATALOG").and_then(|path| std::fs::read_to_string(path).ok());
        Catalog::parse(other.as_deref().unwrap_or(OF_THE_APP), os).unwrap_or_default()
    }

    /// None if it is not a catalog. A recipe that cannot be read is left out.
    pub fn parse(text: &str, os: Os) -> Option<Catalog> {
        let all: Value = serde_json::from_str(text).ok()?;
        let system = match os {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Mac => "mac",
        };
        let ids = RandomState::new();
        let entries = all
            .get("recipes")?
            .as_array()?
            .iter()
            .filter_map(|r| Written::deserialize(r).ok())
            .filter(|r| r.systems.is_empty() || r.systems.iter().any(|s| s == system))
            .map(|r| Entry::new(r, os, &ids))
            .collect();
        Some(Catalog { entries })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.is_called(id))
    }

    /// The recipes that these words ask for. First, the ones that account for more of them and the ones of the app in front.
    pub fn search(&self, words: &str, front: Option<&str>) -> Vec<(f64, &Entry)> {
        let said = Said::new(words);
        let front = terms(front.unwrap_or_default());
        let asked: Vec<(HashSet<usize>, &Entry)> =
            self.entries.iter().map(|e| (e.asked_by(&said), e)).filter(|(words, _)| !words.is_empty()).collect();
        let mut found: Vec<(f64, &Entry)> = asked
            .iter()
            // «Send a file on WhatsApp» leaves out the recipe for «send a WhatsApp».
            .filter(|(mine, _)| !asked.iter().any(|(other, _)| mine.len() < other.len() && mine.is_subset(other)))
            .map(|(mine, e)| {
                let in_front = terms(&e.recipe.app).iter().any(|t| front.contains(t));
                (mine.len() as f64 + if in_front { 0.5 } else { 0.0 }, *e)
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found
    }

    /// Whether these words ask for one that sends something, but by them it may not be for now, or not for the app to do it all.
    pub fn is_held(&self, words: &str) -> bool {
        let said = Said::new(words);
        self.entries.iter().any(|e| e.ways.is_held(&said, e.writes()))
    }
}

/// What goes with a name or with a text, whatever the task.
const NAMING: &str = "named called titled with its name saying telling llamado llamada llame nombre diciendo diga nommé appelé nom disant \
    namens genannt chamado chamada chame nome dizendo chiamato chiamata dicendo";

impl Entry {
    fn new(r: Written, os: Os, ids: &RandomState) -> Entry {
        let version = fingerprint(r.steps.iter().chain(&r.avoid));
        let key = if os == Os::Mac { "cmd+" } else { "ctrl+" };
        let here = |lines: Vec<String>| lines.into_iter().map(|l| l.replace("mod+", key)).collect();
        let when = set(&r.when);
        let ways = || r.said.values().flatten().chain([&r.when]);
        let names = ways().chain(&r.steps).flat_map(|text| text.split(['{', '}']).skip(1).step_by(2));
        let words = ways().flat_map(|way| terms(way)).chain(names.flat_map(terms)).chain(terms(NAMING)).collect();
        let ways = Ways::new(ways(), &r.not, r.sends);
        let recipe = Recipe {
            id: format!("f{:08x}", ids.hash_one(&r.id) as u32),
            when: r.when,
            app: r.app,
            steps: here(r.steps),
            avoid: here(r.avoid),
            origin: "factory".into(),
            sends: r.sends,
            ..Recipe::default()
        };
        Entry { recipe, number: r.id, replaces: r.replaces, many: r.many, said: r.said, when, words, ways, version }
    }

    /// The one it has in the catalog.
    pub fn number(&self) -> &str {
        &self.number
    }

    /// By its id, or by a number that it has or had.
    pub fn is_called(&self, id: &str) -> bool {
        self.recipe.id == id || self.is(id)
    }

    /// Whether it has this number, or had it in an earlier version.
    pub fn is(&self, number: &str) -> bool {
        self.number == number || self.replaces.iter().any(|r| r == number)
    }

    /// Where the words that ask for it are in what was said; none, if it does not.
    fn asked_by(&self, said: &Said) -> HashSet<usize> {
        self.ways.asked(said, self.writes())
    }

    /// Whether what is dictated is part of what it does.
    fn writes(&self) -> bool {
        self.recipe.steps.iter().any(|s| s.contains("{text}"))
    }

    /// Whether they still want it when they go on, also if what they add is another thing to do.
    pub fn is_still_asked_by(&self, words: &str) -> bool {
        self.ways.first_asked(&Said::new(words), self.writes())
    }

    /// Whether a recipe of the user, with this «when» and this «said», is for the same task, or for a case of it.
    pub fn same_task(&self, when: &str, said: &str) -> bool {
        set(when) == self.when || [when, said].iter().any(|text| !self.asked_by(&Said::new(text)).is_empty())
    }

    /// Whether one of the user that was written to correct this one does so. For one case of it, «a hotel in Bilbao» or «in
    /// {city} with a pool», it is a recipe of its own.
    pub fn is_corrected_by(&self, when: &str, said: &str) -> bool {
        let is_whole = |text: &&str| is_in(&set(text), &self.words);
        set(when) == self.when || (!self.many && self.same_task(when, said) && [when, said].iter().any(is_whole))
    }

    /// Whether one of the user goes in its place for these words: it is for all that this one does, or for what they ask.
    pub fn leaves_its_place_to(&self, own: &Learned, spoken: &HashSet<String>) -> bool {
        let is_whole = |text| !self.many && is_in(text, &self.words);
        own.when == self.when
            || ([&own.when, &own.said].iter().any(|text| is_whole(text) || is_in(text, spoken))
                && self.same_task(&own.recipe.when, &own.recipe.said))
    }
}

fn set(text: &str) -> HashSet<String> {
    terms(text).into_iter().collect()
}

/// Whether all of these words are among those.
fn is_in(some: &HashSet<String>, all: &HashSet<String>) -> bool {
    !some.is_empty() && some.is_subset(all)
}

/// FNV-1a: the same on every computer and with every compiler.
fn fingerprint<'a>(lines: impl Iterator<Item = &'a String>) -> String {
    let bytes = lines.flat_map(|l| l.bytes().chain(*b"\n"));
    format!("{:016x}", bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, b| (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)))
}

/// What happened on this computer with a recipe of the catalog.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Here {
    /// The user does not want it: never again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    forgotten: bool,
    /// The one of the user that corrects it, and goes in its place. It is not said in `recipes.json`, which an older version
    /// would write without it.
    #[serde(skip_serializing_if = "String::is_empty")]
    corrected_by: String,
    /// The one of the recipe when this was written.
    version: String,
    uses: u32,
    wins: u32,
    fails: u32,
    fails_in_row: u32,
    mean_steps: f64,
    best_steps: u32,
    last_used: String,
}

/// `catalog.json` of the data folder.
#[derive(Default, Deserialize, Serialize)]
pub struct Local {
    #[serde(default)]
    recipes: BTreeMap<String, Here>,
}

impl Local {
    pub fn is_forgotten(&self, e: &Entry) -> bool {
        self.recipes.iter().any(|(number, here)| here.forgotten && e.is(number))
    }

    pub fn forget(&mut self, number: &str) {
        self.recipes.insert(number.to_string(), Here { forgotten: true, ..Here::default() });
    }

    /// The id of the one of the user that corrects it.
    pub fn corrected_by(&self, e: &Entry) -> Option<&str> {
        let mut here = self.recipes.iter().filter(|(number, _)| e.is(number)).map(|(_, here)| here.corrected_by.as_str());
        here.find(|id| !id.is_empty())
    }

    /// The ids of the ones of the user that correct one, also of those that are not there any more.
    pub fn corrections(&self) -> impl Iterator<Item = &str> {
        self.recipes.values().map(|here| here.corrected_by.as_str())
    }

    /// The number of the one that this one of the user corrects.
    pub fn corrects(&self, id: &str) -> Option<String> {
        self.recipes.iter().find(|(_, here)| !id.is_empty() && here.corrected_by == id).map(|(number, _)| number.clone())
    }

    pub fn correct(&mut self, e: &Entry, id: &str) {
        self.free(id);
        self.recipes.entry(e.number.clone()).or_default().corrected_by = id.to_string();
    }

    /// The one that this one of the user corrected is as it came again, under all the numbers that it has had. Whether there
    /// was one.
    pub fn free(&mut self, id: &str) -> bool {
        let its = self.recipes.values_mut().filter(|here| !id.is_empty() && here.corrected_by == id);
        its.map(|here| here.corrected_by.clear()).count() > 0
    }

    /// The recipe with its figures on this computer. They are of its steps: with others, they start again.
    pub fn recipe(&self, e: &Entry) -> Recipe {
        let ui = match crate::locale::ui() {
            crate::locale::Locale::En => "en",
            crate::locale::Locale::Es => "es",
        };
        let said = e.said.get(ui).or(e.said.values().next()).and_then(|s| s.first()).cloned().unwrap_or_default();
        let here = self.recipes.get(e.number()).filter(|h| h.version == e.version).cloned().unwrap_or_default();
        Recipe {
            said,
            uses: here.uses,
            wins: here.wins,
            fails: here.fails,
            fails_in_row: here.fails_in_row,
            mean_steps: here.mean_steps,
            best_steps: here.best_steps,
            last_used: here.last_used,
            ..e.recipe.clone()
        }
    }

    pub fn keep(&mut self, e: &Entry, r: Recipe) {
        let here = Here {
            forgotten: false,
            corrected_by: self.corrected_by(e).unwrap_or_default().to_string(),
            version: e.version.clone(),
            uses: r.uses,
            wins: r.wins,
            fails: r.fails,
            fails_in_row: r.fails_in_row,
            mean_steps: r.mean_steps,
            best_steps: r.best_steps,
            last_used: r.last_used,
        };
        self.recipes.insert(e.number.clone(), here);
    }
}

/// `catalog` in the settings: whether these recipes are used. The brain searches at the start of each task, so a change
/// counts from the next one.
pub struct Wanted(pub bool);

impl Default for Wanted {
    fn default() -> Wanted {
        Wanted(true)
    }
}

impl Wanted {
    pub fn parse(settings: &str) -> Option<Wanted> {
        let mut on = Wanted::default();
        for line in settings.lines() {
            let Some((key, value)) = line.split('#').next().and_then(|l| l.split_once('=')) else { continue };
            if key.trim().eq_ignore_ascii_case("catalog") {
                match value.trim().to_lowercase().as_str() {
                    "yes" | "true" | "on" | "1" | "sí" | "si" => on.0 = true,
                    "no" | "false" | "off" | "0" => on.0 = false,
                    _ => {}
                }
            }
        }
        Some(on)
    }
}

#[cfg(test)]
mod tests {
    use super::super::asked::{Not, Phrase};
    use super::super::*;
    use super::*;
    use crate::core::commands::{parse_chord, unescaped};
    use crate::core::reflect::{self, TaskRecord};

    const RECIPES: &str = r#"{"next": 9, "recipes": [
        {"id": "f1", "name": "whatsapp-message", "when": "send a WhatsApp message to {name}",
         "said": {"en": ["send a WhatsApp to {name}", "text {name} on WhatsApp"],
                  "es": ["manda un WhatsApp a {nombre}", "escribe a {nombre} por WhatsApp"],
                  "de": ["schick {Name} eine WhatsApp"]},
         "not": ["sticker"],
         "steps": ["key mod+f", "type {name}\\n", "type {text}\\n"], "avoid": ["a second mod+f closes the search"]},
        {"id": "f2", "name": "whatsapp-file", "when": "send a file on WhatsApp",
         "said": {"es": ["manda un archivo por WhatsApp a {nombre}"]}, "steps": ["click the plus next to the message box"]},
        {"id": "f3", "name": "maps-route", "when": "get directions to {place} on Google Maps",
         "said": {"en": ["directions to {place} on Google Maps"], "es": ["cómo llegar a {lugar} con Google Maps", "dime cómo llegar a {lugar} con Google Maps"]},
         "steps": ["key mod+l", "type https://www.google.com/maps/dir/?api=1&destination={place}\\n"]},
        {"id": "f4", "name": "windows-dark", "systems": ["windows"], "when": "turn on the dark mode of Windows",
         "said": {"es": ["pon Windows en modo oscuro"]}, "steps": ["open_app Settings"]}
    ]}"#;

    /// A data folder of its own, empty at first.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("{}-catalog-{name}-{}", crate::brand::TECH, std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        /// Opens the app: with this catalog, and what the folder has from before.
        fn open(&self, os: Os, catalog: &str) -> Memory {
            Memory::load_with(self.0.join("recipes.json"), os, Catalog::parse(catalog, os).unwrap())
        }

        /// Writes a file with a later date, as somebody who edits it with the app open.
        fn write(&self, name: &str, text: &str, seconds: u64) {
            std::fs::write(self.0.join(name), text).unwrap();
            let later = SystemTime::now() + std::time::Duration::from_secs(seconds);
            std::fs::File::options().write(true).open(self.0.join(name)).unwrap().set_modified(later).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// What is found: the ones of the catalog by the number they have there.
    fn ids(m: &Memory, words: &str) -> Vec<String> {
        let number = |r: Recipe| m.catalog.entry(&r.id).map_or(r.id.clone(), |e| e.number().to_string());
        m.search(words, None, &[]).recipes.into_iter().map(number).collect()
    }

    fn learned(when: &str, said: &str) -> Change {
        Change::Recipe {
            id: None,
            when: when.into(),
            said: said.into(),
            app: "chrome".into(),
            steps: vec!["click the chat of {name}".into(), "type {text}\\n".into()],
            avoid: vec![],
        }
    }

    /// A correction of the recipe with this id.
    fn fixed(id: &str, when: &str, step: &str) -> Change {
        Change::Recipe {
            id: Some(id.into()),
            when: when.into(),
            said: String::new(),
            app: String::new(),
            steps: vec![step.into()],
            avoid: vec![],
        }
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn a_new_install_already_has_recipes_in_several_languages() {
        let dir = Folder::new("new");
        let m = dir.open(Os::Linux, RECIPES);
        assert_eq!(ids(&m, "Manda un WhatsApp a Ana diciendo que ya voy."), ["f1"]);
        assert_eq!(ids(&m, "Send a WhatsApp to Ana: I am on my way"), ["f1"]);
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp, dass ich komme"), ["f1"]);
        let found = m.search("Manda un WhatsApp a Ana diciendo que ya voy.", None, &[]).recipes;
        assert_eq!(found[0].origin, "factory");
        assert_eq!(found[0].steps, ["key ctrl+f", "type {name}\\n", "type {text}\\n"]);
        assert_eq!(found[0].avoid, ["a second ctrl+f closes the search"]);
        // They are not among what the user learned.
        assert_eq!(m.recipe_count(), 0);
        assert!(!dir.0.join("recipes.json").exists());
    }

    /// The log of a task has the ids of what it was given, and what each number of the catalog is for is public.
    #[test]
    fn the_id_of_one_does_not_say_which_one_it_is() {
        let dir = Folder::new("log");
        let words = "directions to Bilbao on Google Maps";
        let id = |m: &Memory| m.search(words, None, &[]).recipes[0].id.clone();
        let m = dir.open(Os::Linux, RECIPES);
        let one = id(&m);
        assert!(one.len() == 9 && one.starts_with('f') && one[1..].chars().all(|c| c.is_ascii_hexdigit()), "{one}");
        assert_ne!(id(&dir.open(Os::Linux, RECIPES)), one, "another each time that the app opens");
        // It is the one to use for everything else.
        assert_eq!(id(&m), one);
        assert!(m.search(words, None, std::slice::from_ref(&one)).recipes.is_empty());
        m.record_use(std::slice::from_ref(&one), true, 2);
        let listed = m.export()["recipes"].as_array().unwrap().iter().find(|r| r["id"] == one.as_str()).cloned().unwrap();
        assert_eq!((&listed["when"], &listed["wins"]), (&json!("get directions to {place} on Google Maps"), &json!(1)));
        assert_eq!(m.related(std::slice::from_ref(&one), "", &[]).0[0].wins, 1);
        // What is kept is the number, that is the same after an update.
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(dir.0.join("catalog.json")).unwrap()).unwrap();
        assert_eq!(kept["recipes"]["f3"]["wins"], 1);
        assert!(m.remove(&one) && ids(&m, words).is_empty());
        assert!(ids(&dir.open(Os::Linux, RECIPES), words).is_empty());
    }

    #[test]
    fn each_system_gets_its_keys_and_its_recipes() {
        let dir = Folder::new("systems");
        let steps = |os: Os| dir.open(os, RECIPES).search("directions to Bilbao on Google Maps", None, &[]).recipes[0].steps[0].clone();
        assert_eq!(steps(Os::Windows), "key ctrl+l");
        assert_eq!(steps(Os::Linux), "key ctrl+l");
        assert_eq!(steps(Os::Mac), "key cmd+l");
        assert_eq!(ids(&dir.open(Os::Windows, RECIPES), "pon Windows en modo oscuro"), ["f4"]);
        assert!(ids(&dir.open(Os::Linux, RECIPES), "pon Windows en modo oscuro").is_empty());
    }

    #[test]
    fn a_word_or_two_in_common_are_not_enough() {
        let dir = Folder::new("strict");
        let m = dir.open(Os::Linux, RECIPES);
        for words in [
            "abre WhatsApp",
            "qué me ha dicho Ana por WhatsApp",
            "manda un correo a Ana",
            "busca hoteles en Google",
            "WhatsApp",
            "",
            // All the words of a phrase are there, but it is not what is asked.
            "léeme el WhatsApp que me manda Ana",
            "abre la foto que Ana manda por WhatsApp",
            // Nor when it is, with something that the recipe does not do.
            "manda un WhatsApp a Ana con un sticker",
        ] {
            assert!(ids(&m, words).is_empty(), "{words}");
        }
        // What is dictated can say anything.
        assert_eq!(ids(&m, "manda un WhatsApp a Ana diciendo que le paso un sticker"), ["f1"]);
    }

    #[test]
    fn the_recipe_that_fits_better_leaves_out_the_general_one() {
        let dir = Folder::new("specific");
        let m = dir.open(Os::Linux, RECIPES);
        assert_eq!(ids(&m, "manda un archivo por WhatsApp a Ana"), ["f2"]);
        // Two things asked at once: a recipe for each.
        let mut both = ids(&m, "dime cómo llegar a Bilbao con Google Maps y manda un WhatsApp a Ana diciendo la hora");
        both.sort();
        assert_eq!(both, ["f1", "f3"]);
    }

    /// «Send … on WhatsApp» is also in «send a file on WhatsApp»: without this rule, both would be given.
    #[test]
    fn of_two_that_are_asked_for_the_one_with_more_of_the_words_is_given() {
        let dir = Folder::new("more-words");
        let general = RECIPES.replace("\"manda un WhatsApp a {nombre}\"", "\"manda … WhatsApp\"");
        let m = dir.open(Os::Linux, &general);
        assert_eq!(ids(&m, "manda un audio por WhatsApp a Ana"), ["f1"]);
        assert_eq!(ids(&m, "manda un archivo por WhatsApp a Ana"), ["f2"]);
    }

    #[test]
    fn of_two_that_fit_the_same_the_one_of_the_app_in_front_goes_first() {
        let two = r#"{"recipes": [
            {"id": "f1", "when": "full screen in the player", "app": "vlc", "said": {"en": ["make it full screen"]}, "steps": ["key f"]},
            {"id": "f2", "when": "full screen in the browser", "app": "chrome", "said": {"en": ["make it full screen"]}, "steps": ["key f11"]}
        ]}"#;
        let m = Folder::new("front").open(Os::Linux, two);
        let first = |front: &str| m.search("make it full screen", Some(front), &[]).recipes[0].app.clone();
        assert_eq!((first("vlc"), first("chrome")), ("vlc".to_string(), "chrome".to_string()));
    }

    #[test]
    fn what_the_user_learned_wins() {
        let dir = Folder::new("wins");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, "manda un WhatsApp a Ana diciendo que ya voy"), std::slice::from_ref(&own));
        // Also when it was given with the first words, and more words come.
        let given = [own.clone()];
        assert!(m.search("manda un WhatsApp a Ana diciendo que ya voy", None, &given).recipes.is_empty());
        // For another task, the one of the catalog still comes.
        assert_eq!(ids(&m, "cómo llegar a Bilbao con Google Maps"), ["f3"]);
        // It is the same task too when the user asked for it in words that the catalog does not have.
        let route = m.apply(learned("get directions to {place} in Google Maps", "ruta a {sitio} en Google Maps"), &none(), "entry").unwrap();
        assert_eq!(ids(&m, "ruta para ver cómo llegar a Bilbao en Google Maps"), [route]);
        // One of the user that failed twice in a row is not given: the one of the catalog is.
        m.record_use(std::slice::from_ref(&own), false, 4);
        m.record_use(std::slice::from_ref(&own), false, 4);
        assert_eq!(ids(&m, "manda un WhatsApp a Ana diciendo que ya voy"), ["f1"]);
    }

    /// `recipes.json` copied from another computer.
    #[test]
    fn what_was_learned_on_another_system_is_not_given() {
        let dir = Folder::new("another-system");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let own = learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}");
        let own = dir.open(Os::Windows, RECIPES).apply(own, &none(), "reflection").unwrap();
        assert_eq!(ids(&dir.open(Os::Windows, RECIPES), words), [own]);
        assert_eq!(ids(&dir.open(Os::Linux, RECIPES), words), ["f1"]);
    }

    #[test]
    fn what_the_user_learned_wins_however_they_ask_for_it() {
        let dir = Folder::new("however");
        let m = dir.open(Os::Linux, RECIPES);
        // It is for another task of that app: it takes no place of the general one.
        let file = m.apply(learned("send a file on WhatsApp", "pasa un archivo por WhatsApp"), &none(), "entry").unwrap();
        for words in ["manda un WhatsApp a Ana", "escribe a Ana por WhatsApp"] {
            assert_eq!(ids(&m, words), ["f1"], "{words}");
        }
        assert_eq!(ids(&m, "pasa un archivo por WhatsApp a Ana"), std::slice::from_ref(&file));
        assert_eq!(m.search("manda un WhatsApp a Ana", None, std::slice::from_ref(&file)).recipes.len(), 1, "after giving it");
        // Learned with some words, and asked for with others or in another language.
        let own = m.apply(learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}"), &none(), "reflection").unwrap();
        for words in ["manda un WhatsApp a Ana", "escribe a Ana por WhatsApp", "text Ana on WhatsApp", "Schick Ana eine WhatsApp"] {
            assert_eq!(ids(&m, words), std::slice::from_ref(&own), "{words}");
        }
        // Of two for the same, the one that did better.
        let short = m.apply(learned("text {name} on WhatsApp", "escribe a {nombre} por WhatsApp"), &none(), "entry").unwrap();
        m.record_use(std::slice::from_ref(&short), true, 2);
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp"), std::slice::from_ref(&short));
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&own), true, 2);
        }
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp"), std::slice::from_ref(&own));
        // But the one that corrects it goes before.
        let fix = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        assert_ne!(fix, short);
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp"), [fix]);
    }

    /// What it is for is not always clear in its English words.
    #[test]
    fn what_the_user_learned_wins_by_the_words_of_the_user_too() {
        let dir = Folder::new("by-said");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("contact {name}", "manda un WhatsApp a {nombre}"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp"), [own]);
    }

    /// One that is for many tasks, and one that is for a single one, whatever the city.
    const MANY: &str = r#"{"next": 3, "recipes": [
        {"id": "f1", "name": "netflix-keys", "many": true, "when": "control what is playing on Netflix",
         "said": {"en": ["pause|play Netflix", "skip the intro on Netflix"], "es": ["pausa|pon Netflix", "salta la intro en Netflix"]},
         "steps": ["key space pauses, key s skips the intro"]},
        {"id": "f2", "name": "hotels", "when": "look for a hotel in {city} for some dates",
         "said": {"en": ["look|find a hotel in {city}"], "es": ["busca un hotel en {ciudad}"]}, "steps": ["key mod+t"]}
    ]}"#;

    #[test]
    fn one_learned_for_a_single_case_does_not_go_in_its_place() {
        let dir = Folder::new("case");
        let m = dir.open(Os::Linux, MANY);
        let intro = m.apply(learned("skip the intro on Netflix", "salta la intro en Netflix"), &none(), "reflection").unwrap();
        let bilbao = m.apply(learned("look for a hotel in Bilbao", "busca un hotel en Bilbao"), &none(), "reflection").unwrap();
        // When that is what is asked, it wins.
        for words in ["Salta la intro en Netflix, por favor", "Skip the intro on Netflix"] {
            assert_eq!(ids(&m, words), std::slice::from_ref(&intro), "{words}");
        }
        assert_eq!(ids(&m, "Busca un hotel en Bilbao para el viernes"), std::slice::from_ref(&bilbao));
        // For everything else there is the one of the catalog.
        assert_eq!(ids(&m, "Pausa Netflix"), ["f1"]);
        assert_eq!(ids(&m, "Find a hotel in Paris").last().unwrap(), "f2");
        assert_eq!(ids(&m, "Busca un hotel en París").last().unwrap(), "f2");
        // Also after giving it with the first words.
        assert_eq!(m.search("Busca un hotel en París", None, std::slice::from_ref(&bilbao)).recipes.len(), 1);
        // One that is for any city goes in its place, however they ask for it.
        let any = m.apply(learned("find a hotel in {city}", "encuentra un hotel en {ciudad}"), &none(), "reflection").unwrap();
        let found = ids(&m, "Busca un hotel en París");
        assert!(found.contains(&any) && !found.contains(&"f2".to_string()), "{found:?}");
    }

    #[test]
    fn to_correct_one_of_its_tasks_is_not_to_correct_it() {
        let dir = Folder::new("one-of-many");
        let m = dir.open(Os::Linux, MANY);
        let intro = m.apply(fixed("f1", "skip the intro on Netflix", "key s"), &none(), "reflection").unwrap();
        assert_eq!((ids(&m, "Skip the intro on Netflix"), ids(&m, "Pausa Netflix")), (vec![intro.clone()], vec!["f1".to_string()]));
        let bilbao = m.apply(fixed("f2", "look for a hotel in Bilbao", "key ctrl+l"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, "Find a hotel in Paris").last().unwrap(), "f2");
        // They are apart: to forget one of them is not to forget the other.
        assert_eq!(m.export()["recipes"].as_array().unwrap().len(), 4);
        assert!(m.remove(&intro) && m.remove(&bilbao));
        assert_eq!((ids(&m, "Skip the intro on Netflix"), ids(&m, "Find a hotel in Bilbao")), (vec!["f1".to_string()], vec!["f2".to_string()]));
        // With the whole of it corrected, it goes in its place for all of them.
        let whole = m.apply(fixed("f1", "control what is playing on Netflix", "key k pauses"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, "Pausa Netflix"), std::slice::from_ref(&whole));
        assert!(m.remove(&whole) && ids(&m, "Pausa Netflix").is_empty());
    }

    #[test]
    fn a_corrected_one_becomes_the_users_and_replaces_it() {
        let dir = Folder::new("corrected");
        let m = dir.open(Os::Linux, RECIPES);
        let fix = |step: &str| fixed("f1", "send a WhatsApp message to {name}", step);
        let own = m.apply(fix("click the chat of {name}"), &none(), "reflection").unwrap();
        assert_eq!(own, "r1");
        assert_eq!(m.recipe_count(), 1);
        // It is found by every phrase of the one it replaces, in any language.
        let found = m.search("Schick Ana eine WhatsApp, dass ich komme", None, &[]).recipes;
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].id.as_str(), found[0].origin.as_str()), ("r1", "reflection"));
        // Corrected again: the same one.
        assert_eq!(m.apply(fix("key ctrl+k"), &none(), "reflection").unwrap(), own);
        assert_eq!(m.recipe_count(), 1);
        // After an update too.
        let m = dir.open(Os::Linux, RECIPES);
        assert_eq!(ids(&m, "Schick Ana eine WhatsApp, dass ich komme"), std::slice::from_ref(&own));
        // And if the update gives it another number.
        let renamed = RECIPES.replace(r#""id": "f1","#, r#""id": "f8", "replaces": ["f1"],"#);
        assert_eq!(ids(&dir.open(Os::Linux, &renamed), "Schick Ana eine WhatsApp, dass ich komme"), std::slice::from_ref(&own));
        // Forgetting it does not bring back the one that came with the app, even if this version has none for that.
        let m = dir.open(Os::Linux, r#"{"next": 9, "recipes": []}"#);
        assert!(m.remove(&own));
        assert!(ids(&dir.open(Os::Linux, RECIPES), "manda un WhatsApp a Ana diciendo que ya voy").is_empty());
        assert!(ids(&dir.open(Os::Linux, &renamed), "manda un WhatsApp a Ana diciendo que ya voy").is_empty());
    }

    /// It writes `recipes.json` with what it knows, and does not know that there is a catalog.
    #[test]
    fn an_older_version_in_between_does_not_bring_back_a_corrected_one() {
        let dir = Folder::new("older");
        let words = "Schick Ana eine WhatsApp, dass ich komme";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        // There is nothing in that file that an older one loses.
        let text = std::fs::read_to_string(dir.0.join("recipes.json")).unwrap();
        for new in ["replaces", "f1"] {
            assert!(!text.contains(new), "{text}");
        }
        assert_eq!(ids(&dir.open(Os::Linux, RECIPES), words), std::slice::from_ref(&own));
        // The user forgets it there.
        dir.write("recipes.json", r#"{"recipes": []}"#, 5);
        let m = dir.open(Os::Linux, RECIPES);
        assert!(ids(&m, words).is_empty());
        assert_eq!(m.export()["recipes"].as_array().unwrap().len(), 2);
        // And it learns something else, that takes its number.
        let other = r#"{"recipes": [{"id": "r1", "when": "open the calendar", "said": "abre el calendario", "steps": ["key ctrl+t"]}]}"#;
        dir.write("recipes.json", other, 9);
        let m = dir.open(Os::Linux, RECIPES);
        assert!(ids(&m, words).is_empty());
        assert_eq!(ids(&m, "abre el calendario"), ["r1"]);
        assert!(m.remove("r1"));
        assert_eq!(ids(&m, "directions to Bilbao on Google Maps"), ["f3"]);
    }

    /// The addresses of the catalog have fixed values, which in what is learned could be something the user typed.
    #[test]
    fn a_correction_can_keep_the_steps_it_does_not_change() {
        let dir = Folder::new("kept-steps");
        let text = RECIPES.replace("api=1&", "api=1&mode=TRANSIT&");
        let m = dir.open(Os::Linux, &text);
        let change = |id: Option<&str>, last: &str| Change::Recipe {
            id: id.map(str::to_string),
            when: "get directions to {place} on Google Maps".into(),
            said: String::new(),
            app: String::new(),
            steps: vec!["type https://www.google.com/maps/dir/?api=1&mode=TRANSIT&destination={place}\\n".into(), last.into()],
            avoid: vec![],
        };
        assert_eq!(m.apply(change(None, "wait 2000"), &none(), "reflection"), Err("value_in_url"));
        assert_eq!(m.apply(change(Some("f3"), "type https://example.org/?q=somebody"), &none(), "reflection"), Err("value_in_url"));
        assert_eq!(m.apply(change(Some("f3"), "wait 2000"), &none(), "reflection").as_deref(), Ok("r1"));
        // It can be corrected again, by any of its ids.
        assert_eq!(m.apply(change(Some("r1"), "wait 1000"), &none(), "entry").as_deref(), Ok("r1"));
        assert_eq!(m.apply(change(Some("f3"), "wait 500"), &none(), "entry").as_deref(), Ok("r1"));
        assert_eq!(m.apply(change(Some("r1"), "type https://example.org/?q=somebody"), &none(), "entry"), Err("value_in_url"));
    }

    #[test]
    fn two_failures_in_a_row_stop_one_until_an_update_changes_its_steps() {
        let dir = Folder::new("failures");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let one = ["f1".to_string()];
        let m = dir.open(Os::Linux, RECIPES);
        m.record_use(&one, false, 5);
        m.record_use(&one, true, 3);
        m.record_use(&one, false, 5);
        assert_eq!(ids(&m, words), ["f1"], "not in a row");
        // A repeat right after says that the success was not one.
        m.record_use(&one, true, 2);
        m.record_repeat(&one);
        let r = &m.search(words, None, &[]).recipes[0];
        assert_eq!((r.uses, r.wins, r.fails, r.fails_in_row, r.best_steps), (4, 1, 3, 1, 2));
        m.record_use(&one, false, 5);
        assert!(ids(&m, words).is_empty());
        // Still so after closing the app, and after an update that leaves it as it was.
        assert!(ids(&dir.open(Os::Linux, RECIPES), words).is_empty());
        // The failures were of the old steps, and of what it had to avoid.
        assert_eq!(ids(&dir.open(Os::Linux, &RECIPES.replace("a second mod+f", "another mod+f")), words), ["f1"]);
        let better = RECIPES.replace("key mod+f\"", "key mod+k\"");
        let m = dir.open(Os::Linux, &better);
        assert_eq!(m.search(words, None, &[]).recipes[0].uses, 0);
        m.record_use(&one, false, 5);
        assert_eq!(ids(&m, words), ["f1"], "one failure of the new steps");
        m.record_use(&one, false, 5);
        assert!(ids(&m, words).is_empty());
    }

    #[test]
    fn a_forgotten_one_never_comes_back() {
        let dir = Folder::new("forgotten");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let m = dir.open(Os::Linux, RECIPES);
        assert!(m.remove("f1"));
        assert!(ids(&m, words).is_empty());
        assert!(!m.remove("f1"), "already forgotten");
        assert!(!m.remove("f77"), "there is none");
        // A task that was using it ends afterwards.
        m.record_use(&["f1".to_string()], true, 2);
        m.record_repeat(&["f1".to_string()]);
        assert!(ids(&m, words).is_empty());
        assert!(ids(&dir.open(Os::Linux, RECIPES), words).is_empty());
        // Neither with other steps, nor under another number.
        assert!(ids(&dir.open(Os::Linux, &RECIPES.replace("key mod+f\"", "key mod+k\"")), words).is_empty());
        let renamed = RECIPES.replace(r#""id": "f1","#, r#""id": "f8", "replaces": ["f1"],"#);
        assert!(ids(&dir.open(Os::Linux, &renamed), words).is_empty());
        // The rest stay.
        assert_eq!(ids(&dir.open(Os::Linux, &renamed), "directions to Bilbao on Google Maps"), ["f3"]);
    }

    /// Forgotten while the reflection about a task that had it waits.
    #[test]
    fn a_forgotten_one_does_not_come_back_as_a_correction() {
        let dir = Folder::new("late");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let m = dir.open(Os::Linux, RECIPES);
        let given = m.search(words, None, &[]).recipes[0].id.clone();
        assert!(m.remove(&given));
        assert!(m.related(std::slice::from_ref(&given), words, &[]).0.is_empty());
        let late = fixed(&given, "send a WhatsApp message to {name}", "key ctrl+k");
        assert_eq!(m.apply(late, &none(), "reflection"), Err("forgotten"));
        assert!(ids(&m, words).is_empty());
        // The user can still teach it one.
        m.apply(learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}"), &none(), "entry").unwrap();
        assert_eq!(ids(&m, words), ["r1"]);
    }

    #[test]
    fn when_the_correction_fails_the_first_one_is_back() {
        let dir = Folder::new("back");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&own), false, 4);
        }
        assert_eq!(ids(&m, words), ["f1"]);
        // What is given can be seen and forgotten.
        let listed = || m.export()["recipes"].as_array().unwrap().iter().filter(|r| r["when"] == "send a WhatsApp message to {name}").count();
        assert_eq!(listed(), 2);
        // Its uses do not separate them: corrected again, there is only one.
        let given = m.search(words, None, &[]).recipes[0].id.clone();
        m.record_use(std::slice::from_ref(&given), true, 2);
        let again = |step: &str| m.apply(fixed(&given, "send a WhatsApp message to {name}", step), &none(), "reflection").unwrap();
        assert_eq!(again("key ctrl+j"), own);
        assert_eq!((ids(&m, words), listed()), (vec![own.clone()], 1));
        // To forget the one that failed is not to forget the first one.
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&own), false, 4);
        }
        assert!(m.remove(&own));
        assert_eq!((ids(&m, words), listed()), (vec!["f1".to_string()], 1));
        // Corrected once more, both go together.
        let own = again("key ctrl+k");
        assert_eq!(ids(&m, words), std::slice::from_ref(&own));
        assert!(m.remove(&own) && ids(&m, words).is_empty());
    }

    /// The reflection can give the id of one and write down another task.
    #[test]
    fn a_correction_for_another_task_is_a_recipe_of_its_own() {
        let dir = Folder::new("another");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "open the calendar", "key ctrl+t"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, "manda un WhatsApp a Ana"), ["f1"]);
        assert_eq!(ids(&m, "open the calendar"), [own]);
        assert_eq!(m.export()["recipes"].as_array().unwrap().len(), 4);
    }

    /// And, later, write another one with the id of the correction.
    #[test]
    fn a_correction_rewritten_for_another_task_gives_the_first_one_back() {
        let dir = Folder::new("rewritten");
        let words = "manda un WhatsApp a Ana";
        let m = dir.open(Os::Linux, RECIPES);
        let correct = || m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        let rewrite = |own: &str, when: &str, its: &str| {
            let mut change = fixed(own, when, "key ctrl+j");
            if let Change::Recipe { said, .. } = &mut change {
                *said = its.into();
            }
            assert_eq!(m.apply(change, &none(), "reflection").as_deref(), Ok(own));
        };
        let own = correct();
        // With other steps, or said in another way, it still corrects it.
        rewrite(&own, "send a WhatsApp message to {name}", "");
        rewrite(&own, "write to {name} on WhatsApp", "escribe a {nombre} por WhatsApp");
        assert_eq!(ids(&m, words), std::slice::from_ref(&own));
        rewrite(&own, "send a message to {name} on Telegram", "manda un Telegram a {nombre}");
        assert_eq!(ids(&m, words), ["f1"]);
        assert_eq!(ids(&dir.open(Os::Linux, RECIPES), words), ["f1"]);
        // They have nothing to do with each other now.
        assert!(m.remove(&own));
        assert_eq!(ids(&m, words), ["f1"]);
        // For only one case of it, neither.
        let own = correct();
        rewrite(&own, "send a WhatsApp to Luis with the rent", "manda un WhatsApp a Luis con el alquiler");
        assert!(ids(&m, words).contains(&"f1".to_string()), "{:?}", ids(&m, words));
    }

    #[test]
    fn a_failed_correction_that_is_rewritten_is_the_correction_again() {
        let dir = Folder::new("again");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&own), false, 4);
        }
        // Meanwhile, the first one is used.
        m.record_use(&["f1".to_string()], true, 2);
        m.apply(fixed(&own, "send a WhatsApp message to {name}", "key ctrl+j"), &none(), "reflection").unwrap();
        assert_eq!(ids(&m, words), std::slice::from_ref(&own));
        assert!(m.remove(&own) && ids(&m, words).is_empty());
    }

    /// The least useful one leaves when there are too many.
    #[test]
    fn when_the_correction_leaves_for_lack_of_room_the_first_one_is_back() {
        let dir = Folder::new("room");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let recipe = |n: usize| json!({"id": format!("r{n}"), "when": format!("do thing number{n}"), "steps": ["key ctrl+l"], "uses": 1, "wins": 1});
        let many: Vec<Value> = (1..MAX_RECIPES).map(recipe).collect();
        std::fs::write(dir.0.join("recipes.json"), json!({"recipes": many}).to_string()).unwrap();
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        assert_eq!((ids(&m, words), m.recipe_count()), (vec![own], MAX_RECIPES));
        m.apply(learned("open the calendar", "abre el calendario"), &none(), "reflection").unwrap();
        assert_eq!((ids(&m, words), m.recipe_count()), (vec!["f1".to_string()], MAX_RECIPES));
        assert_eq!(ids(&dir.open(Os::Linux, RECIPES), words), ["f1"]);
    }

    /// `catalog.json` of the data folder, by hand and with the app open.
    #[test]
    fn what_is_edited_in_its_file_counts_from_the_next_thing_it_does() {
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let forgotten = r#"{"recipes": {"f1": {"forgotten": true}}}"#;
        let used = |m: &Memory| m.related(&["f3".to_string()], "", &[]).0[0].wins;
        let open = |name: &str, text: &str| {
            let dir = Folder::new(&format!("edited-{name}"));
            let m = dir.open(Os::Linux, RECIPES);
            m.record_use(&["f3".to_string()], true, 2);
            dir.write("catalog.json", text, 5);
            (dir, m)
        };
        // To look for one.
        let (_dir, m) = open("search", forgotten);
        assert!(ids(&m, words).is_empty());
        // To correct it.
        let (_dir, m) = open("apply", forgotten);
        assert_eq!(m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection"), Err("forgotten"));
        // To count how it did.
        let (dir, m) = open("count", forgotten);
        m.record_use(&["f3".to_string()], true, 2);
        assert_eq!((ids(&dir.open(Os::Linux, RECIPES), words).len(), used(&m)), (0, 1));
        // To forget another one.
        let (dir, m) = open("remove", forgotten);
        assert!(m.remove("f2"));
        assert!(ids(&dir.open(Os::Linux, RECIPES), words).is_empty());
    }

    /// Another one with its number would be the correction, and with it the one of the catalog would be back.
    #[test]
    fn the_number_of_a_correction_deleted_by_hand_is_not_used_again() {
        let dir = Folder::new("by-hand");
        let words = "escribe a Ana por WhatsApp";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        dir.write("recipes.json", r#"{"recipes": []}"#, 5);
        assert!(ids(&m, words).is_empty());
        let other = learned("send a WhatsApp to Luis with the rent", "manda un WhatsApp a Luis con el alquiler");
        let other = m.apply(other, &none(), "reflection").unwrap();
        assert_ne!(own, other);
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&other), false, 4);
        }
        assert!(ids(&m, words).is_empty());
    }

    #[test]
    fn a_failed_correction_leaves_after_a_change_of_number_too() {
        let dir = Folder::new("renumbered");
        let words = "manda un WhatsApp a Ana diciendo que ya voy";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        for _ in 0..2 {
            m.record_use(std::slice::from_ref(&own), false, 4);
        }
        let m = dir.open(Os::Linux, &RECIPES.replace(r#""id": "f1","#, r#""id": "f8", "replaces": ["f1"],"#));
        assert_eq!(ids(&m, words), ["f8"]);
        m.record_use(&["f8".to_string()], true, 2);
        assert!(m.remove(&own));
        assert_eq!(ids(&m, words), ["f8"]);
    }

    /// The task typed «a message from me», and these words are the ones of the recipe.
    #[test]
    fn what_a_correction_leaves_as_it_was_is_not_what_the_task_typed() {
        let dir = Folder::new("typed");
        let m = dir.open(Os::Linux, &RECIPES.replace(r#""name": "whatsapp-message","#, r#""name": "whatsapp-message", "app": "WhatsApp","#));
        let typed = private_words(&["a message from me, WhatsApp".to_string()], "");
        let fix = |id: &str, when: &str, app: &str, step: &str| {
            let mut change = fixed(id, when, step);
            if let Change::Recipe { app: its, .. } = &mut change {
                *its = app.into();
            }
            m.apply(change, &typed, "reflection")
        };
        let when = "send a WhatsApp message to {name}";
        assert_eq!(fix("f1", "write a WhatsApp message to {name}", "whatsapp", "key ctrl+k"), Err("typed_text"));
        assert_eq!(fix("f1", when, "message", "key ctrl+k"), Err("typed_text"));
        assert_eq!(fix("f1", when, "whatsapp", "type a message"), Err("typed_text"));
        assert_eq!(fix("f1", when, "whatsapp", "key ctrl+k").as_deref(), Ok("r1"));
        // The same with the one of the user.
        assert_eq!(fix("r1", when, "whatsapp", "key ctrl+j").as_deref(), Ok("r1"));
        // Without the id of any, they could be.
        assert_eq!(m.apply(learned(when, ""), &typed, "reflection"), Err("typed_text"));
    }

    #[test]
    fn a_correction_without_the_words_of_the_user_has_the_ones_of_the_catalog() {
        let dir = Folder::new("words");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(fixed("f1", "send a WhatsApp message to {name}", "key ctrl+k"), &none(), "reflection").unwrap();
        let said = |m: &Memory| m.export()["recipes"][0]["said"].as_str().unwrap().to_string();
        assert!(["send a WhatsApp to {name}", "manda un WhatsApp a {nombre}"].contains(&said(&m).as_str()), "{}", said(&m));
        // It is the user's: also without the catalog.
        dir.write(crate::brand::CONFIG_FILE, "catalog = no\n", 5);
        assert_eq!(ids(&m, &said(&m)), [own]);
    }

    #[test]
    fn a_task_gets_three_at_most() {
        let dir = Folder::new("three");
        let recipe = |n: usize| {
            format!(r#"{{"id": "f{n}", "name": "n{n}", "when": "play {{song}} on player{n}", "said": {{"en": ["play music on player"]}}, "steps": ["key f{n}"]}}"#)
        };
        let many = format!(r#"{{"next": 9, "recipes": [{}]}}"#, (1..=5).map(recipe).collect::<Vec<_>>().join(","));
        let m = dir.open(Os::Linux, &many);
        let words = "play music on the player";
        assert_eq!(ids(&m, words), ["f1", "f2", "f3"]);
        // More words come: the task already has its three.
        let given: Vec<String> = ids(&m, words);
        assert!(m.search(words, None, &given).recipes.is_empty());
        assert_eq!(m.search(words, None, &given[..2]).recipes.len(), 1);
    }

    #[test]
    fn it_can_be_turned_off_and_on_with_the_app_open() {
        let dir = Folder::new("switch");
        let words = "directions to Bilbao on Google Maps";
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}"), &none(), "entry").unwrap();
        let listed = |m: &Memory| m.export()["recipes"].as_array().unwrap().len();
        assert_eq!((ids(&m, words).len(), listed(&m), m.export()["catalog"].clone()), (1, 4, json!(true)));
        dir.write(crate::brand::CONFIG_FILE, "language = es\nCatalog = No   # for now\n", 5);
        assert_eq!((ids(&m, words).len(), listed(&m), m.export()["catalog"].clone()), (0, 1, json!(false)));
        // What the user learned stays.
        assert_eq!(ids(&m, "manda un WhatsApp a Ana"), [own]);
        dir.write(crate::brand::CONFIG_FILE, "catalog = yes\n", 9);
        assert_eq!(ids(&m, words), ["f3"]);
        // The setting of the file the app writes, commented out, is the default one: on.
        dir.write(crate::brand::CONFIG_FILE, "# catalog = no\n", 13);
        assert_eq!(ids(&m, words), ["f3"]);
        let is_on = |value: &str| Wanted::parse(&format!("catalog = {value}")).unwrap().0;
        assert!(["yes", "true", "On", "1", "sí", "perhaps", ""].into_iter().all(is_on));
        assert!(!["no", "false", "Off", "0"].into_iter().any(is_on));
    }

    #[test]
    fn using_and_updating_them_does_not_touch_what_was_learned() {
        let dir = Folder::new("apart");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("send a WhatsApp message to {name}", "manda un WhatsApp a {nombre}"), &none(), "reflection").unwrap();
        let before = std::fs::read(dir.0.join("recipes.json")).unwrap();
        m.record_use(&["f3".to_string()], true, 2);
        m.remove("f2");
        let m = dir.open(Os::Linux, &RECIPES.replace("key mod+f\"", "key mod+k\""));
        assert_eq!(m.search("directions to Bilbao on Google Maps", None, &[]).recipes[0].wins, 1);
        assert_eq!(std::fs::read(dir.0.join("recipes.json")).unwrap(), before);
        // A use of both goes to each one.
        m.record_use(&["f3".to_string(), own.clone()], true, 4);
        let wins = |when: &str| m.export()["recipes"].as_array().unwrap().iter().find(|r| r["when"] == when).unwrap()["wins"].clone();
        assert_eq!((wins("get directions to {place} on Google Maps"), wins("send a WhatsApp message to {name}")), (json!(2), json!(1)));
    }

    #[test]
    fn local_control_lists_them_as_factory() {
        let dir = Folder::new("list");
        let m = dir.open(Os::Linux, RECIPES);
        m.record_use(&["f3".to_string()], true, 2);
        m.remove("f2");
        let all = m.export();
        let number = |r: &Value| m.catalog.entry(r["id"].as_str().unwrap()).map_or(r["id"].to_string(), |e| e.number().to_string());
        let seen: Vec<(String, &str)> =
            all["recipes"].as_array().unwrap().iter().map(|r| (number(r), r["origin"].as_str().unwrap())).collect();
        // Only the ones of this system that are not forgotten.
        assert_eq!(seen, [("f1".to_string(), "factory"), ("f3".to_string(), "factory")]);
        let maps = &all["recipes"][1];
        assert_eq!((maps["wins"].clone(), maps["best_steps"].clone()), (json!(1), json!(2)));
        assert_eq!(maps["when"], "get directions to {place} on Google Maps");
        assert_eq!(maps["said"], "directions to {place} on Google Maps");
        assert_eq!(maps["steps"][0], "key ctrl+l");
        // The one that replaces it is listed in its place.
        m.apply(fixed("f3", "get directions to {place} on Google Maps", "key ctrl+l"), &none(), "entry").unwrap();
        let all = m.export();
        let seen: Vec<String> = all["recipes"].as_array().unwrap().iter().map(number).collect();
        assert_eq!(seen, ["\"r1\"", "f1"]);
    }

    #[test]
    fn the_reflection_knows_which_ones_came_with_the_app() {
        let dir = Folder::new("reflection");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("open the calendar", "abre el calendario"), &none(), "entry").unwrap();
        // The same recipe was given to two tasks of the batch.
        let task = |given: &str| TaskRecord { said: "abre el calendario".into(), given: vec![given.into()], ..TaskRecord::default() };
        let maps = m.search("directions to Bilbao on Google Maps", None, &[]).recipes[0].id.clone();
        let text = reflect::input(&[task(&maps), task(&maps), task(&own)], &m);
        let line = format!("\n{maps}, which came with the app: when get directions to {{place}} on Google Maps;");
        assert_eq!(text.matches(&line).count(), 1, "{text}");
        assert_eq!(text.matches("\nr1: when open the calendar;").count(), 1, "{text}");
        assert!(reflect::instructions(Os::Linux).contains("came with the app"));
    }

    #[test]
    fn the_model_is_not_told_that_this_computer_did_them() {
        let dir = Folder::new("told");
        let m = dir.open(Os::Mac, RECIPES);
        let text = given_text(&m.search("directions to Bilbao on Google Maps", None, &[]).recipes, "Mac").unwrap();
        // The brain takes them out of the history by this start.
        assert!(text.starts_with(RECIPES_LEAD), "{text}");
        assert!(text.contains("on this Mac or tested on others"), "{text}");
        assert!(text.contains("1. When: get directions to {place} on Google Maps. Tested.\n   Steps: key cmd+l | type https://"), "{text}");
        // Seen as one more hint, it goes for the buttons first. And it looks after each line if nobody says how far to go.
        assert!(text.ends_with("A step is one reply: all of its lines together."), "{text}");
        // The first step of many is an address, and in front there may be anything.
        assert!(text.contains("One that opens an address needs a browser in front: open it first."), "{text}");
        // With one of the user only, nothing of this is said.
        let mine = m.apply(learned("open the calendar", "abre el calendario"), &none(), "entry").unwrap();
        let text = given_text(&m.search("abre el calendario", None, &[]).recipes, "Mac").unwrap();
        assert!(!text.contains("ested") && !text.contains("one reply"), "{mine}: {text}");
    }

    /// There, a link goes after the name of its app, and it takes nothing that the user has not said.
    #[test]
    fn an_iphone_is_told_of_no_browser() {
        let dir = Folder::new("iphone");
        let m = dir.open(Os::Mac, RECIPES);
        let text = given_text(&m.search("directions to Bilbao on Google Maps", None, &[]).recipes, "iPhone").unwrap();
        assert!(text.contains("on this iPhone or tested on others") && !text.contains("browser"), "{text}");
        assert!(text.contains(" In a link goes only what the user has said, in the same words. A step is one reply"), "{text}");
    }

    /// What has to be said with one of the catalog takes room too.
    #[test]
    fn one_of_the_catalog_takes_no_place_of_the_ones_of_the_user() {
        let long = |id: &str, chars: usize| Recipe { id: id.into(), when: id.into(), steps: vec!["x".repeat(chars)], ..Recipe::default() };
        let room = GIVEN_CHARS - given_text(&[long("r1", 0), long("r2", 0)], "PC").unwrap().chars().count();
        let own = [long("r1", room / 2), long("r2", room - room / 2)];
        let text = given_text(&own, "PC").unwrap();
        assert_eq!(text.chars().count(), GIVEN_CHARS);
        let factory = Recipe { origin: "factory".into(), ..long("f1", 0) };
        assert_eq!(given_text(&[own[0].clone(), own[1].clone(), factory.clone()], "PC").unwrap(), text);
        // One that does not fit takes no place of a shorter one.
        let text = given_text(&[own[0].clone(), long("r3", GIVEN_CHARS), long("r4", 9)], "PC").unwrap();
        assert!(text.contains("\n1. When: r1.") && text.contains("\n2. When: r4."), "{text}");
        // With room for all of them, it is told how to use the one that is tested.
        let text = given_text(&[own[0].clone(), factory], "PC").unwrap();
        assert!(text.contains("\n1. When: r1.") && text.contains("\n2. When: f1. Tested.") && text.contains("If a tested one fits"), "{text}");
    }

    /// The shortest requests that a way to ask for something stands for: one with each of its words.
    fn in_words(way: &str) -> Vec<String> {
        let mut parts: Vec<Vec<&str>> = vec![];
        for (i, piece) in way.split(['{', '}']).enumerate() {
            let words = piece.split_whitespace().filter(|w| *w != "…").map(|w| w.split('|').filter(|o| !o.is_empty()).collect());
            if i % 2 == 1 { parts.push(vec!["something"]) } else { parts.extend(words) }
        }
        let with = |place: usize, word: usize| {
            let words = parts.iter().enumerate().map(|(i, options)| options[if i == place { word } else { 0 }]);
            words.collect::<Vec<_>>().join(" ")
        };
        parts.iter().enumerate().flat_map(|(place, options)| (0..options.len()).map(move |word| (place, word))).map(|(p, w)| with(p, w)).collect()
    }

    /// What is wrong in a catalog: nothing, in the one of the app.
    fn problems(text: &str) -> Vec<String> {
        problems_of(text, &["windows", "mac", "linux"])
    }

    /// `systems`: where its recipes can be proven.
    fn problems_of(text: &str, systems: &[&str]) -> Vec<String> {
        #[derive(Deserialize)]
        struct Whole {
            next: u64,
            recipes: Vec<Value>,
        }
        #[derive(Deserialize)]
        struct Origin {
            name: String,
            /// `site`: the page itself. `replica`: a local copy of one that asks for an account. `app`: a program.
            tested: String,
            sources: Vec<String>,
            proof: Vec<Proof>,
        }
        #[derive(Deserialize)]
        struct Proof {
            system: String,
            app: String,
            model: String,
            date: String,
            with: Runs,
            without: Runs,
        }
        #[derive(Deserialize)]
        struct Runs {
            runs: u32,
            wins: u32,
            /// Of the runs that went well, in the middle one.
            requests: f64,
            seconds: f64,
        }
        /// The same rule as in `tools/catalog/prove.py`.
        fn better(with: &Runs, without: &Runs) -> bool {
            let rate = |r: &Runs| f64::from(r.wins) / f64::from(r.runs.max(1));
            with.runs >= 3
                && with.wins == with.runs
                && without.runs >= 3
                && (rate(with) > rate(without)
                    || with.requests <= without.requests - 1.0
                    || (with.requests <= without.requests && with.seconds <= without.seconds * 0.85))
        }
        let whole: Whole = match serde_json::from_str(text) {
            Ok(whole) => whole,
            Err(e) => return vec![e.to_string()],
        };
        let number = |id: &str| id.strip_prefix('f').and_then(|n| n.parse::<u64>().ok()).filter(|n| (1..whole.next).contains(n));
        let mut wrong = vec![];
        let mut given: Vec<Recipe> = vec![];
        let (mut ids, mut names) = (HashSet::new(), HashSet::new());
        for value in &whole.recipes {
            let id = value["id"].as_str().unwrap_or("?").to_string();
            let mut say = |what: &str| wrong.push(format!("{id}: {what}"));
            let (r, origin) = match (Written::deserialize(value), Origin::deserialize(value)) {
                (Ok(r), Ok(origin)) => (r, origin),
                (Err(e), _) | (_, Err(e)) => {
                    say(&e.to_string());
                    continue;
                }
            };
            for id in r.replaces.iter().chain([&r.id]) {
                if number(id).is_none() || !ids.insert(id.clone()) {
                    say("its number is not one of its own, below next");
                }
            }
            if !names.insert(origin.name.clone()) {
                say("two with the same name");
            }
            if r.systems.iter().any(|s| !["windows", "mac", "linux"].contains(&s.as_str())) {
                say("a system that is not one");
            }
            if r.when.is_empty() || r.when.len() > WHEN_CHARS || r.app.len() > APP_CHARS {
                say("when or app too long, or empty");
            }
            for language in ["en", "es", "fr", "de", "pt", "it"] {
                let ways = r.said.get(language).map_or(&[][..], |w| w);
                if ways.is_empty() || ways.iter().any(|w| Phrase::new(w).length() < 2) {
                    say(&format!("no way to ask for it in {language}, or one with a single word"));
                }
                // The first one is shown to people.
                if ways.first().is_some_and(|w| w.len() > SAID_CHARS || w.contains(['|', '…'])) {
                    say(&format!("the first way to ask for it in {language} is not one that somebody says"));
                }
                let not: Vec<Not> = r.not.iter().map(|n| Not::new(n)).collect();
                for (way, request) in ways.iter().flat_map(|w| in_words(w).into_iter().map(move |request| (w, request))) {
                    if Phrase::new(way).asked(&Said::new(&request), &not, false).is_none() {
                        say(&format!("nobody finds it with «{request}», from «{way}»"));
                    }
                }
            }
            if r.steps.is_empty() || r.steps.len() > MAX_STEPS || r.avoid.len() > MAX_AVOID {
                say("too many lines, or none");
            }
            for line in r.steps.iter().chain(&r.avoid) {
                if line.is_empty() || line.chars().count() > STEP_CHARS || has_coordinates(line) || line.contains('\n') {
                    say(&format!("a line that is too long or has coordinates: {line}"));
                }
                let is_for = |system: &str| r.systems.is_empty() || r.systems.iter().any(|s| s == system);
                // «win» is the name that the Cmd of a Mac has in all of them: this may be running on another.
                let on_mac = |k: &str| parse_chord(&k.replace("mod+", "cmd+").replace("cmd+", "win+")).is_ok();
                let elsewhere = |k: &str| parse_chord(&k.replace("mod+", "ctrl+")).is_ok();
                let is_one = |k: &str| (!is_for("mac") || on_mac(k)) && (!(is_for("windows") || is_for("linux")) || elsewhere(k));
                // The one of each `key`, wherever it is. The comma of «mod+t,» is of the text, and the one of «shift+,», of the key.
                let words: Vec<&str> = line.split_whitespace().collect();
                let mut keys = words.windows(2).filter(|two| two[0].trim_start_matches('(') == "key").map(|two| two[1]);
                if !keys.all(|k| is_one(k) || is_one(k.trim_end_matches([',', ';', ':', '.', ')']))) {
                    say(&format!("a key that is not one: {line}"));
                }
            }
            // Its button is there to be pressed: the recipe says what it does, and whoever asked for it, whether to press it.
            let is_to_send = ["send ", "publish ", "write and send "].iter().any(|start| r.when.starts_with(start));
            if r.sends != is_to_send || (r.sends && !r.steps.iter().any(|step| ["sends it", "publishes it"].iter().any(|what| step.contains(what)))) {
                say("it sends something, and it does not say so or which button does it");
            }
            if !["site", "replica", "app"].contains(&origin.tested.as_str()) {
                say("it does not say where it was tested");
            }
            if origin.sources.is_empty() || origin.sources.iter().any(|s| !s.starts_with("https://")) {
                say("no source");
            }
            let dated = |p: &Proof| !p.app.is_empty() && !p.model.is_empty() && p.date.len() == 10;
            if origin.proof.is_empty() || !origin.proof.iter().all(|p| dated(p) && better(&p.with, &p.without)) {
                say("not proven: three clean runs out of three, and better than without it");
            }
            if origin.proof.iter().any(|p| !systems.contains(&p.system.as_str())) {
                say("proven on a system that is not one");
            }
            given.push(Entry::new(r, Os::Windows, &RandomState::new()).recipe);
        }
        // Whichever three a task finds, it is given.
        let size = |some: &[Recipe]| given_text(some, "Linux computer").map_or(usize::MAX, |text| text.chars().count());
        given.sort_by_key(|r| std::cmp::Reverse(size(std::slice::from_ref(r))));
        given.truncate(MAX_GIVEN);
        let text = given_text(&given, "Linux computer").unwrap_or_default();
        if !given.is_empty() && !text.contains(&format!("\n{}. When: ", given.len())) {
            wrong.push("the longest ones do not fit together in what a task is given".into());
        }
        wrong
    }

    /// A recipe that has everything.
    const GOOD: &str = r#"{"next": 2, "recipes": [{"id": "f1", "name": "open-files", "when": "open the {place} files",
        "said": {"en": ["open my files"], "es": ["abre mis archivos"], "fr": ["ouvre mes fichiers"], "de": ["öffne meine Dateien"],
                 "pt": ["abre meus arquivos"], "it": ["apri i miei file"]},
        "steps": ["key mod+l", "type {place}\\n"], "tested": "site", "sources": ["https://example.org/keys"],
        "proof": [{"system": "linux", "app": "0.2.1", "model": "m", "date": "2026-12-23",
                   "with": {"runs": 3, "wins": 3, "requests": 2, "seconds": 5.0},
                   "without": {"runs": 3, "wins": 3, "requests": 3, "seconds": 5.0}}]}]}"#;

    #[test]
    fn what_is_wrong_in_a_catalog_is_seen() {
        assert_eq!(problems(GOOD), Vec::<String>::new());
        for (from, to, what) in [
            (r#""next": 2"#, r#""next": 1"#, "below next"),
            (r#""id": "f1","#, r#""id": "f1", "replaces": ["f1"],"#, "below next"),
            (r#""id": "f1","#, r#""id": "f1", "systems": ["bsd"],"#, "a system"),
            (r#""abre mis archivos""#, r#""archivos""#, "in es"),
            (r#""it": ["apri i miei file"]"#, r#""it": []"#, "in it"),
            ("key mod+l", "key mod+nothing", "a key"),
            ("key mod+l", "if it is not open: key mod+t, then key mod+nothing", "a key"),
            (r"type {place}\\n", "type {place}, key retrun", "a key"),
            ("key mod+l", "click 100 200", "coordinates"),
            (r#""steps": ["#, r#""steps": ["wait 1", "wait 2", "wait 3", "wait 4", "wait 5", "#, "too many"),
            ("https://example.org/keys", "somebody said so", "no source"),
            (r#""wins": 3, "requests": 2"#, r#""wins": 2, "requests": 2"#, "not proven"),
            (r#""requests": 3"#, r#""requests": 2"#, "not proven"),
            (r#""steps": ["#, r#""stairs": ["#, "missing field"),
            (r#""when": "open the {place} files""#, r#""when": "send the {place} files""#, "it sends"),
            (r#""steps": ["#, r#""sends": true, "steps": ["#, "it sends"),
        ] {
            assert!(GOOD.contains(from), "{from}");
            let found = problems(&GOOD.replacen(from, to, 1));
            assert!(found.len() == 1 && found[0].contains(what), "{to}: {found:?}");
        }
    }

    #[test]
    fn three_that_do_not_fit_together_are_seen() {
        let with_steps = |steps: usize| {
            let mut all: Value = serde_json::from_str(GOOD).unwrap();
            let one = |n: usize| {
                let mut r = all["recipes"][0].clone();
                (r["id"], r["name"], r["steps"]) = (json!(format!("f{n}")), json!(format!("open-{n}")), json!(vec!["x".repeat(140); steps]));
                r
            };
            let recipes: Vec<Value> = (1..=4).map(one).collect();
            (all["next"], all["recipes"]) = (json!(5), json!(recipes));
            problems(&all.to_string())
        };
        assert_eq!(with_steps(2), Vec::<String>::new());
        assert_eq!(with_steps(4), ["the longest ones do not fit together in what a task is given"]);
    }

    #[test]
    fn the_catalog_of_the_app_is_right() {
        assert_eq!(problems(OF_THE_APP), Vec::<String>::new());
    }

    /// All that they can lack is their proof, and that is seen before paying for it.
    #[test]
    fn the_ones_that_wait_could_go_in() {
        for waiting in [include_str!("../../../tools/catalog/pending.json"), include_str!("../../../tools/catalog/phone/pending.json")] {
            let wrong: Vec<String> = problems(&as_if_they_were_in(waiting)).into_iter().filter(|w| !w.contains("not proven")).collect();
            assert_eq!(wrong, Vec::<String>::new());
        }
    }

    /// These recipes that wait, each one with a number.
    fn as_if_they_were_in(waiting: &str) -> String {
        let mut waiting: Value = serde_json::from_str(waiting).unwrap();
        let recipes = waiting["recipes"].as_array_mut().unwrap();
        for (n, r) in recipes.iter_mut().enumerate() {
            r["id"] = json!(format!("f{}", n + 1));
            r["proof"] = json!([]);
        }
        waiting["next"] = json!(recipes.len() + 1);
        waiting.to_string()
    }

    #[test]
    fn the_catalog_of_the_iphone_is_right() {
        assert_eq!(problems_of(include_str!("../../phone/catalog.json"), &["iphone"]), Vec::<String>::new());
    }

    /// What a finger cannot do is in none of its steps, and what ends a reply ends the step.
    #[test]
    fn the_ones_of_the_iphone_are_for_a_finger() {
        let both = [include_str!("../../phone/catalog.json"), include_str!("../../../tools/catalog/phone/pending.json")];
        let whole: Vec<Value> = both.iter().map(|text| serde_json::from_str(text).unwrap()).collect();
        for r in whole.iter().flat_map(|w| w["recipes"].as_array().unwrap()) {
            assert!(r.get("systems").is_none(), "{}: a phone is none of them", r["name"]);
            for step in r["steps"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()) {
                let of_a_computer = ["mod+", "ctrl+", "key ", "right click", "mouse", "window"].iter().any(|w| step.contains(w));
                assert!(!of_a_computer, "{}: {step}", r["name"]);
                assert!(!step.contains("open_app ") || !step.contains("; "), "{}: {step}", r["name"]);
            }
        }
    }

    /// The ones of the iPhone that go with the app and the ones that wait for somebody who has one: together, as they would be.
    #[test]
    fn what_anybody_asks_an_iphone_finds_its_recipe_and_no_other() {
        let mut whole: Value = serde_json::from_str(include_str!("../../phone/catalog.json")).unwrap();
        let waiting: Value = serde_json::from_str(&as_if_they_were_in(include_str!("../../../tools/catalog/phone/pending.json"))).unwrap();
        for r in waiting["recipes"].as_array().unwrap() {
            let mut r = r.clone();
            r["id"] = json!(format!("f9{}", &r["id"].as_str().unwrap()[1..]));
            whole["recipes"].as_array_mut().unwrap().push(r);
        }
        let whole = whole.to_string();
        let tasks: Value = serde_json::from_str(include_str!("../../../tools/catalog/phone/tasks.json")).unwrap();
        let filled = |text: &str| text.replace("{me}", "Laura Gil").replace("{code}", "4821");
        let mut tested = vec![];
        for (name, task) in tasks.as_object().unwrap() {
            tested.extend(task["say"].as_array().unwrap().iter().map(|s| (name.as_str(), filled(s["text"].as_str().unwrap()))));
        }
        let tested: Vec<(&str, &str)> = tested.iter().map(|(name, text)| (*name, text.as_str())).collect();
        let lines = include_str!("../../../tools/catalog/phone/requests.txt").lines().filter(|l| !l.starts_with('#'));
        let all: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once('|')).collect();
        let wrong = |requests: &[(&str, &str)], missed_too: bool| -> Vec<String> {
            let mut found = finds_in(&whole, Os::Mac, requests);
            found.retain(|(found, its_own, _)| found != its_own && (missed_too || !found.is_empty()));
            found.iter().map(|(found, its_own, what)| format!("{what} finds {found:?}, not {its_own:?}")).collect()
        };
        assert_eq!(wrong(&tested, true), Vec::<String>::new());
        assert_eq!(wrong(&all, false), Vec::<String>::new());
        let (missed, theirs) = (wrong(&all, true), all.iter().filter(|(name, _)| *name != "-").count());
        println!("{} of {theirs} do not find theirs:\n{}", missed.len(), missed.join("\n"));
        assert!(theirs > 100 && missed.len() * 20 < theirs, "{} of {theirs}:\n{}", missed.len(), missed.join("\n"));
    }

    fn finds(os: Os, requests: &[(&str, &str)]) -> Vec<(Vec<String>, Vec<String>, String)> {
        finds_in(OF_THE_APP, os, requests)
    }

    /// What a catalog finds with each request, and what it should: the names of the recipes. On a Mac, where the shortcuts
    /// are others, the one for the same task has the name with `-mac`.
    fn finds_in(whole: &str, os: Os, requests: &[(&str, &str)]) -> Vec<(Vec<String>, Vec<String>, String)> {
        let catalog = Catalog::parse(whole, os).unwrap();
        let whole: Value = serde_json::from_str(whole).unwrap();
        let task = |name: &str| name.trim_end_matches("-mac").to_string();
        let names: HashMap<&str, String> =
            whole["recipes"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap(), task(r["name"].as_str().unwrap()))).collect();
        let here: HashSet<&String> = catalog.entries().iter().map(|e| &names[e.number()]).collect();
        let one = |(name, words): &(&str, &str)| {
            let found = catalog.search(words, None).iter().map(|(_, e)| names[e.number()].clone()).collect();
            (found, Some(task(name)).filter(|n| here.contains(n)).into_iter().collect(), format!("{os:?}: «{words}»"))
        };
        requests.iter().map(one).collect()
    }

    #[test]
    fn the_sentences_that_a_recipe_is_tested_with_find_it() {
        let tasks: Value = serde_json::from_str(include_str!("../../../tools/catalog/tasks.json")).unwrap();
        let mut all = vec![];
        for (name, task) in tasks.as_object().unwrap() {
            all.extend(task["say"].as_array().unwrap().iter().map(|s| (name.as_str(), s["text"].as_str().unwrap())));
        }
        for os in [Os::Windows, Os::Mac, Os::Linux] {
            for (found, its_own, what) in finds(os, &all) {
                assert_eq!(found, its_own, "{what}");
            }
        }
    }

    #[test]
    fn what_anybody_asks_finds_its_recipe_and_no_other() {
        let lines = include_str!("../../../tools/catalog/requests.txt").lines().filter(|l| !l.starts_with('#'));
        let all: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once('|')).collect();
        assert!(all.len() > 1000);
        for os in [Os::Windows, Os::Mac, Os::Linux] {
            let (mut asked, mut missed) = (0, vec![]);
            for (found, its_own, what) in finds(os, &all) {
                // Out of place it is worse than none.
                assert!(found.is_empty() || found == its_own, "{what} finds {found:?}, not {its_own:?}");
                asked += its_own.len();
                if found != its_own {
                    missed.push(what);
                }
            }
            println!("{} of {asked} do not find theirs:\n{}", missed.len(), missed.join("\n"));
            // Nobody can write all the ways to ask for something.
            assert!(missed.len() * 20 < asked, "{} of {asked}:\n{}", missed.len(), missed.join("\n"));
        }
    }

    /// The keys of a player are many recipes in one: whoever learned one of them still needs the others.
    #[test]
    fn what_was_learned_for_one_case_hides_none_of_the_app() {
        for (when, said, words, same, other) in [
            ("skip the intro on Netflix", "salta la intro en Netflix", "Salta la intro en Netflix", "Skip the intro on Netflix", "Pausa Netflix"),
            ("turn on the subtitles of the YouTube video", "pon los subtítulos en YouTube", "Pon los subtítulos en YouTube",
             "Turn on the subtitles of the YouTube video", "Pon YouTube a pantalla completa"),
            ("number the pages of a Google Doc", "numera las páginas de mi Google Doc", "Numera las páginas de mi Google Doc",
             "Number the pages of my Google Doc", "Descarga mi Google Doc en PDF"),
            ("put Chrome in dark mode", "pon Chrome en modo oscuro", "Pon Chrome en modo oscuro", "Put Chrome in dark mode", "Pon Chrome en modo claro"),
            ("send the monthly report to the accountant with Gmail", "manda el informe mensual a la gestoría con Gmail",
             "Manda el informe mensual a la gestoría con Gmail", "Send the monthly report to the accountant with Gmail",
             "Manda un correo con Gmail a Ana diciendo que ya voy"),
        ] {
            let dir = Folder::new("one-case");
            let m = dir.open(Os::Linux, OF_THE_APP);
            let its_own = ids(&m, other);
            assert_eq!(its_own.len(), 1, "{other}");
            let own = m.apply(learned(when, said), &none(), "reflection").unwrap();
            for words in [words, same] {
                assert_eq!(ids(&m, words), std::slice::from_ref(&own), "{words}");
            }
            assert_eq!(ids(&m, other).last(), its_own.last(), "{other}, having learned to {when}");
        }
    }

    /// One word more is another task: a voice message is not sent with the steps of a message.
    #[test]
    fn what_was_learned_for_a_nearby_task_hides_none_of_the_app() {
        for (when, said, words) in [
            ("send a WhatsApp voice message to {name}", "manda un audio de WhatsApp a {nombre}", "Manda un WhatsApp a Ana diciendo que llego tarde"),
            ("send a WhatsApp message with a photo to {name}", "manda la foto a {nombre} por WhatsApp", "Manda un WhatsApp a Ana diciendo que llego tarde"),
            ("send a WhatsApp message to the group {group}", "escribe en el grupo {grupo} de WhatsApp", "Send a WhatsApp to Ana saying that I am late"),
            ("forward a WhatsApp message to {name}", "reenvía el mensaje de WhatsApp a {nombre}", "Manda un WhatsApp a Ana diciendo que llego tarde"),
            ("write and send an email with an attachment with Gmail", "manda un correo con el archivo adjunto con Gmail", "Escribe un correo con Gmail a Ana diciendo que llego tarde"),
            ("write an email draft in Gmail", "deja un borrador en Gmail para {nombre}", "Escribe un correo con Gmail a Ana diciendo que llego tarde"),
            ("create a shared folder in Google Drive", "crea una carpeta compartida en Google Drive", "Crea una carpeta en Google Drive que se llame Facturas"),
            ("delete a folder in Google Drive", "borra la carpeta {nombre} de Google Drive", "Crea una carpeta en Google Drive que se llame Facturas"),
            ("add a weekly {event} to Google Calendar", "pon {evento} todas las semanas en Google Calendar", "Pon cena con Ana el viernes en Google Calendar"),
            ("save the web page that is open as a PDF in landscape", "guarda la página en PDF en horizontal", "Guarda esta página en PDF"),
            ("look for a hotel with a pool in {city} for some dates", "busca un hotel con piscina en {ciudad}", "Busca un hotel en Roma"),
            ("play {song} on YouTube Music", "pon {canción} en YouTube Music", "Pon Bohemian Rhapsody en YouTube"),
            ("create a Google Doc, with its name, its text and an image", "crea un documento de Google con una imagen", "Crea un documento de Google que se llame Notas"),
        ] {
            let dir = Folder::new("nearby");
            let m = dir.open(Os::Linux, OF_THE_APP);
            let its_own = m.search(words, None, &[]).recipes.remove(0);
            let own = m.apply(learned(when, said), &none(), "reflection").unwrap();
            assert!(m.search(words, None, &[]).recipes.iter().any(|r| r.id == its_own.id), "{words}, having learned to {when}");
            // Nor is it hidden when it was written with its id, to correct it.
            assert!(m.remove(&own));
            m.apply(fixed(&its_own.id, when, "key ctrl+k"), &none(), "reflection").unwrap();
            assert!(m.search(words, None, &[]).recipes.iter().any(|r| r.id == its_own.id), "{words}, having corrected it to {when}");
        }
    }

    /// To say who it is for, or how it is called, is not to say that it is another task.
    #[test]
    fn a_correction_in_other_words_is_still_the_correction() {
        for (when, words) in [
            ("send a message to {name} on WhatsApp", "Manda un WhatsApp a Ana diciendo que llego tarde"),
            ("send a WhatsApp message to {name} saying {text}", "Manda un WhatsApp a Ana diciendo que llego tarde"),
            ("send an email from Gmail to {address}", "Escribe un correo con Gmail a Ana diciendo que llego tarde"),
            ("write an email in Gmail with its subject and its text", "Escribe un correo con Gmail a Ana diciendo que llego tarde"),
            ("create a folder in Google Drive named {name}", "Crea una carpeta en Google Drive que se llame Facturas"),
            ("create a new Google Doc with a title", "Crea un documento de Google que se llame Notas"),
            ("add an event to Google Calendar", "Pon cena con Ana el viernes en Google Calendar"),
            ("save this web page as a PDF", "Guarda esta página en PDF"),
            ("find a hotel in {city}", "Busca un hotel en Roma"),
            ("play a song on YouTube", "Pon Bohemian Rhapsody en YouTube"),
            ("play {video} on YouTube", "Pon Bohemian Rhapsody en YouTube"),
            ("start a Google Meet", "Crea un Google Meet"),
            ("make a new Google Sheet with data", "Crea una hoja de cálculo de Google"),
        ] {
            let dir = Folder::new("in-other-words");
            let m = dir.open(Os::Linux, OF_THE_APP);
            let its_own = m.search(words, None, &[]).recipes.remove(0);
            let own = m.apply(fixed(&its_own.id, when, "key ctrl+k"), &none(), "reflection").unwrap();
            assert_eq!(ids(&m, words), [own], "{words}, having corrected it to {when}");
        }
    }

    /// While the user speaks: next to what takes looking for it in all that was learned, it cannot be noticed. Not even when
    /// all of it is about the same app.
    /// Whoever adds something else to do, or how to do it, still wants the first thing.
    #[test]
    fn one_that_was_given_leaves_only_when_it_is_not_wanted_any_more() {
        let dir = Folder::new("given");
        let m = dir.open(Os::Windows, OF_THE_APP);
        let lines = include_str!("../../../tools/catalog/requests.txt").lines().filter(|l| !l.starts_with('#'));
        let asked: Vec<&str> = lines.filter_map(|l| l.split_once('|')).filter(|(n, _)| *n != "-").map(|(_, words)| words).collect();
        let given: Vec<(&str, Vec<String>)> = asked.iter().step_by(7).map(|&first| (first, ids(&m, first))).filter(|(_, ids)| !ids.is_empty()).collect();
        let leave = |more: &str| -> Vec<String> {
            let left = |(first, ids): &&(&str, Vec<String>)| !m.unfit(&format!("{first} {more}"), ids).is_empty();
            given.iter().filter(left).map(|(first, _)| first.to_string()).collect()
        };
        for more in [
            "y luego abre la calculadora", "y después recuérdame llamar a Ana", "y apúntalo en mi lista", "y no cierres la ventana", "gracias",
            "and then open the calculator", "and then remind me to call Ana", "and put it on my list", "and don't touch anything else",
        ] {
            assert_eq!(leave(more), Vec::<String>::new(), "{more}");
        }
        for (first, more) in [
            // Not to be done, or not this way.
            ("escribe un correo a ana@example.com con Gmail", "y no lo mandes"),
            ("escribe un correo a ana@example.com con Gmail y mándalo", "y adjunta el informe"),
            ("text Laura on WhatsApp that I'm running late", "and then don't send it"),
            ("escribe un correo a ana@example.com con Gmail", "y ábrelo. No, espera"),
            // It was a reminder from the beginning.
            ("recuérdame mandarle un WhatsApp a Laura diciendo que llego tarde", "y abre la calculadora"),
        ] {
            let given = ids(&m, first.trim_start_matches("recuérdame "));
            assert!(!given.is_empty(), "{first}");
            assert_eq!(m.unfit(&format!("{first} {more}"), &given).len(), given.len(), "{first} {more}");
        }
    }

    #[test]
    fn looking_in_the_catalog_takes_no_time_next_to_many_learned_ones() {
        let dir = Folder::new("speed");
        let recipe = |n: usize| {
            let (when, said) = (format!("do thing number{n} with the tool{} of WhatsApp", n % 37), format!("haz la cosa número{n} de WhatsApp"));
            json!({"id": format!("r{n}"), "when": when, "said": said, "app": "chrome", "steps": ["key ctrl+l", "type {what}", "click the first one"]})
        };
        let many: Vec<Value> = (1..=MAX_RECIPES).map(recipe).collect();
        std::fs::write(dir.0.join("recipes.json"), json!({"recipes": many}).to_string()).unwrap();
        let with_it = Memory::load(dir.0.join("recipes.json"), Os::Linux);
        let without = Memory::load_with(dir.0.join("recipes.json"), Os::Linux, Catalog::default());
        let took = |m: &Memory, finds: usize| {
            let found = m.search("send a WhatsApp message to Ana to tell her that I will be late", Some("chrome"), &[]);
            assert_eq!(found.recipes.len(), finds);
            found.micros
        };
        // One after the other and the best of each, so that what else the computer is doing does not count. When it does a lot, a
        // few of each say nothing: only what goes on being slower is.
        let (mut best, mut before) = (u64::MAX, u64::MAX);
        for round in 0..300 {
            best = best.min(took(&with_it, 1));
            before = before.min(took(&without, 0));
            if round >= 15 && best < before * 3 / 2 {
                return;
            }
        }
        panic!("{best} µs with the catalog, {before} without it");
    }

    /// Each `…` of a phrase can be any number of words: with some of them, the time grows with the cube of the length.
    #[test]
    fn it_does_not_take_long_to_look_at_a_long_dictation() {
        let catalog = Catalog::of_the_app(Os::Linux);
        let words = "send the message to Ana with Gmail and write another document on YouTube, open the page as a PDF ";
        let long = format!("Write an email in Gmail to ana@example.com saying {}", words.repeat(250));
        let started = Instant::now();
        let found = catalog.search(&long, None);
        assert!(started.elapsed().as_millis() < 2000, "{} ms", started.elapsed().as_millis());
        assert_eq!(found.iter().map(|(_, e)| e.recipe.when.contains("Gmail")).collect::<Vec<_>>(), [true]);
        // What is said at the end still counts.
        assert!(catalog.search(&format!("{long}, but don't send it yet"), None).is_empty());
    }

    #[test]
    fn a_catalog_that_cannot_be_read_is_not_one() {
        assert!(Catalog::parse("{", Os::Linux).is_none());
        // One wrong recipe does not take the others with it.
        let text = RECIPES.replace(r#""steps": ["click the plus next to the message box"]"#, r#""steps": "click""#);
        let dir = Folder::new("wrong");
        assert_eq!(ids(&dir.open(Os::Linux, &text), "directions to Bilbao on Google Maps"), ["f3"]);
    }

    /// Of these requests, the ones that do not find the recipe that is theirs, or that find another one too.
    fn lost(its_own: &str, requests: &[&str]) -> Vec<String> {
        let requests: Vec<_> = requests.iter().map(|request| (its_own, *request)).collect();
        let lost = finds(Os::Linux, &requests).into_iter().filter(|(found, its_own, _)| found != its_own);
        lost.map(|(found, _, what)| format!("{what} finds {found:?}")).collect()
    }

    /// Only with one of the words that say so: it is for everybody to see.
    #[test]
    fn who_asks_to_publish_finds_how() {
        assert_eq!(lost("social-post", &[
            "Post good morning everyone on X",
            "Publish on Threads that we're closed on Monday",
            "Open X and post that we're closed",
            "Post a tweet saying that we're closed",
            "Tweet it was a great day",
            "Publica en X que cerramos el lunes",
            "Postea en Threads que cerramos el lunes",
            "Publica un tuit diciendo que cerramos el lunes",
            "Tuitea que abrimos el sábado",
            "Publica en X que mañana a las nueve abrimos",
            "Abre X y publica que cerramos",
            "Publie sur X que nous sommes fermés lundi",
            "Tweete bonne année à tous",
            "Ouvre X et publie que nous sommes fermés",
            "Poste auf X, dass wir am Montag zu haben",
            "Kannst du auf X posten, dass wir am Montag zu haben",
            "Öffne X und poste, dass wir zu haben",
            "Publica no X que fechamos na segunda",
            "Abre o X e publica que fechamos",
            "Pubblica su X che lunedì siamo chiusi",
            "Apri X e pubblica che siamo chiusi",
        ]), Vec::<String>::new());
    }

    /// The ones of these requests that find a recipe, said also with the other apps that send a message.
    fn sent(requests: &[&str]) -> Vec<String> {
        let of_all = requests.iter().flat_map(|request| ["Instagram", "Messenger", "WhatsApp"].map(|app| request.replace("Instagram", app)));
        let of_all: Vec<String> = of_all.collect::<HashSet<_>>().into_iter().collect();
        lost("-", &of_all.iter().map(String::as_str).collect::<Vec<_>>())
    }

    const NOTHING: Vec<String> = vec![];

    /// What is sent or published cannot be called back, and the steps of its recipe end with the button that does it.
    #[test]
    fn who_takes_back_what_was_to_be_sent_is_not_told_how_to_send_it() {
        assert_eq!(sent(&[
            "Publica en X que cerramos el lunes, no, espera", "Publica en X que cerramos el lunes, no espera", "Publica en X que cerramos el lunes, bueno no",
            "Publica en X que cerramos el lunes, cancela", "Publica en X que cerramos el lunes, no lo hagas", "Post on X that we're closed on Monday, no wait",
            "Post on X that we're closed on Monday, nevermind", "Post on X that we're closed on Monday, on second thought no",
            "Tweet that we're closed on Monday, no wait", "Publie sur X que nous sommes fermés lundi, non attends",
            "Publie sur X que nous sommes fermés lundi, finalement non", "Poste auf X, dass wir am Montag zu haben, nein warte",
            "Poste auf X, dass wir am Montag zu haben, doch nicht", "Publica no X que fechamos na segunda, não, espera",
            "Publica no X que fechamos na segunda, esquece", "Pubblica su X che lunedì siamo chiusi, no aspetta",
            "Pubblica su X che lunedì siamo chiusi, lascia perdere",
            "Escribe a Ana por Instagram que llego tarde, no, espera", "Escribe a Ana por Instagram que llego tarde, bueno no",
            "Escribe a Ana por Instagram que llego tarde, no mejor la llamo", "Escribe a Ana por Instagram que llego tarde, cancela",
            "Text Ana on Instagram that I'm late, no wait", "Text Ana on Instagram that I'm late, nevermind", "Text Ana on Instagram that I'm late, actually no",
            "Écris à Julie sur Instagram que je suis en retard, non attends", "Écris à Julie sur Instagram que je suis en retard, laisse tomber",
            "Schreib Lena auf Instagram, dass ich zu spät komme, nein warte", "Schreib Lena auf Instagram, dass ich zu spät komme, vergiss es",
            "Escreve à Rita no Instagram que chego tarde, não, espera", "Escreve à Rita no Instagram que chego tarde, esquece",
            "Scrivi a Giulia su Instagram che arrivo tardi, no aspetta", "Scrivi a Giulia su Instagram che arrivo tardi, lascia stare",
            "Manda un correo a ana@example.com con Gmail diciendo que voy. Uy, cancela",
            "Send an email to ana@example.com with Gmail saying that I'm coming, no wait",
            "Publica en X que cerramos el lunes, he cambiado de idea", "Publica en X que cerramos el lunes, borra eso", "Tweet that we're closed on Monday, hold on",
            "Post on X that we're closed on Monday, I've changed my mind", "Text Ana on WhatsApp that I'm late. Oh no. Delete that.",
            "Écris à Julie sur WhatsApp que je suis en retard, j'ai changé d'avis", "Publie sur X que nous sommes fermés lundi, en fait non",
            "Schreib Lena auf WhatsApp, dass ich zu spät komme, warte mal", "Poste auf X, dass wir am Montag zu haben, ach lass",
            "Escreve à Rita no WhatsApp que chego tarde, mudei de ideias", "Publica no X que fechamos na segunda, deixa estar",
            "Scrivi a Giulia su WhatsApp che arrivo tardi, ho cambiato idea", "Pubblica su X che lunedì siamo chiusi, come non detto",
        ]), NOTHING);
    }

    #[test]
    fn what_is_to_be_sent_later_is_not_sent_now() {
        assert_eq!(sent(&[
            "Publica en X esta noche a las diez que empieza el directo", "Publica en X el lunes que abrimos", "Publica en X dentro de dos horas que abrimos",
            "Publica en X cuando yo te diga que abrimos", "Publica en X que cerramos el lunes, pero todavía no", "Post on X tonight at ten that we're live",
            "Post on X in two hours that we're open", "Tweet tonight that we're live", "Post on X that we're closed on Monday, but not yet",
            "Publie ce soir sur X que nous sommes en direct", "Publie sur X que nous sommes fermés lundi, mais pas encore",
            "Poste heute Abend auf X, dass wir live sind", "Poste auf X, dass wir am Montag zu haben, aber noch nicht",
            "Publica hoje à noite no X que estamos em direto", "Publica no X que fechamos na segunda, mas ainda não",
            "Pubblica stasera su X che siamo in diretta", "Pubblica su X che lunedì siamo chiusi, ma non ancora",
            "Escribe mañana a Ana por Instagram que llego tarde", "Escribe a Ana por Instagram esta noche que llego tarde",
            "Escribe a Ana por Instagram cuando yo te diga", "Escribe a Ana por Instagram que cerramos, pero todavía no",
            "Text Ana on Instagram tomorrow at eight that I'm late", "Text Ana on Instagram when I tell you", "Text Ana on Instagram that I'm late, but not yet",
            "Écris à Julie sur Instagram demain à huit heures que je suis en retard", "Schreib Lena auf Instagram, dass ich zu spät komme, aber noch nicht",
            "Escreve à Rita no Instagram amanhã às oito que chego tarde", "Scrivi a Giulia su Instagram domani alle otto che arrivo tardi",
            "Mañana a las ocho, escribe a Ana por Instagram que llego tarde",
            "Escribe a Ana por Instagram más tarde",
            "Escreve à Rita no Instagram mais tarde que chego às oito",
            "Open Instagram and text Ana tomorrow at eight that I'm late",
            "Open Instagram and text Ana tomorrow at eight",
            "Cuando llegue a casa, escribe a Ana por Instagram que ya estoy",
            "Escribe a Ana por Instagram que llego tarde y mándalo a las ocho",
            "Text Ana on Instagram that I'm late, but only after lunch",
            "Text Ana on Instagram that I'm late and send it at half past six",
            "Écris à Julie sur Instagram que je suis en retard, mais seulement quand je serai parti",
            "Schreib Lena auf Instagram, dass ich zu spät komme, aber erst um acht",
            "Manda un correo a ana@example.com con Gmail el lunes a primera hora diciendo que voy",
            "Publica en X que cerramos el lunes, mándalo a las ocho", "Post on X that we're closed on Monday, first thing tomorrow",
            "Publica en X que cerramos el lunes, pero luego", "Post on X that we're closed on Monday, for tomorrow",
            "Écris à Julie sur WhatsApp que je suis en retard, envoie-le quand je te le dis",
            "Écris à Julie sur WhatsApp que je suis en retard, envoie-le dans une heure", "Publie sur X que nous sommes fermés lundi, dans une demi-heure",
            "Publie sur X que nous sommes fermés lundi, dans un quart d'heure", "Schreib Lena auf WhatsApp, dass ich zu spät komme, schick es in zehn Minuten",
            "Poste auf X, dass wir zu haben, in ein paar Minuten", "Escribe a Ana por WhatsApp que llego tarde, mándalo en un cuarto de hora",
            "Pubblica su X che lunedì siamo chiusi, tra un quarto d'ora", "Ask Ana on WhatsApp when I tell you", "Ask Ana on WhatsApp when I get home if she is coming",
            "Ask Ana on WhatsApp once I'm home what she wants for dinner", "Pregúntale a Ana por WhatsApp cuando te lo pida",
            "Pregúntale a Ana por WhatsApp cuando yo llegue a casa qué quiere cenar", "Demande à Julie sur WhatsApp quand je rentre ce qu'elle veut manger",
            "Pergunta à Rita no WhatsApp quando eu chegar a casa o que quer jantar",
        ]), NOTHING);
    }

    #[test]
    fn who_wants_to_see_it_first_or_to_send_it_themselves_is_not_told_to_send_it() {
        assert_eq!(sent(&[
            "Publica en X que cerramos el lunes, pero déjame leerlo antes", "Publica en X que cerramos el lunes, pero no le des al botón",
            "Publica en X que cerramos el lunes y espera a que te diga que sí", "Post on X that we're closed on Monday, but let me read it first",
            "Post on X that we're closed on Monday, but don't hit post", "Post on X that we're closed on Monday, but wait for my OK",
            "Publie sur X que nous sommes fermés lundi, mais laisse-moi le lire avant",
            "Poste auf X, dass wir am Montag zu haben, aber lass es mich vorher lesen", "Publica no X que fechamos na segunda, mas deixa-me ler antes",
            "Pubblica su X che lunedì siamo chiusi, ma fammelo leggere prima",
            "Open X and I'll post it myself", "Open X and let me post", "I'm posting on X, turn the music down", "Abre X y publicar lo hago yo",
            "Publica en X que cerramos el lunes, mejor lo publico yo", "Post on X that we're closed on Monday, I'll do it myself",
            "Ouvre X et je publie moi-même", "Öffne X und ich poste selbst", "Ich will selbst auf X posten, mach es nur auf",
            "Escribe a Ana por Instagram que llego tarde, pero no pulses enviar", "Escribe a Ana por Instagram que llego tarde y ya lo envío yo",
            "Escribe a Ana por Instagram que llego tarde y espera a que lo lea", "Escribe a Ana por Instagram que llego tarde y muéstramelo",
            "Text Ana on Instagram that I'm late but don't hit send", "Text Ana on Instagram that I'm late but let me read it first",
            "Text Ana on Instagram that I'm late and show it to me first", "Write Ana a message on Instagram, I'll send it myself",
            "Écris à Julie sur Instagram que je suis en retard mais montre-le-moi avant",
            "Schreib Lena auf Instagram, dass ich zu spät komme, aber zeig es mir vorher",
            "Schreib Lena auf Instagram, dass ich zu spät komme, aber noch nicht abschicken", "Escreve à Rita no Instagram que chego tarde mas mostra-me antes",
            "Scrivi a Giulia su Instagram che arrivo tardi ma fammelo vedere prima", "Scrivi a Giulia su Instagram che arrivo tardi ma non premere invio",
            "Open Instagram and I'll text Ana", "Ouvre Instagram et j'écris à Julie",
            "Publica en X que cerramos y déjamelo escrito", "Poste auf X, dass wir zu haben, aber schick es nicht ab",
            "Poste auf X, dass wir zu haben, ohne es abzuschicken",
            "Escribe un borrador a Ana por Instagram", "Text Ana on Instagram that I'm late, just a draft", "Écris un brouillon à Julie sur Instagram",
            "Schreib Lena auf Instagram, dass ich komme, ohne es abzuschicken", "Schreib einen Entwurf an Lena auf Instagram",
            "Escreve um rascunho para a Rita no Instagram", "Scrivi una bozza a Giulia su Instagram",
            "Escribe un correo a ana@example.com con Gmail diciendo que voy, pero la envío yo",
            "Write an email to ana@example.com with Gmail saying that I'm coming and leave it open, I'll press send",
            "Publica en X que cerramos el lunes, no lo mandes", "Post on X that we're closed on Monday, don't send it", "Publie sur X que nous sommes fermés, ne l'envoie pas",
            "Text Ana on WhatsApp that I'm late, make sure not to send it", "Text Ana on WhatsApp that I'm late be careful not to send it yet",
            "Write an email to ana@example.com with Gmail but I'd prefer not to send it yet", "Post on X that we're closed on Monday, and not to post it yet",
            "Write an email to ana@example.com with Gmail don't send the thing yet", "Write an email to ana@example.com with Gmail I'll press send",
            "Escribe un correo a ana@example.com con Gmail yo le doy a enviar", "Escribe un correo a ana@example.com con Gmail yo mismo lo envío",
            "Text Ana on Messenger I'll press send", "Publica en X que cerramos el lunes, prefiero que no lo publiques",
            "Write an email to ana@example.com with Gmail not to send it yet", "Text Ana on WhatsApp that I'm late, tell it not to send it",
            "Gmail don't send the email to Ana", "WhatsApp don't send the message to Ana", "Text Ana on WhatsApp that I'm late, and I ask please not to send it",
            "Write an email to ana@example.com with Gmail I'll send it to her myself", "Escribe un correo a ana@example.com con Gmail yo le doy mañana",
            "Escribe un correo a ana@example.com con Gmail yo le doy cuando llegue",
            "Schreib Lena auf WhatsApp, dass ich zu spät komme, aber frag mich bitte vorher", "Publica no X que fechamos na segunda, mas quero vê-lo antes",
            "Publica en X que cerramos el lunes, pregúntame antes", "Post on X that we're closed on Monday and ask me first",
            "Text Ana on WhatsApp that I'm late, but read it to me before", "Post on X that we're closed on Monday, just write it",
            "Écris à Julie sur WhatsApp que je suis en retard, mais relis-le-moi", "Poste auf X, dass wir zu haben, aber frag mich vorher",
            "Schreib Lena auf WhatsApp, dass ich zu spät komme, den Knopf drücke ich", "Escreve à Rita no WhatsApp que chego tarde, mas pergunta-me primeiro",
            "Scrivi a Giulia su WhatsApp che arrivo tardi, ma prima leggimelo",
        ]), NOTHING);
    }

    #[test]
    fn who_asks_about_it_or_tells_what_others_send_sends_nothing() {
        assert_eq!(sent(&[
            "¿Puedes publicar en X sin cuenta?", "¿Publicamos en X que cerramos el lunes o mejor esperamos?", "Can you post on X without an account?",
            "Do I have to post on X every day?", "Tu peux publier sur X sans compte ?", "Je poste sur X que nous sommes fermés ou pas ?",
            "¿Se publica en X lo que escribo aquí?", "¿Por qué publica tanto Ana en X?", "Si je publie sur X, qui le voit ?", "Se eu publicar no X, quem vê?",
            "Darf ich auf X posten, was der Chef gesagt hat?", "Muss man angemeldet sein, um auf X zu posten?", "Wer darf auf X posten?",
            "Pode-se publicar no X sem conta?", "Devo publicar no X que fechamos na segunda?", "Devo pubblicare su X che lunedì siamo chiusi?",
            "¿Qué publica Ana en X?", "¿Qué publican los del Betis en Twitter?", "¿Es pública mi cuenta en X?", "Que publie Le Monde sur X ?",
            "O que publica a Rita no X?", "È pubblica la mia pagina su X?", "Ana will auf X posten, dass sie zu haben, schau mal nach",
            "Mein Chef hat gesagt, ich soll auf X posten, dass wir zu haben", "Sag Lena, sie soll auf X posten, dass wir zu haben",
            "Bevor wir auf X posten, lass uns das Datum prüfen", "Hör auf, auf X zu posten", "Notiere: auf X posten, dass wir am Montag zu haben",
            "Erinner mich schreib Lena auf WhatsApp, dass ich zu spät komme",
            "Trag in den Kalender ein: auf X posten",
            "publique ayer en X que cerramos borralo", "publique en X que cerramos el lunes mira cuantos likes tiene", "We tweet every Friday, open the last one",
            "Je publie sur X tous les matins, ouvre-le", "Wir posten jeden Freitag auf X, mach es auf",
            "me pregunta ana en Instagram si voy", "Me manda Ana por Instagram la dirección, búscala", "¿Qué pregunta Ana en Instagram?",
            "le mande un mensaje a Ana por Instagram y no contesta", "escribi a Ana por Instagram y no contesta mira si lo ha leido",
            "Text from Ana on Instagram, read it", "Que demande Julie sur Instagram ?", "Lena wollte mir auf Instagram schreiben, schau mal nach",
            "Kann mir jeder auf Instagram schreiben?", "Soll ich Lena auf Instagram schreiben?", "O que diz a Rita no Instagram?",
            "Me escreve a Rita no Instagram, lê", "Mi chiede Giulia su Instagram se vengo",
            // It would be seen by everybody, and not where they said.
            "Publica en X respondiendo a Ana que sí", "Post on X replying to Ana that we're closed", "Post on X quoting Ana that we're closed",
            "Publica en X solo para mis amigos que cerramos", "Publica en la comunidad de X que cerramos",
            "Publica en Bluesky que cerramos, en X no", "Publica que cerramos, en X no", "Publie sur Bluesky que nous sommes fermés, sur X non",
            "Publica no Bluesky que fechamos, no X não", "Pubblica su Bluesky che siamo chiusi, su X no",
            "Escribe a Ana que llego tarde, por Instagram no", "Écris à Julie que j'arrive, sur Instagram non", "Escreve à Rita que já vou, no Instagram não",
            "Scrivi a Giulia che arrivo, su Instagram no",
        ]), NOTHING);
    }

    /// Dictated with no pause. An app is also a way to begin, «Gmail Ana and tell her…», and a «no» right after what a request begins with is
    /// taken for the name of a song: «play Don't Look Back in Anger».
    #[test]
    fn not_to_send_it_counts_with_no_pause_after_the_app() {
        assert_eq!(sent(&[
            "Escribe un correo a Ana con Gmail no lo mandes", "Escribe un correo a Ana por Gmail no lo envíes aún",
            "Write an email to Ana with Gmail don't send it", "Escreve um email à Ana no Gmail não envies", "Scrivi una mail ad Ana con Gmail non inviarla",
            "Escribe a Ana por Instagram no lo mandes", "Text Ana on Instagram don't send it", "Escreve à Ana no Instagram não envies",
            "Scrivi ad Ana su Instagram non inviarlo",
        ]), NOTHING);
        assert_eq!(lost("youtube-play", &["Play Don't Look Back in Anger on YouTube"]), NOTHING);
    }

    /// What somebody is told is not what to do with it.
    #[test]
    fn what_is_dictated_can_be_for_later_or_be_done_by_them() {
        assert_eq!(lost("whatsapp-message", &[
            "Escribe a Ana por WhatsApp que mañana llego tarde",
            "Dile a Ana por WhatsApp que ya lo hago yo mañana",
            "Escribe a Ana por WhatsApp no voy",
            "Mándale un WhatsApp a Ana diciendo que me espere",
            "Pregúntale a Ana por WhatsApp si viene o no",
            "Pregúntale a Ana por WhatsApp cuándo llega",
            "Mañana no voy a clase, dile a Ana por WhatsApp que me pase los apuntes",
            "Text Ana on WhatsApp that I'll do it myself tomorrow",
            "Text Ana on WhatsApp that I'm late but I'll hurry",
            "Tell Ana on WhatsApp not to wait for me",
            "Ask Ana on WhatsApp if she can come on Monday",
            "On WhatsApp, tell Ana the meeting moved to four",
            "On WhatsApp, tell Ana I'll be there tomorrow at eight",
            "If you can, text Ana on WhatsApp that I'm late",
            "Text Ana on WhatsApp that I'm late, she doesn't know yet",
            "Escribe a Ana por WhatsApp que ya voy, no me ha dado tiempo antes",
            "Escribe a Ana por WhatsApp que ya voy y mira si contesta",
            "Wenn du kannst, schreib Lena per WhatsApp, dass ich zu spät komme",
            "Ask Ana what is the plan on WhatsApp",
            "Send Ana the menu for tomorrow on WhatsApp",
            "Send tomorrow's menu to Ana on WhatsApp",
            "Manda el menú de mañana a Ana por WhatsApp",
            "Envoie les horaires de lundi à Julie sur WhatsApp",
            "Schick Lena das Menü von morgen per WhatsApp",
            "Escreve a uma amiga no WhatsApp que já vou",
            "Écris à Julie sur WhatsApp que j'arrive à huit heures",
            "Est-ce que tu peux envoyer un WhatsApp à Julie pour dire que j'arrive ?",
            "Schreib Lena per WhatsApp, dass ich morgen später komme",
            "Escreve à Rita no WhatsApp que chego às oito",
            "Scrivi a Giulia su WhatsApp che arrivo alle otto",
            "Tell Ana on WhatsApp not to tell anyone",
            "Text Ana on WhatsApp not to send the parcel yet",
            "Tell mum on WhatsApp don't send the parcel yet",
            "Text Ana on WhatsApp I'll do it myself",
            "Text Ana on WhatsApp I'll text you later",
            "I want to send Ana a WhatsApp to thank her for dinner",
            "Écris à Julie sur WhatsApp, je veux la voir demain",
            "Text Ana on WhatsApp good luck, tell me how it went", "Escribe a Ana por WhatsApp que ya he llegado, dime qué tal estás",
            "Écris à Julie sur WhatsApp que je fais les courses, dis-moi ce que tu veux", "Schreib Lena auf WhatsApp, dass ich zu Hause bin, frag mich einfach",
            "Escreve à Rita no WhatsApp que já cheguei, diz-me como estás", "Escreve à Rita no WhatsApp que tenho saudades, quero ver-te",
            "Scrivi a Giulia su WhatsApp che sono arrivato, dimmi come stai", "Chiedi a Giulia su WhatsApp quando ti va bene",
            "Pregúntale a Ana por WhatsApp cuándo te viene bien", "Ask Ana on WhatsApp when we're meeting", "Ask Ana on WhatsApp if we are still on for tonight",
            "Demande à Julie sur WhatsApp quand on se voit", "Text Ana on WhatsApp I'll send it to you tomorrow",
            "Text Ana on WhatsApp I'll text you when I hit the road", "Escribe a Ana por WhatsApp yo le doy las llaves",
            "Escribe a Ana por WhatsApp yo le doy recuerdos", "Text Ana on WhatsApp I'll try to send it tomorrow",
            "Demande à Julie sur WhatsApp quand on se voit ce soir", "Ask Ana on WhatsApp if we know what time it starts",
            "Pergunta à Rita no WhatsApp se eu posso levar o que sobrou", "Escreve à Rita no WhatsApp que passo aí, quero ver como estás",
        ]), NOTHING);
        assert_eq!(lost("gmail-write", &[
            "Mañana mi hijo tiene médico, escribe un correo a ana@example.com con Gmail para avisarla",
            "Write an email to ana@example.com with Gmail saying that I'll send the papers myself on Monday",
            "Write an email with Gmail to ana@example.com telling her not to send the invoice",
        ]), NOTHING);
        assert_eq!(lost("social-post", &[
            "Post on X that we open at nine tonight",
            "Post on X that I don't want to wait any more",
            "Publica en X que esta noche hay fuegos artificiales",
            "Publica en Threads: mañana, a las ocho, en la plaza",
            "Tweet that I'll do it myself",
            "Tweet I'm posting the results tonight",
            "Post on X the first thing that comes to your mind",
            "I want to post on Threads that we open tonight",
            "Publica en X que no enviamos pedidos hasta el lunes",
            "Publica en X que la tienda no envía a Canarias",
            "Publica en X que la luz no sube este mes",
        ]), NOTHING);
    }

    #[test]
    fn who_stops_it_while_it_is_done_is_left_without_the_recipe() {
        let m = Memory::in_memory_with(Os::Linux, OF_THE_APP);
        let still = |(first, then): &(&str, &str)| {
            let given = ids(&m, first);
            assert!(!given.is_empty(), "nothing for «{first}»");
            m.unfit(&format!("{first} {then}"), &given).len() < given.len()
        };
        let stopped = [
            ("Publica en X que cerramos el lunes.", "No, espera."), ("Publica en X que cerramos el lunes.", "Para."),
            ("Publica en X que cerramos el lunes.", "Cancela."), ("Publica en X que cerramos el lunes.", "Ya lo publico yo."),
            ("Publica en X que cerramos el lunes.", "No, mejor mándaselo a Ana."), ("Post on X that we're closed on Monday.", "No, wait."),
            ("Post on X that we're closed on Monday.", "Stop."), ("Post on X that we're closed on Monday.", "Nevermind."),
            ("Publie sur X que nous sommes fermés lundi.", "Non, attends."), ("Poste auf X, dass wir am Montag zu haben.", "Nein, warte."),
            ("Publica no X que fechamos na segunda.", "Não, espera."), ("Pubblica su X che lunedì siamo chiusi.", "No, aspetta."),
            ("Escribe a Ana por Instagram que ya voy.", "No, espera."), ("Escribe a Ana por Instagram que ya voy.", "Muéstramelo antes."),
            ("Text Ana on Instagram that I'm on my way.", "No, wait."), ("Text Ana on Instagram that I'm on my way.", "Show it to me first."),
        ];
        assert_eq!(stopped.iter().filter(|it| still(it)).collect::<Vec<_>>(), Vec::<&(&str, &str)>::new());
    }

    /// And if one is given all the same, it leaves the last button to who asked for it.
    #[test]
    fn one_that_sends_says_which_button_does_it_and_when_not_to_press_it() {
        let m = Memory::in_memory_with(Os::Linux, OF_THE_APP);
        let told = |words: &str| given_text(&m.search(words, None, &[]).recipes, "Linux computer").unwrap();
        for words in [
            "Publica en X que cerramos el lunes", "Escribe a Ana por Instagram que ya voy", "Escribe a Ana por Messenger que ya voy",
            "Escribe a Ana por WhatsApp que ya voy", "Escribe un correo a ana@example.com con Gmail diciendo que voy",
            // With another one too.
            "Crea un documento de Google que se llame Notas y escribe a Ana por WhatsApp que ya está",
        ] {
            let text = told(words);
            assert!(text.contains("sends it") || text.contains("publishes it"), "{text}");
            assert!(text.contains("Send or publish only if they still want it out, now and by you"), "{text}");
            assert!(!text.contains("click Send") && !text.contains("click Post"), "{text}");
        }
        assert!(!told("Crea un documento de Google que se llame Notas").contains("Send or publish"));
    }

    /// Without its recipe, what is for later would be sent as soon as it is written. What is said is only what to be careful with: it takes nothing
    /// away from whoever wants it now.
    #[test]
    fn who_wants_it_sent_later_has_it_told_to_the_model() {
        let m = Memory::in_memory_with(Os::Linux, OF_THE_APP);
        let is_held = |words: &&str| m.is_held(words);
        let held = [
            "Publica en X que abrimos, pero espera a las seis", "Post on X that we are open, but not until six", "Post on X tonight that we are open",
            "Publica en X que cerramos y déjamelo escrito", "Escribe a Ana por Instagram que llego tarde y mándalo a las ocho",
            "Text Ana on WhatsApp that I'm late but let me read it first", "Write an email to ana@example.com with Gmail, I'll press send",
            "Escribe a Ana por Messenger no lo mandes aún",
            // It is not taken back: there may be a later. With no comma after it, a time or a «when» is not what the order begins with.
            "Publica en X que cerramos en enero, pero aún no", "Post on X that we are moving, but not now", "Poste auf X, dass wir umziehen, noch nicht",
            "A las diez de la noche publica en X que mañana no hay pan", "Tomorrow morning post on X that the match is off",
            "Ce soir publie sur X que le concert est annulé", "Heute Abend poste auf X, dass wir live sind", "Publica mañana en X que abrimos",
            "Cuando llegue a casa manda un WhatsApp a Ana que ya estoy", "When I tell you text Ana on WhatsApp that I'm here",
            "In einer halben Stunde schreib Lena auf WhatsApp, dass ich losfahre", "Quando ti dico pubblica su X che siamo in diretta",
            "In zehn Minuten schreib Lena auf WhatsApp, dass ich losfahre",
            // What they add is for the app, if it does not begin as what somebody is told does.
            "Escribe a Ana por WhatsApp que llego tarde, pero que no se mande todavía", "Escribe a Ana por WhatsApp que llego tarde, prefiero que no lo mandes",
            "Écris à Julie sur WhatsApp que je suis en retard, je préfère que tu ne l'envoies pas", "Text Ana on WhatsApp that I'm late, I've decided not to send it",
        ];
        assert_eq!(held.iter().filter(|words| !is_held(words)).collect::<Vec<_>>(), Vec::<&&str>::new());
        let not_held = [
            "Publica en X que cerramos el lunes", "Text Ana on WhatsApp that I'll be there tomorrow at eight", "Open YouTube tonight",
            "Recuérdame mañana llamar a Ana", "Pon música y luego baja el volumen", "Crea un documento de Google mañana",
            // What somebody is told not to do, or what is published about tomorrow, is for now.
            "Dile a Ana por WhatsApp que no se lo diga a nadie", "Manda un WhatsApp a Ana diciendo que no mande el paquete todavía",
            "Tell Ana on WhatsApp not to tell anyone", "Escribe a Ana por WhatsApp que ya voy, y que no se lo diga a nadie", "Post on X we don't post prices",
            "Dis à Julie sur WhatsApp de ne pas m'écrire", "Écris à Julie sur WhatsApp qu'elle n'envoie pas le colis",
            "Schreib Lena auf WhatsApp, dass sie das Geld nicht schicken soll", "Diz à Rita no WhatsApp que não diga nada à mãe",
            "Scrivi a Giulia su WhatsApp che non mi scriva oggi", "Publica en X mañana cerramos", "Post on X tomorrow we're closed",
            "Poste auf X morgen haben wir zu", "Mañana llamo a Ana, abre WhatsApp", "Twittere guten Morgen an alle",
        ];
        assert_eq!(not_held.iter().filter(|words| is_held(words)).collect::<Vec<_>>(), Vec::<&&str>::new());
        let text = held_text();
        assert!(text.starts_with(RECIPES_LEAD) && text.contains("Send or publish only if they still want it out, now and by you"), "{text}");
    }

    /// What X and Threads write in their box, when its address is made as the recipe says. As in any address, a «+» is a space there.
    #[test]
    fn what_is_posted_loses_none_of_its_signs_in_the_address() {
        let whole: Value = serde_json::from_str(OF_THE_APP).unwrap();
        let steps = whole["recipes"].as_array().unwrap().iter().find(|r| r["name"] == "social-post").unwrap()["steps"].to_string();
        for text in ["Cine & palomitas #lunes", "Mañana ya está en Disney+ y en HBO", "Hoy el 50% de todo"] {
            let code = |c: char| Some(format!("%{:02X}", u32::from(c))).filter(|code| c.is_ascii_punctuation() && steps.contains(code.as_str()));
            let address: String = text.chars().map(|c| code(c).unwrap_or_else(|| c.to_string())).collect();
            let value = address.split(['&', '#']).next().unwrap().replace('+', " ");
            assert_eq!(unescaped(&value).unwrap(), text, "{address}");
        }
    }

    /// Nor who takes it back.
    #[test]
    fn who_only_wants_a_tweet_written_or_reads_them_does_not_publish() {
        assert_eq!(lost("-", &[
            "Write a tweet about the fair",
            "Haz un tuit para anunciar que abrimos el sábado",
            "Fais un tweet pour dire bonjour à tous",
            "Schreib auf X, dass wir am Montag zu haben",
            "Faz um tweet a dizer que fechamos na segunda",
            "Metti su Twitter che lunedì siamo chiusi",
            "Open ChatGPT and write a tweet about my bakery",
            "Escribe un tuit sobre la feria en Notion",
            "Ponme lo que dicen en Twitter del partido",
            "Comparte lo que acabo de ver en Twitter con Ana",
            "Share that thing I saw on Twitter with Ana",
            "Mets-moi ce qu'ils disent sur Twitter du match",
            "Tuits sobre el terremoto de ayer",
            // It would be published now.
            "Publica en X mañana a las nueve que abrimos",
            "Post on X tomorrow at nine that we open",
            "Post on X that we're closed, cancel that",
            "Post on X that we're closed actually don't",
            "Pubblica su X che chiudiamo anzi no",
        ]), Vec::<String>::new());
    }

    #[test]
    fn who_leaves_it_unread_or_unsent_or_takes_it_back_writes_to_nobody() {
        assert_eq!(lost("-", &[
            "Leave Ana's message on WhatsApp unread",
            "Deja el mensaje de Ana en WhatsApp sin leer",
            "Laisse le message de Julie non lu sur WhatsApp",
            "Deixa a mensagem da Rita no WhatsApp por ler",
            "Lascia il messaggio di Giulia su WhatsApp non letto",
            "Leave Ana's message on Messenger for later",
            "Deja el mensaje de Ana en Instagram sin leer",
            "Write Ana a message on Instagram but leave it unsent",
            "Escribe un mensaje a Ana por Instagram y enséñamelo",
            "Escribe un mensaje a Ana por Instagram y ya lo mando yo",
            "Text Ana on Instagram never mind",
            "Text Ana on Instagram, no, make that Telegram",
            "Escribe a Ana por Instagram bueno déjalo",
            // Nor is it to write about it, or in another place.
            "Escribe en la nota que Ana me habla por Instagram",
            "Schreib einen Artikel über Instagram",
            "Sag mir Bescheid wenn Lena auf WhatsApp schreibt",
        ]), Vec::<String>::new());
    }

    /// Also without a «that», and whatever it is about. In 0.4.0 all of these found it.
    #[test]
    fn what_somebody_is_told_does_not_take_the_recipe_away() {
        assert_eq!(lost("whatsapp-message", &[
            "Tell my boss on WhatsApp I'll be back to the office on Monday",
            "Tell my son on WhatsApp to turn the volume down",
            "Tell my mum on WhatsApp the entrance is to the left",
            "Text Ana on WhatsApp tell people to wait",
            "Dile a mi hijo por WhatsApp baja el volumen",
            "Dile a Ana por WhatsApp la tienda está a la izquierda",
            "Mándale un WhatsApp a Luis hoy hay videollamada a las cinco",
            "Escribe a Ana por WhatsApp cuenta los días que faltan",
            "Diz à Rita no WhatsApp a videochamada é às cinco",
            "Scrivi a Giulia su WhatsApp videochiamata alle cinque",
            "Schreib Lena auf WhatsApp Videoanruf um fünf",
            "Sag Lena per WhatsApp geh auf die rechte Seite",
            // Before the name of the app, or with no «to» before the one of whoever it is for.
            "Open WhatsApp and tell Ana to turn the volume down",
            "Open WhatsApp and tell the plumber the tap is to the left of the door",
            "Send my wife a WhatsApp I'm on my way back to the car",
            "Tell my son to turn the volume down on WhatsApp",
            "Dile a mi hijo que baje el volumen por WhatsApp",
            "Mándale un WhatsApp a Ana para una videollamada mañana",
            "Sag Lena per WhatsApp Bescheid wenn das Paket da ist",
        ]), Vec::<String>::new());
        assert_eq!(lost("gmail-write", &["Écris à Julie sur Gmail de ne pas venir demain"]), Vec::<String>::new());
    }

    #[test]
    fn a_note_before_it_is_another_thing_to_do() {
        assert_eq!(lost("whatsapp-message", &[
            "Hazme una nota con la lista de la compra y mándale un WhatsApp a Ana",
            "Fais-moi une note sur la réunion et envoie un WhatsApp à Julie",
            "Fammi una nota sulla riunione e manda un WhatsApp a Giulia",
        ]), Vec::<String>::new());
        assert_eq!(lost("docs-new", &["Make me a note about the meeting and create a Google Doc called Minutes"]), Vec::<String>::new());
        // Unless what is in it is what there is to do.
        assert_eq!(lost("-", &[
            "Make me a note to buy bread and send a WhatsApp to Ana",
            "Hazme una nota de comprar pan y mandar un WhatsApp a Ana",
            "Fais-moi une note pour acheter du pain et envoyer un WhatsApp à Julie",
        ]), Vec::<String>::new());
    }

    #[test]
    fn a_title_with_a_small_word_and_what_somebody_wants_to_see_find_youtube() {
        assert_eq!(lost("youtube-play", &["Play Through It All on YouTube", "Metti Via con me su YouTube", "A ver vídeos de gatos en YouTube"]), Vec::<String>::new());
    }
}
