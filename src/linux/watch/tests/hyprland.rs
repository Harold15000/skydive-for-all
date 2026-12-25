//! The shortcuts that the app sets in Hyprland, against a stand-in that takes them as each version does.

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

use serde_json::json;

use super::*;
use crate::linux::input::keymap_on;
use crate::linux::keymap::Keymap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    /// 0.55 and 0.56 with `hyprland.lua` (`HyprCtl.cpp`, `KeybindManager.cpp`).
    Lua56,
    /// 0.57, without `keyword`. A modifier by its name carries its own mask, written or not (`Commands.cpp`, `Bind.cpp`).
    Lua57,
    /// One to come, that takes them in a way that the app does not know.
    Other,
}

/// A key of the keyboard: how XKB calls it, its code and the mask that it carries.
type Key = (&'static str, i64, i64);
const RIGHT_CTRL: Key = ("Control_R", 105, 4);
const F13: Key = ("XF86Tools", 191, 0);
const ESC: Key = ("Escape", 9, 0);

/// A shortcut that is set.
#[derive(Clone)]
struct Put {
    /// As it was written: «CTRL + Control_R».
    keys: String,
    modmask: i64,
    /// By its name or by its code. The other one, empty.
    name: String,
    code: i64,
    description: String,
    /// It only goes off inside this one. Outside of any, empty.
    submap: &'static str,
}

struct Hyprland {
    version: Version,
    put: Mutex<Vec<Put>>,
    /// Those of XKB for the keyboards.
    options: Mutex<String>,
    /// How a request begins, and how many of them are answered in time before the one that is not.
    late: Mutex<Option<(&'static str, usize)>>,
    /// Where the pointer is, whoever moves it.
    pointer: Mutex<Point>,
    socket: PathBuf,
}

impl Drop for Hyprland {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Hyprland {
    fn bind(&self, keys: &str, description: &str) {
        self.bind_in("", keys, description);
    }

    fn bind_in(&self, submap: &'static str, keys: &str, description: &str) {
        let (mut modmask, mut name, mut code) = (0, String::new(), 0);
        for part in keys.split('+').map(str::trim) {
            match (part, part.strip_prefix("code:")) {
                ("CTRL", _) => modmask |= 4,
                ("MOD5", _) => modmask |= 128,
                (_, Some(number)) => code = number.parse().unwrap(),
                _ => name = part.to_string(),
            }
        }
        if name == RIGHT_CTRL.0 && self.version != Version::Lua56 {
            modmask |= RIGHT_CTRL.2;
        }
        self.put.lock().unwrap().push(Put { keys: keys.into(), modmask, name, code, description: description.into(), submap });
    }

    /// It does what it is asked, but says so too late.
    fn is_late(&self, request: &str) -> bool {
        let mut late = self.late.lock().unwrap();
        let Some((begins, before)) = late.filter(|(begins, _)| request.starts_with(begins)) else { return false };
        *late = before.checked_sub(1).map(|left| (begins, left));
        before == 0
    }

    fn answer(&self, request: &str) -> String {
        if let Some(batch) = request.strip_prefix("[[BATCH]]") {
            return batch.split(';').map(|one| self.answer(one)).collect::<Vec<_>>().join("\n\n\n");
        }
        if let Some(code) = request.strip_prefix("eval ").filter(|_| self.version != Version::Other) {
            let texts: Vec<&str> = code.split('"').skip(1).step_by(2).collect();
            if code.starts_with("hl.bind(") {
                self.bind(texts[0], texts[1]);
            } else if code.starts_with("hl.unbind(") {
                // Whatever the submap, in all versions (`removeByDisplayKey`, `removeKeybind`).
                let plain = |keys: &str| keys.replace(' ', "").to_lowercase();
                self.put.lock().unwrap().retain(|p| plain(&p.keys) != plain(texts[0]));
            } else if code.starts_with("hl.config(") {
                *self.options.lock().unwrap() = texts[1].into();
            } else {
                panic!("{code}");
            }
            return "ok".into();
        }
        match request {
            "j/binds" => Value::Array(self.put.lock().unwrap().iter().map(|p| self.listed(p)).collect()).to_string(),
            "binds" => self.put.lock().unwrap().iter().map(|p| self.shown(p)).collect(),
            "j/getoption input:kb_options" => json!({"option": "input:kb_options", "str": *self.options.lock().unwrap()}).to_string(),
            "j/devices" => json!({"keyboards": [{"name": "at-translated-set-2-keyboard"}]}).to_string(),
            "j/cursorpos" => {
                let at = self.pointer.lock().unwrap();
                json!({"x": at.x, "y": at.y}).to_string()
            }
            _ if request.starts_with("keyword ") && self.version == Version::Lua56 => {
                "keyword can't work with non-legacy parsers. Use eval.".into()
            }
            _ => "unknown request".into(),
        }
    }

    fn listed(&self, p: &Put) -> Value {
        // Until 0.56, one by its code tells neither.
        let code = if self.version == Version::Lua56 { 0 } else { p.code };
        json!({"mouse": false, "modmask": p.modmask, "submap": p.submap, "key": p.name, "keycode": code, "catch_all": false,
            "description": p.description, "dispatcher": "__lua", "arg": "7"})
    }

    fn shown(&self, p: &Put) -> String {
        let first = if self.version == Version::Lua56 { "bindnd\n" } else { "bind\n\tflags: non_consuming\n" };
        let key = if p.name.is_empty() { &p.keys } else { &p.name };
        format!("{first}\tmodmask: {}\n\tsubmap: \n\tkey: {key}\n\tkeycode: 0\n\tcatchall: false\n\n", p.modmask)
    }

    /// What goes off when a key is pressed alone.
    fn press(&self, key: Key) -> Vec<String> {
        self.press_with(0, key)
    }

    fn press_with(&self, held: i64, (name, code, own): Key) -> Vec<String> {
        // Until 0.56 the mask of the key itself does not count, and one by its code also goes off with a key without a name.
        let is_old = self.version == Version::Lua56;
        let mask = if is_old { held } else { held | own };
        // XKB takes a key by its number too.
        let is_named = |p: &Put| p.name == name || p.name == ESC_KEY && name == ESC.0;
        let is_key = |p: &Put| if p.code > 0 { p.code == code || is_old && name.is_empty() } else { is_named(p) };
        let list = self.put.lock().unwrap();
        list.iter().filter(|p| p.submap.is_empty() && p.modmask == mask && is_key(p)).map(|p| p.description.clone()).collect()
    }

    /// What goes off when the app types this with this map: with the keys that are held, and with the one of each character. One that
    /// no keyboard has is without a name in the layout of Hyprland.
    fn typed(&self, map: &Keymap, text: &str) -> Vec<String> {
        let press = |held: u32, code: u32| {
            let name = if matches!(code, 2..=13 | 16..=27 | 30..=54 | 57 | 84) { "one of the layout" } else { "" };
            self.press_with(held as i64, (name, code as i64 + 8, 0))
        };
        let mut off = Vec::new();
        for c in text.chars() {
            let stroke = map.stroke(c).unwrap_or_else(|| panic!("no key for {c}"));
            stroke.held().into_iter().for_each(|key| off.extend(press(0, key)));
            off.extend(press(stroke.mods, stroke.code));
        }
        off
    }

    fn all(&self) -> Vec<String> {
        self.put.lock().unwrap().iter().map(|p| p.keys.clone()).collect()
    }
}

/// The watcher of an app on this Hyprland, before it sets anything.
fn watcher(version: Version, talk: Option<(TalkKey, bool)>) -> (Arc<Hyprland>, UserWatch) {
    static HOW_MANY: AtomicUsize = AtomicUsize::new(0);
    let number = HOW_MANY.fetch_add(1, Ordering::SeqCst);
    let socket = std::env::temp_dir().join(format!("skydive-hypr-{}-{number}", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let hyprland = Arc::new(Hyprland {
        version,
        put: Mutex::new(Vec::new()),
        options: Mutex::new("compose:caps".into()),
        late: Mutex::new(None),
        pointer: Mutex::new(Point::new(100.0, 500.0)),
        socket: socket.clone(),
    });
    let serves = Arc::downgrade(&hyprland);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Some(hyprland) = serves.upgrade() else { return };
            let mut stream = stream.unwrap();
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]).to_string();
            let answer = hyprland.answer(&request).into_bytes();
            // For the app, one that is not text is as none in time, and nobody has to wait for it.
            let _ = stream.write_all(if hyprland.is_late(&request) { &[0xff] } else { &answer });
        }
    });
    // The guard of right Ctrl: something that ends when its input closes.
    let guard = std::process::Command::new("cat").stdin(std::process::Stdio::piped()).spawn().unwrap();
    let watch = UserWatch {
        shared: Arc::new(Shared::new(talk.map(|(key, _)| key.evdev()))),
        takeovers: Arc::new(AtomicU64::new(0)),
        source: Source::Hyprland,
        marker: Some(socket.with_extension("keyboard")),
        compositor: Compositor::Hyprland(socket),
        raw: channel().0,
        binds: Mutex::new(Binds::default()),
        dialect: Mutex::new(None),
        talk: Mutex::new(talk),
        installing: Mutex::new(()),
        plan: Mutex::new(TalkPlan::Seen),
        unheard: AtomicBool::new(false),
        takes_none: AtomicBool::new(false),
        tells: Mutex::new(None),
        unsure: AtomicBool::new(false),
        remapped_from: Mutex::new(None),
        guard: Mutex::new(Some(guard)),
    };
    (hyprland, watch)
}

const TALK: Option<(TalkKey, bool)> = Some((TalkKey::RightCtrl, false));

#[test]
fn right_ctrl_comes_and_goes_in_each_hyprland() {
    for version in [Version::Lua56, Version::Lua57] {
        let (hyprland, watch) = watcher(version, TALK);
        assert_eq!(watch.install_permanent(), Ok(()), "{version:?}");
        let set = hyprland.all();
        assert_eq!(set, [ESC_KEY, "Control_R", "CTRL + Control_R"], "{version:?}");
        assert!(!hyprland.press(RIGHT_CTRL).is_empty() && watch.lacks().is_none(), "{version:?}");
        for _ in 0..3 {
            watch.set_talk_key(None);
            assert_eq!(hyprland.all(), [ESC_KEY], "on hold it is a key like the others: {version:?}");
            watch.set_talk_key(TALK);
            assert_eq!(hyprland.all(), set, "{version:?}");
        }
        // The same keys again, as when a keyboard comes.
        assert_eq!(watch.install_permanent(), Ok(()));
        assert_eq!(hyprland.all(), set, "{version:?}");
        watch.set_talk_key(Some((TalkKey::F(13), false)));
        assert_eq!(hyprland.all(), [ESC_KEY, "code:191", "CTRL + code:191"], "{version:?}");
        assert!(hyprland.press(RIGHT_CTRL).is_empty() && !hyprland.press(F13).is_empty(), "{version:?}");
        watch.close();
        assert!(hyprland.all().is_empty(), "{version:?}: {:?}", hyprland.all());
    }
}

#[test]
fn what_an_app_that_did_not_close_left_goes() {
    for version in [Version::Lua56, Version::Lua57] {
        let (hyprland, watch) = watcher(version, Some((TalkKey::F(13), false)));
        for keys in ["Control_R", "CTRL + Control_R"] {
            hyprland.bind(keys, &shortcut_tag(crate::brand::TECH, "talk"));
        }
        hyprland.bind("Escape", &shortcut_tag(crate::brand::TECH, "esc"));
        assert_eq!(watch.install_permanent(), Ok(()));
        assert_eq!(hyprland.all(), [ESC_KEY, "code:191", "CTRL + code:191"], "{version:?}");
        assert_eq!(hyprland.press(ESC).len(), 1);
    }
}

/// Hyprland removes at once all that is written alike, whatever its submap: one that the user cannot leave would be a trap.
#[test]
fn what_the_user_has_in_a_submap_stays() {
    let theirs = ["right", "Escape", "mouse:272"];
    for version in [Version::Lua56, Version::Lua57] {
        for talk in [TALK, Some((TalkKey::RightCtrl, true)), Some((TalkKey::F(13), true))] {
            let (hyprland, watch) = watcher(version, talk);
            theirs.iter().for_each(|keys| hyprland.bind_in("resize", keys, "Mine"));
            let what = format!("{version:?} {talk:?}");
            let has_them = || hyprland.all().iter().filter(|keys| theirs.contains(&keys.as_str())).count() == theirs.len();
            assert_eq!(watch.install_permanent(), Ok(()), "{what}");
            assert_eq!((hyprland.press(ESC), watch.lacks()), (vec!["skydive-for-all:esc".to_string()], None), "{what}");
            watch.set_talk_key(None);
            assert!(has_them(), "on hold, {what}");
            watch.set_talk_key(talk);
            watch.install_clicks();
            assert!(hyprland.all().contains(&"mouse:273".to_string()), "{what}");
            watch.idle();
            assert!(has_them() && !hyprland.all().contains(&"mouse:273".to_string()), "{what}");
            watch.close();
            assert_eq!(hyprland.all(), theirs, "{what}");
        }
    }
}

/// Hyprland does what it is asked but says so too late, once, in whatever moment: a little later all is as it had to be.
#[test]
fn what_has_no_answer_is_tried_again() {
    let requests = ["j/binds", "binds", "j/getoption", "j/devices", "eval hl.bind", "eval hl.unbind", "eval hl.config", "[[BATCH]]"];
    let state = |hyprland: &Hyprland| {
        let mut all = hyprland.all();
        all.sort();
        (all, hyprland.options.lock().unwrap().clone())
    };
    for version in [Version::Lua56, Version::Lua57] {
        for talk in [TALK, Some((TalkKey::RightCtrl, true)), Some((TalkKey::F(13), true))] {
            let (hyprland, watch) = watcher(version, talk);
            assert_eq!(watch.install_permanent(), Ok(()));
            let listening = state(&hyprland);
            watch.set_talk_key(None);
            let on_hold = state(&hyprland);
            assert_eq!(on_hold, (vec![ESC_KEY.to_string()], "compose:caps".to_string()));
            for (request, before) in requests.iter().flat_map(|request| (0..4).map(move |before| (*request, before))) {
                let what = format!("{version:?} {talk:?} {request} {before}");
                let late = || *hyprland.late.lock().unwrap() = Some((request, before));
                late();
                watch.set_talk_key(talk);
                assert_eq!(watch.lacks(), None, "going on, {what}");
                watch.refresh_keyboards();
                watch.refresh_keyboards();
                assert_eq!((state(&hyprland), watch.lacks()), (listening.clone(), None), "going on, {what}");
                late();
                watch.set_talk_key(None);
                watch.refresh_keyboards();
                watch.refresh_keyboards();
                assert_eq!((state(&hyprland), watch.lacks()), (on_hold.clone(), None), "on hold, {what}");
                assert!(!watch.marker.as_ref().unwrap().exists(), "on hold, {what}");
                // And if it is closed without time to try again.
                let (hyprland, watch) = watcher(version, talk);
                assert_eq!(watch.install_permanent(), Ok(()));
                *hyprland.late.lock().unwrap() = Some((request, before));
                watch.set_talk_key(None);
                watch.close();
                assert_eq!(state(&hyprland), (vec![], "compose:caps".to_string()), "closed, {what}");
                assert!(!watch.marker.as_ref().unwrap().exists(), "closed, {what}");
            }
        }
    }
}

#[test]
fn a_shortcut_of_the_user_on_right_ctrl_is_told_and_stays() {
    for version in [Version::Lua56, Version::Lua57] {
        let (hyprland, watch) = watcher(version, TALK);
        hyprland.bind("Control_R", "Mine");
        let _ = watch.install_permanent();
        assert_eq!(hyprland.press(RIGHT_CTRL), ["Mine"], "{version:?}");
        assert!(watch.lacks().unwrap().contains("Choose another key"), "{version:?}");
        assert!(!watch.is_free(TalkKey::RightCtrl) && watch.is_free(TalkKey::F(13)), "{version:?}");
        watch.set_talk_key(Some((TalkKey::F(13), false)));
        assert_eq!((hyprland.press(RIGHT_CTRL), watch.lacks()), (vec!["Mine".to_string()], None), "{version:?}");
        watch.close();
        assert_eq!(hyprland.all(), ["Control_R"], "{version:?}");
    }
    // Until 0.56, the one that needs the other Ctrl too is not the talk key.
    let (hyprland, watch) = watcher(Version::Lua56, TALK);
    hyprland.bind("CTRL + Control_R", "Mine");
    assert_eq!((watch.install_permanent(), watch.lacks()), (Ok(()), None));
    assert_eq!(hyprland.press(RIGHT_CTRL).len(), 1);
}

/// Until 0.56, a key without a name in the layout sets off any shortcut by its code, which can be the talk key. The characters that are
/// not on the keyboard do not go on any of those, nor where the shortcuts of the user are.
#[test]
fn what_the_app_types_sets_off_no_shortcut() {
    let text = "ñúé¿¡Éíóáü ÊËÏÖ Aa1!";
    for version in [Version::Lua56, Version::Lua57] {
        let (hyprland, watch) = watcher(version, TALK);
        assert_eq!(watch.install_permanent(), Ok(()));
        let map = keymap_on(&watch.compositor);
        assert!(hyprland.typed(&map, text).is_empty(), "{version:?}");
        // With another talk key, chosen while the app runs.
        watch.set_talk_key(Some((TalkKey::F(13), true)));
        assert!(hyprland.typed(&map, text).is_empty(), "{version:?}");
        assert_eq!(hyprland.press(("", 97, 0)).is_empty(), version != Version::Lua56, "a key without a name does");
        // One of the user with AltGr, by its code.
        hyprland.bind("MOD5 + code:10", "Mine");
        assert_eq!(hyprland.typed(&map, "ñ"), ["Mine"], "{version:?}");
        assert!(hyprland.typed(&keymap_on(&watch.compositor), text).is_empty(), "{version:?}");
    }
}

/// LAN Mouse: a mouse that is in no device of this computer. The one that is here is told by its device, and only by it: twice, it
/// would stop a task with half the way.
#[test]
fn a_mouse_from_another_computer_is_heard_where_the_devices_are_read() {
    for is_here in [false, true] {
        let (hyprland, watch) = watcher(Version::Lua57, None);
        let shared = watch.shared.clone();
        shared.acting_until.store(f64::INFINITY.to_bits(), Ordering::SeqCst);
        // Where the devices have it, which is not a place of the screen.
        *shared.hand.lock().unwrap() = Point::new(7.0, 7.0);
        let device_at = if is_here { f64::INFINITY } else { f64::NEG_INFINITY };
        shared.device_moved_at.store(device_at.to_bits(), Ordering::SeqCst);
        let (tx, rx) = channel();
        let compositor = watch.compositor.clone();
        let looking = std::thread::spawn(move || cursor_loop(compositor, Source::Evdev, tx, shared));
        for _ in 0..12 {
            sleep_ms(CURSOR_POLL_MS);
            hyprland.pointer.lock().unwrap().x += 20.0;
        }
        sleep_ms(4.0 * CURSOR_POLL_MS);
        watch.shared.quit.store(true, Ordering::SeqCst);
        looking.join().unwrap();
        let told: Vec<Raw> = rx.iter().collect();
        let (mut watcher, now) = (Watch::new(None, KEY_ESC, false), now_ms());
        let reactions: Vec<Reaction> = told.iter().flat_map(|raw| watcher.take(*raw, now)).collect();
        if is_here {
            assert_eq!(told, []);
        } else {
            assert_eq!(told.first(), Some(&Raw::Move { at: Point::new(7.0, 7.0), own: false }));
            assert_eq!(told.last(), Some(&Raw::Move { at: *watch.shared.hand(), own: false }), "a device would go on from there");
            assert!(reactions.contains(&Reaction::Stop(Rejection::TakeoverMove)), "{told:?}");
        }
    }
}

#[test]
fn where_no_shortcut_can_be_set_the_app_says_so() {
    let (hyprland, watch) = watcher(Version::Other, TALK);
    assert!(watch.install_permanent().is_err());
    assert!(watch.lacks().unwrap().contains("No keyboard access"));
    // Also with nothing to hear, as on hold.
    watch.set_talk_key(None);
    assert!(watch.lacks().unwrap().contains("No keyboard access"));
    assert!(hyprland.all().is_empty());
    assert_eq!(hyprland.press(F13).len(), 0);
}
