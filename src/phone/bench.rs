//! For the tests: the app and a made-up phone, with a model that says what each test wants.

use std::sync::{Arc, LazyLock};

use super::fake::{self, Fake, Item, NOTES, What};
use super::link::{Address, Element, Place};
use super::{Phone, SETTLE_MS, connect};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::Step;
use crate::core::desktop::{Desktop, Outcome};
use crate::core::executor::{Around, Executor, StepContext};
use crate::core::gate::{Gate, InputSink};
use crate::core::geometry::{Point, Rect};
use crate::core::log::Log;
use crate::core::memory::Memory;
use crate::core::os::Os;
use crate::core::screen::{FrameSource, settled};

pub const TITLE: [f64; 4] = [16.0, 120.0, 370.0, 44.0];
pub const DONE: [f64; 4] = [300.0, 60.0, 80.0, 44.0];
pub const ROWS: [f64; 4] = [0.0, 200.0, 402.0, 600.0];
/// More than anything here takes.
pub const LONG: f64 = 8_000.0;

/// The phone, and the core with what a model says.
pub struct Bench {
    pub fake: Arc<Fake>,
    pub phone: Phone,
    pub gate: Arc<Gate>,
    exec: Executor,
    pub ctx: StepContext,
    /// What the person has asked for.
    said: Vec<String>,
}

/// Notes in front, with a field, a button and a long list, and a model that has just seen it.
pub fn bench() -> Bench {
    bench_with(|_| {})
}

pub fn bench_with(also: impl FnOnce(&mut fake::Phone)) -> Bench {
    let fake = Fake::start();
    {
        let mut phone = fake.phone();
        phone.open(NOTES);
        phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE), Item::list("Rows", ROWS, 3_000.0)]);
        also(&mut phone);
    }
    let address = Address { place: Place::Local(fake.port()), token: fake.token().into(), apps: Vec::new(), file: None };
    let phone = connect(address, &Log::none()).unwrap();
    let gate = Arc::new(Gate::new());
    gate.tell(phone.sink.clone());
    let run = gate.advance(false, false);
    gate.accept(run);
    let exec = Executor::new(phone.sink.clone(), gate.clone(), phone.desktop.clone(), phone.frames.clone(), Os::Mac);
    let ctx = seen(&phone, run, 1, now_ms());
    Bench { fake, phone, gate, exec, ctx, said: Vec::new() }
}

/// The recipes for a phone that wait to be proven on a real one, as if they were the ones of the app.
pub const RECIPES: &str = include_str!("../../tools/catalog/phone/pending.json");

/// The steps of the ones that are found with these words.
pub fn tested(words: &str) -> Vec<String> {
    static MEMORY: LazyLock<Memory> = LazyLock::new(|| Memory::in_memory_with(Os::Mac, &numbered(RECIPES)));
    let found: Vec<String> = MEMORY.search(words, None, &[]).recipes.into_iter().map(|recipe| recipe.id).collect();
    MEMORY.tested_steps(&found, words)
}

/// The ones that wait have no number yet, and without one they are not in the catalog.
fn numbered(waiting: &str) -> String {
    let mut all: serde_json::Value = serde_json::from_str(waiting).unwrap();
    for recipe in all["recipes"].as_array_mut().unwrap() {
        recipe["id"] = recipe["name"].clone();
    }
    all.to_string()
}

/// What a model knows when it gets an image of after this time.
fn seen(phone: &Phone, run: u64, turn: usize, after: f64) -> StepContext {
    let desktop = &phone.desktop;
    StepContext {
        run,
        turn,
        frame: settled(&*phone.frames, after, None, LONG, &|| false).unwrap(),
        windows: Arc::new(desktop.windows()),
        front: desktop.front_app().map(|app| app.pid),
        focus: desktop.focused_element(),
        around: Around { in_front: desktop.front_window(), asked_at: now_ms(), ..Around::default() },
    }
}

impl Bench {
    /// A line of the reply of the model.
    pub fn run(&mut self, line: &str) -> Outcome {
        self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
    }

    pub fn says(&mut self, words: &str) {
        self.said.push(words.into());
        self.knows_what_is_asked();
    }

    /// As the brain tells it: what the person has said, and the recipes of a phone that it finds.
    fn knows_what_is_asked(&mut self) {
        self.ctx.around.said = self.said.clone();
        self.ctx.around.tested = tested(&self.said.join(" "));
    }

    /// A line that has to go out, or why it does not.
    pub fn does(&mut self, line: &str) {
        let outcome = self.run(line);
        assert!(outcome.ran(), "{line}: {outcome:?}");
    }

    /// The reply is over, and the model gets another image. As the brain does, that is when it asks whether it can go on.
    pub fn looks(&mut self) {
        let after = self.phone.sink.hands.last().map_or(0.0, |last| last.at) + SETTLE_MS;
        self.ctx = seen(&self.phone, self.ctx.run, self.ctx.turn + 1, after.max(now_ms()));
        self.knows_what_is_asked();
        self.phone.sink.check_listening().unwrap();
    }

    /// Something changes by itself, and the model gets an image of after that.
    pub fn changes(&mut self, change: impl FnOnce(&mut fake::Phone)) {
        change(&mut self.fake.phone());
        let from = now_ms();
        while self.phone.sink.hands.pictured_at() < from {
            // It goes on for as long as somebody looks.
            self.phone.frames.latest();
            assert!(now_ms() - from < LONG);
            sleep_ms(5.0);
        }
        self.looks();
    }

    /// All that the phone has done, once it has nothing else to do.
    pub fn done(&self) -> Vec<String> {
        assert!(self.phone.sink.hands.rest(false, LONG));
        self.fake.done()
    }

    /// The fingers of the last touch.
    pub fn fingers(&self) -> Vec<Vec<[f64; 3]>> {
        assert!(self.phone.sink.hands.rest(false, LONG));
        let What::Touch { fingers, .. } = self.fake.orders().pop().unwrap().what else { panic!("it is not a touch") };
        fingers
    }
}

pub fn center([x, y, w, h]: [f64; 4]) -> Point {
    Point::new(x + w / 2.0, y + h / 2.0)
}

/// What the phone tells of something on the screen of Notes, whose process goes first in the id.
pub fn element(role: &str, label: &str, [x, y, w, h]: [f64; 4]) -> Element {
    Element {
        id: "902.1".into(),
        role: role.into(),
        label: label.into(),
        frame: Rect::new(x, y, w, h),
        is_enabled: true,
        is_selected: false,
        is_secure: false,
        takes_lines: false,
        is_search: false,
    }
}
