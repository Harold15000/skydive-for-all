//! The reflection. When things are quiet after tasks, a request reviews what happened and proposes recipes and app
//! data. It includes the task text and, for each click, a small crop of what was under the pointer: without it,
//! «click 1830 32» does not say what was pressed.
//!
//! - It never matches a task or uses its connection: if something starts, it is cut off and the logs wait for the
//!   next quiet period.
//! - What it proposes goes through `Memory::apply`, which drops any change containing something the user said or
//!   typed.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;

use super::clock::now_ms;
use super::log::Log;
use super::memory::{self, Change, Memory};
use super::model::{Model, ModelOptions, TextRequest};
use super::os::Os;
use super::screens::{Monitor, ReadRules, Seen};

/// The quiet required: no task, no words, and no talk key.
pub const QUIET_MS: f64 = 6000.0;
/// Logs that go together in one request.
pub const BATCH: usize = 3;
/// Logs wait at most this long; after that, the oldest ones are dropped.
pub const MAX_WAITING: usize = 12;
/// The maximum length sent for a task.
pub const RECORD_CHARS: usize = 3000;
/// The maximum length of the response, including reasoning.
pub const MAX_OUTPUT: u32 = 1500;
/// Click views per task: a recipe has at most 6 steps.
pub const MAX_VIEWS: usize = 8;
/// For a task with more clicks, these first ones (where it went wrong) and the last ones (the path that worked) are
/// kept.
pub const FIRST_VIEWS: usize = 2;

/// What was under the pointer at a click, in JPEG, with the command that requested it («click 1830 32»).
#[derive(Clone, Debug, Default)]
pub struct View {
    pub line: String,
    pub jpeg: Vec<u8>,
    /// With several monitors, the one it is from.
    pub screen: Option<Monitor>,
}

/// What remains of a task for reflection. It lives only in memory: it is never written to disk.
#[derive(Clone, Debug, Default)]
pub struct TaskRecord {
    pub task: usize,
    /// The user's words.
    pub said: String,
    /// The words, the model's commands and their results, as in the history.
    pub transcript: String,
    /// What was typed with `type`: none of it can remain in a recipe.
    pub typed: Vec<String>,
    pub outcome: String,
    pub reason: Option<String>,
    pub steps: u32,
    pub seconds: f64,
    pub apps: Vec<String>,
    /// The user said something new while it was running.
    pub corrected: bool,
    /// The user asked for the same thing right after: this one did not go well.
    pub repeated: bool,
    /// This one asks for the same thing as the previous one, right after.
    pub retry: bool,
    pub given: Vec<String>,
    pub views: Vec<View>,
    /// How many clicks were made; if more than `views`, these are the first and last.
    pub clicks: usize,
}

impl TaskRecord {
    /// A short task with no recipes or anything to fix teaches nothing.
    pub fn worth_it(&self) -> bool {
        if self.reason.as_deref().is_some_and(|r| r == "modelFailed" || r == "budgetSpent") {
            return false;
        }
        match self.outcome.as_str() {
            "no_action" | "asked" => !self.given.is_empty(),
            "stopped" | "failed" | "replaced" => self.steps >= 2 || !self.given.is_empty(),
            // A recipe that succeeded in 1 or 2 steps already counted its success locally: there is nothing to fix.
            _ => self.steps >= 3 || self.corrected || self.repeated || self.retry,
        }
    }

    fn describe(&self, n: usize) -> String {
        let how = match self.reason.as_deref() {
            Some("takeoverEscape") => " with Esc",
            Some("takeoverClick") => " with a click",
            Some("takeoverKey") => " by pressing a key",
            Some("takeoverMove" | "takeoverDrag" | "takeoverScroll") => " by using the mouse",
            Some("cancelledByUser") => " with the stop button",
            _ => "",
        };
        let ending = match self.outcome.as_str() {
            "finished" => "finished, and the result was seen on the screen".to_string(),
            "unverified" => "ended without the result being seen".into(),
            "asked" => "ended with a question to the user".into(),
            "no_action" => "ended without doing anything".into(),
            "replaced" => "was cut short by new words from the user".into(),
            "stopped" => format!("was stopped by the user{how}"),
            "failed" => format!("failed ({})", self.reason.as_deref().unwrap_or("unknown")),
            other => other.to_string(),
        };
        let mut text = format!("Task {n}: it {ending}, after {} steps and {:.0} s.", self.steps, self.seconds);
        if self.corrected {
            text += " The user said something new while it ran.";
        }
        if self.retry {
            text += " The user had asked for the same just before, so that try did not work.";
        }
        if self.repeated {
            text += " The user asked for the same again right after, so this one probably did not work.";
        }
        if !self.apps.is_empty() {
            text += &format!("\nApps in front: {}.", self.apps.join(", "));
        }
        let given = if self.given.is_empty() { "none".to_string() } else { self.given.join(", ") };
        text += &format!("\nRecipes given: {given}.");
        if !self.views.is_empty() {
            let views = self.views.len();
            text += &format!("\nWhat its clicks hit: {views} images after the text, marked \"Task {n}\"");
            if self.clicks > views {
                text += &format!(": the first {FIRST_VIEWS} and the last {} of its {} clicks", views - FIRST_VIEWS, self.clicks);
            }
            text += ".";
        }
        text += &format!("\nWhat happened:\n{}", clip(&self.transcript, RECORD_CHARS));
        text
    }
}

/// The click views for all tasks, in order, each with its footer: «Task 2: click 1830 32».
pub fn images(batch: &[TaskRecord]) -> Vec<(String, Vec<u8>)> {
    let mut out = vec![];
    for (i, r) in batch.iter().enumerate() {
        for v in &r.views {
            out.push((format!("Task {}: {}", i + 1, v.line), v.jpeg.clone()));
        }
    }
    out
}

/// The beginning and, above all, the end, which is where you see how it finished.
fn clip(text: &str, most: usize) -> String {
    let count = text.chars().count();
    if count <= most {
        return text.to_string();
    }
    let head: String = text.chars().take(most / 3).collect();
    let tail: String = text.chars().skip(count - (most - most / 3)).collect();
    format!("{head}\n[…]\n{tail}")
}

/// The reflection instructions, in English like the task ones. The recipes, in the user's language.
pub fn instructions(os: Os) -> String {
    format!(
        "You keep the memory of a voice assistant that controls the user's {machine} by looking at the screen and writing \
commands, one per line. After some tasks you are told what happened in them, and you decide whether something is worth \
keeping for next time.\n\
\n\
Reply with JSON only, in this shape: {{\"changes\": [...]}}. When nothing is worth keeping, reply {{\"changes\": []}}.\n\
\n\
A change is one of:\n\
- {{\"type\": \"recipe\", \"id\": null, \"when\": \"...\", \"said\": \"...\", \"app\": \"...\", \"steps\": [\"...\"], \"avoid\": [\"...\"]}}\n\
- {{\"type\": \"app_fact\", \"app\": \"...\", \"text\": \"...\"}}\n\
Write everything in English, except said.\n\
\n\
A recipe tells the assistant how to do a kind of task in fewer steps next time. Write or fix one when:\n\
- a task took 3 or more steps and reached its result: its recipe is the shortest way that works, made of the clicks \
that reached the result, leaving out the ones that led nowhere. A task that had to search for something hidden is the \
one that most needs a recipe; or\n\
- a recipe it was given was wrong or did not help, or the user stopped, corrected or repeated the task.\n\
Do not write one when the task already went the shortest way with the recipe it was given.\n\
To fix a recipe that is shown to you, use its id; never add a near copy of one. One that came with the app was tested \
before: fix it only if its steps did not work in these tasks. The fields:\n\
- when: the kind of task, with placeholders in braces for what changes from one time to the next: \"play a video \
about {{topic}} on YouTube\".\n\
- said: the user's request in their own words and language, copied from the task, with placeholders in the same \
places: \"pon un vídeo de {{tema}} en YouTube\". It is how the next request like it finds the recipe.\n\
- app: the app where it starts, lowercase as in \"Apps in front\"; empty if it starts from anywhere.\n\
- steps: at most 6 short steps. Use the assistant's commands where they fit (key, type, open_app, wait), and plain words \
for what to click or look for, by its label and where it is: \"click Settings at the top right\". Keyboard shortcuts \
and addresses beat clicks. Never coordinates, and never a step about waiting for the user to speak or to finish the \
request: the assistant acts while they talk.\n\
- avoid: at most 2 traps seen in these tasks, or none.\n\
\n\
After the text come small images, one for each click: what was under the pointer when the assistant clicked, with a red \
square on the point. They tell you what each click hit. A click that led nowhere is a trap or a step to leave out.\n\
\n\
An app fact is one line about an app that helps any task in it, such as a shortcut: \"ctrl+l goes to the address bar\". \
At most 300 characters. The text replaces the app's fact, so include what is worth keeping from the old one; an empty \
text deletes it.\n\
\n\
Never write down personal content: what the user typed, names of people, chats or files, search terms, messages, \
addresses, numbers, or anything from mail, chats or documents. Put a placeholder in its place, in said too. Labels of \
menus, buttons and settings are fine. A change that contains personal content is thrown away.",
        machine = os.machine()
    )
}

/// What is sent: the tasks and, to improve instead of duplicating, the similar recipes and data.
pub fn input(batch: &[TaskRecord], memory: &Memory) -> String {
    let mut text = String::new();
    for (i, r) in batch.iter().enumerate() {
        text += &r.describe(i + 1);
        text += "\n\n";
    }
    let ids: Vec<String> = batch.iter().flat_map(|r| r.given.clone()).collect();
    let words: Vec<&str> = batch.iter().map(|r| r.said.as_str()).collect();
    let mut apps: Vec<String> = vec![];
    for app in batch.iter().flat_map(|r| r.apps.iter()) {
        if !apps.contains(app) {
            apps.push(app.clone());
        }
    }
    let (recipes, facts) = memory.related(&ids, &words.join(" "), &apps);
    if recipes.is_empty() {
        text += "No recipes are kept for tasks like these yet.\n";
    } else {
        text += "Recipes kept that may be the same kind of task:\n";
        for r in recipes {
            let app = if r.app.is_empty() { "-" } else { &r.app };
            let said = if r.said.is_empty() { "-" } else { &r.said };
            let avoid = if r.avoid.is_empty() { "-".to_string() } else { r.avoid.join(" | ") };
            let factory = if r.is_factory() { ", which came with the app" } else { "" };
            text += &format!(
                "{}{factory}: when {}; said {said}; app {app}; steps: {}; avoid: {avoid}; worked {} of {} times.\n",
                r.id,
                r.when,
                r.steps.join(" | "),
                r.wins,
                r.uses
            );
        }
    }
    if !facts.is_empty() {
        text += "App facts kept:\n";
        for f in facts {
            text += &format!("{}: {}\n", f.app, f.text);
        }
    }
    text
}

/// The queue of tasks to review and the calm it waits for. Shared by the brain (which signals activity) and the
/// thread.
pub struct Reflector {
    line: Mutex<Line>,
    wake: Condvar,
    /// The ongoing reflection must be cut off.
    pub cancel: AtomicBool,
    quiet_ms: f64,
}

struct Line {
    records: VecDeque<TaskRecord>,
    /// The last activity: calm counts from here.
    since: f64,
    running: bool,
    /// What is running does not come back to the line if it is cut off.
    dropped: bool,
    shut: bool,
    count: u64,
}

impl Reflector {
    pub fn new(quiet_ms: f64) -> Arc<Reflector> {
        Arc::new(Reflector {
            line: Mutex::new(Line {
                records: VecDeque::new(),
                since: now_ms(),
                running: false,
                dropped: false,
                shut: false,
                count: 0,
            }),
            wake: Condvar::new(),
            cancel: AtomicBool::new(false),
            quiet_ms,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Something started (a task, words, the talk key): what is running is cut off and calm starts counting again.
    pub fn busy(&self) {
        let mut l = self.lock();
        l.since = now_ms();
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn push(&self, record: TaskRecord) {
        let mut l = self.lock();
        l.records.push_back(record);
        while l.records.len() > MAX_WAITING {
            l.records.pop_front();
        }
        self.wake.notify_all();
    }

    /// The task `task`, if it is still waiting, was repeated right after.
    pub fn mark_repeated(&self, task: usize) -> bool {
        let mut l = self.lock();
        let found = l.records.iter_mut().find(|r| r.task == task);
        found.map(|r| r.repeated = true).is_some()
    }

    /// The user made it forget what they had asked: nothing is learned from the tasks until now.
    pub fn forget(&self) {
        let mut l = self.lock();
        l.records.clear();
        l.dropped = l.running;
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn shut(&self) {
        let mut l = self.lock();
        l.shut = true;
        self.cancel.store(true, Ordering::SeqCst);
        self.wake.notify_all();
    }

    pub fn waiting(&self) -> usize {
        self.lock().records.len()
    }

    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    /// Wait for logs and quiet, then emit the next ones. `is_busy` is checked without the queue lock, because the
    /// brain signals with its own held.
    fn next(&self, is_busy: &dyn Fn() -> bool) -> Option<(u64, Vec<TaskRecord>)> {
        loop {
            let busy = is_busy();
            let mut l = self.lock();
            if l.shut {
                return None;
            }
            if busy {
                l.since = now_ms();
            }
            let quiet_for = now_ms() - l.since;
            if !busy && !l.records.is_empty() && quiet_for >= self.quiet_ms {
                self.cancel.store(false, Ordering::SeqCst);
                l.running = true;
                l.count += 1;
                let n = l.records.len().min(BATCH);
                let batch = l.records.drain(..n).collect();
                return Some((l.count, batch));
            }
            let wait = if l.records.is_empty() { 1000.0 } else { (self.quiet_ms - quiet_for).clamp(20.0, 250.0) };
            drop(self.wake.wait_timeout(l, Duration::from_millis(wait as u64)));
        }
    }

    fn put_back(&self, batch: Vec<TaskRecord>) {
        let mut l = self.lock();
        if l.dropped {
            return;
        }
        for r in batch.into_iter().rev() {
            l.records.push_front(r);
        }
    }

    fn finished(&self) {
        let mut l = self.lock();
        l.running = false;
        l.dropped = false;
        drop(l);
        self.wake.notify_all();
    }
}

/// The reflection thread: until `shut`.
pub fn start(
    reflector: Arc<Reflector>,
    model: Arc<dyn Model>,
    memory: Arc<Memory>,
    options: ModelOptions,
    os: Os,
    log: Log,
    rules: ReadRules,
    is_busy: Box<dyn Fn() -> bool + Send>,
) -> JoinHandle<()> {
    // No one waits for reflection: it runs at normal priority (half the cost) with minimal reasoning.
    let options = ModelOptions { effort: "low".into(), tier: None, ..options };
    std::thread::Builder::new()
        .name("reflection".into())
        .spawn(move || {
            while let Some((count, mut batch)) = reflector.next(&*is_busy) {
                if memory.is_enabled() {
                    leave_out(&mut batch, &rules().seen);
                    reflect(&reflector, &*model, &memory, &options, os, &log.scoped(json!({"reflection": count})), batch);
                }
                reflector.finished();
            }
        })
        .expect("reflection thread")
}

/// Without the images of the monitors that the user has put off limits since they were taken.
fn leave_out(batch: &mut [TaskRecord], seen: &Seen) {
    for record in batch {
        let had = record.views.len();
        let is_seen = |m: &Monitor| seen.by_id(std::slice::from_ref(m)).allows(&m.id);
        record.views.retain(|view| view.screen.as_ref().map_or(*seen == Seen::All, is_seen));
        if record.views.len() < had {
            // Which clicks are the ones that are left is not told any more.
            record.clicks = record.views.len();
        }
    }
}

fn reflect(reflector: &Reflector, model: &dyn Model, memory: &Memory, options: &ModelOptions, os: Os, log: &Log, batch: Vec<TaskRecord>) {
    let request = TextRequest {
        options: options.clone(),
        instructions: instructions(os),
        input: input(&batch, memory),
        images: images(&batch),
        max_output: MAX_OUTPUT,
    };
    let started = now_ms();
    let tasks: Vec<usize> = batch.iter().map(|r| r.task).collect();
    let image_bytes: usize = request.images.iter().map(|(_, jpeg)| jpeg.len()).sum();
    log.write(
        "reflection_started",
        json!({"tasks": tasks, "input_chars": request.input.chars().count(), "images": request.images.len(), "image_bytes": image_bytes}),
    );
    let text = match model.reflect(&request, log, &reflector.cancel) {
        Ok(text) => text,
        Err(e) if e.code == "cancelled" => {
            log.write("reflection_cancelled", json!({"ms": (now_ms() - started).round()}));
            reflector.put_back(batch);
            return;
        }
        Err(e) => {
            log.write("reflection_failed", json!({"failure": e.code, "ms": (now_ms() - started).round()}));
            return;
        }
    };
    let Some(changes) = memory::parse_changes(&text) else {
        log.write("reflection_unreadable", json!({"chars": text.chars().count()}));
        return;
    };
    let kept = keep(changes, &batch, memory, log);
    log.write("reflection_done", json!({"ms": (now_ms() - started).round(), "changes": kept}));
}

/// Keep what passes the checks and report how many changes remain.
fn keep(changes: Vec<Change>, batch: &[TaskRecord], memory: &Memory, log: &Log) -> usize {
    let private: HashSet<String> = batch.iter().flat_map(|r| memory::private_words(&r.typed, &r.said)).collect();
    let heard: Vec<&str> = batch.iter().map(|r| r.said.as_str()).collect();
    let mut kept = 0;
    // At most three per task (one recipe, one fix, and one data point), in case the response runs wild.
    for mut change in changes.into_iter().take(3 * batch.len()) {
        let kind = match &change {
            Change::Recipe { id: Some(_), .. } => "recipe_fixed",
            Change::Recipe { .. } => "recipe",
            Change::Fact { .. } => "app_fact",
        };
        // A «said» that goes beyond what was said, or contains private content, is dropped; the recipe stays.
        if let Change::Recipe { said, .. } = &mut change {
            if !said.is_empty() {
                let reason = if !memory::said_fits(said, &heard) {
                    Some("not_heard")
                } else {
                    memory::check_text(said, &private).err()
                };
                if let Some(reason) = reason {
                    log.write("said_dropped", json!({"kind": kind, "reason": reason}));
                    said.clear();
                }
            }
        }
        match memory.apply(change, &private, "reflection") {
            Ok(id) => {
                kept += 1;
                log.write("memory_changed", json!({"kind": kind, "id": id}));
            }
            Err(reason) => log.write("memory_refused", json!({"kind": kind, "reason": reason})),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{ModelError, ScriptedModel};
    use crate::core::screens::Rules;

    fn no_rules() -> ReadRules {
        Arc::new(Rules::default)
    }

    fn record(task: usize, steps: u32) -> TaskRecord {
        TaskRecord {
            task,
            said: "pon un vídeo de gatitos en youtube".into(),
            transcript: "Instruction: pon un vídeo de gatitos en youtube\nAssistant:\nkey ctrl+l\ntype youtube.com/results?search_query=gatitos\\n".into(),
            typed: vec!["youtube.com/results?search_query=gatitos\\n".into()],
            outcome: "finished".into(),
            steps,
            seconds: 12.0,
            apps: vec!["chrome".into()],
            ..TaskRecord::default()
        }
    }

    fn wait_for(what: impl Fn() -> bool) {
        for _ in 0..300 {
            if what() {
                return;
            }
            crate::core::clock::sleep_ms(10.0);
        }
        panic!("it did not arrive");
    }

    #[test]
    fn short_plain_tasks_are_not_worth_a_reflection() {
        assert!(!record(1, 2).worth_it());
        assert!(record(1, 3).worth_it());
        assert!(!TaskRecord { given: vec!["r1".into()], ..record(1, 2) }.worth_it());
        assert!(TaskRecord { given: vec!["r1".into()], outcome: "stopped".into(), ..record(1, 1) }.worth_it());
        assert!(TaskRecord { corrected: true, ..record(1, 2) }.worth_it());
        assert!(TaskRecord { outcome: "stopped".into(), ..record(1, 2) }.worth_it());
        assert!(!TaskRecord { outcome: "failed".into(), reason: Some("modelFailed".into()), ..record(1, 5) }.worth_it());
        assert!(!TaskRecord { outcome: "no_action".into(), ..record(1, 4) }.worth_it());
    }

    #[test]
    fn the_input_says_what_happened_and_what_is_kept() {
        let memory = Memory::in_memory(Os::Windows);
        let id = memory
            .apply(
                Change::Recipe {
                    id: None,
                    when: "play a video about {topic} on YouTube".into(),
                    said: "pon un vídeo de {tema} en YouTube".into(),
                    app: "chrome".into(),
                    steps: vec!["key ctrl+l".into()],
                    avoid: vec![],
                },
                &HashSet::new(),
                "entry",
            )
            .unwrap();
        let r = TaskRecord { outcome: "stopped".into(), reason: Some("takeoverEscape".into()), given: vec![id.clone()], ..record(4, 5) };
        let text = input(&[r], &memory);
        assert!(text.starts_with("Task 1: it was stopped by the user with Esc, after 5 steps and 12 s."), "{text}");
        assert!(text.contains("Apps in front: chrome.\nRecipes given: r1.\nWhat happened:\nInstruction: pon un vídeo"));
        assert!(text.contains(
            "r1: when play a video about {topic} on YouTube; said pon un vídeo de {tema} en YouTube; app chrome; steps: key ctrl+l; avoid: -; worked 0 of 0 times."
        ));
        let rules = instructions(Os::Windows);
        assert!(rules.contains("controls the user's Windows PC"));
        assert!(rules.contains("Write everything in English, except said."));
    }

    #[test]
    fn a_said_that_was_not_heard_or_is_private_is_dropped_and_the_recipe_stays() {
        let memory = Memory::in_memory(Os::Windows);
        let (log, lines) = Log::memory();
        let recipe = |when: &str, said: &str, app: &str| Change::Recipe {
            id: None,
            when: when.into(),
            said: said.into(),
            app: app.into(),
            steps: vec!["key ctrl+l".into()],
            avoid: vec![],
        };
        let changes = vec![
            recipe("play a video about {topic} on YouTube", "pon un vídeo de {tema} en youtube", "chrome"),
            recipe("open the history of {browser}", "open the history", "edge"),
            recipe("search for {topic} on YouTube", "pon un vídeo de gatitos en youtube", "firefox"),
        ];
        assert_eq!(keep(changes, &[record(1, 4)], &memory, &log), 3);
        let saids: Vec<String> = ["pon un video de gatitos", "open history", "search youtube"]
            .iter()
            .map(|w| memory.search(w, None, &[]).recipes.first().map(|r| r.said.clone()).unwrap_or_default())
            .collect();
        assert_eq!(saids, ["pon un vídeo de {tema} en youtube", "", ""]);
        let dropped: Vec<String> = lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l["event"] == "said_dropped")
            .map(|l| l["reason"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(dropped, ["not_heard", "typed_text"]);
    }

    #[test]
    fn clicks_go_as_small_images_after_the_text() {
        let view = |line: &str| View { line: line.into(), jpeg: vec![0xFF, 0xD8, 1, 2], screen: None };
        let batch = [
            TaskRecord { views: vec![view("click 1830 32"), view("click 140 320")], ..record(1, 4) },
            record(2, 3),
            TaskRecord { views: vec![view("drag 10 10 50 50")], ..record(3, 3) },
        ];
        let text = input(&batch, &Memory::in_memory(Os::Linux));
        assert!(text.contains("Recipes given: none.\nWhat its clicks hit: 2 images after the text, marked \"Task 1\".\nWhat happened:"));
        assert!(!text.contains("marked \"Task 2\""));
        let request = TextRequest {
            options: ModelOptions::default(),
            instructions: instructions(Os::Linux),
            input: text.clone(),
            images: images(&batch),
            max_output: MAX_OUTPUT,
        };
        let body = request.body(true);
        let parts = body["input"][0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 1 + 2 * 3);
        assert_eq!(parts[0]["text"], text);
        assert_eq!(parts[1]["text"], "Task 1: click 1830 32");
        assert_eq!(parts[2]["detail"], "low");
        assert!(parts[2]["image_url"].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
        assert_eq!(parts[5]["text"], "Task 3: drag 10 10 50 50");
        // Without clicks, the content is just the text, as before.
        let plain = TextRequest { images: vec![], ..request };
        assert_eq!(plain.body(false)["input"][0]["content"], json!(text));
    }

    #[test]
    fn long_tasks_keep_their_start_and_their_end() {
        let text: String = (0..2000).map(|i| format!("{i} ")).collect();
        let clipped = clip(&text, 300);
        assert!(clipped.starts_with("0 1 2 "));
        assert!(clipped.ends_with("1998 1999 "));
        assert!(clipped.chars().count() <= 306);
    }

    #[test]
    fn waits_for_calm_then_keeps_only_clean_changes() {
        let mut model = ScriptedModel::new(|_| vec![]);
        model.reflect_script = Some(Box::new(|_| {
            Ok(r#"{"changes": [
                {"type": "recipe", "id": null, "when": "play a video about {topic} on YouTube", "said": "pon un vídeo de {tema} en youtube",
                 "app": "chrome", "steps": ["key ctrl+l", "type youtube.com/results?search_query={topic}\\n", "click the first video"], "avoid": []},
                {"type": "recipe", "id": null, "when": "play gatitos on YouTube", "app": "chrome", "steps": ["key ctrl+l"], "avoid": []},
                {"type": "app_fact", "app": "chrome", "text": "ctrl+l goes to the address bar"}
            ]}"#
            .to_string())
        }));
        let model = Arc::new(model);
        let memory = Arc::new(Memory::in_memory(Os::Windows));
        let reflector = Reflector::new(60.0);
        let (log, lines) = Log::memory();
        let busy = Arc::new(AtomicBool::new(true));
        let is_busy = {
            let busy = busy.clone();
            Box::new(move || busy.load(Ordering::SeqCst))
        };
        let thread = start(reflector.clone(), model.clone(), memory.clone(), ModelOptions::default(), Os::Windows, log, no_rules(), is_busy);
        reflector.push(record(1, 4));
        // While there is activity, nothing is emitted.
        crate::core::clock::sleep_ms(150.0);
        assert!(model.reflections.lock().unwrap().is_empty());
        busy.store(false, Ordering::SeqCst);
        wait_for(|| lines.lock().unwrap().iter().any(|l| l["event"] == "reflection_done"));
        let sent = model.reflections.lock().unwrap()[0].clone();
        assert_eq!(sent.options.tier, None);
        assert_eq!(sent.options.effort, "low");
        assert!(sent.input.contains("Task 1: it finished"));
        // The clean recipe and the data point stay; the one with «gatitos» (the search query) does not.
        assert_eq!(memory.recipe_count(), 1);
        assert_eq!(memory.fact_for("chrome").as_deref(), Some("ctrl+l goes to the address bar"));
        let refused: Vec<_> = lines.lock().unwrap().iter().filter(|l| l["event"] == "memory_refused").cloned().collect();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0]["reason"], "typed_text");
        reflector.shut();
        thread.join().unwrap();
    }

    #[test]
    fn activity_cuts_the_reflection_and_the_tasks_wait() {
        let mut model = ScriptedModel::new(|_| vec![]);
        model.reflect_ms = 400.0;
        model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".to_string())));
        let model = Arc::new(model);
        let memory = Arc::new(Memory::in_memory(Os::Linux));
        let reflector = Reflector::new(30.0);
        let (log, lines) = Log::memory();
        let thread = start(reflector.clone(), model.clone(), memory, ModelOptions::default(), Os::Linux, log, no_rules(), Box::new(|| false));
        reflector.push(record(1, 4));
        reflector.push(record(2, 5));
        wait_for(|| reflector.is_running());
        reflector.busy();
        wait_for(|| lines.lock().unwrap().iter().any(|l| l["event"] == "reflection_cancelled"));
        // Both return to the queue, and are emitted together in the next quiet.
        wait_for(|| lines.lock().unwrap().iter().any(|l| l["event"] == "reflection_done"));
        let sent = model.reflections.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].input.contains("Task 2:"));
        drop(sent);
        assert_eq!(reflector.waiting(), 0);
        reflector.shut();
        thread.join().unwrap();
    }

    #[test]
    fn a_task_asked_again_is_marked_while_it_waits() {
        let reflector = Reflector::new(0.0);
        reflector.push(record(7, 4));
        assert!(reflector.mark_repeated(7));
        assert!(!reflector.mark_repeated(8));
        let (_, batch) = reflector.next(&|| false).unwrap();
        assert!(batch[0].repeated);
        assert!(batch[0].describe(1).contains("asked for the same again right after"));
    }

    #[test]
    fn a_failed_reflection_drops_its_tasks() {
        let mut model = ScriptedModel::new(|_| vec![]);
        model.reflect_script = Some(Box::new(|_| Err(ModelError::new("server_error", ""))));
        let model = Arc::new(model);
        let reflector = Reflector::new(0.0);
        let (log, lines) = Log::memory();
        let thread =
            start(reflector.clone(), model, Arc::new(Memory::in_memory(Os::Linux)), ModelOptions::default(), Os::Linux, log, no_rules(), Box::new(|| false));
        reflector.push(record(1, 4));
        wait_for(|| lines.lock().unwrap().iter().any(|l| l["event"] == "reflection_failed"));
        wait_for(|| !reflector.is_running());
        assert_eq!(reflector.waiting(), 0);
        reflector.shut();
        thread.join().unwrap();
    }
}
