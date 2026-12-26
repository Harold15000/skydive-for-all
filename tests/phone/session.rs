//! The app itself, `phone serve`, with a made-up phone in the place of a real one. The tasks come from `ctl`, as on a server, and what the
//! model would say is written by the test (`model = simulated`: free, and nothing leaves the computer). It has a data folder, a port and
//! a lock of its own: several can be open at once, and none of them meets the one that the user may have open.

use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::fake::{Fake, Phone};
use crate::picture::Picture;

const APP: &str = env!("CARGO_BIN_EXE_skydive-for-all");
/// The longest that a task here takes. One that takes longer hangs.
const LONGEST_S: u64 = 20;
/// How many are open at once. Each one is a whole app, and who tries this may have little memory left.
const MOST_OPEN: usize = 8;

static OPEN: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// One of the places that there are.
struct Place;

impl Place {
    fn wait() -> Place {
        let mut open = OPEN.0.lock().unwrap_or_else(|e| e.into_inner());
        while *open >= MOST_OPEN {
            open = OPEN.1.wait(open).unwrap_or_else(|e| e.into_inner());
        }
        *open += 1;
        Place
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *OPEN.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        OPEN.1.notify_one();
    }
}

/// A folder for one app, which goes with it.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let name = format!("phone-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::SeqCst));
        let folder = Folder(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        for inside in ["data/skydive-for-all", "run", "home"] {
            fs::create_dir_all(folder.0.join(inside)).expect("the folder of the tests can be written");
        }
        folder
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Where the app keeps its things.
    fn data(&self, file: &str) -> PathBuf {
        self.0.join("data/skydive-for-all").join(file)
    }

    /// The program, that finds here all that it has, and nothing of who runs the tests.
    pub fn run(&self, args: &[&str]) -> Command {
        let mut app = Command::new(APP);
        app.args(args).env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).stdin(Stdio::null());
        app.env("HOME", self.0.join("home")).env("XDG_DATA_HOME", self.0.join("data")).env("XDG_RUNTIME_DIR", self.0.join("run"));
        app
    }

    /// A catalog with the recipes for a phone that wait: they have no number yet, and without one they are not in it.
    fn recipes(&self) -> PathBuf {
        let mut all: Value = serde_json::from_str(include_str!("../../tools/catalog/phone/pending.json")).expect("it is a catalog");
        for recipe in all["recipes"].as_array_mut().expect("it has recipes") {
            recipe["id"] = recipe["name"].clone();
        }
        let file = self.0.join("recipes-that-wait.json");
        fs::write(&file, all.to_string()).expect("the folder of the tests can be written");
        file
    }

    /// What it has written in its log.
    fn log(&self) -> Vec<Value> {
        let days = fs::read_dir(self.data("logs")).into_iter().flatten().flatten();
        let text: String = days.filter_map(|day| fs::read_to_string(day.path()).ok()).collect();
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Session {
    pub fake: Arc<Fake>,
    app: Child,
    tasks: usize,
    /// The number of the last task that ended before the one there is.
    after: u64,
    folder: Folder,
    _place: Place,
}

impl Session {
    /// The app open, and the phone as `prepare` leaves it.
    pub fn start(prepare: impl FnOnce(&mut Phone)) -> Session {
        Session::start_with("memory = no", prepare)
    }

    /// The same, with the recipes that wait to be proven on a real one, as whoever tries them has it.
    pub fn with_recipes(prepare: impl FnOnce(&mut Phone)) -> Session {
        Session::open("memory = yes", true, prepare)
    }

    /// The same, with these settings besides.
    pub fn start_with(settings: &str, prepare: impl FnOnce(&mut Phone)) -> Session {
        Session::open(settings, false, prepare)
    }

    fn open(settings: &str, has_recipes: bool, prepare: impl FnOnce(&mut Phone)) -> Session {
        let place = Place::wait();
        let (fake, folder) = (Fake::start(), Folder::new());
        // What goes wrong because an answer comes long after the finger has gone down is only seen at this pace.
        fake.phone().slow_as_a_real_one();
        prepare(&mut fake.phone());
        let link = fake.link(folder.path());
        // If somebody takes it meanwhile, the app finds another one.
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|free| free.local_addr()).expect("there is a free port").port();
        let settings = format!("model = simulated\nport = {port}\nlanguage = en\n{settings}\n");
        fs::write(folder.data("skydive-for-all.conf"), settings).expect("the folder of the tests can be written");
        let words = fs::File::create(folder.path().join("words.txt")).expect("the folder of the tests can be written");
        let mut app = folder.run(&["phone", "serve", "--link", link.to_str().expect("it is plain text")]);
        if has_recipes {
            app.env("SKYDIVE_CATALOG", folder.recipes());
        }
        let app = app.stdout(Stdio::null()).stderr(words).spawn().expect("the app starts");
        let mut session = Session { fake, app, tasks: 0, after: 0, folder, _place: place };
        let until = Instant::now() + Duration::from_secs(LONGEST_S);
        while !session.folder.run(&["ctl", "status"]).output().is_ok_and(|said| said.status.success()) {
            let ended = session.app.try_wait().expect("it is a child of this one");
            assert!(ended.is_none() && Instant::now() < until, "the app does not open: {}", session.words());
            std::thread::sleep(Duration::from_millis(20));
        }
        session
    }

    pub fn phone(&self) -> MutexGuard<'_, Phone> {
        self.fake.phone()
    }

    /// What `ctl` says to this.
    pub fn ctl(&self, args: &[&str]) -> Value {
        let said = self.folder.run(&[&["ctl"], args].concat()).output().expect("the app starts");
        serde_json::from_slice(&said.stdout).unwrap_or_else(|_| panic!("ctl {args:?}: {}", String::from_utf8_lossy(&said.stderr)))
    }

    /// Gives it a task, for which the model answers this, and waits for how it ends. The pieces between lines of `---` are each for one
    /// request and, when there are no more, it says `done`. `{Add}` is the point in the middle of what has that name now.
    pub fn task(&mut self, script: &str) -> Value {
        self.begin(script);
        self.end()
    }

    /// A task that the person asks for with these words, and what the model answers to them.
    pub fn asked(&mut self, words: &str, script: &str) -> Value {
        self.begin_with(words, script);
        self.end()
    }

    /// The same, without waiting.
    pub fn begin(&mut self, script: &str) {
        // With the words of the one before, the model would go on from where it was.
        self.begin_with(&format!("Do number {}", self.tasks + 1), script);
    }

    pub fn begin_with(&mut self, words: &str, script: &str) {
        fs::write(self.folder.data("script.txt"), self.filled(script)).expect("the folder of the tests can be written");
        self.tasks += 1;
        let taken = self.ctl(&["task", words]);
        self.after = taken["after"].as_u64().unwrap_or_else(|| panic!("the task was not taken: {taken}"));
    }

    /// How the task ends: `end`, `note`, `reason`…
    pub fn end(&mut self) -> Value {
        let said = self.ctl(&["result", "--after", &self.after.to_string(), "--max", &LONGEST_S.to_string()]);
        assert_eq!(said["ok"], true, "the task hangs: {said}");
        said["result"].clone()
    }

    fn filled(&self, script: &str) -> String {
        let phone = self.phone();
        let mut parts = script.split('{');
        let mut out = parts.next().unwrap_or_default().to_string();
        for part in parts {
            let (name, rest) = part.split_once('}').expect("a name is closed");
            let [x, y, w, h] = phone.item(name).frame;
            out.push_str(&format!("{} {}{rest}", x + w / 2.0, y + h / 2.0));
        }
        out
    }

    /// Whether it has this file in its folder.
    pub fn keeps(&self, file: &str) -> bool {
        self.folder.data(file).exists()
    }

    /// The lines of its log with this event.
    pub fn logged(&self, event: &str) -> Vec<Value> {
        self.folder.log().into_iter().filter(|line| line["event"] == event).collect()
    }

    /// All that there is in its log, as it is written.
    pub fn whole_log(&self) -> String {
        self.folder.log().iter().map(|line| format!("{line}\n")).collect()
    }

    /// Why each command that it did not do was not done, for the model.
    pub fn refusals(&self) -> Vec<String> {
        self.logged("command_refused").iter().map(|line| line["reason"].as_str().unwrap_or_default().to_string()).collect()
    }

    /// The screen, as the model would get it.
    pub fn picture(&self) -> Picture {
        let file = self.folder.path().join("screen.jpg");
        let said = self.ctl(&["screen", file.to_str().expect("it is plain text")]);
        assert_eq!(said["ok"], true, "there is no picture: {said}");
        Picture::read(&fs::read(&file).expect("ctl has just written it"))
    }

    /// What it has told whoever opened it.
    pub fn words(&self) -> String {
        fs::read_to_string(self.folder.path().join("words.txt")).unwrap_or_default()
    }

    /// Closes it as the user would, and says how it went.
    pub fn quit(&mut self) -> ExitStatus {
        assert_eq!(self.ctl(&["quit"])["ok"], true);
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.app.try_wait().expect("it is a child of this one") {
                return status;
            }
            assert!(Instant::now() < until, "it does not close");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
        // Of a test that fails, all that is left is what is written here.
        if std::thread::panicking() {
            let orders = self.fake.orders();
            let mut asked = HashMap::new();
            orders.iter().for_each(|o| *asked.entry(o.status).or_insert(0) += 1);
            eprintln!("{}\n{asked:?}", self.words());
            orders.iter().for_each(|o| eprintln!("  {:?} {}", o.status, o.words));
            self.folder.log().iter().for_each(|line| eprintln!("  {line}"));
        }
    }
}
