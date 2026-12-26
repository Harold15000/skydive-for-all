//! Learned data for tasks: recipes ("how to do X") and app data, in `recipes.json`.
//!
//! - Recipes are searched in memory with BM25 while the user speaks, and go to the task as hints, never as macros.
//! - Reflection writes them, outside the task, as does local control (an assistant, for example).
//! - Every change passes through `check_text` before saving: nothing typed in the task, no coordinates, no emails, no
//!   long numbers.
//! - The file can be edited by hand with the app open: it is re-read if it changes.
//! - Everything is in English, keys and texts, except `said`: the request as the user said it, to find the recipe in
//!   their language. Files with Spanish keys from before are still read.
//! - The app comes with recipes of its own (`catalog`), for the places that the learned ones leave.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::commands::unescaped_bytes;
use super::conversation::Conversation;
use super::os::{IPHONE, Os, is_phone};

mod asked;
mod catalog;
use catalog::{Catalog, Local, Wanted};

/// This is how the recipe message for a task starts; with this, it is removed from the history when the next one
/// starts.
pub const RECIPES_LEAD: &str = "Recipes from earlier tasks";
/// Recipes given to a task, and their text at most (about 400 tokens).
pub const MAX_GIVEN: usize = 3;
pub const GIVEN_CHARS: usize = 1800;

/// What is sent cannot be called back, and the button that does it is there to be pressed whatever they said.
const ONLY_IF_WANTED: &str = "Send or publish only if they still want it out, now and by you: if it is for later, or they will press it \
themselves, leave it written and say so.";
/// An app data item, about 80 tokens.
pub const FACT_CHARS: usize = 320;
pub const MAX_STEPS: usize = 6;
pub const STEP_CHARS: usize = 160;
pub const WHEN_CHARS: usize = 120;
pub const SAID_CHARS: usize = 160;
pub const APP_CHARS: usize = 40;
pub const MAX_AVOID: usize = 2;
/// How many recipes fit in the file; past the cap, the least useful one is dropped.
pub const MAX_RECIPES: usize = 500;
/// After two consecutive failures, a recipe stops being given until it is rewritten.
pub const DEMOTED_AFTER: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub id: String,
    pub when: String,
    /// The request as the user said it, in their language, with gaps for what changes: «pon un vídeo de {tema} en
    /// YouTube». Empty in older ones.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    #[serde(default)]
    pub app: String,
    /// `windows`, `linux` or empty (for any, like web recipes).
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub avoid: Vec<String>,
    #[serde(default)]
    pub uses: u32,
    #[serde(default)]
    pub wins: u32,
    #[serde(default)]
    pub fails: u32,
    #[serde(default)]
    pub fails_in_row: u32,
    #[serde(default)]
    pub mean_steps: f64,
    #[serde(default)]
    pub best_steps: u32,
    #[serde(default)]
    pub last_used: String,
    /// `reflection`, `entry` (local control), `hand` or `factory` (it came with the app).
    #[serde(default)]
    pub origin: String,
    /// One of the app that ends by sending something to somebody, or by publishing it.
    #[serde(skip)]
    pub sends: bool,
}

impl Recipe {
    pub fn is_factory(&self) -> bool {
        self.origin == "factory"
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppFact {
    pub app: String,
    #[serde(default)]
    pub system: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    recipes: Vec<Recipe>,
    #[serde(rename = "app_facts", default)]
    facts: Vec<AppFact>,
}

/// What a search found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub recipes: Vec<Recipe>,
    pub scores: Vec<f64>,
    pub micros: u64,
}

/// A change proposed by reflection (or local control).
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Recipe { id: Option<String>, when: String, said: String, app: String, steps: Vec<String>, avoid: Vec<String> },
    Fact { app: String, text: String },
}

pub struct Memory {
    os: Os,
    enabled: AtomicBool,
    state: Mutex<State>,
    catalog: Catalog,
    /// What was asked and done in the tasks before, next to the recipes.
    pub conversation: Conversation,
}

/// One that can be given, with its words. A request finds it by its English «when» or by its «said» in the user's language.
struct Learned<'a> {
    recipe: &'a Recipe,
    when: HashSet<String>,
    said: HashSet<String>,
    /// All of them, as many times as they count: «when» and «said», double.
    all: Vec<String>,
}

impl Learned<'_> {
    fn new(recipe: &Recipe) -> Learned<'_> {
        let (when, said) = (terms(&recipe.when), terms(&recipe.said));
        let mut all = [&when[..], &when, &said, &said].concat();
        all.extend(terms(&recipe.app));
        all.extend(recipe.steps.iter().flat_map(|s| terms(s)));
        Learned { recipe, when: when.into_iter().collect(), said: said.into_iter().collect(), all }
    }
}

struct State {
    learned: Kept<Stored>,
    /// How the recipes of the catalog did here.
    local: Kept<Local>,
    /// Whether the settings want them.
    wanted: Kept<Wanted>,
}

impl State {
    /// The one of the user that corrects this one of the catalog.
    fn correction(&self, e: &catalog::Entry) -> Option<&Recipe> {
        let id = self.local.value.corrected_by(e)?;
        self.learned.value.recipes.iter().find(|r| r.id == id && e.same_task(&r.when, &r.said))
    }

    /// Whether the user does not want it: they forgot it, or the one that corrected it.
    fn is_forgotten(&self, e: &catalog::Entry) -> bool {
        self.local.value.is_forgotten(e) || (self.local.value.corrected_by(e).is_some() && self.correction(e).is_none())
    }

    /// Whether this one of the user goes in the place of that one of the app, for who says these words.
    fn has_the_place_of(&self, e: &catalog::Entry, own: &Learned, spoken: &HashSet<String>) -> bool {
        self.local.value.corrected_by(e) == Some(own.recipe.id.as_str()) || e.leaves_its_place_to(own, spoken)
    }
}

/// A file of the data folder and what it says.
struct Kept<T> {
    /// None: only in memory.
    path: Option<PathBuf>,
    /// The file date from the last time it was read or written: if it changes, someone edited it.
    seen: Option<SystemTime>,
    parse: fn(&str) -> Option<T>,
    value: T,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl<T: Default> Kept<T> {
    fn open(path: Option<PathBuf>, parse: fn(&str) -> Option<T>) -> Kept<T> {
        let mut kept = Kept { path, seen: None, parse, value: T::default() };
        kept.refresh();
        kept
    }

    /// Reads it again if it changed. One that cannot be read leaves things as they were, and is not overwritten until the
    /// first change.
    fn refresh(&mut self) {
        let Some(path) = &self.path else { return };
        let now = modified(path);
        if now.is_some() && now != self.seen {
            if let Some(value) = std::fs::read_to_string(path).ok().and_then(|text| (self.parse)(&text)) {
                self.value = value;
            }
            self.seen = now;
        }
    }
}

impl<T: Serialize> Kept<T> {
    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        let Ok(text) = serde_json::to_string_pretty(&self.value) else { return };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_ok() {
            self.seen = modified(path);
        }
    }
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

/// Today's UTC date, «2026-12-20».
pub fn today() -> String {
    let s = super::log::stamp();
    format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8])
}

impl Memory {
    /// Keeps nothing, and has no catalog.
    pub fn in_memory(os: Os) -> Memory {
        Memory::new(None, os, Catalog::default(), Conversation::in_memory())
    }

    /// The same, with these recipes as the ones that come with the app.
    #[cfg(test)]
    pub fn in_memory_with(os: Os, catalog: &str) -> Memory {
        Memory::new(None, os, Catalog::parse(catalog, os).unwrap(), Conversation::in_memory())
    }

    /// Reads `recipes.json`, and what goes with it from the same folder.
    pub fn load(path: PathBuf, os: Os) -> Memory {
        let catalog = if is_phone() { Catalog::parse(&crate::phone::recipes(), os).unwrap_or_default() } else { Catalog::of_the_app(os) };
        Memory::load_with(path, os, catalog)
    }

    fn load_with(path: PathBuf, os: Os, catalog: Catalog) -> Memory {
        let conversation = Conversation::load(path.with_file_name("conversation.json"));
        Memory::new(Some(path), os, catalog, conversation)
    }

    fn new(path: Option<PathBuf>, os: Os, catalog: Catalog, conversation: Conversation) -> Memory {
        let next_to_it = |name: &str| path.as_ref().map(|p| p.with_file_name(name));
        // What is kept of a phone has a folder of its own, inside the one with the settings.
        let settings = match &path {
            Some(p) if is_phone() => p.parent().map(|folder| folder.with_file_name(crate::brand::CONFIG_FILE)),
            _ => next_to_it(crate::brand::CONFIG_FILE),
        };
        let state = State {
            local: Kept::open(next_to_it("catalog.json"), from_json),
            wanted: Kept::open(settings, Wanted::parse),
            learned: Kept::open(path, from_json),
        };
        Memory { os, enabled: AtomicBool::new(true), state: Mutex::new(state), catalog, conversation }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// What the settings say when the app opens. Turned off, what was asked before leaves the disk too.
    pub fn start(&self, on: bool) {
        self.set_enabled(on);
        if !on {
            self.conversation.clear();
        }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::SeqCst);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.learned.refresh();
        s
    }

    /// The recipes that came with the app, with what is known of them here; none if the settings do not want them.
    fn factory<'a>(&'a self, s: &mut State) -> &'a [catalog::Entry] {
        s.wanted.refresh();
        s.local.refresh();
        if s.wanted.value.0 { self.catalog.entries() } else { &[] }
    }

    fn system(&self) -> &'static str {
        match self.os {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Mac if is_phone() => "iphone",
            Os::Mac => "mac",
        }
    }

    fn fits_here(&self, system: &str) -> bool {
        system.is_empty() || system.eq_ignore_ascii_case(self.system())
    }

    /// How many recipes were learned.
    pub fn recipe_count(&self) -> usize {
        self.lock().learned.value.recipes.len()
    }

    // MARK: Buscar

    /// Recipes that may fit these words with this app in front, excluding those already given to the task. The learned
    /// ones go first. Only the ones that fit in the message: the rest are not given, and do not count as used.
    pub fn search(&self, words: &str, app: Option<&str>, skip: &[String]) -> Found {
        let started = Instant::now();
        let all = self.find(words, app, skip);
        let (mut fit, _) = message(&all.recipes, self.os.owner_machine());
        fit.sort_unstable();
        let recipes = fit.iter().map(|&i| all.recipes[i].clone()).collect();
        let scores = fit.iter().map(|&i| all.scores[i]).collect();
        Found { recipes, scores, micros: started.elapsed().as_micros() as u64 }
    }

    /// The steps of those of these that came with the app, as they came. What has been learned is not one of them: a model wrote it, and it had read
    /// what was on the screen. But the one of the app that these words ask for, and in whose place it goes, is.
    pub fn tested_steps(&self, ids: &[String], words: &str) -> Vec<String> {
        if ids.is_empty() {
            return vec![];
        }
        let s = self.lock();
        let own: Vec<Learned> = s.learned.value.recipes.iter().filter(|r| ids.contains(&r.id)).map(Learned::new).collect();
        let asked = if own.is_empty() { vec![] } else { self.catalog.search(words, None) };
        let spoken: HashSet<String> = terms(words).into_iter().collect();
        let is_behind_one = |e: &catalog::Entry| {
            asked.iter().any(|(_, a)| a.number() == e.number()) && !s.is_forgotten(e) && own.iter().any(|l| s.has_the_place_of(e, l, &spoken))
        };
        let given = self.catalog.entries().iter().filter(|e| ids.iter().any(|id| e.is_called(id)) || is_behind_one(e));
        given.flat_map(|e| s.local.value.recipe(e).steps).collect()
    }

    /// Of the ones that were given, those of the catalog that these words do not ask for. They were found with the first ones, and
    /// what somebody wants is not known until they end: «write to Ana with Gmail… but don't send it». The learned ones stay: they
    /// were found because of some words in common, and with more words there are not fewer.
    pub fn unfit(&self, words: &str, given: &[String]) -> Vec<Recipe> {
        if given.is_empty() {
            return vec![];
        }
        let asked = self.catalog.search(words, None);
        let is_asked = |e: &catalog::Entry| asked.iter().any(|(_, a)| a.number() == e.number()) || e.is_still_asked_by(words);
        let is_unfit = |e: &&catalog::Entry| given.iter().any(|id| e.is_called(id)) && !is_asked(e);
        let s = self.lock();
        self.catalog.entries().iter().filter(is_unfit).map(|e| s.local.value.recipe(e)).collect()
    }

    /// Whether these words ask to send something, but by them it may not be for now, or not for the app to do it all.
    pub fn is_held(&self, words: &str) -> bool {
        let has_factory = !self.factory(&mut self.lock()).is_empty();
        has_factory && self.catalog.is_held(words)
    }

    fn find(&self, words: &str, app: Option<&str>, skip: &[String]) -> Found {
        let mut s = self.lock();
        let has_factory = !self.factory(&mut s).is_empty();
        let recipes = s.learned.value.recipes.iter().filter(|r| self.is_given(r) && !skip.contains(&r.id));
        let learned: Vec<Learned> = recipes.map(Learned::new).collect();
        let mut found = self.search_learned(&learned, words, app);
        if has_factory {
            self.add_factory(&s, &learned, words, app, skip, &mut found);
        }
        found
    }

    /// The recipes of the catalog take the places that are left, up to `MAX_GIVEN` in the whole task. If the user has one of
    /// their own for that, it goes in its place.
    fn add_factory(&self, s: &State, learned: &[Learned], words: &str, app: Option<&str>, skip: &[String], found: &mut Found) {
        let mut places = MAX_GIVEN.saturating_sub(skip.len() + found.recipes.len());
        let spoken: HashSet<String> = terms(words).into_iter().collect();
        let is_there = |r: &&Recipe| skip.contains(&r.id) || found.recipes.iter().any(|f| f.id == r.id);
        let mut given: Vec<Learned> = s.learned.value.recipes.iter().filter(is_there).map(Learned::new).collect();
        for (score, entry) in self.catalog.search(words, app) {
            if places == 0 {
                break;
            }
            let recipe = s.local.value.recipe(entry);
            let corrects = |l: &Learned| s.local.value.corrected_by(entry) == Some(l.recipe.id.as_str());
            let is_mine = |l: &&Learned| s.has_the_place_of(entry, l, &spoken);
            if skip.contains(&recipe.id) || s.is_forgotten(entry) || given.iter().any(|l| is_mine(&l)) {
                continue;
            }
            // Learned with other words, the search has not found it.
            let mine = learned.iter().filter(is_mine).max_by_key(|l| (corrects(l), l.recipe.wins)).map(|l| l.recipe);
            if mine.is_none() && !self.is_given(&recipe) {
                continue;
            }
            given.extend(mine.map(Learned::new));
            found.recipes.push(mine.cloned().unwrap_or(recipe));
            found.scores.push(score);
            places -= 1;
        }
    }

    /// Whether it works for this system and did not fail the last times.
    fn is_given(&self, r: &Recipe) -> bool {
        self.fits_here(&r.system) && r.fails_in_row < DEMOTED_AFTER
    }

    fn search_learned(&self, learned: &[Learned], words: &str, app: Option<&str>) -> Found {
        let unique = |list: Vec<String>| -> Vec<String> {
            let mut seen = HashSet::new();
            list.into_iter().filter(|t| seen.insert(t.clone())).collect()
        };
        // The utterance decides which recipes are valid; the front app only helps rank them.
        let spoken = unique(terms(words));
        let query = unique(spoken.iter().cloned().chain(app.map(terms).unwrap_or_default()).collect());
        let mut found = Found::default();
        if spoken.is_empty() || learned.is_empty() {
            return found;
        }
        let when_context = context_terms(learned.iter().map(|l| &l.when));
        let said_context = context_terms(learned.iter().map(|l| &l.said));
        let n = learned.len() as f64;
        let mean = learned.iter().map(|l| l.all.len()).sum::<usize>() as f64 / n;
        let mut df: HashMap<&str, usize> = HashMap::new();
        for l in learned {
            let unique: HashSet<&str> = l.all.iter().map(String::as_str).collect();
            for t in unique {
                *df.entry(t).or_default() += 1;
            }
        }
        // Two common terms from the utterance (one if only one was said), and the utterance covers at least half of
        // what distinguishes its «when» or «said».
        let needed = spoken.len().min(2);
        let mut scored: Vec<(f64, usize)> = vec![];
        for (i, l) in learned.iter().enumerate() {
            let mut tf: HashMap<&str, usize> = HashMap::new();
            for t in &l.all {
                *tf.entry(t.as_str()).or_default() += 1;
            }
            let matched = spoken.iter().filter(|q| tf.contains_key(q.as_str())).count();
            if matched < needed || !(covers(&l.when, &when_context, &spoken) || covers(&l.said, &said_context, &spoken)) {
                continue;
            }
            let length = l.all.len() as f64;
            let score: f64 = query
                .iter()
                .filter_map(|q| {
                    let f = *tf.get(q.as_str())? as f64;
                    let k = *df.get(q.as_str()).unwrap_or(&0) as f64;
                    let idf = (1.0 + (n - k + 0.5) / (k + 0.5)).ln();
                    Some(idf * f * 2.2 / (f + 1.2 * (0.25 + 0.75 * length / mean)))
                })
                .sum();
            scored.push((score, i));
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (score, i) in scored.into_iter().take(MAX_GIVEN) {
            found.recipes.push(learned[i].recipe.clone());
            found.scores.push(score);
        }
        found
    }

    /// App data for this system.
    pub fn fact_for(&self, app: &str) -> Option<String> {
        let s = self.lock();
        let mut facts = s.learned.value.facts.iter();
        facts.find(|f| f.app.eq_ignore_ascii_case(app) && self.fits_here(&f.system)).map(|f| f.text.clone())
    }

    // MARK: Signals

    /// Count one use of each given recipe: success (with the steps it took) or failure.
    pub fn record_use(&self, ids: &[String], success: bool, steps: u32) {
        self.count(ids, |r| {
            r.uses += 1;
            r.last_used = today();
            if success {
                r.wins += 1;
                r.fails_in_row = 0;
                r.mean_steps = ((r.mean_steps * f64::from(r.wins - 1)) + f64::from(steps)) / f64::from(r.wins);
                r.mean_steps = (r.mean_steps * 10.0).round() / 10.0;
                r.best_steps = if r.best_steps == 0 { steps } else { r.best_steps.min(steps) };
            } else {
                r.fails += 1;
                r.fails_in_row += 1;
            }
        });
    }

    /// The task repeated immediately: what was counted as a success was not.
    pub fn record_repeat(&self, ids: &[String]) {
        self.count(ids, |r| {
            r.wins = r.wins.saturating_sub(1);
            r.fails += 1;
            r.fails_in_row += 1;
        });
    }

    /// Notes down what happened with these recipes: the learned ones and the ones of the catalog, each in its file.
    fn count(&self, ids: &[String], tally: impl Fn(&mut Recipe)) {
        let mut s = self.lock();
        let mut learned: Vec<&mut Recipe> = s.learned.value.recipes.iter_mut().filter(|r| ids.contains(&r.id)).collect();
        learned.iter_mut().for_each(|r| tally(r));
        if !learned.is_empty() {
            s.learned.save();
        }
        for entry in self.catalog.entries().iter().filter(|e| ids.iter().any(|id| e.is_called(id))) {
            s.local.refresh();
            if !s.is_forgotten(entry) {
                let mut recipe = s.local.value.recipe(entry);
                tally(&mut recipe);
                s.local.value.keep(entry, recipe);
                s.local.save();
            }
        }
    }

    // MARK: Changes

    /// Verify a change and save it. `private` is what cannot appear (`private_words` from the tasks it comes from).
    /// Returns the recipe id, or the app data; if anything fails, nothing is saved.
    pub fn apply(&self, change: Change, private: &HashSet<String>, origin: &str) -> Result<String, &'static str> {
        match change {
            Change::Recipe { id, when, said, app, steps, avoid } => {
                let when = clean(&when, WHEN_CHARS);
                let said = clean(&said, SAID_CHARS);
                let app = clean(&app, APP_CHARS).to_lowercase();
                if when.is_empty() {
                    return Err("no_when");
                }
                let mut s = self.lock();
                s.local.refresh();
                let corrected = id.as_deref().and_then(|id| self.catalog.entry(id));
                if corrected.is_some_and(|e| s.is_forgotten(e)) {
                    return Err("forgotten");
                }
                // With the id of one and the words of another task, it corrects nothing.
                let corrected = corrected.filter(|e| e.is_corrected_by(&when, &said));
                let as_it_came = corrected.map(|e| s.local.value.recipe(e));
                let mine = s.learned.value.recipes.iter().find(|r| id.as_ref() == Some(&r.id));
                // The lines that a correction leaves as they were do not come from this task.
                let has = |r: &Recipe, line: &String| {
                    let is_a_name = r.app.eq_ignore_ascii_case(line);
                    is_a_name || r.when == *line || r.said == *line || r.steps.contains(line) || r.avoid.contains(line)
                };
                let is_kept = |line: &String| mine.into_iter().chain(&as_it_came).any(|r| has(r, line));
                let check_line = |line: &String| if is_kept(line) { Ok(()) } else { check_text(line, private) };
                [&when, &said, &app].into_iter().try_for_each(check_line)?;
                let mut kept_steps = vec![];
                for step in steps.iter().map(|x| clean(x, STEP_CHARS)).filter(|x| !x.is_empty()).take(MAX_STEPS) {
                    if has_coordinates(&step) {
                        continue;
                    }
                    check_line(&step)?;
                    kept_steps.push(step);
                }
                if kept_steps.is_empty() {
                    return Err("no_steps");
                }
                let mut kept_avoid = vec![];
                for a in avoid.iter().map(|x| clean(x, STEP_CHARS)).filter(|x| !x.is_empty()).take(MAX_AVOID) {
                    check_line(&a)?;
                    kept_avoid.push(a);
                }
                let before = corrected.and_then(|e| s.correction(e)).map(|r| r.id.clone());
                // The words of the catalog, so that the correction is found on its own.
                let said = if said.is_empty() { as_it_came.map(|r| r.said).unwrap_or_default() } else { said };
                let recipes = &s.learned.value.recipes;
                let system = self.system().to_string();
                let target = recipes
                    .iter()
                    .position(|r| id.as_ref() == Some(&r.id) || before.as_ref() == Some(&r.id))
                    .or_else(|| {
                        // Nearly the same task: the same «when», or the utterance as its «said» or as the Spanish
                        // «when» of a previous recipe.
                        let (new_when, new_said) = (terms(&when), terms(&said));
                        recipes.iter().position(|r| {
                            r.app.eq_ignore_ascii_case(&app)
                                && self.fits_here(&r.system)
                                && (similar(&terms(&r.when), &new_when) >= 0.7
                                    || (!new_said.is_empty()
                                        && (similar(&terms(&r.said), &new_said) >= 0.7
                                            || similar(&terms(&r.when), &new_said) >= 0.7)))
                        })
                    });
                let is_of = |e: &&catalog::Entry| s.correction(e).is_some_and(|r| target.is_some_and(|i| recipes[i].id == r.id));
                let was_of = self.catalog.entries().iter().find(is_of);
                let another = next_id(recipes.iter().map(|r| r.id.as_str()).chain(s.local.value.corrections()));
                let recipes = &mut s.learned.value.recipes;
                let id = match target {
                    Some(i) => {
                        let r = &mut recipes[i];
                        r.when = when;
                        // Without a new «said», the existing one stays.
                        if !said.is_empty() || r.said.is_empty() {
                            r.said = said;
                        }
                        r.app = app;
                        r.steps = kept_steps;
                        r.avoid = kept_avoid;
                        r.fails_in_row = 0;
                        r.origin = origin.to_string();
                        r.id.clone()
                    }
                    None => {
                        let id = another;
                        recipes.push(Recipe {
                            id: id.clone(),
                            when,
                            said,
                            app,
                            system,
                            steps: kept_steps,
                            avoid: kept_avoid,
                            origin: origin.to_string(),
                            last_used: today(),
                            ..Recipe::default()
                        });
                        if recipes.len() > MAX_RECIPES {
                            // The least useful one goes: fewer successes and, on a tie, the one used longest ago.
                            if let Some(worst) = recipes
                                .iter()
                                .enumerate()
                                .filter(|(_, r)| r.id != id)
                                .min_by(|a, b| a.1.wins.cmp(&b.1.wins).then(a.1.last_used.cmp(&b.1.last_used)))
                                .map(|(i, _)| i)
                            {
                                let worst = recipes.remove(worst);
                                if s.local.value.free(&worst.id) {
                                    s.local.save();
                                }
                            }
                        }
                        id
                    }
                };
                s.learned.save();
                // Rewritten for another task, it does not correct that one any more.
                let is_another = |e: &catalog::Entry| {
                    let now = s.learned.value.recipes.iter().find(|r| r.id == id);
                    now.is_some_and(|r| !e.is_corrected_by(&r.when, &r.said))
                };
                if let Some(e) = corrected {
                    s.local.value.correct(e, &id);
                    s.local.save();
                } else if was_of.is_some_and(is_another) && s.local.value.free(&id) {
                    s.local.save();
                }
                Ok(id)
            }
            Change::Fact { app, text } => {
                let app = clean(&app, APP_CHARS).to_lowercase();
                if app.is_empty() {
                    return Err("no_app");
                }
                let text = clean(&text, FACT_CHARS);
                if !text.is_empty() {
                    check_text(&text, private)?;
                    if has_coordinates(&text) {
                        return Err("coordinates");
                    }
                }
                let mut s = self.lock();
                let system = self.system().to_string();
                let facts = &mut s.learned.value.facts;
                facts.retain(|f| !(f.app == app && f.system == system));
                if !text.is_empty() {
                    facts.push(AppFact { app: app.clone(), system, text });
                }
                s.learned.save();
                Ok(app)
            }
        }
    }

    /// Forgets a recipe. One that came with the app never comes back.
    pub fn remove(&self, id: &str) -> bool {
        let mut s = self.lock();
        s.local.refresh();
        let recipes = &mut s.learned.value.recipes;
        let own = recipes.iter().position(|r| r.id == id).map(|i| recipes.remove(i));
        let factory = if let Some(r) = &own {
            s.learned.save();
            // Without the one that corrected it, the one of the catalog would be back. If it is back already, it stays.
            let corrected = s.local.value.corrects(id);
            if self.is_given(r) { corrected } else { None }
        } else {
            self.catalog.entry(id).filter(|e| !s.is_forgotten(e)).map(|e| e.number().to_string())
        };
        let changed = if let Some(number) = &factory {
            s.local.value.forget(number);
            true
        } else {
            s.local.value.free(id)
        };
        if changed {
            s.local.save();
        }
        own.is_some() || factory.is_some()
    }

    /// Everything, for local control: first what was learned, then what came with the app and is still used as it came.
    pub fn export(&self) -> Value {
        let mut s = self.lock();
        let factory = self.factory(&mut s);
        let mut recipes = s.learned.value.recipes.clone();
        let as_it_came = |e: &&catalog::Entry| !s.is_forgotten(e) && !s.correction(e).is_some_and(|r| self.is_given(r));
        recipes.extend(factory.iter().filter(as_it_came).map(|e| s.local.value.recipe(e)));
        json!({
            "recipes": recipes,
            "app_facts": s.learned.value.facts,
            "enabled": self.is_enabled(),
            "catalog": s.wanted.value.0,
        })
    }

    /// What reflection needs to see to improve instead of duplicate: the given recipes and similar ones, and the app
    /// data for the task.
    pub fn related(&self, ids: &[String], words: &str, apps: &[String]) -> (Vec<Recipe>, Vec<AppFact>) {
        let mut recipes: Vec<Recipe> = {
            let s = self.lock();
            let learned = s.learned.value.recipes.iter().filter(|r| ids.contains(&r.id)).cloned();
            let is_there = |e: &&catalog::Entry| ids.iter().any(|id| e.is_called(id)) && !s.is_forgotten(e);
            let factory = self.catalog.entries().iter().filter(is_there);
            learned.chain(factory.map(|e| s.local.value.recipe(e))).collect()
        };
        let known: Vec<String> = recipes.iter().map(|r| r.id.clone()).collect();
        for app in apps.iter().map(String::as_str).chain(std::iter::once("")) {
            let app = (!app.is_empty()).then_some(app);
            for r in self.find(words, app, &known).recipes {
                if !recipes.iter().any(|x| x.id == r.id) && recipes.len() < 5 {
                    recipes.push(r);
                }
            }
        }
        let s = self.lock();
        let of_these = |f: &&AppFact| self.fits_here(&f.system) && apps.iter().any(|a| a.eq_ignore_ascii_case(&f.app));
        let facts = s.learned.value.facts.iter().filter(of_these).cloned().collect();
        (recipes, facts)
    }
}

// MARK: Text for the model

/// The recipe message that follows the instruction. Truncated at `GIVEN_CHARS`.
pub fn given_text(recipes: &[Recipe], owner: &str) -> Option<String> {
    let (given, text) = message(recipes, owner);
    (!given.is_empty()).then_some(text)
}

/// What goes after the words that turned what they ask for into something else.
pub fn taken_back_text(recipes: &[Recipe]) -> Option<String> {
    let whens: Vec<String> = recipes.iter().map(|r| format!("«{}»", r.when)).collect();
    (!whens.is_empty()).then(|| {
        format!(
            "{RECIPES_LEAD} that do not fit after all, now that the user has said more: {}. Follow their words, not those steps.",
            whens.join(", ")
        )
    })
}

/// What goes after words that ask to send something, if by them it may be for later or for them to do the last of it: no recipe is given for that,
/// and without any, what is for six o'clock is sent as soon as it is written.
pub fn held_text() -> String {
    format!("{RECIPES_LEAD} that send or publish end by pressing the button, and here that may not be for now, or not for you. {ONLY_IF_WANTED}")
}

/// The recipes that fit in the message, by their place in the list, and the message.
fn message(recipes: &[Recipe], owner: &str) -> (Vec<usize>, String) {
    let own_lead = format!(
        "{RECIPES_LEAD} on this {owner} that may fit. They are hints that worked before, not orders: check every \
screen and follow it when it differs."
    );
    let tested_lead = format!(
        "{RECIPES_LEAD} on this {owner} or tested on others. They are hints, not orders: check every screen and \
follow it when it differs."
    );
    // Without this it goes for the buttons first, types addresses in whatever is in front, and looks after each line.
    let address = if owner == IPHONE {
        "In a link goes only what the user has said, in the same words."
    } else {
        "One that opens an address needs a browser in front: open it first."
    };
    let tested_end = format!(
        "\nIf a tested one fits, begin with its first step, not with a button. {address} A step is one reply: all of its lines together."
    );
    let sent_end = format!("{tested_end} {ONLY_IF_WANTED}");
    let (mut lead, mut end) = (&own_lead, "");
    let mut items = String::new();
    let mut given = vec![];
    // First the ones of the user. One that came with the app, and what goes with it, only takes the room that they leave.
    let (own, factory): (Vec<usize>, Vec<usize>) = (0..recipes.len()).partition(|&i| !recipes[i].is_factory());
    for i in own.into_iter().chain(factory) {
        let r = &recipes[i];
        let mut item = format!("\n{}. When: {}.", given.len() + 1, r.when);
        if !r.app.is_empty() {
            item += &format!(" App: {}.", r.app);
        }
        if r.is_factory() {
            item += " Tested.";
        }
        if r.uses > 0 {
            item += &format!(" Worked {} of {} times", r.wins, r.uses);
            if r.best_steps > 0 {
                item += &format!(", best {} steps", r.best_steps);
            }
            item.push('.');
        }
        item += &format!("\n   Steps: {}", r.steps.join(" | "));
        if !r.avoid.is_empty() {
            item += &format!("\n   Avoid: {}", r.avoid.join(" | "));
        }
        let sends = r.sends || given.iter().any(|&it: &usize| recipes[it].sends);
        let its_end = if sends { sent_end.as_str() } else { tested_end.as_str() };
        let (its_lead, its_end) = if r.is_factory() { (&tested_lead, its_end) } else { (&own_lead, "") };
        if [its_lead, &items, &item, its_end].iter().map(|t| t.chars().count()).sum::<usize>() > GIVEN_CHARS {
            continue;
        }
        (lead, end) = (its_lead, its_end);
        items += &item;
        given.push(i);
    }
    (given, format!("{lead}{items}{end}"))
}

// MARK: Words

const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "this", "that", "una", "uno", "unos", "unas", "los", "las", "del", "por", "para",
    "con", "que", "como", "esta", "este", "esto", "ese", "esa", "eso", "mas", "muy", "sin", "sus", "mis", "tus", "les",
    "nos", "pero", "porfa", "favor", "ahora", "luego", "despues", "aqui", "alli", "ahi", "dame", "quiero", "puedes",
    "podrias", "hazme", "haz", "please", "can", "you", "your", "then", "there", "here", "all", "todo", "toda", "todos",
    "todas", "algo", "cual", "cuales", "donde", "cuando", "hay", "tengo", "tiene", "tienes",
];

fn fold(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// No `{…}` placeholders, no accents, lowercase, and no stop words; each word is reduced to its first 5 letters,
/// which in Spanish merges singular and plural and almost all verb forms.
pub fn terms(text: &str) -> Vec<String> {
    let mut plain = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            _ => plain.extend(c.to_lowercase().map(fold)),
        }
    }
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(w))
        .map(|w| w.chars().take(5).collect())
        .collect()
}

/// What appears in more than half of these lists (counting non-empty ones with 3 or more items) is context, like the
/// site or app in almost all recipes: it does not distinguish one task from another.
fn context_terms<'a>(lists: impl Iterator<Item = &'a HashSet<String>>) -> HashSet<String> {
    let full: Vec<&HashSet<String>> = lists.filter(|l| !l.is_empty()).collect();
    if full.len() < 3 {
        return HashSet::new();
    }
    let mut df: HashMap<&str, usize> = HashMap::new();
    for t in full.iter().flat_map(|l| l.iter()) {
        *df.entry(t.as_str()).or_default() += 1;
    }
    df.into_iter().filter(|(_, n)| n * 2 > full.len()).map(|(t, _)| t.to_string()).collect()
}

/// If the spoken text covers at least half of what distinguishes this list (all of it, if everything is context).
fn covers(list: &HashSet<String>, context: &HashSet<String>, spoken: &[String]) -> bool {
    let content: Vec<&String> = list.iter().filter(|t| !context.contains(*t)).collect();
    let content = if content.is_empty() { list.iter().collect() } else { content };
    let covered = content.iter().filter(|t| spoken.contains(t)).count();
    covered > 0 && covered * 2 >= content.len()
}

/// If a «said» comes from what the user said in any of these tasks: its words, excluding placeholders, are all
/// present in one of them. This prevents saving an invented or translated phrase.
pub fn said_fits(said: &str, heard: &[&str]) -> bool {
    let own: HashSet<String> = words(&without_placeholders(said)).collect();
    !own.is_empty() && heard.iter().any(|h| own.is_subset(&words(h).collect()))
}

/// How similar two term lists are (Jaccard): 1 if identical, 0 if they share nothing.
pub fn similar(a: &[String], b: &[String]) -> f64 {
    let a: HashSet<&String> = a.iter().collect();
    let b: HashSet<&String> = b.iter().collect();
    let union = a.union(&b).count();
    if union == 0 { 0.0 } else { a.intersection(&b).count() as f64 / union as f64 }
}

/// One after all of these.
fn next_id<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    let top = ids.filter_map(|id| id.strip_prefix('r')?.parse::<u64>().ok()).max().unwrap_or(0);
    format!("r{}", top + 1)
}

fn clean(text: &str, most: usize) -> String {
    let one: String = text.chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect();
    let one = one.replace('\n', "\\n");
    one.trim().chars().take(most).collect::<String>().trim().to_string()
}

// MARK: Privacidad

fn is_url(token: &str) -> bool {
    token.contains("://")
        || (token.contains('.') && (token.contains('/') || token.contains('?') || token.contains('='))
            && token.chars().next().is_some_and(char::is_alphanumeric))
        || token.starts_with("www.")
}

/// A click, movement, or drag with numbers: they are coordinates of a specific screen. And the number of a screen, which is the one
/// that it had in that order.
fn has_coordinates(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let Some(first) = words.next() else { return false };
    let first = first.to_lowercase();
    ["click", "double_click", "right_click", "move", "drag", "scroll", "hover", "screen"].contains(&first.as_str())
        && words.next().is_some_and(|w| w.trim_start_matches('-').chars().next().is_some_and(|c| c.is_ascii_digit()))
}

/// Words of 3 letters or more, without accents, excluding stop words and those that are only digits.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|w| w.to_lowercase().chars().map(fold).collect::<String>())
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
}

/// The text without what is inside braces: placeholders are never private.
fn without_placeholders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// Splits a URL into path (without the site) and what follows `?` or `#`.
fn url_parts(token: &str) -> (&str, &str) {
    let (place, query) = token.split_once(['?', '#']).unwrap_or((token, ""));
    let place = place.split_once("://").map_or(place, |(_, rest)| rest);
    (place.split_once('/').map_or("", |(_, path)| path), query)
}

/// What is kept of a long one can end in the middle of a letter: up to there, it is read.
fn as_read(part: &str) -> String {
    String::from_utf8_lossy(&unescaped_bytes(part)).into_owned()
}

/// The names, in an address, of what some pages want to be told of themselves: which part of them it is, or in which language.
const OF_THE_PAGE: [&str; 5] = ["gl", "hl", "ia", "tbm", "view"];
/// And of how they show what there is, with what they are told, which is not the name of anybody: in which order, of when, in which money or language.
const OF_HOW: [&str; 16] = [
    "sort", "sortby", "sort_by", "order", "orderby", "order_by", "dir", "t", "time", "range", "period", "curr", "currency", "lang", "language", "filter",
];
const HOW: [&str; 14] = ["all", "asc", "day", "deu", "eng", "eur", "fra", "gbp", "hot", "ita", "new", "spa", "top", "usd"];

fn url_pairs(query: &str) -> impl Iterator<Item = (&str, &str)> {
    query.split(['&', '#', '?']).filter_map(|part| part.split_once('='))
}

/// What the task typed with `type` and cannot remain in a recipe. From a URL, count values after `=` and path words
/// the user said; the site never, because «youtube» or «results» belong to no one.
pub fn private_words(typed: &[String], said: &str) -> HashSet<String> {
    let said: HashSet<String> = words(said).collect();
    let mut out = HashSet::new();
    for text in typed {
        let text = text.replace("\\n", " ").replace("\\t", " ");
        for token in text.split_whitespace() {
            if is_url(token) {
                let (path, query) = url_parts(token);
                out.extend(words(&as_read(path)).filter(|w| said.contains(w)));
                for (name, value) in url_pairs(query) {
                    // Without it the recipe leads somewhere else: «tbm=nws».
                    let is_how = OF_HOW.contains(&name) && HOW.contains(&value.to_lowercase().as_str());
                    let is_of_the_page = is_how || OF_THE_PAGE.contains(&name) && value.chars().count() <= 3;
                    out.extend(words(&as_read(value)).filter(|w| !is_of_the_page || said.contains(w)));
                }
            } else {
                out.extend(words(&as_read(token)));
            }
        }
    }
    out
}

/// What is never saved: emails, long numbers (6 consecutive digits, or 7 with spaces or hyphens, like a phone
/// number), non-placeholder URL values, and what the task typed.
pub fn check_text(text: &str, private: &HashSet<String>) -> Result<(), &'static str> {
    let (mut run, mut spread) = (0, 0);
    for c in text.chars() {
        if c.is_ascii_digit() {
            run += 1;
            spread += 1;
        } else {
            run = 0;
            if !" -.()/+".contains(c) {
                spread = 0;
            }
        }
        if run >= 6 || spread >= 7 {
            return Err("long_number");
        }
    }
    let text = without_placeholders(text);
    for token in text.split_whitespace() {
        let token = token.trim_matches(|c: char| "\"'()[],;|".contains(c));
        if let Some(at) = token.find('@') {
            if at > 0 && token[at..].contains('.') {
                return Err("email");
            }
        }
        if is_url(token) {
            let (path, query) = url_parts(token);
            if words(&as_read(path)).any(|w| private.contains(&w)) {
                return Err("typed_text");
            }
            for (_, value) in url_pairs(query) {
                let value = value.trim_end_matches("\\n");
                if !(value.is_empty() || value.chars().count() <= 3) {
                    return Err("value_in_url");
                }
                if words(value).any(|w| private.contains(&w)) {
                    return Err("typed_text");
                }
            }
            continue;
        }
        if words(&as_read(token)).any(|w| private.contains(&w)) {
            return Err("typed_text");
        }
    }
    Ok(())
}

/// Reads the changes from the reflection response: `{"changes": [...]}`, with or without surrounding text.
pub fn parse_changes(text: &str) -> Option<Vec<Change>> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    let list = value.get("changes")?.as_array()?;
    let string = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let strings = |v: &Value, k: &str| -> Vec<String> {
        v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    Some(
        list.iter()
            .filter_map(|c| match c.get("type").and_then(Value::as_str) {
                Some("recipe") => Some(Change::Recipe {
                    id: c.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
                    when: string(c, "when"),
                    said: string(c, "said"),
                    app: string(c, "app"),
                    steps: strings(c, "steps"),
                    avoid: strings(c, "avoid"),
                }),
                Some("app_fact") => Some(Change::Fact { app: string(c, "app"), text: string(c, "text") }),
                _ => None,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video() -> Change {
        Change::Recipe {
            id: None,
            when: "play a video about {topic} on YouTube".into(),
            said: "pon un vídeo de {tema} en YouTube".into(),
            app: "chrome".into(),
            steps: vec!["key ctrl+l".into(), "type youtube.com/results?search_query={topic}\\n".into(), "click the first video".into()],
            avoid: vec!["the YouTube search box loads slowly".into()],
        }
    }

    /// A recipe without «said», like the old ones.
    fn plain(when: &str, app: &str, steps: &[&str]) -> Change {
        Change::Recipe {
            id: None,
            when: when.into(),
            said: String::new(),
            app: app.into(),
            steps: steps.iter().map(|s| s.to_string()).collect(),
            avoid: vec![],
        }
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn terms_fold_accents_plurals_and_placeholders() {
        assert_eq!(terms("Pon un VÍDEO de {tema} en YouTube"), vec!["pon", "video", "youtu"]);
        assert_eq!(terms("vídeos"), terms("video"));
        assert_eq!(terms("canciones"), terms("canción"));
        assert!(terms("la de en y o").is_empty());
    }

    #[test]
    fn finds_the_recipe_that_fits_and_not_others() {
        let m = Memory::in_memory(Os::Windows);
        let id = m.apply(video(), &none(), "reflection").unwrap();
        m.apply(
            Change::Recipe {
                id: None,
                when: "calculate {operation} in Calculator".into(),
                said: "calcula {operación} en la calculadora".into(),
                app: "calculatorapp".into(),
                steps: vec!["open_app Calculator".into(), "type {operation}=".into()],
                avoid: vec![],
            },
            &none(),
            "reflection",
        )
        .unwrap();
        // In Spanish it finds its «said»; in English, its «when».
        let found = m.search("pon un video de gatitos en youtube", Some("chrome"), &[]);
        assert_eq!(found.recipes.len(), 1);
        assert_eq!(found.recipes[0].id, id);
        assert_eq!(m.search("play a video of kittens on youtube", None, &[]).recipes[0].id, id);
        // One common word, and not from the «when», is not enough.
        assert!(m.search("abre chrome", Some("explorer"), &[]).recipes.is_empty());
        assert!(m.search("calcula 25 por 4", None, &[]).recipes[0].when.contains("Calculator"));
        // What is already given is not repeated.
        assert!(m.search("pon un video de gatitos en youtube", Some("chrome"), &[id]).recipes.is_empty());
        // Those from another system do not appear.
        assert!(Memory::in_memory(Os::Linux).search("pon un video en youtube", None, &[]).recipes.is_empty());
    }

    #[test]
    fn the_site_name_alone_does_not_make_a_recipe_fit() {
        let m = Memory::in_memory(Os::Linux);
        let add = |when: &str| {
            let change = plain(when, "org.gnome.epiphany", &["Haz clic en Preferencias arriba a la derecha."]);
            m.apply(change, &none(), "reflection").unwrap()
        };
        // Four recipes that all appeared in any panel task.
        let theme = add("poner el tema oscuro en el panel de pruebas");
        // With a single recipe there is no context to discount: the said must cover half of its «when».
        assert!(m.search("En el panel de pruebas, pon el texto en tamaño grande.", None, &[]).recipes.is_empty());
        assert_eq!(m.search("En el panel de pruebas, pon el tema oscuro.", None, &[]).recipes[0].id, theme);
        let size = add("cambiar el tamaño del texto a {tamaño} en el panel de pruebas");
        let stats = add("dejar de compartir las estadísticas de uso en el panel de pruebas");
        let digest = add("cambiar la frecuencia del resumen de actividad a {frecuencia} en el panel de pruebas");
        let ids = |words: &str| -> Vec<String> { m.search(words, None, &[]).recipes.into_iter().map(|r| r.id).collect() };
        assert_eq!(ids("En el panel de pruebas, pon el tema oscuro."), std::slice::from_ref(&theme));
        assert_eq!(ids("En el panel de pruebas, pon el texto en tamaño grande."), [size]);
        assert_eq!(ids("En el panel de pruebas, deja de compartir las estadísticas de uso."), [stats]);
        assert_eq!(ids("En el panel de pruebas, haz que el resumen de actividad me llegue cada día."), [digest]);
        assert!(ids("En el panel de pruebas, abre el Perfil.").is_empty());
        // It also fits without stating the place: «panel» and «tests» were already context.
        assert_eq!(ids("pon el tema oscuro"), [theme]);
    }

    #[test]
    fn english_recipes_fit_by_what_the_user_said() {
        let m = Memory::in_memory(Os::Linux);
        let add = |when: &str, said: &str| {
            let change = Change::Recipe {
                id: None,
                when: when.into(),
                said: said.into(),
                app: "org.gnome.epiphany".into(),
                steps: vec!["click Preferences at the top right".into()],
                avoid: vec![],
            };
            m.apply(change, &none(), "reflection").unwrap()
        };
        let theme = add("turn on the dark theme in the test panel", "en el panel de pruebas, pon el tema oscuro");
        let size = add("set the text size to {size} in the test panel", "en el panel de pruebas, pon el texto en tamaño {tamaño}");
        let stats = add(
            "stop sharing usage statistics in the test panel",
            "en el panel de pruebas, deja de compartir las estadísticas de uso",
        );
        let digest = add(
            "set how often the activity digest comes to {frequency} in the test panel",
            "en el panel de pruebas, haz que el resumen de actividad me llegue {cada cuánto}",
        );
        let ids = |words: &str| -> Vec<String> { m.search(words, None, &[]).recipes.into_iter().map(|r| r.id).collect() };
        assert_eq!(ids("En el panel de pruebas, pon el tema oscuro."), std::slice::from_ref(&theme));
        assert_eq!(ids("En el panel de pruebas, pon el texto en tamaño grande."), [size]);
        assert_eq!(ids("En el panel de pruebas, deja de compartir las estadísticas de uso."), [stats]);
        assert_eq!(ids("En el panel de pruebas, haz que el resumen de actividad me llegue cada semana."), [digest]);
        assert!(ids("En el panel de pruebas, abre el Perfil.").is_empty());
        assert_eq!(ids("pon el tema oscuro"), std::slice::from_ref(&theme));
        assert_eq!(ids("turn on the dark theme in the test panel"), [theme]);
    }

    #[test]
    fn said_must_come_from_what_was_heard() {
        let heard = ["Pon un vídeo de gatitos en YouTube.", "abre la calculadora"];
        assert!(said_fits("pon un video de {tema} en youtube", &heard));
        assert!(said_fits("abre la {app}", &heard));
        // Translated, invented, or just gaps: no.
        assert!(!said_fits("play a video about {topic} on YouTube", &heard));
        assert!(!said_fits("pon una canción de {tema} en Spotify", &heard));
        assert!(!said_fits("{todo}", &heard));
        // The words must be in the same task.
        assert!(!said_fits("abre un vídeo de {tema}", &heard));
    }

    #[test]
    fn given_text_is_short_and_says_how_it_went() {
        let m = Memory::in_memory(Os::Windows);
        let id = m.apply(video(), &none(), "reflection").unwrap();
        m.record_use(std::slice::from_ref(&id), true, 3);
        m.record_use(std::slice::from_ref(&id), true, 2);
        let found = m.search("pon un video de youtube", None, &[]);
        let text = given_text(&found.recipes, "PC").unwrap();
        assert!(text.starts_with("Recipes from earlier tasks on this PC that may fit."));
        // The model only receives English: the «said» is for searching.
        assert!(text.contains("1. When: play a video about {topic} on YouTube. App: chrome. Worked 2 of 2 times, best 2 steps."));
        assert!(!text.contains("pon un"));
        assert!(text.contains("Steps: key ctrl+l | type youtube.com/results?search_query={topic}\\n | click the first video"));
        assert!(text.contains("Avoid: the YouTube search box loads slowly"));
        assert!(text.chars().count() <= GIVEN_CHARS);
        assert!(given_text(&[], "PC").is_none());
    }

    /// The ones that are found count as used, and with a failure, against them.
    #[test]
    fn one_that_does_not_fit_in_the_message_is_not_found() {
        let m = Memory::in_memory(Os::Windows);
        for place in ["YouTube", "Vimeo", "Twitch"] {
            let mut change = plain(&format!("play a video about {{topic}} on {place}"), "chrome", &[]);
            if let Change::Recipe { steps, .. } = &mut change {
                steps.extend((0..MAX_STEPS).map(|n| format!("step {n} {}", "more ".repeat(20))));
            }
            m.apply(change, &none(), "reflection").unwrap();
        }
        let words = "play a video about cats on YouTube, on Vimeo or on Twitch";
        let found = m.search(words, None, &[]);
        assert_eq!((found.recipes.len(), found.scores.len()), (2, 2));
        assert_eq!(given_text(&found.recipes, Os::Windows.owner_machine()).unwrap().matches("When: ").count(), 2);
        // The other one is found with the next words.
        let given: Vec<String> = found.recipes.iter().map(|r| r.id.clone()).collect();
        let next = m.search(words, None, &given).recipes;
        assert!(next.len() == 1 && !given.contains(&next[0].id));
    }

    #[test]
    fn two_failures_in_a_row_hide_a_recipe_until_it_is_rewritten() {
        let m = Memory::in_memory(Os::Windows);
        let id = m.apply(video(), &none(), "reflection").unwrap();
        m.record_use(std::slice::from_ref(&id), false, 5);
        assert_eq!(m.search("video en youtube", None, &[]).recipes.len(), 1);
        m.record_use(std::slice::from_ref(&id), false, 5);
        assert!(m.search("video en youtube", None, &[]).recipes.is_empty());
        // Rewritten (same id, no «said»: the one it had remains), it returns.
        let Change::Recipe { when, app, steps, avoid, .. } = video() else { unreachable!() };
        let fixed = Change::Recipe { id: Some(id.clone()), when, said: String::new(), app, steps, avoid };
        m.apply(fixed, &none(), "reflection").unwrap();
        assert_eq!(m.search("pon un vídeo en youtube", None, &[]).recipes[0].said, "pon un vídeo de {tema} en YouTube");
        assert_eq!(m.search("video en youtube", None, &[]).recipes.len(), 1);
        assert_eq!(m.recipe_count(), 1);
    }

    #[test]
    fn a_similar_new_recipe_improves_the_old_one() {
        let m = Memory::in_memory(Os::Windows);
        let id = m.apply(video(), &none(), "reflection").unwrap();
        let again = Change::Recipe {
            id: None,
            when: "play video about {topic} on YouTube".into(),
            said: "ponme un vídeo de {tema} en YouTube".into(),
            app: "chrome".into(),
            steps: vec!["key ctrl+l".into(), "type youtube.com/results?search_query={topic}\\n".into()],
            avoid: vec![],
        };
        assert_eq!(m.apply(again, &none(), "reflection").unwrap(), id);
        assert_eq!(m.recipe_count(), 1);
        // An older one, with the «when» in Spanish, improves the same one in English: its «said» resembles it.
        let old = m.apply(plain("descargar una copia de tus datos", "epiphany", &["click Settings"]), &none(), "entry").unwrap();
        let english = Change::Recipe {
            id: None,
            when: "download a copy of your data".into(),
            said: "descarga una copia de mis datos".into(),
            app: "epiphany".into(),
            steps: vec!["click Settings".into(), "click Download a copy of your data".into()],
            avoid: vec![],
        };
        assert_eq!(m.apply(english, &none(), "reflection").unwrap(), old);
        assert_eq!(m.recipe_count(), 2);
        assert_eq!(m.search("descarga una copia de mis datos", None, &[]).recipes[0].when, "download a copy of your data");
    }

    #[test]
    fn private_words_take_values_and_said_paths_but_not_sites() {
        let said = "pon un vídeo de Ariana Grande en YouTube y escribe a mamá que llego tarde, y abre el perfil de lucía";
        let typed = vec![
            "youtube.com/results?search_query=ariana%20grande\\n".to_string(),
            "Hola mamá, llego tarde".to_string(),
            "https://example.org/lucia.perez".to_string(),
        ];
        let private = private_words(&typed, said);
        for w in ["ariana", "grande", "hola", "mama", "llego", "tarde", "lucia"] {
            assert!(private.contains(w), "{w}");
        }
        // As the web writes them, they are the same words.
        let written = private_words(&["https://example.org/luc%C3%ADa?q=jarr%C3%B3n%20azul+sol%26mar&size=100%".to_string()], said);
        assert_eq!(written, ["lucia", "jarron", "azul", "sol", "mar"].map(String::from).into());
        for step in ["type https://example.org/luc%C3%ADa", "open_app Maps https://example.org/luc%C3%ADa?q={place}", "type jarr%C3%B3n", "type example.org/?q=mar"] {
            assert_eq!(check_text(step, &written), Err("typed_text"), "{step}");
        }
        assert_eq!(check_text("type example.org/?q={place}&size=100&hl=eng", &written), Ok(()));
        // Neither the site nor the fixed parts of the URL belong to anyone; «perez» was not said by the user.
        for w in ["youtube", "com", "results", "search", "query", "facebook", "perez"] {
            assert!(!private.contains(w), "{w}");
        }
    }

    /// It learns its own one from the one that comes with the app, with the same link, and gives that one from then on.
    #[test]
    fn a_learned_recipe_does_not_take_away_the_link_of_the_tested_one_that_it_is_in_the_place_of() {
        const SAID: &str = "Dile a +44 7700 900123 por WhatsApp que llego tarde";
        const LINK: &str = "open_app WhatsApp https://wa.me/{number}?text={text}";
        let catalog = json!({"recipes": [{
            "id": "f1", "name": "whatsapp-message", "when": "send a WhatsApp message", "said": {"es": ["manda un WhatsApp", "dile a {nombre} por WhatsApp"]},
            "app": "whatsapp", "steps": [LINK]
        }]});
        let m = Memory::in_memory_with(Os::Mac, &catalog.to_string());
        let given = |said: &str| m.search(said, None, &[]).recipes.into_iter().map(|r| r.id).collect::<Vec<_>>();
        let tested = given(SAID);
        assert_eq!((tested.len(), m.tested_steps(&tested, SAID)), (1, vec![LINK.to_string()]));
        let own = Change::Recipe {
            id: None,
            when: "send a WhatsApp message".into(),
            said: "manda un WhatsApp".into(),
            app: "whatsapp".into(),
            steps: vec![LINK.into(), "click Send".into()],
            avoid: vec![],
        };
        m.apply(own, &none(), "reflection").unwrap();
        let learned = given(SAID);
        assert_ne!(learned, tested, "it is in its place");
        assert_eq!(m.tested_steps(&learned, SAID), [LINK], "only what came with the app is tested");
        // With words that do not ask for it, there is none in whose place it is.
        assert!(m.tested_steps(&learned, "abre WhatsApp").is_empty());
        assert!(m.tested_steps(&[], SAID).is_empty());
    }

    /// Of a long task only the beginning of each thing it did is left, and a link can end there in the middle of a letter.
    #[test]
    fn a_link_cut_inside_a_letter_still_keeps_its_words_out_of_what_is_learned() {
        let link = "https://www.google.com/search?q=Perfil%20Marta%20%C3%91and%C3%BA%E2%82%AC";
        for end in link.find("%20%C3").unwrap()..=link.len() {
            let private = private_words(&[link[..end].to_string()], "búscala en Google");
            assert_eq!(check_text("click the profile of Marta", &private), Err("typed_text"), "{}: {private:?}", &link[..end]);
        }
    }

    /// It is in the address because the page wants it, and without it the recipe leads somewhere else.
    #[test]
    fn a_fixed_part_of_an_address_is_nobodys() {
        for (typed, said, step) in [
            ("https://www.google.com/search?q=gatos&tbm=vid\\n", "busca en Google vídeos de gatos", "type https://www.google.com/search?q={tema}&tbm=vid\\n"),
            ("https://duckduckgo.com/?q=gatos&ia=web\\n", "busca gatos en DuckDuckGo", "type https://duckduckgo.com/?q={tema}&ia=web\\n"),
            ("https://www.google.com/maps/dir/?api=1&destination=Toledo\\n", "llévame a Toledo", "type https://www.google.com/maps/dir/?api=1&destination={place}\\n"),
            ("https://www.reddit.com/search/?q=rust&sort=new\\n", "busca lo nuevo de rust en Reddit", "type https://www.reddit.com/search/?q={tema}&sort=new\\n"),
            ("https://www.reddit.com/r/rust/top/?t=day\\n", "abre lo mejor del día en rust", "type https://www.reddit.com/r/{sub}/top/?t=day\\n"),
            ("https://www.google.com/travel/flights?q=madrid&curr=EUR\\n", "vuelos a madrid", "type https://www.google.com/travel/flights?q={lugar}&curr=EUR\\n"),
        ] {
            assert_eq!(check_text(step, &private_words(&[typed.to_string()], said)), Ok(()), "{step}");
        }
        // Of three letters too, what goes anywhere else is of them, also what they have not said: the model can have read it.
        for said in ["escribe a Ana", "escríbele"] {
            let private = private_words(&["https://example.org/?to=Ana&hl=eng".to_string()], said);
            assert_eq!(check_text("type https://example.org/?to=Ana&hl=eng", &private), Err("typed_text"), "{said}");
            assert_eq!(check_text("click Ana", &private), Err("typed_text"), "{said}");
        }
        // Nor is it of the page because it goes with a name of the page, or because it is written like one of its words.
        for address in ["https://example.org/?sort=Ana", "https://example.org/?to=Spa", "https://example.org/?name=Ita&sort=new"] {
            let private = private_words(&[address.to_string()], "escríbele");
            assert_eq!(check_text(&format!("type {address}"), &private), Err("typed_text"), "{address}");
        }
    }

    #[test]
    fn privacy_keeps_out_what_was_typed_and_personal_data() {
        let m = Memory::in_memory(Os::Windows);
        let said = "pon un vídeo de ariana grande en youtube y dile a mamá que llego tarde";
        let typed = vec!["youtube.com/results?search_query=ariana grande\\n".to_string(), "hola mamá, llego tarde".to_string()];
        let private = private_words(&typed, said);
        let with = |when: &str, step: &str| plain(when, "chrome", &[step]);
        // Typed input only enters as a slot; the site name can still go in.
        assert_eq!(m.apply(with("play a video about Ariana on YouTube", "key ctrl+l"), &private, "reflection"), Err("typed_text"));
        assert_eq!(m.apply(with("write to {person}", "type hola mamá"), &private, "reflection"), Err("typed_text"));
        assert_eq!(m.apply(with("write to mamá", "type {message}"), &private, "reflection"), Err("typed_text"));
        assert_eq!(
            m.apply(with("play a video", "type youtube.com/results?search_query=ariana\\n"), &private, "reflection"),
            Err("value_in_url")
        );
        assert_eq!(
            m.apply(with("play a video", "type youtube.com/results?search_query=xyzw\\n"), &none(), "reflection"),
            Err("value_in_url")
        );
        // Same for «said»: the searched term goes in as a slot.
        let Change::Recipe { when, app, steps, avoid, .. } = video() else { unreachable!() };
        let leaky = Change::Recipe { id: None, when, said: "pon un vídeo de ariana grande en youtube".into(), app, steps, avoid };
        assert_eq!(m.apply(leaky, &private, "reflection"), Err("typed_text"));
        let good = Change::Recipe {
            id: None,
            when: "play a video about {topic} on YouTube".into(),
            said: "pon un vídeo de {tema} en YouTube".into(),
            app: "chrome".into(),
            steps: vec!["key ctrl+l".into(), "type youtube.com/results?search_query={topic}\\n".into(), "click the first video in the results".into()],
            avoid: vec![],
        };
        assert!(m.apply(good, &private, "reflection").is_ok());
        // No emails or long numbers, even with spaces.
        assert_eq!(m.apply(with("write to {person}", "type ana@example.org"), &none(), "reflection"), Err("email"));
        assert_eq!(m.apply(with("call {person}", "type 600123456"), &none(), "reflection"), Err("long_number"));
        assert_eq!(m.apply(with("call {person}", "type 600 12 34 56"), &none(), "reflection"), Err("long_number"));
        assert!(m.apply(with("calculate {operation}", "type 25*4="), &none(), "reflection").is_ok());
        // Coordinate clicks are removed, and so is the number that a screen had then; if no step remains, there is no recipe.
        assert_eq!(m.apply(with("open the menu", "click 120 40"), &none(), "reflection"), Err("no_steps"));
        let steps = ["screen 3", "click 120 40", "key alt"];
        let id = m.apply(plain("open the menu of {app}", "notepad", &steps), &none(), "reflection").unwrap();
        let all = m.export();
        let steps = all["recipes"].as_array().unwrap().iter().find(|r| r["id"] == id.as_str()).unwrap()["steps"].clone();
        assert_eq!(steps, json!(["key alt"]));
    }

    #[test]
    fn app_facts_replace_and_delete() {
        let m = Memory::in_memory(Os::Linux);
        m.apply(Change::Fact { app: "Spotify".into(), text: "ctrl+l searches".into() }, &none(), "reflection").unwrap();
        assert_eq!(m.fact_for("spotify").as_deref(), Some("ctrl+l searches"));
        m.apply(Change::Fact { app: "spotify".into(), text: "ctrl+k searches".into() }, &none(), "reflection").unwrap();
        assert_eq!(m.fact_for("SPOTIFY").as_deref(), Some("ctrl+k searches"));
        m.apply(Change::Fact { app: "spotify".into(), text: String::new() }, &none(), "entry").unwrap();
        assert!(m.fact_for("spotify").is_none());
        // The Linux part does not appear on Windows.
        let w = Memory::in_memory(Os::Windows);
        w.apply(Change::Fact { app: "chrome".into(), text: "ctrl+l goes to the address bar".into() }, &none(), "reflection").unwrap();
        assert!(w.fact_for("chrome").is_some());
        assert!(m.fact_for("chrome").is_none());
        // Long content is truncated.
        m.apply(Change::Fact { app: "x".into(), text: "x".repeat(400) }, &none(), "entry").unwrap();
        assert_eq!(m.fact_for("x").unwrap().chars().count(), FACT_CHARS);
    }

    #[test]
    fn reads_the_reflection_answer() {
        let text = "Here:\n{\"changes\": [{\"type\": \"recipe\", \"id\": null, \"when\": \"w\", \"said\": \"s\", \"app\": \"a\", \"steps\": [\"key x\"], \"avoid\": []}, {\"type\": \"app_fact\", \"app\": \"a\", \"text\": \"t\"}, {\"type\": \"other\"}]}";
        let changes = parse_changes(text).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(matches!(&changes[0], Change::Recipe { id: None, steps, said, .. } if steps == &vec!["key x".to_string()] && said == "s"));
        assert_eq!(parse_changes("{\"changes\": []}").unwrap().len(), 0);
        assert!(parse_changes("no json").is_none());
    }

    #[test]
    fn saves_reloads_and_follows_hand_edits() {
        let dir = std::env::temp_dir().join(format!("skydive-recipes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recipes.json");
        let _ = std::fs::remove_file(&path);
        let m = Memory::load(path.clone(), Os::Windows);
        let id = m.apply(video(), &none(), "reflection").unwrap();
        m.record_use(std::slice::from_ref(&id), true, 2);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["recipes"][0]["said"], "pon un vídeo de {tema} en YouTube");
        assert_eq!(saved["recipes"][0]["wins"], 1);
        let again = Memory::load(path.clone(), Os::Windows);
        assert_eq!(again.search("video youtube", None, &[]).recipes[0].wins, 1);
        // Manually: the recipe is deleted with the app open.
        std::fs::write(&path, "{\"recipes\": [], \"app_facts\": []}").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert_eq!(m.recipe_count(), 0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn search_is_fast_with_many_recipes() {
        let m = Memory::in_memory(Os::Windows);
        let apps = ["chrome", "explorer", "notepad", "spotify", "outlook", "excel", "word", "teams"];
        let verbs = ["abrir", "buscar", "poner", "cambiar", "enviar", "guardar", "cerrar", "copiar", "mover", "borrar"];
        let things = ["vídeo", "canción", "correo", "archivo", "carpeta", "ajuste", "pestaña", "tabla", "nota", "foto"];
        for (i, (v, t)) in verbs.iter().flat_map(|v| things.iter().map(move |t| (v, t))).enumerate() {
            let app = apps[i % apps.len()];
            m.apply(
                Change::Recipe {
                    id: None,
                    when: format!("{v} {t} {i} in {app}"),
                    said: format!("{v} el {t} {i} en {app}"),
                    app: app.into(),
                    steps: vec![format!("key ctrl+{}", i % 9), format!("click the {t} button"), "key enter".into()],
                    avoid: vec![],
                },
                &none(),
                "entry",
            )
            .unwrap();
        }
        assert!(m.recipe_count() >= 90);
        let search = || m.search("busca la canción en spotify y ponla", Some("spotify"), &[]);
        assert!(!search().recipes.is_empty());
        // Measured in a test build; in the real one it is about ten times less. The best of some, for a computer that is busy.
        let best = (0..20).map(|_| search().micros).min().unwrap();
        assert!(best < 20_000, "{best} µs");
    }
}
