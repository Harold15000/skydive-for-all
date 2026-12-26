//! The settings changing with the whole session running, over fake parts. The window of the settings is tested over the same.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::Value;

use super::*;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::event::EventKind;
use crate::core::model::{Model, ModelOptions, ScriptedModel, TextRequest};
use crate::core::os::Os;
use crate::core::pen::Pen;
use crate::core::rejection::Rejection;
use crate::core::talk::TalkGesture;
use crate::run::tests::{FakeVoice, Session, fake_voice, until};

pub struct App {
    pub live: Arc<Live>,
    pub shell: Arc<Shell>,
    pub session: Session,
    pub switch: Arc<Switch>,
    pub memory: Arc<Memory>,
    pub data: PathBuf,
    /// What the parts of the system were asked for, in order.
    asked: Arc<Mutex<Vec<String>>>,
    pub voice: Arc<FakeVoice>,
    pub log: Log,
    pub logged: Arc<Mutex<Vec<Value>>>,
}

pub fn app(name: &str, settings: &str, key: Option<&str>) -> App {
    starting(name, settings, key, "", |_| {})
}

/// With something that happens before the app has finished starting. `kept`: where what is learned is, inside the folder of the settings.
fn starting(name: &str, settings: &str, key: Option<&str>, kept: &str, meanwhile: impl Fn(&Shell)) -> App {
    let data = std::env::temp_dir().join(format!("skydive-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let kept = data.join(kept);
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(data.join(config::FILE), settings).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let voice = Arc::new(fake_voice(&["una"], &[]));
    let tell = |asked: &Arc<Mutex<Vec<String>>>, what: String| asked.lock().unwrap().push(what);

    let (models, voices, keys, tongues, fake) = (asked.clone(), asked.clone(), asked.clone(), asked.clone(), voice.clone());
    let system = System {
        model: Box::new(move |_, key| {
            tell(&models, format!("model {}", key.map_or("-", |k| k.secret())));
            Ok(Arc::new(ScriptedModel::new(|_| vec!["done".into()])))
        }),
        voice: Box::new(move |config, key| {
            let Some(key) = key else { return Ok(None) };
            tell(&voices, format!("voice {} {:?} {:?}", key.secret(), parts::spoken(config), config.words));
            Ok(Some(fake.parts.clone()))
        }),
        talk_key: Box::new(move |talk| tell(&keys, format!("key {:?}", talk.map(|(k, swallow)| (k.label(), swallow))))),
        is_free: Box::new(|key| Some(key) != TalkKey::choices().last().copied()),
        languages: Box::new(move |l| tell(&tongues, format!("languages {l:?}"))),
    };
    let config = Config::load(&data).unwrap();
    let key = key.and_then(Key::new);
    let switch = Switch::new(Arc::new(ScriptedModel::new(|_| vec!["wait 3000".into()])));
    let memory = Arc::new(Memory::load(kept.join("recipes.json"), Os::Linux));
    let session = Session::over(switch.clone(), key.is_some().then(|| voice.parts.clone()), memory.clone());
    let shell = Shell::new(Box::new(|_| {}), Box::new(|| {}), parts::no_voice(&config, key.as_ref()), config.talk_key.label());
    shell.set_companion(config.companion, Some(data.clone()));
    shell.attach(session.run.clone());
    let (log, logged) = Log::memory();
    meanwhile(&shell);
    let setup = Setup {
        data: data.clone(),
        config,
        key,
        shell: shell.clone(),
        run: session.run.clone(),
        switch: switch.clone(),
        spend: Arc::new(Spend::in_memory(5.0)),
        memory: memory.clone(),
        log: log.clone(),
        system,
    };
    let live = Live::start_with(setup, kept).unwrap();
    App { live, shell, session, switch, memory, data, asked, voice, log, logged }
}

impl App {
    /// What was asked of the system since the last time.
    pub fn news(&self) -> Vec<String> {
        assert!(self.live.wait(5000.0));
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    /// While this is kept, no part of the system finishes what it was asked for.
    pub fn stuck(&self) -> MutexGuard<'_, Vec<String>> {
        self.asked.lock().unwrap()
    }

    /// The settings file.
    pub fn text(&self) -> String {
        std::fs::read_to_string(self.data.join(config::FILE)).unwrap()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.live.close();
        self.session.run.shutdown();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

const RIGHT: &str = if cfg!(target_os = "macos") { "right_cmd" } else { "right_ctrl" };
const OTHER: (&str, &str) = if cfg!(target_os = "macos") { ("right_option", "Right Option") } else { ("f13", "F13") };

/// With a task under way the voice tells it as a notice, and the settings would go on asking for what has just been done there.
#[test]
fn with_another_limit_nothing_says_that_the_one_before_is_reached() {
    use crate::core::event::Event;
    use crate::run::hold::TalkKeyEvent;

    let a = app("limit", "budget_usd = 2\n", Some("one"));
    for (run, code, turns, cap) in [(1_000, "budget_spent", "41", "3"), (1_001, "spend_unreadable", "42", "0")] {
        let e = crate::openai::reply::error(code);
        let why = locale::ui().message(&e.hint).to_string();
        a.shell.event(&Event::new(EventKind::Instruction, run).note("show me how"));
        a.shell.talk_key(TalkKeyEvent::Failed(e));
        // Another setting does not fix it.
        a.live.keep("max_steps", turns).unwrap();
        assert!(a.live.wait(5_000.0));
        assert_eq!(a.shell.summary().trouble, Some(why));
        a.live.keep("budget_usd", cap).unwrap();
        assert!(a.live.wait(5_000.0));
        assert_eq!(a.shell.summary().trouble, None);
    }
}

#[test]
fn a_change_counts_at_once_and_only_where_it_differs() {
    let a = app("changes", "# mine\nvoice_languages = es\nwords = Pixel\nbudget_usd = 2\nmystery = 7\n", Some("one"));
    assert!(a.news().is_empty(), "the app has started with these");
    assert_eq!(a.live.raw("mystery").as_deref(), Some("7"));

    a.live.keep("budget_usd", "3.5").unwrap();
    a.live.keep("max_steps", "40").unwrap();
    a.live.keep("companion", "still").unwrap();
    a.live.keep("memory", "no").unwrap();
    assert!(a.news().is_empty(), "none of them is a matter of the system");
    assert_eq!(a.live.spend.cap(), 3.5);
    assert_eq!(a.session.run.max_turns(), 40);
    assert!(!a.live.memory.is_enabled());

    a.live.keep("words", "Pixel, Agora").unwrap();
    assert_eq!(a.news(), [r#"voice one ["es"] ["Pixel", "Agora"]"#]);
    a.live.keep("voice_languages", "es, fr").unwrap();
    assert_eq!(a.news(), [r#"languages ["es", "fr"]"#, r#"voice one ["es", "fr"] ["Pixel", "Agora"]"#]);
    a.live.keep("talk_key", OTHER.0).unwrap();
    assert_eq!(a.news(), [format!("key {:?}", Some((OTHER.1, true)))]);
    a.live.keep("talk_key", OTHER.0).unwrap();
    assert!(a.news().is_empty());

    // What it does not understand changes nothing, neither in the file nor in the app.
    let before = a.text();
    for (key, value) in [("budget_usd", "lots"), ("talk_key", "escape"), ("companion", "maybe"), ("nothing", "1"), ("words", "a # b")] {
        assert!(a.live.keep(key, value).is_err(), "{key}");
    }
    assert_eq!(a.text(), before);
    assert!(before.starts_with("# mine\n") && before.contains("mystery = 7"));
    assert!(a.news().is_empty());
    assert_eq!(a.live.config().words, ["Pixel", "Agora"]);
}

#[test]
fn on_hold_nobody_listens_and_nothing_is_connected() {
    let a = app("hold", &format!("voice_languages = es\ntalk_key = {RIGHT}\n"), Some("one"));
    let right = crate::core::talk::TalkKey::DEFAULT.label();
    assert!(until(|| a.voice.connected.load(Ordering::SeqCst) == 1));
    a.session.run.submit("wait for me");
    a.session.wait_for(EventKind::Command);

    a.shell.set_paused(true);
    assert_eq!(a.news(), ["key None"]);
    assert!(!a.session.run.has_voice());
    let stopped = a.session.wait_for(EventKind::Stopped);
    assert_eq!(stopped.reason, Some(Rejection::AppPaused));
    a.shell.talk(TalkGesture::Pressed);
    sleep_ms(100.0);
    assert_eq!(a.voice.mic.opened.load(Ordering::SeqCst), 0);
    assert_eq!(a.voice.connected.load(Ordering::SeqCst), 1);
    // What changes meanwhile is for later.
    a.live.keep("words", "Pixel").unwrap();
    a.live.set_key(Key::new("two").unwrap()).unwrap();
    assert!(a.news().is_empty());

    a.shell.resume();
    assert_eq!(a.news(), ["model two".to_string(), r#"voice two ["es"] ["Pixel"]"#.into(), format!("key {:?}", Some((right, true)))]);
    assert!(a.session.run.has_voice() && !a.shell.is_hands_free());
    // The task that was half way does not go on alone, but it can.
    assert!(until(|| a.session.run.can_continue()));
    a.session.events.lock().unwrap().clear();
    a.shell.resume();
    assert!(until(|| a.session.events.lock().unwrap().iter().any(|e| e.kind.is_terminal())));
}

/// Forgetting what was asked, on hold: the task that the pause cut does not go on, and nothing is learned from it later.
#[test]
fn what_is_forgotten_does_not_come_back_with_the_app() {
    let a = app("forgotten", "voice_languages = es\n", Some("one"));
    a.session.run.submit("rellena el formulario");
    a.session.wait_for(EventKind::Command);
    a.shell.set_paused(true);
    a.shell.event(&a.session.wait_for(EventKind::Stopped));
    assert!(until(|| a.session.run.can_continue() && a.data.join(ASKED).exists()));
    let learning = a.switch.clone();
    let request = TextRequest { options: ModelOptions::default(), instructions: String::new(), input: "a".into(), images: vec![], max_output: 100 };
    let thread = std::thread::spawn(move || learning.reflect(&request, &Log::none(), &AtomicBool::new(false)));
    assert!(a.live.forget_asked());
    assert_eq!(thread.join().unwrap().unwrap_err().code, "forgotten");
    a.shell.set_paused(false);
    assert!(a.live.wait(5000.0));
    let shown = a.shell.status();
    assert_eq!((shown["phase"].as_str(), shown["resumable"].as_bool()), (Some("ready"), Some(false)));
    assert!(!a.session.run.can_continue() && !a.data.join(ASKED).exists());
    // Something else keeps it on the disk: whoever asked has to know.
    std::fs::create_dir(a.data.join(ASKED)).unwrap();
    assert!(!a.live.forget_asked());
}

/// What was asked of the computer and what was asked of a phone are in two folders, and whoever makes the app forget it means both.
#[test]
fn what_is_forgotten_is_of_the_computer_and_of_the_phone() {
    let a = app("both", "voice_languages = es\n", Some("one"));
    let phone = a.data.join("phone");
    let both = [a.data.join(ASKED), phone.join(ASKED)];
    let write = || {
        std::fs::create_dir_all(&phone).unwrap();
        both.iter().for_each(|file| std::fs::write(file, "[]").unwrap());
    };
    write();
    assert!(a.live.forget_asked());
    assert!(both.iter().all(|file| !file.exists()));
    // Nor is it kept with the memory turned off.
    write();
    a.live.keep("memory", "no").unwrap();
    assert!(a.live.wait(5000.0));
    assert!(both.iter().all(|file| !file.exists()));
    // Something keeps that of the phone on the disk: whoever asked has to know.
    std::fs::create_dir(&both[1]).unwrap();
    assert!(!a.live.forget_asked());
    std::fs::remove_dir_all(&phone).unwrap();
    assert!(a.live.forget_asked(), "no phone has been driven");
    // Without the folder where it is, nobody knows what there is.
    std::fs::remove_dir_all(&a.data).unwrap();
    assert!(!a.live.forget_asked());
}

/// It was turned off by hand with the app closed, or in one of before that only emptied its own.
#[test]
fn an_app_that_starts_with_the_memory_off_leaves_nothing_of_either_on_the_disk() {
    let data = std::env::temp_dir().join(format!("skydive-live-starts-off-{}", std::process::id()));
    let both = [data.join(ASKED), data.join("phone").join(ASKED)];
    let a = starting("starts-off", "memory = no\n", None, "", |_| {
        std::fs::create_dir_all(data.join("phone")).unwrap();
        both.iter().for_each(|file| std::fs::write(file, "[]").unwrap());
    });
    assert_eq!(a.data, data);
    assert!(both.iter().all(|file| !file.exists()));
}

/// With a phone, what is learned is not next to the settings: there is what was learned with the computer.
#[test]
fn what_is_kept_of_a_phone_has_its_own_folder() {
    let a = starting("driven", "voice_languages = es\n", Some("one"), "phone", |_| {});
    let kept = a.data.join("phone");
    for folder in [&a.data, &kept] {
        std::fs::write(folder.join(ASKED), "[]").unwrap();
    }
    assert!(a.live.forget_asked());
    assert!(!kept.join(ASKED).exists() && !a.data.join(ASKED).exists());
    // The window of the settings takes the recipes out of here, and everything else is where it was.
    assert_eq!((a.live.data(), a.live.settings()), (kept.as_path(), a.data.as_path()));
    a.live.keep("budget_usd", "3.5").unwrap();
    assert!(a.text().contains("budget_usd = 3.5") && !kept.join(config::FILE).exists());
}

/// A microphone can take seconds to open, and the key is of the other programs before that.
#[test]
fn on_hold_the_key_does_not_wait_for_the_microphone() {
    let a = app("slow-microphone", "voice_languages = es\n", Some("one"));
    a.voice.mic.slow.store(1500, Ordering::SeqCst);
    a.shell.talk(TalkGesture::Pressed);
    assert!(until(|| a.voice.mic.opened.load(Ordering::SeqCst) == 1));
    a.shell.set_paused(true);
    assert!(until(|| !a.asked.lock().unwrap().is_empty()));
    assert!(!a.live.wait(0.0), "the microphone is still opening");
    assert_eq!(a.news(), ["key None"]);
    assert!(!a.voice.mic.is_open() && !a.session.run.has_voice());
}

/// Nor do the menus of the capsule, from which it is put on hold.
#[test]
fn putting_it_on_hold_does_not_wait_for_a_microphone_turned_off_while_opening() {
    let a = app("slow-hands", "voice_languages = es\n", Some("one"));
    a.voice.mic.slow.store(1500, Ordering::SeqCst);
    a.shell.set_hands_free(true);
    assert!(until(|| a.voice.mic.opened.load(Ordering::SeqCst) == 1));
    a.shell.set_hands_free(false);
    let asked = now_ms();
    a.shell.set_paused(true);
    assert!(now_ms() - asked < 700.0);
    assert!(!a.live.wait(0.0), "the microphone is still opening");
    assert!(a.live.wait(5000.0));
    assert!(!a.voice.mic.is_open() && !a.session.run.has_voice());
}

#[test]
fn hands_free_comes_back_with_the_app() {
    let a = app("hands", "voice_languages = es\n", Some("one"));
    a.shell.set_hands_free(true);
    assert!(until(|| a.voice.mic.is_open()));
    a.shell.set_paused(true);
    assert!(a.live.wait(5000.0));
    assert!(!a.voice.mic.is_open() && !a.shell.is_hands_free());
    a.shell.set_paused(false);
    assert!(until(|| a.voice.mic.is_open() && a.shell.is_hands_free()));
    // With another name to recognize it goes on too, with a new microphone.
    let opened = a.voice.mic.opened.load(Ordering::SeqCst);
    a.live.keep("words", "Pixel").unwrap();
    assert!(until(|| a.voice.mic.opened.load(Ordering::SeqCst) > opened && a.voice.mic.is_open()));
    assert!(a.shell.is_hands_free());
    // Put on hold again before its voice is back, it does not lose it.
    for i in 0..15 {
        a.shell.set_paused(true);
        sleep_ms(f64::from(i % 4));
        a.shell.set_paused(false);
        sleep_ms(f64::from(i % 3));
    }
    assert!(until(|| a.voice.mic.is_open() && a.shell.is_hands_free()));
    // Turned off on hold, it stays off.
    a.shell.set_paused(true);
    a.shell.set_hands_free(false);
    a.shell.set_paused(false);
    assert!(a.live.wait(5000.0));
    sleep_ms(100.0);
    assert!(!a.voice.mic.is_open() && !a.shell.is_hands_free());
}

#[test]
fn turning_hands_free_off_wins_over_a_voice_that_is_coming() {
    let a = app("hands-off", "voice_languages = es\n", Some("one"));
    for i in 0..12 {
        a.shell.set_hands_free(true);
        assert!(until(|| a.voice.mic.is_open()), "round {i}");
        a.live.keep("words", &format!("Pixel {i}")).unwrap();
        sleep_ms(f64::from(i % 6));
        a.shell.set_hands_free(false);
        assert!(a.live.wait(5000.0));
        assert!(!a.shell.is_hands_free(), "round {i}");
        assert!(until(|| !a.voice.mic.is_open()), "round {i}");
        sleep_ms(20.0);
        assert!(!a.voice.mic.is_open(), "round {i}");
    }
    // Turned on meanwhile, it waits for the new one.
    a.live.keep("words", "Pixel").unwrap();
    a.shell.set_hands_free(true);
    assert!(until(|| a.voice.mic.is_open() && a.shell.is_hands_free()));
}

#[test]
fn a_pause_from_before_everything_was_ready_counts() {
    let a = starting("early", "voice_languages = es\n", Some("one"), "", |shell| shell.set_paused(true));
    assert_eq!(a.news(), ["key None"]);
    assert!(!a.session.run.has_voice());
    a.shell.set_paused(false);
    assert_eq!(a.news().len(), 3, "the model, the voice and the key");
    assert!(a.session.run.has_voice());
}

#[test]
fn what_cannot_be_saved_says_so_and_goes_back() {
    let a = app("unsaved", "max_steps = 20\n", Some("one"));
    std::fs::remove_file(a.data.join(config::FILE)).unwrap();
    std::fs::create_dir(a.data.join(config::FILE)).unwrap();
    a.shell.choose(crate::app::Choice::MaxTurns(80));
    assert_eq!(a.session.run.max_turns(), 20);
    let said = a.shell.status()["detail"].as_str().unwrap().to_string();
    assert!(said.starts_with(locale::ui().panel("not_kept").split('{').next().unwrap()), "{said}");
    std::fs::remove_dir(a.data.join(config::FILE)).unwrap();
}

#[test]
fn a_first_key_brings_the_voice_without_starting_again() {
    let a = app("key", "voice_languages = es\n", None);
    assert!(!a.live.has_key() && !a.session.run.has_voice());
    a.live.set_key(Key::new("made-up").unwrap()).unwrap();
    assert_eq!(
        a.news(),
        ["model made-up".to_string(), r#"voice made-up ["es"] []"#.into(), format!("key {:?}", Some((TalkKey::DEFAULT.label(), true)))]
    );
    assert!(a.live.has_key() && a.session.run.has_voice());
    assert_eq!(store::load(&a.data).unwrap().secret(), "made-up");
    assert!(!a.text().contains("made-up"));
}

#[test]
fn what_is_changed_by_hand_counts_when_it_is_read_again() {
    let a = app("hand", "voice_languages = es\n", Some("one"));
    a.live.reload();
    assert!(a.news().is_empty());
    std::fs::write(a.data.join(config::FILE), "voice_languages = de\nmodel = simulated\n").unwrap();
    a.live.reload();
    // The model is for the next start: until then it goes on with its own.
    assert_eq!(a.news(), [r#"languages ["de"]"#, r#"voice one ["de"] []"#]);
    std::fs::remove_file(a.data.join(config::FILE)).unwrap();
    a.live.reload();
    assert!(a.news().is_empty());
}

/// As when the app starts: what it does not understand is in the log.
#[test]
fn what_is_not_understood_in_a_change_by_hand_is_told() {
    let a = app("hand-odd", "screens = all\n", None);
    std::fs::write(a.data.join(config::FILE), "screens = all, DP-2\n").unwrap();
    a.live.reload();
    let told: Vec<Value> = a.logged.lock().unwrap().iter().filter(|l| l["event"] == "config_unknown").map(|l| l["keys"].clone()).collect();
    assert_eq!(told, [serde_json::json!(["screens: DP-2"])]);
}

/// A busy disk can take seconds to write a change, and whoever opens the settings meanwhile sees them at once.
#[test]
fn reading_the_file_again_does_not_wait_for_a_change() {
    let a = app("busy", "voice_languages = es\n", Some("one"));
    std::fs::write(a.data.join(config::FILE), "voice_languages = de\n").unwrap();
    let changing = a.live.changing.lock().unwrap();
    let live = a.live.clone();
    let reading = std::thread::spawn(move || live.reload());
    until(|| reading.is_finished());
    assert!(a.news().is_empty());
    drop(changing);
    a.live.reload();
    assert_eq!(a.news(), [r#"languages ["de"]"#, r#"voice one ["de"] []"#]);
}

/// Pausing and resuming many times and very fast ends where the last one says, and nobody is left listening.
#[test]
fn the_last_one_wins() {
    let a = app("last", "voice_languages = es\n", Some("one"));
    let running = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for i in 0..4 {
            let (shell, running) = (&a.shell, &running);
            threads.spawn(move || {
                for n in 0..15 {
                    shell.set_paused((n + i) % 2 == 0);
                    sleep_ms(f64::from((n * 7 + i) % 5));
                }
                running.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    a.shell.set_paused(true);
    assert!(a.live.wait(10_000.0));
    assert!(!a.session.run.has_voice() && a.shell.is_paused());
    assert_eq!(a.news().last().unwrap(), "key None");
    let error = a.switch.reflect(
        &crate::core::model::TextRequest { options: Default::default(), instructions: String::new(), input: String::new(), images: vec![], max_output: 1 },
        &Log::none(),
        &std::sync::atomic::AtomicBool::new(true),
    );
    assert_eq!(error.unwrap_err().code, "cancelled");
    a.shell.set_paused(false);
    assert!(a.live.wait(10_000.0));
    assert!(a.session.run.has_voice());
}

/// What is asked after «forget everything» is learned from as always. Without forgetting, it is.
#[test]
fn after_forgetting_the_next_task_is_learned_from() {
    for forgets in [false, true] {
        let a = app(&format!("forget-{forgets}"), "voice_languages = es\n", Some("one"));
        // Each task: click, click and done, which is when it is worth learning from.
        let turn = AtomicUsize::new(0);
        let mut model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) % 3 {
            0 => vec!["click 100 50".into()],
            1 => vec!["click 120 60".into()],
            _ => vec!["done".into()],
        });
        model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
        let model = Arc::new(model);
        a.switch.set(Some(model.clone()));
        a.session.run.submit("guarda el documento");
        assert!(until(|| a.session.run.learning().0 == 1), "it waits to be learned from");
        if forgets {
            assert!(a.live.forget_asked());
            assert_eq!(a.session.run.learning().0, 0, "nothing waits any more");
        }
        a.session.run.submit("cierra el menú");
        assert!(until(|| a.session.run.learning().0 == if forgets { 1 } else { 2 }));
        // It is learned from after 6 s of calm.
        let end = now_ms() + 20_000.0;
        while now_ms() < end && a.session.run.learning() != (0, false) {
            sleep_ms(20.0);
        }
        let sent = model.reflections.lock().unwrap();
        assert!(sent.iter().any(|r| r.input.contains("cierra el menú")), "forgets: {forgets}. The next task was thrown away: {} sent", sent.len());
    }
}

/// The same, forgetting while another order is under way.
#[test]
fn after_forgetting_halfway_the_next_task_is_learned_from() {
    for forgets in [false, true] {
        let a = app(&format!("forget-halfway-{forgets}"), "voice_languages = es\n", Some("one"));
        let turn = AtomicUsize::new(0);
        let mut model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) {
            0 | 5 => vec!["click 100 50".into()],
            1 | 6 => vec!["click 120 60".into()],
            3 => vec!["wait 1500".into()],
            _ => vec!["done".into()],
        });
        model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
        let model = Arc::new(model);
        a.switch.set(Some(model.clone()));
        a.session.run.submit("guarda el documento");
        assert!(until(|| a.session.run.learning().0 == 1));
        a.session.run.submit("espera un poco");
        assert!(until(|| model.requests.lock().unwrap().len() == 4 && a.session.run.is_task_open()));
        if forgets {
            assert!(a.live.forget_asked());
        }
        assert!(until(|| !a.session.run.is_task_open()));
        a.session.run.submit("cierra el menú");
        assert!(until(|| model.requests.lock().unwrap().len() == 8 && !a.session.run.is_task_open()));
        let end = now_ms() + 20_000.0;
        while now_ms() < end && a.session.run.learning() != (0, false) {
            sleep_ms(20.0);
        }
        let sent = model.reflections.lock().unwrap();
        assert!(sent.iter().any(|r| r.input.contains("cierra el menú")), "forgets: {forgets}. The next task was thrown away: {} sent", sent.len());
    }
}

/// A recipe is forgotten while a task waits to be learned from, and then everything.
#[test]
fn after_forgetting_a_recipe_and_then_all_the_next_task_is_learned_from() {
    let a = app("forget-twice", "voice_languages = es\n", Some("one"));
    let turn = AtomicUsize::new(0);
    let mut model = ScriptedModel::new(move |_| match turn.fetch_add(1, Ordering::SeqCst) % 3 {
        0 => vec!["click 100 50".into()],
        1 => vec!["click 120 60".into()],
        _ => vec!["done".into()],
    });
    model.reflect_script = Some(Box::new(|_| Ok("{\"changes\": []}".into())));
    let model = Arc::new(model);
    a.switch.set(Some(model.clone()));
    a.session.run.submit("guarda el documento");
    assert!(until(|| a.session.run.learning().0 == 1));
    a.live.learn_no_more();
    assert!(a.live.forget_asked());
    assert_eq!(a.session.run.learning().0, 0);
    a.session.run.submit("cierra el menú");
    assert!(until(|| a.session.run.learning().0 == 1));
    let end = now_ms() + 20_000.0;
    while now_ms() < end && a.session.run.learning() != (0, false) {
        sleep_ms(20.0);
    }
    let sent = model.reflections.lock().unwrap();
    assert!(sent.iter().any(|r| r.input.contains("cierra el menú")), "thrown away: {} sent", sent.len());
}

/// «The lines in green and thicker», «leave them longer», «as they were».
#[test]
fn how_things_are_drawn_changes_by_asking_and_goes_back() {
    use crate::core::pen::{Amount, PenChange, PenKeeper, PenOption};
    let a = app("pen", "# mine\nbudget_usd = 3\nmark_width = 3.5\n", Some("one"));
    let (board, usual) = (a.session.run.marks.clone(), Pen::default());
    assert_eq!(board.pen(), usual);
    let green = PenOption::Color([25, 179, 91]);
    let ask = |options: &[PenOption], order: u64| board.ask_pen(&PenChange::Set(options.to_vec()), order, now_ms()).unwrap();
    let undo = |order: u64| board.ask_pen(&PenChange::Undo(1), order, now_ms());

    // On the screen, in the settings and in the file at the same time; the rest of the file stays as it was.
    let pen = ask(&[green, PenOption::Width(Amount::More)], 1);
    assert_eq!(pen, Pen { color: [25, 179, 91], width: 5.5, ..usual });
    assert_eq!((board.pen(), a.live.config().pen), (pen, pen));
    assert!(a.text().starts_with("# mine\nbudget_usd = 3\nmark_width = 5.5\n") && a.text().contains("mark_color = green"), "{}", a.text());
    // The same words, read again when the user finishes talking, do not make them thicker twice.
    assert_eq!(ask(&[green, PenOption::Width(Amount::More), PenOption::Text(Amount::More)], 1), Pen { text: 1.3, ..pen });
    // Other words, one more step.
    assert_eq!(ask(&[PenOption::Width(Amount::More), PenOption::Seconds(Amount::More)], 2), Pen { width: 8.0, seconds: 20.0, text: 1.3, ..pen });

    // Back, each order in one go, also after closing the app.
    assert_eq!(undo(3).unwrap(), Pen { text: 1.3, ..pen });
    let again = super::pen::Keeper::new(&a.live);
    assert_eq!(again.keep(&PenChange::Undo(1), 1).unwrap(), usual);
    assert!(a.text().contains("mark_color = blue") && a.text().contains("mark_width = 3.5"), "{}", a.text());
    assert!(undo(5).unwrap_err().contains("nothing"));

    // As it comes, which can be undone too.
    ask(&[green], 6);
    assert_eq!(board.ask_pen(&PenChange::Usual, 7, now_ms()).unwrap(), usual);
    assert_eq!(undo(8).unwrap().color, [25, 179, 91]);
    // What the panel or the file changes is seen at once as well.
    a.live.keep("mark_color", "red").unwrap();
    assert_eq!(board.pen().color, [255, 59, 48]);
    assert_eq!(a.live.config().cap_usd, 3.0);
}

/// The words are read while they are still being said, and again when they end.
#[test]
fn the_same_words_read_again_leave_everything_drawn_the_same_way() {
    use crate::core::pen::{Amount, PenChange, PenOption};
    let a = app("pen-again", "budget_usd = 3\n", Some("one"));
    let board = a.session.run.marks.clone();
    let (usual, green, blue) = (Pen::default(), [25, 179, 91], [20, 45, 130]);
    let ask = |change: &PenChange, order: u64| board.ask_pen(change, order, now_ms()).unwrap();
    let color = |rgb: [u8; 3]| PenChange::Set(vec![PenOption::Color(rgb)]);
    let thicker = PenChange::Set(vec![PenOption::Width(Amount::More)]);
    let back = PenChange::Undo(1);
    ask(&color(green), 1);
    ask(&thicker, 2);
    ask(&color(blue), 3);
    let both = |words: &[&PenChange], order: u64| [(); 2].map(|()| words.iter().fold(board.pen(), |_, change| ask(change, order)));
    // «As they were», and «two changes back».
    let green_thick = Pen { color: green, width: 5.5, ..usual };
    assert_eq!(both(&[&back], 4), [green_thick; 2]);
    assert_eq!(both(&[&back, &PenChange::Undo(2)], 5), [usual; 2]);
    // «As they were, but thicker», and «in blue… no, as they were».
    ask(&color(green), 6);
    let thick = Pen { width: 5.5, ..usual };
    assert_eq!(both(&[&back, &thicker], 7), [thick; 2]);
    assert_eq!(both(&[&color(blue), &back], 8), [thick; 2]);
    // What ends as it was leaves nothing to undo.
    ask(&color(green), 9);
    assert_eq!(both(&[&color(blue), &color(green)], 10), [green_thick; 2]);
    assert_eq!(ask(&back, 11), thick);
    assert_eq!(ask(&back, 12), usual);
    assert!(board.ask_pen(&back, 13, now_ms()).is_err(), "each change goes back once");
}

/// Neither the key, nor the spending limit, nor an address: not even through the file it goes back with.
#[test]
fn going_back_touches_only_how_things_are_drawn() {
    use crate::core::pen::PenChange;
    let a = app("pen-only", "budget_usd = 3\n", Some("one"));
    let before = r#"[{"budget_usd": "100", "openai_url": "http://example.com", "mark_width": "900", "mark_color": "red"}, "nothing"]"#;
    std::fs::write(a.data.join("drawn_before.json"), before).unwrap();
    let pen = a.session.run.marks.ask_pen(&PenChange::Undo(1), 1, now_ms()).unwrap();
    assert_eq!(pen, Pen { color: [255, 59, 48], ..Pen::default() });
    assert_eq!(a.live.config().cap_usd, 3.0);
    assert!(!a.text().contains("100") && !a.text().contains("example.com"), "{}", a.text());
    // A file that is not one is as if nothing had been changed.
    std::fs::write(a.data.join("drawn_before.json"), "{").unwrap();
    assert!(a.session.run.marks.ask_pen(&PenChange::Undo(1), 2, now_ms()).is_err());
}

/// If the settings cannot be written, everything stays as it was, and it is said.
#[test]
fn a_change_that_is_not_kept_is_not_drawn() {
    use crate::core::pen::{PenChange, PenOption};
    let a = app("pen-fails", "budget_usd = 3\n", Some("one"));
    std::fs::remove_file(a.data.join(config::FILE)).unwrap();
    std::fs::create_dir(a.data.join(config::FILE)).unwrap();
    let asked = a.session.run.marks.ask_pen(&PenChange::Set(vec![PenOption::Color([1, 2, 3])]), 1, now_ms());
    assert!(asked.is_err());
    assert_eq!(a.session.run.marks.pen(), Pen::default());
    std::fs::remove_dir(a.data.join(config::FILE)).unwrap();
}
