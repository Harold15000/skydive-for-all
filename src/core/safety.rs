//! What is in the target and what is blocked. Port of `Safety.swift` and `SafetyPolicy.swift` from OVC (MIT, commit
//! f343f64), with the Windows and Linux app and shortcut lists.

use super::commands::{parse_chord, Command, KeyChord, Modifier};
use super::geometry::{Point, Rect};
use super::motion::{Moving, patch};
use super::os::Os;
use super::screen::{Frame, MAX_CHANGED_FRACTION};

pub type Pid = u32;

/// An accessibility element (UI Automation on Windows, AT-SPI on Linux). Compared only within the process and never
/// logged. `key` is the identity provided by the system (on Windows, the RuntimeId).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ElementRef {
    pub pid: Pid,
    pub role: String,
    pub key: String,
}

/// What takes text, as Windows, Linux and macOS call it.
const FIELD_ROLES: [&str; 11] = [
    "Edit", "ComboBox", "text", "entry", "combo box", "terminal", "password text", "AXTextField", "AXTextArea", "AXComboBox", "AXSearchField",
];
/// A document takes text too, but a web page is another one, and has everything that can be clicked in it.
const DOCUMENT_ROLES: [&str; 2] = ["Document", "document text"];
/// What lists, trees and tables are made of, as Windows and macOS call it. For them, the name of a file in a list is a field.
const ITEM_ROLES: [&str; 6] = ["ListItem", "TreeItem", "DataItem", "AXRow", "AXCell", "AXList"];

/// What does something with one click, as Windows and macOS call it. What a list has in it is not here: programs give it any name.
const BUTTON_ROLES: [&str; 13] = [
    "Button", "SplitButton", "MenuItem", "Hyperlink", "CheckBox", "RadioButton", "AXButton", "AXMenuButton", "AXPopUpButton",
    "AXMenuItem", "AXLink", "AXCheckBox", "AXRadioButton",
];

/// What is at a point is called like the button that it is in, whatever is written or drawn in it: a browser says at first that
/// there is a button, and then what it has in it. Without one, it is called like the first thing with a name, from the inside out.
#[derive(Default)]
pub struct Label {
    name: String,
    is_of_a_button: bool,
}

impl Label {
    /// The next thing, from the inside out. Its name is only asked for if it counts.
    pub fn add(&mut self, role: &str, name: impl FnOnce() -> String) {
        let is_button = BUTTON_ROLES.contains(&role);
        if self.is_of_a_button || !is_button && !self.name.is_empty() {
            return;
        }
        let name = name();
        if !name.is_empty() {
            self.name = name;
        }
        // A button without a name is called like what is in it.
        self.is_of_a_button = is_button && !self.name.is_empty();
    }

    pub fn into_name(self) -> String {
        self.name
    }
}

/// What the accessibility of the site where a command would act says. `element == None`: could not be determined, and
/// the command runs anyway (the log records it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub label: String,
    pub is_password: Option<bool>,
    pub pid: Option<Pid>,
    pub element: Option<ElementRef>,
    /// The element and some ancestors, to relate a click with the focus that produced it.
    pub lineage: Vec<ElementRef>,
    /// It is of a browser, which answers before its page does: this can be what is under a dialog.
    pub is_of_a_browser: bool,
}

impl Target {
    pub fn with(element: ElementRef, lineage: Vec<ElementRef>, is_password: bool, label: String) -> Target {
        let lineage = if lineage.is_empty() { vec![element.clone()] } else { lineage };
        let (is_password, pid) = (Some(is_password), Some(element.pid));
        Target { label, is_password, pid, element: Some(element), lineage, is_of_a_browser: false }
    }

    pub fn is_known(&self) -> bool {
        self.element.is_some()
    }

    /// It is in something that takes text, or in a page that may.
    pub fn is_text_input(&self) -> bool {
        let takes = |e: &ElementRef| FIELD_ROLES.contains(&e.role.as_str()) || DOCUMENT_ROLES.contains(&e.role.as_str());
        self.lineage.iter().any(takes)
    }

    /// It is a field, or in one. Being in a page is not enough. The name of a file in a list is one too.
    pub fn is_field(&self) -> bool {
        let is_document = self.element.as_ref().is_some_and(|e| DOCUMENT_ROLES.contains(&e.role.as_str()));
        is_document || self.outer(&FIELD_ROLES).is_some()
    }

    /// It is a field itself, and not something in one, as the button of a search box, nor the name of a file in a list.
    pub fn is_itself_a_field(&self) -> bool {
        self.element.as_ref().is_some_and(|e| FIELD_ROLES.contains(&e.role.as_str())) && !self.is_item()
    }

    /// A double click on it opens something, unless it is on a text: there, it selects a word.
    pub fn opens(&self) -> bool {
        self.is_item() || !self.is_text_input()
    }

    /// It is in a list, a tree or a table, and that one is not inside an editor.
    fn is_item(&self) -> bool {
        self.outer(&ITEM_ROLES).is_some_and(|item| self.outer(&FIELD_ROLES).is_none_or(|field| field < item))
    }

    /// How far out the last one with one of these roles is.
    fn outer(&self, roles: &[&str]) -> Option<usize> {
        self.lineage.iter().rposition(|e| roles.contains(&e.role.as_str()))
    }

    /// One is the other or one of its close ancestors.
    pub fn is_related(&self, other: &Target) -> bool {
        match (&self.element, &other.element) {
            (Some(mine), Some(theirs)) => mine == theirs || other.lineage.contains(mine) || self.lineage.contains(theirs),
            _ => false,
        }
    }
}

/// The layer of the menus of macOS (`NSPopUpMenuWindowLevel`). The other systems have none there.
pub const MENU_LAYER: i32 = 101;

/// A window on screen, front to back. `layer` 0 are the normal ones; menus, panels, notifications, and layers above.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowStamp {
    pub id: u64,
    pub pid: Pid,
    pub bounds: Rect,
    pub is_own: bool,
    pub layer: i32,
}

/// The topmost normal window (layer 0) under the point, or an own one if it is in front.
pub fn window_top(p: Point, windows: &[WindowStamp]) -> Option<&WindowStamp> {
    windows.iter().find(|w| w.bounds.contains(p) && (w.layer == 0 || w.is_own))
}

/// The frontmost thing under the point, from any layer.
pub fn window_front(p: Point, windows: &[WindowStamp]) -> Option<&WindowStamp> {
    windows.iter().find(|w| w.bounds.contains(p))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub front: Option<WindowStamp>,
    pub top: Option<WindowStamp>,
}

pub fn hit(p: Point, windows: &[WindowStamp]) -> Hit {
    Hit { front: window_front(p, windows).cloned(), top: window_top(p, windows).cloned() }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Clear(f64),
    Stale(f64),
    /// Only what moves on its own changed (a video): pixels do not decide; the window and the element do.
    Moving(f64),
    WindowChanged,
    OwnWindow,
}

/// The stillness of a patch only decides if it is at least this part of it.
const MIN_STILL_SHARE: f64 = 0.25;

/// Quick check before the click against the newest frame already in memory. Never waits. `moving`: what was moving on
/// its own when the model looked. `hidden`: the places of the image that are not of the page.
pub fn quick_check(
    seen: &Frame,
    latest: &Frame,
    pixel: Point,
    window_then: Option<&WindowStamp>,
    window_now: Option<&WindowStamp>,
    moving: &Moving,
    hidden: &[Rect],
) -> Verdict {
    if window_now.is_some_and(|w| w.is_own) {
        return Verdict::OwnWindow;
    }
    if window_then != window_now {
        return Verdict::WindowChanged;
    }
    if latest.geometry != seen.geometry {
        return Verdict::WindowChanged;
    }
    match patch(seen, latest, pixel, moving, hidden) {
        None => Verdict::Clear(0.0),
        Some(p) if p.all <= MAX_CHANGED_FRACTION => Verdict::Clear(p.all),
        Some(p) if p.still_share >= MIN_STILL_SHARE && p.still > MAX_CHANGED_FRACTION => Verdict::Stale(p.all),
        Some(p) => Verdict::Moving(p.all),
    }
}

fn is_function_key(key: &str) -> bool {
    key.len() > 1 && key.starts_with('f') && key[1..].chars().all(|c| c.is_ascii_digit())
}

/// Keys that leave the keyboard in the same field. Editing goes with Ctrl, or with Cmd on Mac.
pub fn keeps_focus(chord: &KeyChord) -> bool {
    if chord.has(Modifier::primary()) {
        return ["a", "c", "v", "x", "z", "backspace", "delete", "left", "right", "up", "down"].contains(&chord.key.as_str());
    }
    if chord.has(Modifier::Win) || chord.has(Modifier::Ctrl) || chord.key == "win" || chord.has(Modifier::Alt) {
        return false;
    }
    !["tab", "return", "escape", "numpadenter", "menu"].contains(&chord.key.as_str()) && !is_function_key(&chord.key)
}

/// Changes or activates what the keyboard has, so it must be the right place.
pub fn edits(command: &Command) -> bool {
    match command {
        Command::Type(_) => true,
        Command::Key(chord) => {
            if chord.has(Modifier::primary()) {
                return ["v", "x", "z", "backspace", "delete", "return", "numpadenter"].contains(&chord.key.as_str());
            }
            !["left", "right", "up", "down", "home", "end", "pageup", "pagedown", "tab", "escape"].contains(&chord.key.as_str())
        }
        _ => false,
    }
}

/// Apps that are never acted on: password managers, lock screens and permission dialogs, and script or automation
/// editors. By process name (without `.exe`) or app name, in lowercase.
fn blocked_apps(os: Os) -> &'static [&'static str] {
    match os {
        Os::Windows => &[
            "1password",
            "bitwarden",
            "keepass",
            "keepassxc",
            "lastpass",
            "dashlane",
            "nordpass",
            "enpass",
            "roboform",
            "keeper",
            "keeperpasswordmanager",
            "proton pass",
            "protonpass",
            "credentialuibroker",
            "consent",
            "logonui",
            "lockapp",
            "credwiz",
            "powershell_ise",
            "pad.console.host",
            "regedit",
        ],
        Os::Linux => &[
            "keepass",
            "keepass2",
            "keepassxc",
            "org.keepassxc.keepassxc",
            "org.gnome.world.secrets",
            "bitwarden",
            "1password",
            "nordpass",
            "enpass",
            "keeper password manager",
            "keeperpasswordmanager",
            "keeperpassword",
            "proton pass",
            "proton-pass",
            "protonpass",
            "seahorse",
            "org.gnome.seahorse.application",
            "gcr-prompter",
            "pinentry",
            "pinentry-gtk",
            "pinentry-qt",
            "hyprpolkitagent",
            "polkit-gnome-authentication-agent-1",
            "polkit-kde-authentication-agent-1",
            "lxqt-policykit-agent",
            "hyprlock",
            "kwalletmanager5",
        ],
        // The OVC ones (`SafetyPolicy.blockedApps`) and the rest of the managers that Windows blocks, by app identifier.
        Os::Mac => &[
            "com.apple.scripteditor2",
            "com.apple.automator",
            "com.apple.keychainaccess",
            "com.apple.passwords",
            "com.1password.1password",
            "com.bitwarden.desktop",
            "com.apple.securityagent",
            "com.apple.loginwindow",
            "com.apple.localauthentication.uiagent",
            "com.agilebits.onepassword7",
            "com.1password.1password-launcher",
            "com.apple.shortcuts",
            "com.apple.security.authorizationhost",
            "com.lastpass.lastpassmacdesktop",
            "com.lastpass.lastpass",
            "org.keepassxc.keepassxc",
            "com.hicknhacksoftware.macpass",
            "com.markmcguill.strongbox",
            "com.markmcguill.strongbox.pro",
            "com.markmcguill.strongbox.mac",
            "com.keepassium.ios",
            "com.keepassium.ios.pro",
            "com.outercorner.secrets",
            "com.dashlane.dashlanephonefinal",
            "com.nordsec.nordpass",
            "in.sinew.enpass-desktop",
            "com.sibersystems.roboformmac",
            "com.sibersystems.roboform",
            "com.keepersecurity.passwordmanager",
            "com.callpod.keepermac.lite",
            "me.proton.pass.electron",
        ],
    }
}

/// The ones added by configuration (`blocked_apps`), in both systems. It is process-wide: apps set it on startup.
static ALSO_BLOCKED: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

fn app_key(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

/// Block these apps too, in addition to the usual ones; with an empty list, only the usual ones.
pub fn block_also(names: &[String]) {
    let keys = names.iter().map(|n| app_key(n)).filter(|k| !k.is_empty()).collect();
    *ALSO_BLOCKED.write().unwrap_or_else(|e| e.into_inner()) = keys;
}

pub fn is_blocked_app(os: Os, name: Option<&str>) -> bool {
    let Some(name) = name else { return false };
    let key = app_key(name);
    if key.is_empty() {
        return false;
    }
    blocked_apps(os).contains(&key.as_str()) || ALSO_BLOCKED.read().unwrap_or_else(|e| e.into_inner()).contains(&key)
}

/// A key blocked by configuration (`blocked_keys`): an exact combination («alt+tab»), or a modifier alone («win»),
/// which blocks that key and any combination that includes it.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockedKey {
    Chord(KeyChord),
    Modifier(Modifier),
}

impl BlockedKey {
    pub fn parse(text: &str) -> Option<BlockedKey> {
        let t = text.trim().to_lowercase();
        let modifier = match t.as_str() {
            "win" | "super" | "meta" | "windows" | "logo" => Some(Modifier::Win),
            "cmd" | "command" if cfg!(target_os = "macos") => Some(Modifier::Win),
            "ctrl" | "control" => Some(Modifier::Ctrl),
            "alt" | "option" => Some(Modifier::Alt),
            "shift" => Some(Modifier::Shift),
            _ => None,
        };
        match modifier {
            Some(m) => Some(BlockedKey::Modifier(m)),
            None if t.is_empty() => None,
            None => parse_chord(&t).ok().map(BlockedKey::Chord),
        }
    }

    fn blocks(&self, chord: &KeyChord) -> bool {
        match self {
            BlockedKey::Chord(c) => c.describe() == chord.describe(),
            BlockedKey::Modifier(m) => chord.has(*m) || chord.key == m.name(),
        }
    }
}

/// The ones added by configuration, in both systems; like `ALSO_BLOCKED`, process-wide.
static ALSO_BLOCKED_KEYS: std::sync::RwLock<Vec<BlockedKey>> = std::sync::RwLock::new(Vec::new());

/// Block these keys too, in addition to the usual ones. Returns the ones it did not understand (and does not block).
pub fn block_keys_also(names: &[String]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut unread = Vec::new();
    for name in names.iter().filter(|n| !n.trim().is_empty()) {
        match BlockedKey::parse(name) {
            Some(k) => keys.push(k),
            None => unread.push(name.trim().to_string()),
        }
    }
    *ALSO_BLOCKED_KEYS.write().unwrap_or_else(|e| e.into_inner()) = keys;
    unread
}

/// Locking the session or logging out leaves the user unable to take control. Configuration can block more (the tests
/// block the Windows key entirely: with GlazeWM it moves workspaces, and opens search).
pub fn is_blocked_chord(chord: &KeyChord) -> bool {
    let d = chord.describe();
    // On Mac, the OVC ones (`SafetyPolicy.blockedChords`): log out of the session and lock the screen.
    let always: &[&str] = if cfg!(target_os = "macos") {
        &["shift+cmd+q", "shift+alt+cmd+q", "ctrl+cmd+q"]
    } else {
        &["win+l", "ctrl+alt+delete", "ctrl+alt+backspace", "ctrl+shift+alt+delete", "ctrl+shift+alt+backspace"]
    };
    always.contains(&d.as_str())
        || ALSO_BLOCKED_KEYS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|b| b.blocks(chord))
}

/// Print Screen, or what the Mac has for it, and the shortcuts to choose what to copy. With `alt`, Windows copies the window in
/// front, but the desktop is one too, and it goes over all the screens.
pub fn can_copy_any_screen(os: Os, chord: &KeyChord) -> bool {
    let has_both = chord.has(Modifier::Win) && chord.has(Modifier::Shift);
    match os {
        Os::Mac => has_both && matches!(chord.key.as_str(), "3" | "4" | "5"),
        _ => chord.key == "printscreen" || has_both && chord.key == "s",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::parse_chord;

    #[test]
    fn a_click_is_called_like_the_button_and_not_like_what_is_in_it() {
        let called = |things: &[(&str, &str)]| {
            let mut label = Label::default();
            things.iter().for_each(|(role, name)| label.add(role, || name.to_string()));
            label.into_name()
        };
        for (things, name) in [
            // The two answers of a browser.
            (&[("Button", "Send")][..], "Send"),
            (&[("Text", ">>"), ("Button", "Send")], "Send"),
            (&[("AXStaticText", ">>"), ("AXButton", "Send")], "Send"),
            (&[("Image", "arrow"), ("Hyperlink", "Next"), ("Button", "Outer")], "Next"),
            // Without a name, what is in it.
            (&[("Text", "Send"), ("Button", ""), ("Hyperlink", "Card")], "Send"),
            (&[("Button", ""), ("ListItem", "Report")], "Report"),
            // A list can call all that it has the same.
            (&[("Text", "Report"), ("ListItem", "App.Models.File")], "Report"),
            (&[("AXStaticText", "Report"), ("AXGroup", "")], "Report"),
            (&[], ""),
        ] {
            assert_eq!(called(things), name, "{things:?}");
        }
        let mut label = Label::default();
        label.add("Button", || "Send".into());
        label.add("Button", || panic!("it was known already"));
    }

    #[test]
    fn what_can_copy_any_screen() {
        let copies = |os, keys: &str| can_copy_any_screen(os, &parse_chord(keys).unwrap());
        for keys in ["printscreen", "win+printscreen", "ctrl+printscreen", "alt+printscreen", "win+shift+s"] {
            assert!(copies(Os::Windows, keys) && copies(Os::Linux, keys), "{keys}");
        }
        for keys in ["win+shift+3", "ctrl+shift+s", "win+s"] {
            assert!(!copies(Os::Windows, keys) && !copies(Os::Linux, keys), "{keys}");
        }
        // The one with the logo is the Cmd of the Mac, and there that one saves a file.
        for keys in ["win+shift+3", "ctrl+win+shift+3", "win+shift+4", "win+shift+5"] {
            assert!(copies(Os::Mac, keys), "{keys}");
        }
        for keys in ["win+3", "shift+4", "win+shift+s"] {
            assert!(!copies(Os::Mac, keys), "{keys}");
        }
    }

    #[test]
    fn blocks_password_managers() {
        assert!(is_blocked_app(Os::Windows, Some("KeePassXC.exe")));
        assert!(is_blocked_app(Os::Windows, Some("consent")));
        assert!(!is_blocked_app(Os::Windows, Some("notepad")));
        assert!(is_blocked_app(Os::Linux, Some("org.keepassxc.KeePassXC")));
        // Omarchy ships Proton Pass.
        assert!(is_blocked_app(Os::Linux, Some("Proton Pass")));
        assert!(is_blocked_app(Os::Linux, Some("proton-pass")));
    }

    /// What the README says of the password managers is so on the three systems: one that is only on the list of one of them is missing
    /// from the others.
    #[test]
    fn a_password_manager_is_blocked_on_every_system_that_it_has() {
        // The program on Windows, the identifiers of the app on the Mac, and the class of the window on Linux.
        let managers: [(&[&str], &[&str], &[&str]); 10] = [
            (&["1Password"], &["com.1password.1password", "com.agilebits.onepassword7"], &["1Password"]),
            (&["Bitwarden"], &["com.bitwarden.desktop"], &["Bitwarden"]),
            (
                &["KeePass.exe", "KeePassXC.exe"],
                &[
                    "org.keepassxc.keepassxc",
                    "com.hicknhacksoftware.MacPass",
                    "com.markmcguill.strongbox",
                    "com.markmcguill.strongbox.pro",
                    "com.markmcguill.strongbox.mac",
                    "com.keepassium.ios",
                    "com.keepassium.ios.pro",
                    "com.outercorner.Secrets",
                ],
                &["KeePass.exe", "KeePass2", "KeePassXC", "org.keepassxc.KeePassXC", "org.gnome.World.Secrets"],
            ),
            // On Linux these two are only in the browser.
            (&["LastPass.exe"], &["com.lastpass.LastPassMacDesktop", "com.lastpass.LastPass"], &[]),
            (&["Dashlane.exe"], &["com.dashlane.dashlanephonefinal"], &[]),
            (&["NordPass.exe"], &["com.nordsec.nordpass"], &["NordPass"]),
            (&["Enpass.exe"], &["in.sinew.Enpass-Desktop"], &["Enpass"]),
            (&["RoboForm.exe"], &["com.sibersystems.RoboFormMac", "com.sibersystems.RoboForm"], &[]),
            (
                &["Keeper.exe", "KeeperPasswordManager.exe"],
                &["com.keepersecurity.passwordmanager", "com.callpod.keepermac.lite"],
                &["Keeper Password Manager", "keeperpasswordmanager", "keeperpassword"],
            ),
            (&["Proton Pass.exe", "ProtonPass.exe"], &["me.proton.pass.electron"], &["Proton Pass", "proton-pass"]),
        ];
        let mut open = Vec::new();
        for (windows, mac, linux) in &managers {
            for (os, names) in [(Os::Windows, windows), (Os::Mac, mac), (Os::Linux, linux)] {
                open.extend(names.iter().filter(|name| !is_blocked_app(os, Some(name))).map(|name| (os, *name)));
            }
        }
        assert!(open.is_empty(), "{open:?}");
        // One that comes to Windows has to come here too, and so to the others.
        let of_the_system = ["credentialuibroker", "consent", "logonui", "lockapp", "credwiz", "powershell_ise", "pad.console.host", "regedit"];
        let known: Vec<String> = managers.iter().flat_map(|(windows, ..)| windows.iter().map(|name| app_key(name))).collect();
        let new: Vec<_> = blocked_apps(Os::Windows).iter().filter(|name| !of_the_system.contains(name) && !known.iter().any(|k| k == *name)).collect();
        assert!(new.is_empty(), "nobody has said how they are called on the other systems: {new:?}");
    }

    // The names of the keys of a PC. The Mac has its own test.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn blocks_the_lock_shortcuts_of_a_pc() {
        assert!(is_blocked_chord(&parse_chord("win+l").unwrap()));
        assert!(is_blocked_chord(&parse_chord("ctrl+alt+del").unwrap()));
        assert!(!is_blocked_chord(&parse_chord("ctrl+l").unwrap()));
    }

    #[test]
    fn the_mac_blocks_what_ovc_blocks() {
        assert!(is_blocked_app(Os::Mac, Some("com.1password.1password")));
        assert!(is_blocked_app(Os::Mac, Some("com.apple.Passwords")));
        assert!(is_blocked_app(Os::Mac, Some("com.apple.loginwindow")));
        assert!(!is_blocked_app(Os::Mac, Some("com.apple.TextEdit")));
        // The lists are not mixed.
        assert!(!is_blocked_app(Os::Mac, Some("keepass")));
        assert!(!is_blocked_app(Os::Windows, Some("com.apple.keychainaccess")));
    }

    /// On Mac, Cmd is the logo key and editing uses it. It only runs there.
    #[cfg(target_os = "macos")]
    #[test]
    fn on_the_mac_cmd_is_its_own_key() {
        let a = parse_chord("cmd+a").unwrap();
        assert!(a.has(Modifier::Win) && !a.has(Modifier::Ctrl));
        assert_eq!(a.describe(), "cmd+a");
        assert_eq!(parse_chord("command+shift+z").unwrap().describe(), "shift+cmd+z");
        assert_eq!(parse_chord("control+a").unwrap().describe(), "ctrl+a");
        assert!(keeps_focus(&a));
        assert!(!keeps_focus(&parse_chord("ctrl+t").unwrap()));
        assert!(is_blocked_chord(&parse_chord("cmd+shift+q").unwrap()));
        assert!(is_blocked_chord(&parse_chord("cmd+ctrl+q").unwrap()));
        assert!(!is_blocked_chord(&parse_chord("cmd+l").unwrap()));
        assert!(!is_blocked_chord(&parse_chord("ctrl+alt+delete").unwrap()));
        assert_eq!(BlockedKey::parse("cmd"), Some(BlockedKey::Modifier(Modifier::Win)));
    }

    #[test]
    fn the_configuration_can_block_more_apps() {
        // A name no other test uses: the list is process-wide.
        assert!(!is_blocked_app(Os::Windows, Some("appdeprueba-skydive.exe")));
        block_also(&[" AppDePrueba-Skydive.EXE ".to_string(), String::new()]);
        assert!(is_blocked_app(Os::Windows, Some("appdeprueba-skydive.exe")));
        assert!(is_blocked_app(Os::Linux, Some("AppDePrueba-Skydive")));
        // The usual ones still apply.
        assert!(is_blocked_app(Os::Windows, Some("keepass")));
        assert!(!is_blocked_app(Os::Windows, Some("")));
        block_also(&[]);
        assert!(!is_blocked_app(Os::Windows, Some("appdeprueba-skydive.exe")));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_lone_modifier_blocks_every_chord_with_it() {
        let win = BlockedKey::parse(" Super ").unwrap();
        assert_eq!(win, BlockedKey::Modifier(Modifier::Win));
        for c in ["win", "win+r", "shift+win+s", "ctrl+win+right", "win+1", "meta+tab"] {
            assert!(win.blocks(&parse_chord(c).unwrap()), "{c}");
        }
        for c in ["ctrl+c", "alt+tab", "r", "escape"] {
            assert!(!win.blocks(&parse_chord(c).unwrap()), "{c}");
        }
        let tab = BlockedKey::parse("alt+tab").unwrap();
        assert!(tab.blocks(&parse_chord("Alt+Tab").unwrap()));
        assert!(!tab.blocks(&parse_chord("alt+shift+tab").unwrap()));
        assert!(BlockedKey::parse("ctrl+esc").unwrap().blocks(&parse_chord("ctrl+escape").unwrap()));
        assert!(BlockedKey::parse("ctrl+shift+esc").unwrap().blocks(&parse_chord("shift+ctrl+esc").unwrap()));
        assert_eq!(BlockedKey::parse("odd key"), None);
        assert_eq!(BlockedKey::parse("  "), None);
    }

    #[test]
    fn the_configuration_can_block_more_keys() {
        // A combination no other test presses: the list is process-wide.
        let odd = parse_chord("ctrl+alt+f11").unwrap();
        assert!(!is_blocked_chord(&odd));
        let unread = block_keys_also(&["Ctrl+Alt+F11".to_string(), "odd key".to_string(), " ".to_string()]);
        assert_eq!(unread, vec!["odd key".to_string()]);
        assert!(is_blocked_chord(&odd));
        // The usual ones still apply.
        let lock = if cfg!(target_os = "macos") { "ctrl+cmd+q" } else { "win+l" };
        assert!(is_blocked_chord(&parse_chord(lock).unwrap()));
        block_keys_also(&[]);
        assert!(!is_blocked_chord(&odd));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn focus_rules() {
        assert!(keeps_focus(&parse_chord("ctrl+a").unwrap()));
        assert!(!keeps_focus(&parse_chord("ctrl+t").unwrap()));
        assert!(!keeps_focus(&parse_chord("tab").unwrap()));
        assert!(!keeps_focus(&parse_chord("f5").unwrap()));
        assert!(keeps_focus(&parse_chord("shift+left").unwrap()));
        assert!(edits(&Command::Key(parse_chord("ctrl+v").unwrap())));
        assert!(!edits(&Command::Key(parse_chord("ctrl+c").unwrap())));
        assert!(!edits(&Command::Key(parse_chord("pagedown").unwrap())));
        assert!(edits(&Command::Key(parse_chord("return").unwrap())));
    }

    #[test]
    fn windows_under_a_point() {
        let menu = WindowStamp { id: 1, pid: 5, bounds: Rect::new(0.0, 0.0, 50.0, 50.0), is_own: false, layer: 3 };
        let app = WindowStamp { id: 2, pid: 5, bounds: Rect::new(0.0, 0.0, 500.0, 500.0), is_own: false, layer: 0 };
        let list = vec![menu.clone(), app.clone()];
        let h = hit(Point::new(10.0, 10.0), &list);
        assert_eq!(h.front, Some(menu));
        assert_eq!(h.top, Some(app.clone()));
        assert_eq!(window_top(Point::new(100.0, 100.0), &list), Some(&app));
    }
}
