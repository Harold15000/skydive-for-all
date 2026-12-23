//! The recipes that come with the app, so that it does the usual tasks well before it has learned anything.
//!
//! - `catalog.json`, in the folder of this file, goes inside the executable and is updated with the app. What happened on
//!   this computer with each of its recipes goes to another `catalog.json`, in the data folder.
//! - They are hints, like the learned ones, and they only take the places that what the user learned leaves.
//! - One is in the catalog only if it was seen to work with the real model, and better than without it:
//!   `tools/catalog/README.md` says how that is tested.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Recipe, similar, terms};
use crate::core::os::Os;

/// Small words of other languages that `terms` keeps, cut to 5 letters like the rest: nobody has to say them for a recipe
/// to fit.
const SMALL: &[&str] = &[
    "any", "into", "its", "our", "some", "their", // English
    "aux", "avec", "cette", "chez", "dans", "des", "leur", "mes", "moi", "mon", "pour", "ses", "sur", "une", "vers", // French
    "auf", "aus", "bei", "bitte", "das", "dass", "dem", "den", "der", "des", "die", "ein", "eine", "einem", "einen", "einer", "fur",
    "ich", "mal", "mein", "meine", "mich", "mir", "mit", "nach", "und", "vom", "von", "zum", "zur", // German
    "agli", "alla", "allo", "che", "dal", "dalla", "della", "delle", "dello", "gli", "mia", "miei", "mio", "nel", "nella", "nello",
    "per", "sul", "sulla", // Italian
    "aos", "com", "dos", "meu", "meus", "minha", "nas", "num", "numa", "para", "pela", "pelo", "seu", "sua", "uma", // Portuguese
];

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
    when: String,
    /// The ways to ask for it, by language.
    #[serde(default)]
    said: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    app: String,
    /// `mod+` is the key of the shortcuts: Cmd on a Mac, Ctrl elsewhere.
    steps: Vec<String>,
    #[serde(default)]
    avoid: Vec<String>,
}

pub struct Entry {
    recipe: Recipe,
    replaces: Vec<String>,
    said: BTreeMap<String, Vec<String>>,
    /// The words of each way to ask for it.
    phrases: Vec<HashSet<String>>,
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
        let entries = all
            .get("recipes")?
            .as_array()?
            .iter()
            .filter_map(|r| Written::deserialize(r).ok())
            .filter(|r| r.systems.is_empty() || r.systems.iter().any(|s| s == system))
            .map(|r| Entry::new(r, os))
            .collect();
        Some(Catalog { entries })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.is(id))
    }

    /// The recipes that these words ask for. First, the ones that account for more of them and the ones of the app in front.
    pub fn search(&self, words: &str, front: Option<&str>) -> Vec<(f64, &Entry)> {
        let said: HashSet<String> = terms(words).into_iter().collect();
        let front = terms(front.unwrap_or_default());
        let asked: Vec<(HashSet<&str>, &Entry)> =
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
}

impl Entry {
    fn new(r: Written, os: Os) -> Entry {
        let version = fingerprint(r.steps.iter().chain(&r.avoid));
        let key = if os == Os::Mac { "cmd+" } else { "ctrl+" };
        let here = |lines: Vec<String>| lines.into_iter().map(|l| l.replace("mod+", key)).collect();
        // One word is not a way to ask for anything.
        let phrases = r.said.values().flatten().chain([&r.when]).map(|p| needed(p)).filter(|p| p.len() > 1).collect();
        let recipe = Recipe {
            id: r.id,
            when: r.when,
            app: r.app,
            steps: here(r.steps),
            avoid: here(r.avoid),
            origin: "factory".into(),
            ..Recipe::default()
        };
        Entry { recipe, replaces: r.replaces, said: r.said, phrases, version }
    }

    pub fn id(&self) -> &str {
        &self.recipe.id
    }

    /// Whether it has this number, or had it in an earlier version.
    pub fn is(&self, id: &str) -> bool {
        self.recipe.id == id || self.replaces.iter().any(|r| r == id)
    }

    pub fn has_line(&self, line: &str) -> bool {
        self.recipe.steps.iter().chain(&self.recipe.avoid).any(|l| l == line)
    }

    /// The words said that ask for it; none, if they do not. They do when all the words of one of its phrases were said: a
    /// recipe out of place is worse than none.
    fn asked_by(&self, said: &HashSet<String>) -> HashSet<&str> {
        self.phrases.iter().filter(|p| p.is_subset(said)).flatten().map(String::as_str).collect()
    }

    /// Whether this recipe of the user is for the same task.
    pub fn same_task(&self, own: &Recipe) -> bool {
        self.is(&own.replaces)
            || [&own.when, &own.said].iter().any(|text| !self.asked_by(&needed(text)).is_empty())
            || similar(&terms(&own.when), &terms(&self.recipe.when)) >= 0.5
    }
}

/// The words of a phrase that somebody has to say.
fn needed(phrase: &str) -> HashSet<String> {
    terms(phrase).into_iter().filter(|t| !SMALL.contains(&t.as_str())).collect()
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
        self.recipes.iter().any(|(id, here)| here.forgotten && e.is(id))
    }

    pub fn forget(&mut self, id: &str) {
        self.recipes.insert(id.to_string(), Here { forgotten: true, ..Here::default() });
    }

    /// The recipe with its figures on this computer. They are of its steps: with others, they start again.
    pub fn recipe(&self, e: &Entry) -> Recipe {
        let ui = match crate::locale::ui() {
            crate::locale::Locale::En => "en",
            crate::locale::Locale::Es => "es",
        };
        let said = e.said.get(ui).or(e.said.values().next()).and_then(|s| s.first()).cloned().unwrap_or_default();
        let here = self.recipes.get(e.id()).filter(|h| h.version == e.version).cloned().unwrap_or_default();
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
            version: e.version.clone(),
            uses: r.uses,
            wins: r.wins,
            fails: r.fails,
            fails_in_row: r.fails_in_row,
            mean_steps: r.mean_steps,
            best_steps: r.best_steps,
            last_used: r.last_used,
        };
        self.recipes.insert(r.id, here);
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
    use super::super::*;
    use super::*;
    use crate::core::commands::parse_chord;
    use crate::core::reflect::{self, TaskRecord};

    const RECIPES: &str = r#"{"next": 9, "recipes": [
        {"id": "f1", "name": "whatsapp-message", "when": "send a WhatsApp message to {name}",
         "said": {"en": ["send a WhatsApp to {name}", "text {name} on WhatsApp"],
                  "es": ["manda un WhatsApp a {nombre}", "escribe a {nombre} por WhatsApp"],
                  "de": ["schick {Name} eine WhatsApp"]},
         "steps": ["key mod+f", "type {name}\\n", "type {text}\\n"], "avoid": ["a second mod+f closes the search"]},
        {"id": "f2", "name": "whatsapp-file", "when": "send a file on WhatsApp",
         "said": {"es": ["manda un archivo por WhatsApp a {nombre}"]}, "steps": ["click the plus next to the message box"]},
        {"id": "f3", "name": "maps-route", "when": "get directions to {place} on Google Maps",
         "said": {"en": ["directions to {place} on Google Maps"], "es": ["cómo llegar a {lugar} con Google Maps"]},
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

    fn ids(m: &Memory, words: &str) -> Vec<String> {
        m.search(words, None, &[]).recipes.into_iter().map(|r| r.id).collect()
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
        for words in ["abre WhatsApp", "qué me ha dicho Ana por WhatsApp", "manda un correo a Ana", "busca hoteles en Google", "WhatsApp", ""] {
            assert!(ids(&m, words).is_empty(), "{words}");
        }
    }

    #[test]
    fn the_recipe_that_fits_better_leaves_out_the_general_one() {
        let dir = Folder::new("specific");
        let m = dir.open(Os::Linux, RECIPES);
        assert_eq!(ids(&m, "manda un archivo por WhatsApp a Ana"), ["f2"]);
        // Two things asked at once: a recipe for each.
        let mut both = ids(&m, "mira cómo llegar a Bilbao con Google Maps y manda un WhatsApp a Ana diciendo la hora");
        both.sort();
        assert_eq!(both, ["f1", "f3"]);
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

    #[test]
    fn a_corrected_one_becomes_the_users_and_replaces_it() {
        let dir = Folder::new("corrected");
        let m = dir.open(Os::Linux, RECIPES);
        let fixed = |step: &str| Change::Recipe {
            id: Some("f1".into()),
            when: "send a WhatsApp message to {name}".into(),
            said: String::new(),
            app: "chrome".into(),
            steps: vec![step.into()],
            avoid: vec![],
        };
        let own = m.apply(fixed("click the chat of {name}"), &none(), "reflection").unwrap();
        assert_eq!(own, "r1");
        assert_eq!(m.recipe_count(), 1);
        // It is found by every phrase of the one it replaces, in any language.
        let found = m.search("Schick Ana eine WhatsApp, dass ich komme", None, &[]).recipes;
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].id.as_str(), found[0].origin.as_str()), ("r1", "reflection"));
        // Corrected again: the same one.
        assert_eq!(m.apply(fixed("key ctrl+k"), &none(), "reflection").unwrap(), own);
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
        // The failures were of the old steps.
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
        let wins = |id: &str| m.export()["recipes"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()["wins"].clone();
        assert_eq!((wins("f3"), wins(&own)), (json!(2), json!(1)));
    }

    #[test]
    fn local_control_lists_them_as_factory() {
        let dir = Folder::new("list");
        let m = dir.open(Os::Linux, RECIPES);
        m.record_use(&["f3".to_string()], true, 2);
        m.remove("f2");
        let all = m.export();
        let seen: Vec<(&str, &str)> =
            all["recipes"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap(), r["origin"].as_str().unwrap())).collect();
        // Only the ones of this system that are not forgotten.
        assert_eq!(seen, [("f1", "factory"), ("f3", "factory")]);
        let maps = &all["recipes"][1];
        assert_eq!((maps["wins"].clone(), maps["best_steps"].clone()), (json!(1), json!(2)));
        assert_eq!(maps["when"], "get directions to {place} on Google Maps");
        assert_eq!(maps["said"], "directions to {place} on Google Maps");
        assert_eq!(maps["steps"][0], "key ctrl+l");
        // The one that replaces it is listed in its place.
        let fixed = Change::Recipe {
            id: Some("f3".into()),
            when: "get directions to {place} on Google Maps".into(),
            said: String::new(),
            app: String::new(),
            steps: vec!["key ctrl+l".into()],
            avoid: vec![],
        };
        m.apply(fixed, &none(), "entry").unwrap();
        let all = m.export();
        let seen: Vec<&str> = all["recipes"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(seen, ["r1", "f1"]);
    }

    #[test]
    fn the_reflection_knows_which_ones_came_with_the_app() {
        let dir = Folder::new("reflection");
        let m = dir.open(Os::Linux, RECIPES);
        let own = m.apply(learned("open the calendar", "abre el calendario"), &none(), "entry").unwrap();
        // The same recipe was given to two tasks of the batch.
        let task = |given: &str| TaskRecord { said: "abre el calendario".into(), given: vec![given.into()], ..TaskRecord::default() };
        let text = reflect::input(&[task("f3"), task("f3"), task(&own)], &m);
        assert_eq!(text.matches("\nf3, which came with the app: when get directions to {place} on Google Maps;").count(), 1, "{text}");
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
        // With one of the user only, nothing of this is said.
        let mine = m.apply(learned("open the calendar", "abre el calendario"), &none(), "entry").unwrap();
        let text = given_text(&m.search("abre el calendario", None, &[]).recipes, "Mac").unwrap();
        assert!(!text.contains("ested") && !text.contains("one reply"), "{mine}: {text}");
    }

    #[test]
    fn the_three_longest_ones_fit() {
        let long = |id: &str| Recipe {
            id: id.into(),
            when: "x".repeat(ITEM_CHARS - "1. When: . Tested.\n   Steps: y\n".chars().count()),
            steps: vec!["y".into()],
            origin: "factory".into(),
            ..Recipe::default()
        };
        let text = given_text(&[long("f1"), long("f2"), long("f3")], "Linux computer").unwrap();
        assert!(text.contains("\n3. When: xxx") && text.ends_with("together."), "{text}");
        assert!(text.chars().count() <= GIVEN_CHARS);
    }

    /// The most that a recipe can take, so that three fit in what a task is given.
    const ITEM_CHARS: usize = 440;

    /// What is wrong in a catalog: nothing, in the one of the app.
    fn problems(text: &str) -> Vec<String> {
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
                if ways.is_empty() || ways.iter().any(|w| w.len() > SAID_CHARS || needed(w).len() < 2) {
                    say(&format!("no way to ask for it in {language}, or one with a single word"));
                }
            }
            if r.steps.is_empty() || r.steps.len() > MAX_STEPS || r.avoid.len() > MAX_AVOID {
                say("too many lines, or none");
            }
            for line in r.steps.iter().chain(&r.avoid) {
                if line.is_empty() || line.chars().count() > STEP_CHARS || has_coordinates(line) || line.contains('\n') {
                    say(&format!("a line that is too long or has coordinates: {line}"));
                }
                let key = line.strip_prefix("key ").map(|k| k.split([' ', ',']).next().unwrap_or_default());
                let is_for = |system: &str| r.systems.is_empty() || r.systems.iter().any(|s| s == system);
                // «win» is the name that the Cmd of a Mac has in all of them: this may be running on another.
                let on_mac = |k: &str| parse_chord(&k.replace("mod+", "cmd+").replace("cmd+", "win+")).is_ok();
                let elsewhere = |k: &str| parse_chord(&k.replace("mod+", "ctrl+")).is_ok();
                if key.is_some_and(|k| (is_for("mac") && !on_mac(k)) || ((is_for("windows") || is_for("linux")) && !elsewhere(k))) {
                    say(&format!("a key that is not one: {line}"));
                }
            }
            // Three together have to fit in what a task is given.
            let entry = Entry::new(r, Os::Windows);
            let given = given_text(std::slice::from_ref(&entry.recipe), "PC").unwrap_or_default();
            // Without the lines before and after it, which are there only once.
            let item = given.split_once("\n1.").and_then(|(_, rest)| rest.rsplit_once('\n')).map(|(item, _)| item);
            let alone = item.map_or(usize::MAX, |item| item.chars().count() + 3);
            if alone > ITEM_CHARS {
                say(&format!("{alone} characters, more than a third of what a task is given"));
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
            if origin.proof.iter().any(|p| !["windows", "mac", "linux"].contains(&p.system.as_str())) {
                say("proven on a system that is not one");
            }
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
            ("key mod+l", "click 100 200", "coordinates"),
            (r#""steps": ["#, r#""steps": ["wait 1", "wait 2", "wait 3", "wait 4", "wait 5", "#, "too many"),
            ("https://example.org/keys", "somebody said so", "no source"),
            (r#""wins": 3, "requests": 2"#, r#""wins": 2, "requests": 2"#, "not proven"),
            (r#""requests": 3"#, r#""requests": 2"#, "not proven"),
            (r#""steps": ["#, r#""stairs": ["#, "missing field"),
        ] {
            assert!(GOOD.contains(from), "{from}");
            let found = problems(&GOOD.replacen(from, to, 1));
            assert!(found.len() == 1 && found[0].contains(what), "{to}: {found:?}");
        }
    }

    #[test]
    fn the_catalog_of_the_app_is_right() {
        assert_eq!(problems(OF_THE_APP), Vec::<String>::new());
    }

    /// All that they can lack is their proof, and that is seen before paying for it.
    #[test]
    fn the_ones_that_wait_could_go_in() {
        let mut waiting: Value = serde_json::from_str(include_str!("../../../tools/catalog/pending.json")).unwrap();
        let recipes = waiting["recipes"].as_array_mut().unwrap();
        for (n, r) in recipes.iter_mut().enumerate() {
            r["id"] = json!(format!("f{}", n + 1));
            r["proof"] = json!([]);
        }
        waiting["next"] = json!(recipes.len() + 1);
        let wrong: Vec<String> = problems(&waiting.to_string()).into_iter().filter(|w| !w.contains("not proven")).collect();
        assert_eq!(wrong, Vec::<String>::new());
    }

    /// Usual requests that no recipe is for.
    const OTHER_TASKS: &[&str] = &[
        "abre WhatsApp", "léeme el último WhatsApp de Ana", "llama a Juan por WhatsApp", "abre YouTube", "pon música",
        "sube este vídeo a YouTube", "resume este vídeo de YouTube", "descarga el vídeo", "graba un vídeo de la pantalla",
        "manda un correo a Juan", "lee mis correos", "borra este correo", "busca en el navegador recetas de paella",
        "cierra el navegador", "abre el navegador", "pon el portátil en modo oscuro", "pon el móvil en modo avión",
        "abre este PDF", "qué dice este PDF", "imprime esta página", "traduce esta página", "haz una captura de pantalla",
        "abre el documento de Google de las vacaciones", "pega el texto en el documento de Google", "crea un documento de Word",
        "crea una carpeta en el escritorio", "comparte la carpeta de Drive con Ana", "sube este archivo a Drive",
        "qué tengo hoy en el calendario", "borra el evento del calendario de Google", "únete a la reunión de Google Meet",
        "cuelga la reunión de Meet", "baja el volumen", "apaga el ordenador", "abre la calculadora", "qué hora es en Tokio",
        "abre la hoja de cálculo de Google de los gastos", "abre Google Maps", "repite el último mensaje",
        "pon una alarma a las siete", "cuánto queda del temporizador", "reserva una mesa para dos", "cuánto cuesta el hotel",
        "open WhatsApp", "read me the last WhatsApp from Ana", "open YouTube", "play some music", "upload this video to YouTube",
        "summarize this video", "download the video", "open my email", "delete this email", "search the web for a paella recipe",
        "close the browser", "put my laptop in dark mode", "open this PDF", "print this page", "translate this page",
        "take a screenshot", "open the Google Doc about holidays", "create a Word document", "create a folder on the desktop",
        "share the Drive folder with Ana", "what is on my calendar today", "join the Google Meet call", "turn down the volume",
        "turn off the computer", "open the calculator", "what time is it in Tokyo", "set an alarm for seven",
        "how much is the hotel", "ouvre WhatsApp", "mets de la musique", "télécharge la vidéo", "supprime ce mail",
        "ferme le navigateur", "imprime cette page", "ouvre le document Google des vacances", "crée un dossier sur le bureau",
        "baisse le volume", "éteins l'ordinateur", "mets une alarme à sept heures", "öffne WhatsApp", "mach die Musik lauter",
        "lade das Video herunter", "lösche diese E-Mail", "drucke diese Seite", "mach den Computer aus", "abre o WhatsApp",
        "toca uma música", "baixa o vídeo", "apaga este e-mail", "fecha o navegador", "desliga o computador", "apri WhatsApp",
        "metti della musica", "scarica il video", "stampa questa pagina", "spegni il computer",
    ];

    /// With the sentences that each recipe is tested with.
    #[test]
    fn what_is_asked_finds_its_recipe_and_no_other() {
        let tasks: Value = serde_json::from_str(include_str!("../../../tools/catalog/tasks.json")).unwrap();
        let whole: Value = serde_json::from_str(OF_THE_APP).unwrap();
        let mut wrong = Vec::new();
        for os in [Os::Windows, Os::Mac, Os::Linux] {
            let catalog = Catalog::parse(OF_THE_APP, os).unwrap();
            let found = |words: &str| catalog.search(words, None).iter().map(|(_, e)| e.id().to_string()).collect::<Vec<_>>();
            for r in whole["recipes"].as_array().unwrap() {
                let (id, name) = (r["id"].as_str().unwrap(), r["name"].as_str().unwrap());
                let its_own = if catalog.entry(id).is_some() { vec![id.to_string()] } else { vec![] };
                for say in tasks[name]["say"].as_array().unwrap_or_else(|| panic!("no task for {name}")) {
                    let words = say["text"].as_str().unwrap();
                    if found(words) != its_own {
                        wrong.push(format!("{os:?}: «{words}» finds {:?}, not {its_own:?}", found(words)));
                    }
                }
            }
            wrong.extend(OTHER_TASKS.iter().filter(|w| !found(w).is_empty()).map(|w| format!("{os:?}: «{w}» finds {:?}", found(w))));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// While the user speaks: next to what takes looking for it in all that was learned, it cannot be noticed.
    #[test]
    fn looking_in_the_catalog_takes_no_time_next_to_many_learned_ones() {
        let dir = Folder::new("speed");
        let recipe = |n: usize| {
            let when = format!("do thing number{n} with the tool{} of the place{}", n % 37, n % 11);
            json!({"id": format!("r{n}"), "when": when, "app": "chrome", "steps": ["key ctrl+l", "type {what}", "click the first one"]})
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
        // One after the other and the best of each, so that what else the computer is doing does not count.
        let (mut best, mut before) = (u64::MAX, u64::MAX);
        for _ in 0..15 {
            best = best.min(took(&with_it, 1));
            before = before.min(took(&without, 0));
        }
        assert!(best < before * 3 / 2, "{best} µs with the catalog, {before} without it");
    }

    #[test]
    fn a_catalog_that_cannot_be_read_is_not_one() {
        assert!(Catalog::parse("{", Os::Linux).is_none());
        // One wrong recipe does not take the others with it.
        let text = RECIPES.replace(r#""steps": ["click the plus next to the message box"]"#, r#""steps": "click""#);
        let dir = Folder::new("wrong");
        assert_eq!(ids(&dir.open(Os::Linux, &text), "directions to Bilbao on Google Maps"), ["f3"]);
    }
}
