//! The shortcuts that the app sets in Hyprland, against a stand-in that takes them as each version does.

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

use serde_json::json;

use super::*;
use crate::linux::input::keymap_in;
use crate::linux::keymap::{FALLBACK_FREE, Keymap};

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
}

struct Hyprland {
    version: Version,
    put: Mutex<Vec<Put>>,
    socket: PathBuf,
}

impl Drop for Hyprland {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Hyprland {
    fn bind(&self, keys: &str, description: &str) {
        let (mut modmask, mut name, mut code) = (0, String::new(), 0);
        for part in keys.split('+').map(str::trim) {
            match (part, part.strip_prefix("code:")) {
                ("CTRL", _) => modmask |= 4,
                (_, Some(number)) => code = number.parse().unwrap(),
                _ => name = part.to_string(),
            }
        }
        if name == RIGHT_CTRL.0 && self.version != Version::Lua56 {
            modmask |= RIGHT_CTRL.2;
        }
        self.put.lock().unwrap().push(Put { keys: keys.into(), modmask, name, code, description: description.into() });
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
                let plain = |keys: &str| keys.replace(' ', "").to_lowercase();
                self.put.lock().unwrap().retain(|p| plain(&p.keys) != plain(texts[0]));
            } else {
                panic!("{code}");
            }
            return "ok".into();
        }
        match request {
            "j/binds" => Value::Array(self.put.lock().unwrap().iter().map(|p| self.listed(p)).collect()).to_string(),
            "binds" => self.put.lock().unwrap().iter().map(|p| self.shown(p)).collect(),
            _ if request.starts_with("keyword ") && self.version == Version::Lua56 => {
                "keyword can't work with non-legacy parsers. Use eval.".into()
            }
            _ => "unknown request".into(),
        }
    }

    fn listed(&self, p: &Put) -> Value {
        // Until 0.56, one by its code tells neither.
        let code = if self.version == Version::Lua56 { 0 } else { p.code };
        json!({"mouse": false, "modmask": p.modmask, "submap": "", "key": p.name, "keycode": code, "catch_all": false,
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
        let is_key = |p: &Put| if p.code > 0 { p.code == code || is_old && name.is_empty() } else { p.name == name };
        self.put.lock().unwrap().iter().filter(|p| p.modmask == mask && is_key(p)).map(|p| p.description.clone()).collect()
    }

    /// What goes off when the app types this with this map. In the one of Hyprland, those keys have no name.
    fn typed(&self, map: &Keymap, text: &str) -> Vec<String> {
        let stroke = |c: char| map.stroke(c).unwrap_or_else(|| panic!("no key for {c}"));
        text.chars().map(stroke).flat_map(|s| self.press_with(s.shift as i64, ("", s.code as i64 + 8, 0))).collect()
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
    let hyprland = Arc::new(Hyprland { version, put: Mutex::new(Vec::new()), socket: socket.clone() });
    let serves = Arc::downgrade(&hyprland);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Some(hyprland) = serves.upgrade() else { return };
            let mut stream = stream.unwrap();
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).unwrap();
            let _ = stream.write_all(hyprland.answer(&String::from_utf8_lossy(&request[..read])).as_bytes());
        }
    });
    let watch = UserWatch {
        shared: Arc::new(Shared::new(talk.map(|(key, _)| key.evdev()))),
        takeovers: Arc::new(AtomicU64::new(0)),
        source: Source::Hyprland,
        compositor: Compositor::Hyprland(socket),
        raw: channel().0,
        binds: Mutex::new(Binds::default()),
        dialect: Mutex::new(None),
        talk: Mutex::new(talk),
        installing: Mutex::new(()),
        installed: AtomicU64::new(0),
        plan: Mutex::new(TalkPlan::Seen),
        unheard: AtomicBool::new(false),
        takes_none: AtomicBool::new(false),
        tells: Mutex::new(None),
        remapped_from: Mutex::new(None),
        guard: Mutex::new(None),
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
        assert_eq!(set, ["Escape", "Control_R", "CTRL + Control_R"], "{version:?}");
        assert!(!hyprland.press(RIGHT_CTRL).is_empty() && watch.lacks().is_none(), "{version:?}");
        for _ in 0..3 {
            watch.set_talk_key(None);
            assert_eq!(hyprland.all(), ["Escape"], "on hold it is a key like the others: {version:?}");
            watch.set_talk_key(TALK);
            assert_eq!(hyprland.all(), set, "{version:?}");
        }
        // The same keys again, as when a keyboard comes.
        assert_eq!(watch.install_permanent(), Ok(()));
        assert_eq!(hyprland.all(), set, "{version:?}");
        watch.set_talk_key(Some((TalkKey::F(13), false)));
        assert_eq!(hyprland.all(), ["Escape", "code:191", "CTRL + code:191"], "{version:?}");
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
        assert_eq!(hyprland.all(), ["Escape", "code:191", "CTRL + code:191"], "{version:?}");
        assert_eq!(hyprland.press(ESC).len(), 1);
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

/// The characters that are not on the keyboard go on keys without a name, which until 0.56 set off any shortcut by its code.
#[test]
fn what_the_app_types_is_not_heard_as_the_talk_key() {
    // Codes of evdev without a symbol, and the one of F13, which some keyboards leave without it too.
    let free = [&FALLBACK_FREE[..], &[183]].concat();
    let text = "ñúé¿¡Éíóáü";
    for version in [Version::Lua56, Version::Lua57] {
        let (hyprland, watch) = watcher(version, TALK);
        assert_eq!(watch.install_permanent(), Ok(()));
        let (first, made_with) = (keymap_in(&free, &watch.compositor), watch.shortcuts());
        assert!(hyprland.typed(&first, text).is_empty(), "{version:?}");
        watch.set_talk_key(Some((TalkKey::F(13), true)));
        if version == Version::Lua56 {
            assert!(!hyprland.typed(&first, text).is_empty(), "with the map of before it is");
        }
        assert_ne!(watch.shortcuts(), made_with);
        assert!(hyprland.typed(&keymap_in(&free, &watch.compositor), text).is_empty(), "{version:?}");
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
