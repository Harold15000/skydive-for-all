//! An iPhone, driven from this computer. For the core it is one more system, like the ones in `linux`, `mac` and `win`: it has a screen, a
//! window in front and a keyboard. On the phone there is only a hand (`phone/ios`), which takes pictures, tells what is on the screen
//! and makes the gestures it is asked for. `phone/PROTOCOL.md` is how it is spoken to.

mod apps;
#[cfg(test)]
mod bench;
mod capture;
mod desktop;
#[cfg(test)]
#[path = "../../tests/phone/fake.rs"]
pub mod fake;
mod guard;
mod hands;
mod input;
mod jpeg;
mod known;
pub mod link;
mod links;
mod pays;
pub mod prompt;
mod row;
mod scroll;
mod select;
#[cfg(all(unix, not(target_os = "ios")))]
mod serve;
pub mod session;
#[cfg(unix)]
mod usb;
pub use guard::off_limits_changed;
#[cfg(all(unix, not(target_os = "ios")))]
pub use session::windows;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::json;

use crate::config::data_dir;
use crate::core::clock::now_ms;
use crate::core::brain::BrainOptions;
use crate::core::captures::Captures;
use crate::core::event::{Event, EventKind};
use crate::core::log::Log;
use crate::core::os::{self, Os};
use crate::core::rejection::Rejection;
use crate::locale::ui;
use desktop::PhoneDesktop;
use hands::Hands;
use input::PhoneInput;
use link::{Address, Hello, Link, Order, Trouble};

/// How long the brain waits after an order before it takes the next image, and it gives it six tenths of a second more. The capture ends the
/// wait as soon as the screen is still: a change of page takes a phone eight tenths, and longer if the app is busy with it. It is less than
/// what the brain waits before its last look, which would be cut as well.
pub const SETTLE_MS: f64 = 640.0;
/// More than it takes the app that this runs in to go away from the front, by either of the two ways.
const AWAY_MS: f64 = 8_000.0;

/// What the phone keeps, in the folder of the app: what is learned on a phone is of no use on a computer.
const FOLDER: &str = "phone";
/// Where the hand is, as `phone/ios/start` leaves it written.
const LINK_FILE: &str = "link.json";

const USAGE: &str = "{bin} phone [--background] [--link FILE]
                                  the app with an iPhone in the place of this computer: phone/ios/start has to be run before
{bin} phone serve [--link FILE]    the same without a capsule or a voice, for a server: the tasks come from ctl";

/// What the brain uses in the place of the screen, the windows, the mouse and the keyboard of this computer.
pub struct Phone {
    pub frames: Arc<Captures>,
    pub desktop: Arc<PhoneDesktop>,
    pub sink: Arc<PhoneInput>,
}

/// The phone that this app drives, if it does.
static CHOSEN: OnceLock<Address> = OnceLock::new();

/// The app of the phone that this runs in, if it runs in one and not in a computer.
struct Own {
    id: String,
    name: String,
}

static OWN: OnceLock<Own> = OnceLock::new();

/// This process is an app of the phone that it drives, with this identifier and this name. For good, and before anything else.
pub fn runs_in(id: &str, name: &str) {
    os::drive_a_phone();
    let _ = OWN.set(Own { id: id.into(), name: name.into() });
}

/// Whether this runs in the phone itself. The person has to go there to talk or to write, and what they were doing is behind it.
pub fn is_here() -> bool {
    OWN.get().is_some()
}

/// Whether this identifier is the one of the app that this runs in.
fn is_own(id: &str) -> bool {
    OWN.get().is_some_and(|own| own.id.eq_ignore_ascii_case(id))
}

/// Finds the hand of this address and puts it to work.
fn connect(address: Address, log: &Log) -> Result<Phone, String> {
    let link = Link::new(address);
    note(&greet(&link).map_err(|trouble| trouble.for_user())?, log);
    Ok(put_to_work(link, log))
}

/// Whether the hand is there.
pub fn greet(link: &Link) -> Result<Hello, Trouble> {
    let hello = link.hello()?;
    // From here on, the size of its screen is known.
    link.state()?;
    Ok(hello)
}

pub fn note(hello: &Hello, log: &Log) {
    log.write("phone", json!({"system": hello.system, "model": hello.model, "simulator": hello.is_simulator}));
}

/// What the brain uses, with nothing asked of the hand yet: it may not be there.
pub fn put_to_work(link: Arc<Link>, log: &Log) -> Phone {
    let hands = Hands::start(link.clone(), log.clone());
    let frames = capture::frames(link.clone(), hands.clone());
    let desktop = Arc::new(PhoneDesktop::new(link, hands.clone(), frames.clone()));
    let sink = Arc::new(PhoneInput::new(hands, desktop.clone(), log.clone()));
    Phone { frames, desktop, sink }
}

/// Takes the app that this runs in away from the front, for the one that the person was in before.
#[derive(Clone)]
pub struct Leaves(Arc<Hands>);

impl Leaves {
    /// Comes back when the phone has done it. False if it has not: it could not, or that was forgotten before it began.
    pub fn leave(&self) -> bool {
        let from = now_ms();
        self.0.put(Order::Away);
        self.0.rest(false, AWAY_MS);
        self.0.last().is_some_and(|last| last.at >= from && last.opens.is_some())
    }
}

impl Phone {
    pub fn leaves(&self) -> Leaves {
        Leaves(self.sink.hands.clone())
    }
}

/// The phone that has to be used in the place of this computer, if there is one.
pub fn chosen(log: &Log) -> Result<Option<Phone>, String> {
    CHOSEN.get().map(|address| connect(address.clone(), log)).transpose()
}

/// The app was open already. For who opens it again that is enough, but not for who wants it with a phone.
pub fn is_late() -> Result<(), String> {
    let told = concat!(app_name!(), " is already running. Quit it, and start it with the phone again.");
    if os::is_phone() { Err(told.into()) } else { Ok(()) }
}

/// Where the lessons, the recipes and what was asked before are kept, for the system that is driven.
pub fn folder(data: &Path) -> Result<PathBuf, String> {
    if !os::is_phone() {
        return Ok(data.to_path_buf());
    }
    let folder = data.join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(folder)
}

/// Where what was asked is kept, with the computer and with a phone: whoever makes the app forget it, or keep nothing, means both.
pub fn asked(data: &Path) -> [PathBuf; 2] {
    [data.to_path_buf(), data.join(FOLDER)].map(|folder| folder.join(crate::live::ASKED))
}

/// What the core takes the system that is driven for: a phone, for a Mac, whose shortcuts and names of apps it has.
pub fn system(own: Os) -> Os {
    if os::is_phone() { Os::Mac } else { own }
}

/// What the brain does in another way with a phone.
pub fn adapt(options: &mut BrainOptions) {
    options.os = system(options.os);
    options.settle = SETTLE_MS;
    // The settings say which monitors of the computer it may see, and the phone is none of them.
    options.rules = Arc::new(Default::default);
}

/// The same, for the person: a task that ends because of the phone says what happens to it. The core only knows that there is no image, or
/// speaks of a computer.
pub fn explained(event: Event, frames: &Captures) -> Event {
    if os::is_phone() { of_the_phone(event, || frames.last_error()) } else { event }
}

fn of_the_phone(event: Event, trouble: impl FnOnce() -> Option<String>) -> Event {
    let why = match event.reason.filter(|_| matches!(event.kind, EventKind::Failed | EventKind::Stopped)) {
        Some(Rejection::SessionLocked) => Some(link::LOCKED.to_string()),
        Some(Rejection::StreamStalled) => trouble(),
        _ => None,
    };
    let Some(why) = why else { return event };
    Event { reason: None, note: Some(sentence(&ui().diagnostic(&why))), ..event }
}

/// What is said inside of another sentence, on its own.
pub fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| format!("{}{}.", first.to_uppercase(), letters.as_str()))
}

/// The recipes that come with the app for a phone. `SKYDIVE_CATALOG`: others in their place, to try them.
pub fn recipes() -> String {
    let others = std::env::var_os("SKYDIVE_CATALOG").and_then(|path| std::fs::read_to_string(path).ok());
    others.unwrap_or_else(|| include_str!("catalog.json").to_string())
}

pub fn usage() -> String {
    crate::brand::fill(USAGE)
}

/// What comes after `phone`.
#[derive(Debug, PartialEq)]
struct Asked {
    serves: bool,
    is_quiet: bool,
    link: Option<PathBuf>,
}

fn parse(args: &[String]) -> Option<Asked> {
    let mut asked = Asked { serves: false, is_quiet: false, link: None };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "serve" => asked.serves = true,
            crate::BACKGROUND => asked.is_quiet = true,
            "--link" => asked.link = Some(args.next()?.into()),
            _ => return None,
        }
    }
    Some(asked)
}

/// `phone …`. `open` starts the usual app, with the window of the settings or without it.
pub fn main(args: &[String], open: impl FnOnce(bool)) -> i32 {
    let Some(asked) = parse(args) else {
        eprintln!("{}", usage());
        return 2;
    };
    // The app of Windows still takes only its own screen.
    if cfg!(windows) {
        eprintln!("{}: an iPhone can be driven from macOS or Linux, not from Windows yet", crate::brand::TECH);
        return 1;
    }
    let address = asked.link.map_or_else(|| Ok(data_dir()?.join(FOLDER).join(LINK_FILE)), Ok).and_then(|file| Address::load(&file));
    let address = match address {
        Ok(address) => address,
        Err(e) => {
            eprintln!("{}: {e}", crate::brand::TECH);
            return 1;
        }
    };
    os::drive_a_phone();
    #[cfg(all(unix, not(target_os = "ios")))]
    if asked.serves {
        return match serve::main(address) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{}: {e}", crate::brand::TECH);
                1
            }
        };
    }
    let _ = CHOSEN.set(address);
    open(!asked.is_quiet);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str) -> Option<Asked> {
        parse(&line.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn a_task_that_ends_because_of_the_phone_says_what_happens_to_it() {
        let told = |kind: EventKind, reason: Rejection| {
            let event = of_the_phone(Event::new(kind, 1).reason(reason), || Some(link::Trouble::Gone("it takes too long".into()).for_user()));
            (event.reason, event.note)
        };
        assert_eq!(told(EventKind::Stopped, Rejection::SessionLocked), (None, Some("The iPhone is locked, or its notices are open.".into())));
        let gone = "The iPhone does not answer: it takes too long.";
        assert_eq!(told(EventKind::Failed, Rejection::StreamStalled), (None, Some(gone.into())));
        // What does not end it, and what is of anything else, stays as it is.
        for (kind, reason) in [(EventKind::Rejected, Rejection::StreamStalled), (EventKind::Failed, Rejection::Stuck)] {
            assert_eq!(told(kind, reason), (Some(reason), None));
        }
        let unknown = of_the_phone(Event::new(EventKind::Failed, 1).reason(Rejection::StreamStalled), || None);
        assert_eq!((unknown.reason, unknown.note), (Some(Rejection::StreamStalled), None));
    }

    #[test]
    fn what_comes_after_phone() {
        assert_eq!(asked(""), Some(Asked { serves: false, is_quiet: false, link: None }));
        assert_eq!(asked("--background"), Some(Asked { serves: false, is_quiet: true, link: None }));
        assert_eq!(asked("serve --link a.json"), Some(Asked { serves: true, is_quiet: false, link: Some("a.json".into()) }));
        assert_eq!(asked("--link"), None);
        assert_eq!(asked("sreve"), None, "a word that is not known is told, and not taken as the usual app");
    }
}
