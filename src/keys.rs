//! Input accounts that do not touch the system and are tested on any platform: model key names to Windows virtual
//! keys, absolute SendInput coordinates, wheel, and text: how it is cut for Windows and for a Mac, and the pause between
//! letters. The Windows part comes from `keys.rs` in the Freefall Windows client (MIT), and the Mac's, from OVC's
//! `EventSink` (MIT).

use crate::core::commands::Modifier;
use crate::core::executor::clusters;
use crate::core::os::Os;

/// The mark of the app in `dwExtraInfo` of each event sent ("OPER"). The watcher does not take what carries this mark
/// for the user.
pub const EXTRA_INFO: usize = 0x4F50_4552;
/// The mark of the test gestures of `touch` («PRUE»). For the watcher they come from the user (they stop a task, the
/// talk key works), but they do not count in how long the user has touched nothing: that count still says whether
/// somebody is using the PC during a test.
pub const TEST_INFO: usize = 0x5052_5545;

pub const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_UNICODE: u32 = 0x0004;

pub const VK_RETURN: u16 = 0x0D;
pub const VK_TAB: u16 = 0x09;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_RSHIFT: u16 = 0xA1;
pub const VK_LCONTROL: u16 = 0xA2;
/// The talk key.
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_RMENU: u16 = 0xA5;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;

/// The modifiers on both sides: if the user has one held down, the app's click or key would be something else.
pub const MODIFIER_VKS: [u16; 8] = [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN];

/// The pause between one character and the next when typing, on each system: the shortest with which every letter is known to
/// arrive. On Windows it depends on who gets them: `window` is the class of the window that has the keyboard.
fn own_type_gap(os: Os, window: &str) -> f64 {
    match os {
        // 8,580 letters arrived, at rest and with the PC busy, in an edit box, in a rich text one and in the pages of a browser.
        Os::Windows if keeps_up(window) => 5.0,
        // Notepad of Windows 11 loses or repeats characters that arrive in a burst; one per call with 15 ms between them was exact
        // in 30 of 30 Freefall tests. Nobody has tried less in it, nor in any other window.
        Os::Windows => 15.0,
        // 23,296 letters arrived, at rest and with the computer busy, in the pages of a browser and in a text box of the system. It
        // hardly matters: a piece of text from the executor goes in one event, and the pause is only between two events of a piece.
        Os::Mac => 5.0,
        // Every letter arrived, at rest and with the computer busy, in a browser and in a terminal, alone and with an input method in
        // between, and in X11 windows: accents, line breaks, emojis of up to seven characters, and so many different ones in a row
        // that the key map has to change.
        Os::Linux => 5.0,
    }
}

/// The classes of the windows in which every letter has been seen to arrive with the short pause: the two text boxes of Windows, and
/// whatever is made with Chromium, which has the same window in all of them (Chrome, Edge, and the apps that are a page inside).
/// Capitals do not count in the name of a class, and Windows gives it as whoever registered it wrote it.
fn keeps_up(window: &str) -> bool {
    let window = window.to_ascii_lowercase();
    matches!(window.as_str(), "edit" | "richedit50w" | "chrome_renderwidgethosthwnd") || window.starts_with("chrome_widgetwin_")
}

/// The one to type with. `SKYDIVE_TYPE_GAP_MS` puts another in its place, and that is how a shorter one is tested without compiling.
/// It only says how long to wait: whether the user has taken over is looked at between characters all the same.
pub fn type_gap_ms() -> f64 {
    type_gap_ms_in("")
}

/// The one to type with in a window, by its class: empty if it is not known.
pub fn type_gap_ms_in(window: &str) -> f64 {
    type_gap(Os::current(), window, std::env::var("SKYDIVE_TYPE_GAP_MS").ok().as_deref())
}

/// What is not a pause, or is one that nobody would test, is not listened to.
fn type_gap(os: Os, window: &str, asked: Option<&str>) -> f64 {
    let asked = asked.and_then(|text| text.trim().parse().ok());
    asked.filter(|ms| (0.0..=100.0).contains(ms)).unwrap_or_else(|| own_type_gap(os, window))
}

/// A Windows key: its virtual code, or the character it types (punctuation depends on the keyboard layout, and is
/// looked up with `VkKeyScanExW` in the layout of the front window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKey {
    Code { vk: u16, extended: bool },
    Char(char),
}

const NAMED: [(&str, u16, bool); 25] = [
    ("return", VK_RETURN, false),
    ("numpadenter", VK_RETURN, true),
    ("escape", VK_ESCAPE, false),
    ("tab", VK_TAB, false),
    ("space", 0x20, false),
    // With PC keyboard names: "delete" is Delete and "backspace" is the backspace key.
    ("backspace", 0x08, false),
    ("delete", 0x2E, true),
    ("left", 0x25, true),
    ("up", 0x26, true),
    ("right", 0x27, true),
    ("down", 0x28, true),
    ("home", 0x24, true),
    ("end", 0x23, true),
    ("pageup", 0x21, true),
    ("pagedown", 0x22, true),
    ("insert", 0x2D, true),
    ("printscreen", 0x2C, true),
    ("menu", 0x5D, true),
    ("win", VK_LWIN, true),
    ("plus", 0xBB, false),
    ("numpaddecimal", 0x6E, false),
    ("numpadplus", 0x6B, false),
    ("numpadminus", 0x6D, false),
    ("numpadmultiply", 0x6A, false),
    ("numpaddivide", 0x6F, true),
];

const PUNCTUATION: [(&str, char, u16); 11] = [
    ("comma", ',', 0xBC),
    ("period", '.', 0xBE),
    ("slash", '/', 0xBF),
    ("semicolon", ';', 0xBA),
    ("quote", '\'', 0xDE),
    ("bracketleft", '[', 0xDB),
    ("bracketright", ']', 0xDD),
    ("backslash", '\\', 0xDC),
    ("minus", '-', 0xBD),
    ("equal", '=', 0xBB),
    ("grave", '`', 0xC0),
];

/// The key for a `KeyChord` name.
pub fn windows_key(name: &str) -> Option<WinKey> {
    if let Some((_, vk, extended)) = NAMED.iter().find(|(n, _, _)| *n == name) {
        return Some(WinKey::Code { vk: *vk, extended: *extended });
    }
    if let Some((_, c, _)) = PUNCTUATION.iter().find(|(n, _, _)| *n == name) {
        return Some(WinKey::Char(*c));
    }
    if let Some(n) = name.strip_prefix("numpad").and_then(|d| d.parse::<u16>().ok()) {
        return (n <= 9).then_some(WinKey::Code { vk: 0x60 + n, extended: false });
    }
    if let Some(n) = name.strip_prefix('f').and_then(|d| d.parse::<u16>().ok()) {
        return (1..=12).contains(&n).then_some(WinKey::Code { vk: 0x70 + n - 1, extended: false });
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_lowercase() || c.is_ascii_digit() => {
            Some(WinKey::Code { vk: c.to_ascii_uppercase() as u16, extended: false })
        }
        _ => None,
    }
}

/// The US code for a punctuation key, when the front layout does not have that character.
pub fn us_punctuation(c: char) -> Option<u16> {
    PUNCTUATION.iter().find(|(_, p, _)| *p == c).map(|(_, _, vk)| *vk)
}

/// The modifiers required by the `VkKeyScanExW` result (high byte: 1 Shift, 2 Ctrl, 4 Alt).
pub fn layout_modifiers(shift_state: u8) -> Vec<Modifier> {
    let mut out = Vec::new();
    if shift_state & 2 != 0 {
        out.push(Modifier::Ctrl);
    }
    if shift_state & 1 != 0 {
        out.push(Modifier::Shift);
    }
    if shift_state & 4 != 0 {
        out.push(Modifier::Alt);
    }
    out
}

/// The virtual key for a modifier; the Windows key is extended. The left-side ones are used: the right Ctrl is the
/// talk key.
pub fn modifier_vk(m: Modifier) -> (u16, bool) {
    match m {
        Modifier::Ctrl => (VK_LCONTROL, false),
        Modifier::Shift => (VK_LSHIFT, false),
        Modifier::Alt => (VK_LMENU, false),
        Modifier::Win => (VK_LWIN, true),
    }
}

/// A keyboard event for SendInput.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRecord {
    pub vk: u16,
    pub scan: u16,
    pub flags: u32,
}

/// Press the modifiers in order, the key, and release them in reverse.
pub fn chord_records(modifiers: &[Modifier], vk: u16, extended: bool, scan: &dyn Fn(u16) -> u16) -> Vec<KeyRecord> {
    let mut mods: Vec<Modifier> = modifiers.to_vec();
    mods.sort();
    mods.dedup();
    let record = |vk: u16, extended: bool, up: bool| KeyRecord {
        vk,
        scan: scan(vk),
        flags: if extended { KEYEVENTF_EXTENDEDKEY } else { 0 } | if up { KEYEVENTF_KEYUP } else { 0 },
    };
    let mut out = Vec::new();
    for m in &mods {
        let (vk, ext) = modifier_vk(*m);
        out.push(record(vk, ext, false));
    }
    out.push(record(vk, extended, false));
    out.push(record(vk, extended, true));
    for m in mods.iter().rev() {
        let (vk, ext) = modifier_vk(*m);
        out.push(record(vk, ext, true));
    }
    out
}

/// A character written exactly as Windows receives it: line breaks as Enter and tabs as Tab (almost no control
/// accepts a bare LF or TAB); everything else as its UTF-16 units, with surrogate pairs kept together. Each element
/// goes in a single SendInput call.
pub fn typed(text: &str) -> Vec<Vec<KeyRecord>> {
    let mut out = Vec::new();
    let mut buf = [0u16; 2];
    for ch in text.replace("\r\n", "\n").chars() {
        let press = |vk: u16| {
            vec![KeyRecord { vk, scan: 0, flags: 0 }, KeyRecord { vk, scan: 0, flags: KEYEVENTF_KEYUP }]
        };
        match ch {
            '\n' | '\r' => out.push(press(VK_RETURN)),
            '\t' => out.push(press(VK_TAB)),
            c if c.is_control() => {}
            c => {
                let units = c.encode_utf16(&mut buf);
                let mut records = Vec::new();
                for u in units.iter() {
                    records.push(KeyRecord { vk: 0, scan: *u, flags: KEYEVENTF_UNICODE });
                }
                for u in units.iter() {
                    records.push(KeyRecord { vk: 0, scan: *u, flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP });
                }
                out.push(records);
            }
        }
    }
    out
}

/// What one keyboard event carries on a Mac: some characters of the text, or the key of a line break or of a tab.
#[derive(Debug, PartialEq, Eq)]
pub enum MacPiece {
    Text(Vec<u16>),
    Key(u16),
}

/// Up to 8 characters to an event, as in OVC, and never more than 20 UTF-16 units: macOS drops the rest.
const MAC_CHARS: usize = 8;
const MAC_UNITS: usize = 20;

/// The text in events for a Mac. No character that fits in an event is cut in two, however many code points it has. And no event
/// begins with a space that fits at the end of the one before, even if that makes nine: macOS puts a full stop in place of the first
/// of two spaces, and in an app that is behind, an older space may still be the last thing typed. That is the likely reason for the
/// only full stop that nobody had typed in 35,000 letters. The executor sends the text already in pieces, and where those begin is
/// up to it.
pub fn mac_pieces(text: &str) -> Vec<MacPiece> {
    let mut out = Vec::new();
    for part in text.replace("\r\n", "\n").split_inclusive(['\n', '\r', '\t']) {
        let line = part.replace(char::is_control, "");
        out.extend(mac_events(&line).iter().map(|event| MacPiece::Text(event.encode_utf16().collect())));
        if part.ends_with('\t') {
            out.push(MacPiece::Key(48));
        } else if part.ends_with(['\n', '\r']) {
            out.push(MacPiece::Key(36));
        }
    }
    out
}

fn mac_events(line: &str) -> Vec<String> {
    let units = |text: &str| text.encode_utf16().count();
    // Each character with the spaces behind it. One that does not fit even in an event of its own goes by code points.
    let mut together: Vec<String> = Vec::new();
    for character in clusters(line) {
        match together.last_mut() {
            Some(last) if character == " " && units(last) < MAC_UNITS => last.push(' '),
            _ if units(&character) > MAC_UNITS => together.extend(character.chars().map(String::from)),
            _ => together.push(character),
        }
    }
    let mut out: Vec<String> = Vec::new();
    for part in together {
        match out.last_mut() {
            Some(last) if clusters(last).len() < MAC_CHARS && units(last) + units(&part) <= MAC_UNITS => last.push_str(&part),
            _ => out.push(part),
        }
    }
    out
}

/// A pixel of the virtual desktop in the 0..65535 space of SendInput (`origin` and `size` from SM_XVIRTUALSCREEN and
/// SM_CXVIRTUALSCREEN), pointing inside the pixel. None if it falls outside.
pub fn absolute(point: f64, origin: i32, size: i32) -> Option<i32> {
    let pixel = point.floor() as i64 - origin as i64;
    if !(0 < size && size <= 65536 && 0 <= pixel && pixel < size as i64) {
        return None;
    }
    Some((((pixel as f64 + 0.5) * 65536.0 / size as f64) - 0.5).ceil() as i32)
}

/// Wheel units per line: one notch (120) is 3 lines, the default on Windows.
pub const WHEEL_PER_LINE: i32 = 40;
const WHEEL_MOST: i32 = 1200;

/// Wheel events for `lines` lines (positive is down). The Windows wheel is positive up, and each event carries at
/// most ten notches.
pub fn wheel_events(lines: i32) -> Vec<i32> {
    let mut left = -(lines.clamp(-10_000, 10_000)) * WHEEL_PER_LINE;
    let mut out = Vec::new();
    while left != 0 {
        let part = left.clamp(-WHEEL_MOST, WHEEL_MOST);
        out.push(part);
        left -= part;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::executor::pieces;

    #[test]
    fn every_key_the_model_may_send_has_a_windows_key() {
        let names = [
            "return", "escape", "tab", "space", "backspace", "delete", "left", "right", "up", "down", "home", "end",
            "pageup", "pagedown", "plus", "numpaddecimal", "numpadplus", "numpadminus", "numpadmultiply",
            "numpaddivide", "numpadenter", "insert", "printscreen", "menu", "win", "comma", "period", "slash", "semicolon", "quote",
            "bracketleft", "bracketright", "backslash", "minus", "equal", "grave", "f1", "f12", "numpad0", "numpad9",
            "a", "z", "0", "9",
        ];
        for n in names {
            assert!(windows_key(n).is_some(), "{n}");
        }
        assert_eq!(windows_key("a"), Some(WinKey::Code { vk: 0x41, extended: false }));
        assert_eq!(windows_key("7"), Some(WinKey::Code { vk: 0x37, extended: false }));
        assert_eq!(windows_key("f5"), Some(WinKey::Code { vk: 0x74, extended: false }));
        assert_eq!(windows_key("left"), Some(WinKey::Code { vk: 0x25, extended: true }));
        assert_eq!(windows_key("printscreen"), Some(WinKey::Code { vk: 0x2C, extended: true }));
        assert_eq!(windows_key("slash"), Some(WinKey::Char('/')));
        assert_eq!(windows_key("f13"), None);
        assert_eq!(windows_key("hyper"), None);
    }

    #[test]
    fn a_chord_presses_and_releases_in_order() {
        let r = chord_records(&[Modifier::Shift, Modifier::Ctrl], 0x54, false, &|_| 0);
        let seq: Vec<(u16, bool)> = r.iter().map(|k| (k.vk, k.flags & KEYEVENTF_KEYUP != 0)).collect();
        assert_eq!(
            seq,
            vec![(VK_LCONTROL, false), (VK_LSHIFT, false), (0x54, false), (0x54, true), (VK_LSHIFT, true), (VK_LCONTROL, true)]
        );
        let win = chord_records(&[Modifier::Win], 0x52, false, &|_| 0);
        assert_eq!(win[0].flags, KEYEVENTF_EXTENDEDKEY);
        assert_eq!(layout_modifiers(1), vec![Modifier::Shift]);
        assert_eq!(layout_modifiers(6), vec![Modifier::Ctrl, Modifier::Alt]);
    }

    #[test]
    fn text_goes_one_character_per_call() {
        let t = typed("a\r\nñ😀\tx");
        assert_eq!(t.len(), 6);
        assert_eq!(t[1][0].vk, VK_RETURN);
        assert_eq!(t[2], vec![
            KeyRecord { vk: 0, scan: 'ñ' as u16, flags: KEYEVENTF_UNICODE },
            KeyRecord { vk: 0, scan: 'ñ' as u16, flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP },
        ]);
        assert_eq!(t[3].len(), 4, "an emoji is two UTF-16 units, together");
        assert_eq!(t[4][0].vk, VK_TAB);
    }

    /// As they arrive: the text of each event of a Mac, or its key.
    fn shown(text: &str) -> Vec<String> {
        let show = |piece| match piece {
            MacPiece::Text(units) => String::from_utf16(&units).unwrap(),
            MacPiece::Key(code) => format!("<{code}>"),
        };
        mac_pieces(text).into_iter().map(show).collect()
    }

    #[test]
    fn a_mac_gets_short_pieces_and_no_space_begins_one() {
        for (text, wanted) in [
            ("hola mundo, ¿qué tal?\nadiós\t1", &["hola mun", "do, ¿qué ", "tal?", "<36>", "adiós", "<48>", "1"][..]),
            ("El veloz murciélago", &["El veloz ", "murciéla", "go"]),
            // As many as there are, behind a piece that is already full.
            ("ocho más   y más", &["ocho más   ", "y más"]),
            // What begins a text or a line has nothing before it to go with.
            ("  hola a todos", &["  hola a ", "todos"]),
            ("uno \r\n  dos \t tres", &["uno ", "<36>", "  dos ", "<48>", " tres"]),
            // A character of several code points is one, and is never cut in two.
            ("Corazón ❤️‍🔥 y otro 💙 más", &["Corazón ", "❤️‍🔥 y otro ", "💙 más"]),
            ("👨‍👩‍👧‍👦 aquí", &["👨‍👩‍👧‍👦 aquí"]),
            // Five thumbs fill an event, and the space takes the last one along.
            ("👍🏽👍🏽👍🏽👍🏽👍🏽 vale", &["👍🏽👍🏽👍🏽👍🏽", "👍🏽 vale"]),
        ] {
            assert_eq!(shown(text), wanted, "{text:?}");
        }
    }

    #[test]
    fn a_mac_gets_the_same_text_however_it_is_cut() {
        // As it was, and whether some event begins with a space that is not the first thing of its line.
        let joined = |text: &str| {
            let (mut arrived, mut bad) = (String::new(), false);
            for piece in shown(text) {
                bad |= piece.starts_with(' ') && !(arrived.is_empty() || arrived.ends_with(['\n', '\t']));
                assert!((1..=20).contains(&piece.encode_utf16().count()), "{piece:?} of {text:?}");
                arrived += match piece.as_str() {
                    "<36>" => "\n",
                    "<48>" => "\t",
                    piece => piece,
                };
            }
            (arrived, bad)
        };
        let parts = ["a", " ", "   ", "siete de", "é", "e\u{301}", "😀", "👍🏽👍🏽👍🏽", "👨‍👩‍👧‍👦", "🇪🇸", "\n", "\t"];
        for i in 0..parts.len().pow(3) {
            let text: String = (0..3).map(|n| parts[i / parts.len().pow(n) % parts.len()]).collect();
            assert_eq!(joined(&text), (text.clone(), false));
            let mut cut = shown(&text);
            cut.retain(|piece| !piece.starts_with('<'));
            assert_eq!(cut.iter().map(|piece| clusters(piece).len()).sum::<usize>(), clusters(&text.replace(['\n', '\t'], "")).len(), "{cut:?}");
            // What the executor sends goes in one event, whole.
            for piece in pieces(&text) {
                assert_eq!(mac_pieces(&piece).len(), 1, "{piece:?}");
            }
        }
        // What does not fit in one event: a character with too many marks, and spaces enough to fill one.
        let marks = format!("e{} y", "\u{301}".repeat(30));
        assert_eq!(joined(&marks), (marks.clone(), false));
        let spaces = format!("x{}y", " ".repeat(45));
        assert_eq!(joined(&spaces), (spaces.clone(), true));
    }

    #[test]
    fn windows_types_fast_only_where_every_letter_was_seen_to_arrive() {
        for window in [
            "Edit", "RICHEDIT50W", "Chrome_WidgetWin_0", "Chrome_WidgetWin_1", "Chrome_RenderWidgetHostHWND",
            // The same, as somebody else may have registered them.
            "EDIT", "RichEdit50W",
        ] {
            assert_eq!(type_gap(Os::Windows, window, None), 5.0, "{window}");
        }
        // The box of Notepad in Windows 11, the two terminals, Word, Firefox, a box of .NET, an older rich text box, and nobody known.
        for window in [
            "RichEditD2DPT", "CASCADIA_HOSTING_WINDOW_CLASS", "ConsoleWindowClass", "_WwG", "MozillaWindowClass",
            "WindowsForms10.EDIT.app.0.1", "RichEdit20W", "Chrome", "",
        ] {
            assert_eq!(type_gap(Os::Windows, window, None), 15.0, "{window}");
        }
    }

    #[test]
    fn the_mac_and_linux_type_fast_everywhere() {
        for window in ["", "Edit", "RichEditD2DPT"] {
            assert_eq!([Os::Mac, Os::Linux].map(|os| type_gap(os, window, None)), [5.0, 5.0]);
        }
    }

    #[test]
    fn a_test_can_ask_for_another_pause_and_what_makes_no_sense_changes_nothing() {
        for (os, window) in [(Os::Windows, "Edit"), (Os::Windows, "RichEditD2DPT"), (Os::Mac, ""), (Os::Linux, "")] {
            assert_eq!(type_gap(os, window, Some("15")), 15.0);
            assert_eq!(type_gap(os, window, Some("5")), 5.0);
            assert_eq!(type_gap(os, window, Some(" 0.5 ")), 0.5);
            assert_eq!(type_gap(os, window, Some("0")), 0.0);
            for odd in ["", "fast", "5 ms", "-1", "NaN", "inf", "100.1", "1e9"] {
                assert_eq!(type_gap(os, window, Some(odd)), type_gap(os, window, None), "{odd:?}");
            }
        }
    }

    #[test]
    fn absolute_coordinates_and_the_wheel() {
        assert_eq!(absolute(0.0, 0, 1920), Some(17));
        assert_eq!(absolute(1919.9, 0, 1920), Some(65519));
        assert_eq!(absolute(-1.0, 0, 1920), None);
        assert_eq!(absolute(-1920.0, -1920, 3840), Some(9));
        assert_eq!(absolute(1920.0, 0, 1920), None);
        assert_eq!(wheel_events(3), vec![-120]);
        assert_eq!(wheel_events(-1), vec![40]);
        assert_eq!(wheel_events(40), vec![-1200, -400]);
        assert!(wheel_events(0).is_empty());
    }
}
