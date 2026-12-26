//! `phone/ios/start`, which puts the hand in an iPhone and ends it: what it says and what it leaves behind. The tools of Apple are made up, and so is
//! the phone at the other end of the cable. No Mac is needed.

use std::fs;
use std::io::{Read, Write, copy};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::fake::Fake;
use crate::session::Folder;

const IPHONE: &str = "00008150-0123456789ABCDEF";
const NAME: &str = "The old iPhone";
const BANK: &str = "com.example.caudal";
/// What there is once Xcode has built the hand.
const BUILT: &str = "mkdir -p \"$build/Build/Products\"; touch \"$build/Build/Products/Hand_iphoneos.xctestrun\"";

/// A Mac with Xcode, and with a copy of `phone` in its folder.
struct Mac {
    folder: Folder,
    hand: Arc<Fake>,
    /// Whether the iPhone is on its cable.
    is_plugged: Arc<AtomicBool>,
}

impl Mac {
    fn new() -> Mac {
        let mac = Mac { folder: Folder::new(), hand: Fake::start(), is_plugged: Arc::new(AtomicBool::new(true)) };
        for folder in ["tools", "phone/ios"] {
            fs::create_dir_all(mac.path(folder)).expect("the folder of the tests can be written");
        }
        let ours = |file: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("phone").join(file);
        for file in ["check.py", "ios/found.py"] {
            fs::copy(ours(file), mac.path("phone").join(file)).expect("the folder of the tests can be written");
        }
        program(&mac.path("phone/ios/start"), &fs::read_to_string(ours("ios/start")).expect("it is in the repository"));
        let device = json!({"udid": IPHONE, "name": NAME, "deviceType": "iPhone", "transportType": "wired"});
        let apps = json!({"result": {"apps": [{"bundleIdentifier": BANK, "name": "Caudal"}]}});
        mac.tool("uname", "echo Darwin");
        mac.tool("openssl", &format!("echo {}", mac.hand.token()));
        mac.tool("taskpolicy", "shift 2; exec \"$@\"");
        mac.builds(BUILT);
        mac.tool(
            "xcrun",
            &format!(
                "case \"$*\" in
                  'python3 '*) exec \"$@\" ;;
                  '-f python3') command -v python3; exit ;;
                  *' info apps '*) said='{apps}' ;;
                  *) said='{}' ;;
                esac
                # What it says to a person, besides.
                [[ \"$*\" == *--quiet* ]] || echo \"$said\"
                while [ \"$1\" != --json-output ]; do shift; done
                echo \"$said\" >\"$2\"",
                json!({"result": {"devices": [device]}})
            ),
        );
        let (cable, is_plugged) = (UnixListener::bind(mac.path("usb")).expect("its folder is not too deep"), mac.is_plugged.clone());
        std::thread::spawn(move || {
            for line in cable.incoming().flatten() {
                let is_plugged = is_plugged.load(Ordering::SeqCst);
                std::thread::spawn(move || usbmuxd(line, is_plugged));
            }
        });
        mac
    }

    fn path(&self, inside: &str) -> PathBuf {
        self.folder.path().join(inside)
    }

    fn tool(&self, name: &str, does: &str) {
        program(&self.path("tools").join(name), &format!("#!/bin/bash\n{does}\n"));
    }

    /// Xcode does this to build the hand. Once it has started it, it stays there for as long as there is a test.
    fn builds(&self, does: &str) {
        let hand = "echo 'The hand listens on its port'; while [ -e \"$0\" ]; do sleep 0.1; done";
        let build = self.path("phone/ios/build");
        self.tool("xcodebuild", &format!("build='{}'\ncase \"$1 $*\" in\ntest-*) {hand} ;;\n*build-for-testing) {does} ;;\nesac", build.display()));
    }

    /// Whether it says that it went well, and all that it says.
    fn start(&self, words: &[&str]) -> (bool, String) {
        let mut start = Command::new(self.path("phone/ios/start"));
        let tools = format!("{}:{}", self.path("tools").display(), std::env::var("PATH").expect("there is one"));
        start.args(words).env_clear().env("PATH", tools).env("HOME", self.path("home")).env("XDG_DATA_HOME", self.path("data"));
        start.env("USBMUXD_SOCKET_ADDRESS", format!("UNIX:{}", self.path("usb").display())).env("DEVELOPMENT_TEAM", "TEAM123456");
        let said = start.env("SKYDIVE_PORT", self.hand.port().to_string()).output().expect("there is a bash");
        (said.status.success(), [said.stdout, said.stderr].map(|words| String::from_utf8_lossy(&words).into_owned()).concat())
    }

    fn link(&self) -> PathBuf {
        self.path("data/skydive-for-all/phone/link.json")
    }

    /// The files that tell, in the folder where it is built, how the iPhone is called or which apps it has.
    fn tell_of_the_person(&self) -> Vec<PathBuf> {
        let (mut folders, mut found) = (vec![self.path("phone/ios/build")], Vec::new());
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(folder).expect("it has been made").flatten().map(|file| file.path()) {
                if file.is_dir() {
                    folders.push(file);
                } else if fs::read_to_string(&file).is_ok_and(|text| text.contains(NAME) || text.contains(BANK)) {
                    found.push(file);
                }
            }
        }
        found
    }
}

/// Puts a program there. It is another one who writes it: what another test starts meanwhile is born with all that is open here, and what is open to
/// be written cannot be run.
fn program(file: &Path, text: &str) {
    let written = Command::new("bash").args(["-c", "printf %s \"$1\" >\"$0\" && chmod 755 \"$0\""]).arg(file).arg(text).status();
    assert!(written.expect("there is a bash").success(), "the folder of the tests can be written");
}

/// The program of macOS that speaks with what is on a cable. It takes one question in each connection, and to open a port turns it into that port.
fn usbmuxd(mut line: UnixStream, is_plugged: bool) {
    let mut head = [0; 16];
    line.read_exact(&mut head).expect("it is asked something");
    let mut asked = vec![0; u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize - head.len()];
    line.read_exact(&mut asked).expect("it is asked something");
    let asked = String::from_utf8(asked).expect("it is a property list");
    let mut say = |what: &str| {
        let what = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>{what}</dict></plist>");
        let numbers = [head.len() as u32 + what.len() as u32, 1, 8, 1].map(u32::to_le_bytes).concat();
        line.write_all(&[numbers, what.into_bytes()].concat()).expect("they wait for it");
    };
    let Some(port) = asked.split("<key>PortNumber</key>").nth(1) else {
        let its = format!("<key>SerialNumber</key><string>{IPHONE}</string><key>ConnectionType</key><string>USB</string>");
        let one = format!("<dict><key>DeviceID</key><integer>1</integer><key>Properties</key><dict>{its}</dict></dict>");
        return say(&format!("<key>DeviceList</key><array>{}</array>", if is_plugged { &one } else { "" }));
    };
    // With its highest byte first.
    let port = u16::from_be(port.split(['<', '>']).nth(2).and_then(|port| port.parse().ok()).expect("it is a number"));
    let Ok(mut hand) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else { return say("<key>Number</key><integer>3</integer>") };
    say("<key>Number</key><integer>0</integer>");
    let (mut from, mut to) = (line.try_clone().expect("it is open"), hand.try_clone().expect("it is open"));
    std::thread::spawn(move || copy(&mut from, &mut to).and_then(|_| to.shutdown(Shutdown::Write)));
    let _ = copy(&mut hand, &mut line);
}

/// It was started from another copy of this, or from this one before its `build` was deleted: the link is all that is known of it.
#[test]
fn a_hand_that_cannot_be_reached_is_not_said_to_be_stopped() {
    let mac = Mac::new();
    let nobody = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|free| free.local_addr()).expect("there is a free port").port();
    let link = |port: u16| json!({"place": "cable", "port": port, "device": IPHONE, "token": "0".repeat(64)}).to_string().replace("\":", "\": ");
    fs::create_dir_all(mac.link().parent().unwrap()).unwrap();
    fs::create_dir_all(mac.path("phone/ios/build")).unwrap();
    // What kept another iPhone going says nothing of this one, and neither does what kept this one and ended long ago.
    for other in ["00008150-00000000000000AA", IPHONE] {
        fs::write(mac.path(&format!("phone/ios/build/keeper-{other}.pid")), "1\n").unwrap();
    }
    // The cable is out, or it is another hand that answers there. Or it is asked about an iPhone of which nothing is known.
    for (is_plugged, port, which) in [(false, nobody, ""), (true, mac.hand.port(), IPHONE), (true, nobody, "00008150-FF")] {
        mac.is_plugged.store(is_plugged, Ordering::SeqCst);
        fs::write(mac.link(), link(port)).unwrap();
        let (is_done, said) = mac.start(&["stop", which]);
        assert!(!is_done && said.contains("two volume buttons") && !said.contains("is stopped") && mac.link().exists(), "{which}: {said}");
    }
    // It is the iPhone who says that there is none.
    let (is_done, said) = mac.start(&["stop"]);
    assert!(is_done && said.contains("The hand is stopped.") && !mac.link().exists(), "{said}");
}

#[test]
fn a_hand_that_was_started_from_here_ends_without_the_cable_too() {
    let mac = Mac::new();
    let (is_done, said) = mac.start(&[]);
    assert!(is_done && said.contains(&format!("The hand is ready in {NAME}.")), "{said}");
    let link: Value = serde_json::from_str(&fs::read_to_string(mac.link()).unwrap()).unwrap();
    assert_eq!(link["apps"], json!([{"id": BANK, "name": "Caudal"}]));
    mac.is_plugged.store(false, Ordering::SeqCst);
    let (is_done, said) = mac.start(&["stop"]);
    assert!(is_done && said.contains("The hand is stopped.") && !mac.link().exists(), "{said}");
}

/// It was cut as it launched the one that goes on without Xcode. Where how to reach it goes, there is only what devicectl said of it.
#[test]
fn what_devicectl_left_half_way_does_not_keep_it_from_being_stopped() {
    let mac = Mac::new();
    let left = mac.path(&format!("phone/ios/build/alone-{IPHONE}.json"));
    fs::create_dir_all(left.parent().unwrap()).unwrap();
    // Nobody knows its token: it can go on, and it is not said to be stopped. The next time it is the same.
    fs::write(&left, r#"{"result":{"process":{"processIdentifier":77}}}"#).unwrap();
    for _ in 0..2 {
        let (is_done, said) = mac.start(&["stop"]);
        assert!(!is_done && said.contains("nothing is known here of such a hand") && !said.contains("is stopped"), "{said}");
    }
    // The next one takes its place, and that one ends without the cable too.
    fs::write(&left, r#"{"result":{"process":{"processIdentifier":77}}}"#).unwrap();
    let (is_done, said) = mac.start(&[]);
    assert!(is_done && !left.exists(), "{said}");
    mac.is_plugged.store(false, Ordering::SeqCst);
    let (is_done, said) = mac.start(&["stop"]);
    assert!(is_done && said.contains("The hand is stopped.") && !mac.link().exists(), "{said}");
}

#[test]
fn what_xcode_tells_of_the_iphone_does_not_stay_where_the_hand_is_built() {
    let mac = Mac::new();
    // It is ready, it cannot be built, and it is ended meanwhile. Not as a window that closes does: whoever runs the tests may have had that ignored.
    for how in [BUILT, "exit 65", "kill -TERM $PPID"] {
        mac.builds(how);
        let (is_done, said) = mac.start(&[]);
        assert!(is_done == (how == BUILT) && said.contains(&format!("Building it for {NAME}")), "{how}: {said}");
        assert_eq!(mac.tell_of_the_person(), Vec::<PathBuf>::new(), "{how}");
    }
}
