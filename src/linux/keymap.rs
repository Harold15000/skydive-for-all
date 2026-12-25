//! The keymap of the virtual keyboard: a US layout on its evdev codes (like a real keyboard, so that the shortcuts of
//! the apps work), plus the characters that are not in it (á, ñ, €, emojis…) with AltGr on the keys that type, which is how half the
//! world types what its keyboard has no room for. When a text has new characters, the keymap is made again and goes in a new keyboard.
//!
//! On those keys and on no others, because every program knows them. Chromium, up to its version 159, throws away a key that is on none
//! of its keyboards, with whatever it types, and so does all that is made with it.

use crate::core::commands::{KeyChord, Modifier};

/// Masks for real XKB modifiers (Shift, Control, Mod1 = Alt, Mod4 = Super).
pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
const MOD3: u32 = 32;
pub const SUPER: u32 = 64;
/// AltGr, in all the layouts of xkeyboard-config.
const MOD5: u32 = 128;

pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_LEFTMETA: u32 = 125;
pub const KEY_ENTER: u32 = 28;
pub const KEY_TAB: u32 = 15;
pub const KEY_ESC: u32 = 1;
pub const KEY_RIGHTCTRL: u32 = 97;
const KEY_U: u32 = 22;
/// AltGr, on a code that no real keyboard has and all the layouts of xkeyboard-config do. The one of right Alt is a second Alt in many of
/// them, and could set off a shortcut.
const KEY_ALTGR: u32 = 84;

/// Evdev code, keysym without and with uppercase ("" if the key has a single level), and what each level types.
const US: &[(u32, &str, &str, char, char)] = &[
    (1, "Escape", "", '\0', '\0'),
    (2, "1", "exclam", '1', '!'),
    (3, "2", "at", '2', '@'),
    (4, "3", "numbersign", '3', '#'),
    (5, "4", "dollar", '4', '$'),
    (6, "5", "percent", '5', '%'),
    (7, "6", "asciicircum", '6', '^'),
    (8, "7", "ampersand", '7', '&'),
    (9, "8", "asterisk", '8', '*'),
    (10, "9", "parenleft", '9', '('),
    (11, "0", "parenright", '0', ')'),
    (12, "minus", "underscore", '-', '_'),
    (13, "equal", "plus", '=', '+'),
    (14, "BackSpace", "", '\0', '\0'),
    (15, "Tab", "ISO_Left_Tab", '\t', '\0'),
    (16, "q", "Q", 'q', 'Q'),
    (17, "w", "W", 'w', 'W'),
    (18, "e", "E", 'e', 'E'),
    (19, "r", "R", 'r', 'R'),
    (20, "t", "T", 't', 'T'),
    (21, "y", "Y", 'y', 'Y'),
    (22, "u", "U", 'u', 'U'),
    (23, "i", "I", 'i', 'I'),
    (24, "o", "O", 'o', 'O'),
    (25, "p", "P", 'p', 'P'),
    (26, "bracketleft", "braceleft", '[', '{'),
    (27, "bracketright", "braceright", ']', '}'),
    (28, "Return", "", '\n', '\0'),
    (29, "Control_L", "", '\0', '\0'),
    (30, "a", "A", 'a', 'A'),
    (31, "s", "S", 's', 'S'),
    (32, "d", "D", 'd', 'D'),
    (33, "f", "F", 'f', 'F'),
    (34, "g", "G", 'g', 'G'),
    (35, "h", "H", 'h', 'H'),
    (36, "j", "J", 'j', 'J'),
    (37, "k", "K", 'k', 'K'),
    (38, "l", "L", 'l', 'L'),
    (39, "semicolon", "colon", ';', ':'),
    (40, "apostrophe", "quotedbl", '\'', '"'),
    (41, "grave", "asciitilde", '`', '~'),
    (42, "Shift_L", "", '\0', '\0'),
    (43, "backslash", "bar", '\\', '|'),
    (44, "z", "Z", 'z', 'Z'),
    (45, "x", "X", 'x', 'X'),
    (46, "c", "C", 'c', 'C'),
    (47, "v", "V", 'v', 'V'),
    (48, "b", "B", 'b', 'B'),
    (49, "n", "N", 'n', 'N'),
    (50, "m", "M", 'm', 'M'),
    (51, "comma", "less", ',', '<'),
    (52, "period", "greater", '.', '>'),
    (53, "slash", "question", '/', '?'),
    (54, "Shift_R", "", '\0', '\0'),
    (55, "KP_Multiply", "", '\0', '\0'),
    (56, "Alt_L", "", '\0', '\0'),
    (57, "space", "", ' ', '\0'),
    (59, "F1", "", '\0', '\0'),
    (60, "F2", "", '\0', '\0'),
    (61, "F3", "", '\0', '\0'),
    (62, "F4", "", '\0', '\0'),
    (63, "F5", "", '\0', '\0'),
    (64, "F6", "", '\0', '\0'),
    (65, "F7", "", '\0', '\0'),
    (66, "F8", "", '\0', '\0'),
    (67, "F9", "", '\0', '\0'),
    (68, "F10", "", '\0', '\0'),
    (71, "KP_7", "", '\0', '\0'),
    (72, "KP_8", "", '\0', '\0'),
    (73, "KP_9", "", '\0', '\0'),
    (74, "KP_Subtract", "", '\0', '\0'),
    (75, "KP_4", "", '\0', '\0'),
    (76, "KP_5", "", '\0', '\0'),
    (77, "KP_6", "", '\0', '\0'),
    (78, "KP_Add", "", '\0', '\0'),
    (79, "KP_1", "", '\0', '\0'),
    (80, "KP_2", "", '\0', '\0'),
    (81, "KP_3", "", '\0', '\0'),
    (82, "KP_0", "", '\0', '\0'),
    (83, "KP_Decimal", "", '\0', '\0'),
    (87, "F11", "", '\0', '\0'),
    (88, "F12", "", '\0', '\0'),
    (96, "KP_Enter", "", '\0', '\0'),
    (97, "Control_R", "", '\0', '\0'),
    (98, "KP_Divide", "", '\0', '\0'),
    (102, "Home", "", '\0', '\0'),
    (103, "Up", "", '\0', '\0'),
    (104, "Prior", "", '\0', '\0'),
    (105, "Left", "", '\0', '\0'),
    (106, "Right", "", '\0', '\0'),
    (107, "End", "", '\0', '\0'),
    (108, "Down", "", '\0', '\0'),
    (109, "Next", "", '\0', '\0'),
];

/// Keys missing from the table above for typing nothing: Print Screen, Insert, Delete, Super and Menu keys.
const EXTRA: [(u32, &str); 6] = [(99, "Print"), (110, "Insert"), (111, "Delete"), (125, "Super_L"), (126, "Super_R"), (127, "Menu")];

/// A press: the evdev code and the mask of the modifiers that go with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub code: u32,
    pub mods: u32,
}

impl Stroke {
    /// The keys of its modifiers, in the order they are pressed. An X11 window hears the keys, and not the mask.
    pub fn held(&self) -> Vec<u32> {
        let keys = [(SHIFT, KEY_LEFTSHIFT), (MOD5 | MOD3, KEY_ALTGR)];
        keys.into_iter().filter(|(mask, _)| self.mods & mask != 0).map(|(_, key)| key).collect()
    }
}

/// The evdev code of a key by command name (`return`, `f5`, `numpad1`, `a`, `comma`…).
pub fn named(key: &str) -> Option<u32> {
    let code = match key {
        "return" => 28,
        "escape" => 1,
        "tab" => 15,
        "space" => 57,
        // With PC keyboard names: «delete» is Delete.
        "backspace" => 14,
        "delete" => 111,
        "left" => 105,
        "right" => 106,
        "up" => 103,
        "down" => 108,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        // Like in Windows, «plus» is the = and + key, without uppercase.
        "plus" => 13,
        "numpaddecimal" => 83,
        "numpadplus" => 78,
        "numpadminus" => 74,
        "numpadmultiply" => 55,
        "numpaddivide" => 98,
        "numpadenter" => 96,
        "insert" => 110,
        "printscreen" => 99,
        "menu" => 127,
        "win" => 125,
        "comma" => 51,
        "period" => 52,
        "slash" => 53,
        "semicolon" => 39,
        "quote" => 40,
        "bracketleft" => 26,
        "bracketright" => 27,
        "backslash" => 43,
        "minus" => 12,
        "equal" => 13,
        "grave" => 41,
        _ => {
            if let Some(n) = key.strip_prefix("numpad").and_then(|n| n.parse::<u32>().ok()) {
                return [82, 79, 80, 81, 75, 76, 77, 71, 72, 73].get(n as usize).copied();
            }
            if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
                return match n {
                    1..=10 => Some(58 + n),
                    11 => Some(87),
                    12 => Some(88),
                    _ => None,
                };
            }
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            return US.iter().find(|k| k.3 == c && (c.is_ascii_lowercase() || c.is_ascii_digit())).map(|k| k.0);
        }
    };
    Some(code)
}

/// The keys and modifier mask of a shortcut, in the order they are pressed.
pub fn modifiers(chord: &KeyChord) -> (Vec<u32>, u32) {
    let mut keys = Vec::new();
    let mut mask = 0;
    for m in &chord.modifiers {
        let (code, bit) = match m {
            Modifier::Ctrl => (KEY_LEFTCTRL, CTRL),
            Modifier::Shift => (KEY_LEFTSHIFT, SHIFT),
            Modifier::Alt => (KEY_LEFTALT, ALT),
            Modifier::Win => (KEY_LEFTMETA, SUPER),
        };
        keys.push(code);
        mask |= bit;
    }
    (keys, mask)
}

/// The XKB name of the keysym for a Unicode character.
fn keysym_name(c: char) -> String {
    format!("U{:04X}", c as u32)
}

/// Characters not in the US layout, most used in Spanish first. They are in the map from the start, because Hyprland only reads a
/// virtual keyboard's map when it becomes active and changing it mid-text forces creating another keyboard; the rest enters when text
/// requests it.
const COMMON: &str = "ñáéíóú¿¡ÑÁÉÍÓÚü€«»—…“”ºª°Ü‘’·çÇàèìòùÀÈÌÒÙâêîôûÂÊÎÔÛäëïöÄËÏÖ";

fn in_layout(c: char) -> bool {
    c != '\0' && US.iter().any(|k| k.3 == c || k.4 == c)
}

pub struct Keymap {
    /// The modifier that AltGr is, or none if there is none to use.
    altgr: Option<u32>,
    /// Where the characters outside the layout go: on the keys that type two characters, with AltGr and then with Shift too.
    places: Vec<Stroke>,
    /// Those characters, each one in the place with its number.
    dynamic: Vec<char>,
    /// When each of them was last typed, counting them: 0, never.
    used: Vec<u64>,
    /// How many of them have been typed.
    typed: u64,
}

impl Default for Keymap {
    fn default() -> Keymap {
        Keymap::new(Some(MOD5))
    }
}

impl Keymap {
    /// A map that has the common characters, with this modifier as AltGr.
    pub fn new(altgr: Option<u32>) -> Keymap {
        let on_each_key = |mods: u32| US.iter().filter(|k| k.4 != '\0').map(move |k| Stroke { code: k.0, mods });
        let places: Vec<Stroke> = altgr.into_iter().flat_map(|altgr| [altgr, altgr | SHIFT]).flat_map(on_each_key).collect();
        let dynamic: Vec<char> = COMMON.chars().take(places.len()).collect();
        Keymap { altgr, places, used: vec![0; dynamic.len()], dynamic, typed: 0 }
    }

    /// The name of the modifier that AltGr is.
    pub fn altgr(&self) -> &'static str {
        match self.altgr {
            Some(MOD5) => "Mod5",
            Some(_) => "Mod3",
            None => "none",
        }
    }

    /// How many characters outside the layout fit in it at once.
    pub fn capacity(&self) -> usize {
        self.places.len()
    }

    /// How to type `c` with the current map.
    pub fn stroke(&self, c: char) -> Option<Stroke> {
        if c != '\0' {
            if let Some(k) = US.iter().find(|k| k.3 == c) {
                return Some(Stroke { code: k.0, mods: 0 });
            }
            if let Some(k) = US.iter().find(|k| k.4 == c) {
                return Some(Stroke { code: k.0, mods: SHIFT });
            }
        }
        self.dynamic.iter().position(|d| *d == c).map(|i| self.places[i])
    }

    fn missing(&self, c: char) -> bool {
        c != '\0' && c != '\r' && self.stroke(c).is_none()
    }

    /// Makes room for the first character of `text`, which is the one that is typed now, if the current map does not have it. The new
    /// map carries what the rest of the text requires, while it fits: so it changes once per text, not once per character. True if it
    /// changed (must be sent, on a new keyboard, before typing).
    ///
    /// The new ones take the place of those that have gone the longest without being typed, and the rest stay where they were. An X11
    /// window does not read each key with the map that it was typed with, but with the one that there is when it gets to it: if what
    /// was typed just before had moved, it would read another character.
    pub fn make_room_for(&mut self, text: &[char]) -> bool {
        let Some(&first) = text.first() else { return false };
        let changes = self.missing(first) && self.capacity() > 0;
        if changes {
            let mut wanted: Vec<char> = Vec::new();
            for &c in text {
                if wanted.len() >= self.capacity() {
                    break;
                }
                if c != '\0' && c != '\r' && !in_layout(c) && !wanted.contains(&c) {
                    wanted.push(c);
                }
            }
            for &c in &wanted {
                if self.dynamic.contains(&c) {
                    continue;
                }
                if self.dynamic.len() < self.capacity() {
                    self.dynamic.push(c);
                    self.used.push(0);
                    continue;
                }
                // Among those that were never typed, the last one, which is the least common.
                let unneeded = (0..self.dynamic.len()).rev().filter(|i| !wanted.contains(&self.dynamic[*i]));
                let Some(place) = unneeded.min_by_key(|i| self.used[*i]) else { break };
                self.dynamic[place] = c;
                self.used[place] = 0;
            }
        }
        if let Some(i) = self.dynamic.iter().position(|d| *d == first) {
            self.typed += 1;
            self.used[i] = self.typed;
        }
        changes
    }

    /// What says that a number comes: Ctrl+Shift+U, and Mod3 with them. Chromium does not look at it, and fcitx5 does and lets the number
    /// go by, which is for the best: what an input method types gets lost in the compositors that are made with wlroots, if the window was
    /// telling it something in the meantime.
    fn number_comes(&self) -> Stroke {
        let aside = if self.altgr == Some(MOD3) { 0 } else { MOD3 };
        Stroke { code: KEY_U, mods: CTRL | SHIFT | aside }
    }

    /// How to type a character by its number, as Chromium takes it in all its versions: what says that it comes, the number and a space.
    pub fn by_number(&self, c: char) -> Vec<Stroke> {
        let number = format!("{:x} ", c as u32);
        let digits = number.chars().filter_map(|digit| US.iter().find(|k| k.3 == digit)).map(|k| Stroke { code: k.0, mods: 0 });
        std::iter::once(self.number_comes()).chain(digits).collect()
    }

    /// If no shortcut of Hyprland (`j/binds`) takes what says that a number comes. One by its code that does not say which, could.
    pub fn numbers_are_free(&self, binds: &serde_json::Value) -> bool {
        let Stroke { code, mods } = self.number_comes();
        let takes_it = |bind: &serde_json::Value| {
            let (name, number) = (bind["key"].as_str().unwrap_or_default(), bind["keycode"].as_u64().unwrap_or(0));
            let is_any = bind["catch_all"].as_bool() == Some(true) || name.is_empty() && number == 0;
            bind["modmask"].as_u64() == Some(mods as u64) && (is_any || name.eq_ignore_ascii_case("u") || number == code as u64 + 8)
        };
        !binds.as_array().is_some_and(|all| all.iter().any(takes_it))
    }

    /// The map in XKB text format.
    pub fn text(&self) -> String {
        let on = |code: u32, mods: u32| {
            let place = self.places.iter().position(|p| *p == Stroke { code, mods });
            place.and_then(|i| self.dynamic.get(i)).map_or_else(|| "NoSymbol".to_string(), |c| keysym_name(*c))
        };
        let mut keys: Vec<(u32, String)> = Vec::new();
        for &(code, low, high, first, second) in US {
            let body = match self.altgr {
                // Its type is written: XKB would choose it by the characters, and with some Shift would not give the one that it has to.
                Some(altgr) if second != '\0' => {
                    let kind = if first.is_ascii_alphabetic() { "FOUR_LEVEL_SEMIALPHABETIC" } else { "FOUR_LEVEL" };
                    format!("type= \"{kind}\", symbols[Group1]= [ {low}, {high}, {}, {} ]", on(code, altgr), on(code, altgr | SHIFT))
                }
                _ if high.is_empty() => format!("[ {low} ]"),
                _ => format!("[ {low}, {high} ]"),
            };
            keys.push((code, body));
        }
        for (code, sym) in EXTRA {
            keys.push((code, format!("[ {sym} ]")));
        }
        if self.altgr.is_some() {
            keys.push((KEY_ALTGR, "[ ISO_Level3_Shift ]".into()));
        }
        let name = crate::brand::TECH;
        let mut out = format!("xkb_keymap {{\nxkb_keycodes \"{name}\" {{\nminimum = 8;\nmaximum = 255;\n");
        for (code, _) in &keys {
            out.push_str(&format!("<I{}> = {};\n", code + 8, code + 8));
        }
        out.push_str(&format!("}};\nxkb_types \"{name}\" {{ include \"complete\" }};\n"));
        out.push_str(&format!("xkb_compatibility \"{name}\" {{ include \"complete\" }};\n"));
        out.push_str(&format!("xkb_symbols \"{name}\" {{\n"));
        for (code, body) in &keys {
            out.push_str(&format!("key <I{}> {{ {body} }};\n", code + 8));
        }
        out.push_str("modifier_map Shift { <I50>, <I62> };\n");
        out.push_str("modifier_map Control { <I37>, <I105> };\n");
        out.push_str("modifier_map Mod1 { <I64> };\n");
        out.push_str("modifier_map Mod4 { <I133>, <I134> };\n");
        if self.altgr.is_some() {
            out.push_str(&format!("modifier_map {} {{ <I{}> }};\n", self.altgr(), KEY_ALTGR + 8));
        }
        out.push_str("};\n};\n");
        out
    }
}

/// The modifier to have as AltGr, by the shortcuts of Hyprland (`j/binds`): one that none of them has, alone or with Shift, which is how
/// the app holds it. A shortcut goes off when its modifiers are the ones that are held, and of one by its code Hyprland 0.56 does not say
/// which key it is. None, if both are taken.
pub fn free_altgr(binds: &serde_json::Value) -> Option<u32> {
    let is_taken = |mods: u32| {
        let has_them = |bind: &serde_json::Value| bind["modmask"].as_u64() == Some(mods as u64) && bind["mouse"].as_bool() != Some(true);
        binds.as_array().is_some_and(|all| all.iter().any(has_them))
    };
    [MOD5, MOD3].into_iter().find(|altgr| !is_taken(*altgr) && !is_taken(altgr | SHIFT))
}

/// If a character does not fit in 16 bits, which is what Chromium keeps of what a key types up to its version 159: it would type another
/// one. Emojis do not.
pub fn is_wide(c: char) -> bool {
    c > '\u{FFFF}'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_uses_the_us_layout() {
        let k = Keymap::default();
        assert_eq!(k.stroke('a'), Some(Stroke { code: 30, mods: 0 }));
        assert_eq!(k.stroke('A'), Some(Stroke { code: 30, mods: SHIFT }));
        assert_eq!(k.stroke('?'), Some(Stroke { code: 53, mods: SHIFT }));
        assert_eq!(k.stroke('\n'), Some(Stroke { code: 28, mods: 0 }));
        assert_eq!(k.stroke(' '), Some(Stroke { code: 57, mods: 0 }));
    }

    /// The code of a real keyboard, and its symbol, which is what the shortcuts of the compositor look for.
    #[test]
    fn print_screen_is_the_one_of_a_real_keyboard() {
        assert_eq!(named("printscreen"), Some(99));
        assert!(Keymap::default().text().contains("key <I107> { [ Print ] };"));
    }

    #[test]
    fn what_is_common_is_in_the_map_from_the_start() {
        let k = Keymap::default();
        assert!(COMMON.chars().chain("ñandú € ¿qué tal? «Él» — Ñ á é í ó ú ü".chars()).all(|c| k.stroke(c).is_some()));
        // With AltGr, on the first key; and with Shift too, once they are all taken.
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 2, mods: MOD5 }));
        assert_eq!(k.stroke('á'), Some(Stroke { code: 3, mods: MOD5 }));
        assert_eq!(k.stroke('Ê'), Some(Stroke { code: 2, mods: MOD5 | SHIFT }));
        assert_eq!(k.stroke('ñ').unwrap().held(), [KEY_ALTGR]);
        assert_eq!(k.stroke('Ê').unwrap().held(), [KEY_LEFTSHIFT, KEY_ALTGR]);
        assert_eq!((k.stroke('A').unwrap().held(), k.stroke('a').unwrap().held()), (vec![KEY_LEFTSHIFT], vec![]));
        // The layout stays under them, and only the keys that type two characters have more.
        let text = k.text();
        assert!(text.contains("key <I10> { type= \"FOUR_LEVEL\", symbols[Group1]= [ 1, exclam, U00F1, U00CA ] };"), "{text}");
        assert!(text.contains("key <I24> { type= \"FOUR_LEVEL_SEMIALPHABETIC\", symbols[Group1]= [ q, Q, U00D3, NoSymbol ] };"), "{text}");
        assert!(text.contains("key <I61> { type= \"FOUR_LEVEL\", symbols[Group1]= [ slash, question, U00C2, NoSymbol ] };"), "{text}");
        assert!(text.contains("key <I23> { [ Tab, ISO_Left_Tab ] };") && text.contains("key <I65> { [ space ] };"), "{text}");
        assert!(text.contains("key <I92> { [ ISO_Level3_Shift ] };") && text.contains("modifier_map Mod5 { <I92> };"), "{text}");
        assert!(text.contains("modifier_map Control { <I37>, <I105> };"));
    }

    /// Up to its version 159, Chromium throws away a key that is on none of the keyboards that it knows, with what it types. All the
    /// programs that are made with it, too, and those stay in the old ones for years.
    #[test]
    fn what_is_not_in_the_layout_goes_on_a_key_that_every_program_knows() {
        let mut k = Keymap::default();
        let more: String = ('α'..='ω').chain('а'..='я').chain('぀'..='ゟ').collect();
        for text in [COMMON, &more, COMMON] {
            let text: Vec<char> = text.chars().collect();
            for (i, c) in text.iter().enumerate() {
                k.make_room_for(&text[i..]);
                let code = k.stroke(*c).unwrap().code;
                assert!(matches!(code, 2..=13 | 16..=27 | 30..=41 | 43..=53), "{c} is on key {code}");
            }
        }
    }

    #[test]
    fn the_rest_of_a_text_gets_room_at_once() {
        let mut k = Keymap::default();
        let free = k.capacity() - COMMON.chars().count();
        // First, where there was nothing.
        let first: Vec<char> = (0..free as u32).map(|i| char::from_u32(0x4E00 + i).unwrap()).collect();
        assert!(k.make_room_for(&first));
        assert!(first.iter().chain(&COMMON.chars().collect::<Vec<_>>()).all(|c| k.stroke(*c).is_some()));
        assert_eq!(k.stroke(first[free - 1]), Some(Stroke { code: 53, mods: MOD5 | SHIFT }));
        // Then, where the least common ones were, of those that nobody had typed. The others do not move.
        first.iter().for_each(|c| assert!(!k.make_room_for(&[*c])));
        let (last, before) = (k.stroke('Ö'), k.stroke('Ï'));
        let text: Vec<char> = "ßx łß".chars().collect();
        assert!(k.make_room_for(&text));
        assert_eq!((k.stroke('ß'), k.stroke('ł')), (last, before));
        assert_eq!((k.stroke('Ö'), k.stroke('Ï')), (None, None));
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 2, mods: MOD5 }));
        assert!(k.text().contains("U00DF") && !k.text().contains("U00D6"), "{}", k.text());
        // What can already be typed does not change the map.
        assert!(!k.make_room_for(&text));
        assert!(!k.make_room_for(&['x', 'Ж']));
        assert!(!k.make_room_for(&[]));
    }

    /// An X11 window looks for a key in the map that there is when it gets to it, which can already be the next one. What was typed just
    /// before has to be the same in both.
    #[test]
    fn a_new_map_leaves_what_was_just_typed_where_it_was() {
        let some = "¿Qué? 🇪🇸🇫🇷🇪🇸 ñandú «ß» 🐶🐱🐭🐹🐰🦊🐻🐼🐨🐯🦁🐮 ¡Ángel! 🍎🍌🍇🍓🥑🌶🍕🍩🍪🎂🍫🍿 5 €";
        let text: Vec<char> = some.chars().chain('一'..='丿').chain(some.chars()).collect();
        let mut k = Keymap::default();
        let (mut typed, mut maps) = (Vec::new(), 0);
        // As the app does it: in pieces of eight, and each character in its turn.
        for piece in text.chunks(8) {
            for i in 0..piece.len() {
                maps += k.make_room_for(&piece[i..]) as usize;
                for (c, stroke) in typed.iter().rev().take(k.capacity() - 8) {
                    assert_eq!(k.stroke(*c), Some(*stroke), "{c} before {:?}", piece[i]);
                }
                typed.push((piece[i], k.stroke(piece[i]).unwrap()));
            }
        }
        assert!(maps > 3, "{maps}");
    }

    #[test]
    fn a_long_text_takes_the_map_in_turns() {
        let mut k = Keymap::default();
        let room = k.capacity();
        assert_eq!(room, 94, "two for each of the keys that type two characters");
        let many: Vec<char> = (0..200).map(|i| char::from_u32(0x4E00 + i).unwrap()).collect();
        // It fits what there is room for, and the rest waits for another map.
        assert!(k.make_room_for(&many));
        assert!(k.stroke(many[room - 1]).is_some());
        assert_eq!(k.stroke(many[room]), None);
        assert!(k.make_room_for(&many[room..]));
        assert!(k.stroke(many[room]).is_some());
        assert_eq!(k.stroke(many[0]), None);
        // What is missing in the remaining text keeps its place even if it was already there.
        let mut k = Keymap::default();
        let text: Vec<char> = "Ωñ".chars().collect();
        assert!(k.make_room_for(&text));
        assert!(k.stroke('ñ').is_some());
    }

    /// Hyprland compares the modifiers that are down with the ones of each shortcut, and they have to be the same.
    #[test]
    fn a_shortcut_with_altgr_does_not_go_off_with_what_is_typed() {
        let bind = |modmask: u32, key: &str| serde_json::json!({"modmask": modmask, "key": key, "keycode": 0, "mouse": key.starts_with("mouse:"), "submap": ""});
        // As in Omarchy: by code in Lua, which says neither its key nor its code, with Super and alone; by name; and of the mouse.
        let usual = [bind(64, ""), bind(0, ""), bind(1, ""), bind(0, "XF86AudioMicMute"), bind(5, "u"), bind(64 | MOD5, "h"), bind(MOD5, "mouse:272")];
        let with = |more: &[serde_json::Value]| free_altgr(&serde_json::Value::Array([&usual, more].concat()));
        assert_eq!(with(&[]), Some(MOD5));
        for of_altgr in [bind(MOD5, "h"), bind(MOD5 | SHIFT, "H"), bind(MOD5, ""), bind(MOD5, "ntilde")] {
            let other = with(std::slice::from_ref(&of_altgr));
            assert_eq!(other, Some(MOD3), "{of_altgr}");
            let k = Keymap::new(other);
            assert_eq!(k.stroke('ñ'), Some(Stroke { code: 2, mods: MOD3 }));
            assert_eq!(k.stroke('Ê').unwrap().held(), [KEY_LEFTSHIFT, KEY_ALTGR]);
            assert!(k.text().contains("modifier_map Mod3 { <I92> };") && !k.text().contains("Mod5"), "{}", k.text());
            // With none left, better a letter that is missing than a shortcut that goes off.
            assert_eq!(with(&[of_altgr, bind(MOD3 | SHIFT, "x")]), None);
        }
        let mut k = Keymap::new(None);
        assert!(!k.make_room_for(&['ñ']) && k.stroke('ñ').is_none() && k.stroke('A').is_some());
        assert!(k.text().contains("key <I38> { [ a, A ] };") && !k.text().contains("<I92>"), "{}", k.text());
    }

    /// Of what a key types, Chromium keeps 16 bits up to its version 159: of an emoji, another character.
    #[test]
    fn an_emoji_can_go_by_its_number() {
        assert_eq!("🦊€\u{FE0F}ñ😀a".chars().map(is_wide).collect::<Vec<_>>(), [true, false, false, false, true, false]);
        // Ctrl+Shift+U, 1f98a and a space.
        let typed: Vec<(u32, u32)> = Keymap::default().by_number('🦊').iter().map(|s| (s.code, s.mods)).collect();
        assert_eq!((typed[0].0, typed[0].1 & (CTRL | SHIFT)), (22, CTRL | SHIFT));
        assert_eq!(typed[1..], [(2, 0), (33, 0), (10, 0), (9, 0), (30, 0), (57, 0)]);
    }

    /// What an input method types gets lost in the compositors that are made with wlroots, if the window was telling it something. fcitx5
    /// compares its shortcuts with all the modifiers of these; Chromium, with Ctrl and Shift.
    #[test]
    fn a_number_is_for_the_window_and_not_for_its_input_method() {
        for (altgr, and_more) in [(Some(MOD5), MOD3), (None, MOD3), (Some(MOD3), 0)] {
            let begins = Keymap::new(altgr).by_number('🦊')[0];
            // It still is a U: with AltGr it would be another character.
            assert_eq!((begins.mods, begins.mods & altgr.unwrap_or(0)), (CTRL | SHIFT | and_more, 0), "{altgr:?}");
        }
    }

    #[test]
    fn a_number_does_not_set_off_a_shortcut() {
        let bind = |modmask: u32, key: &str, keycode: u32| serde_json::json!({"modmask": modmask, "key": key, "keycode": keycode, "mouse": false, "catch_all": false});
        for (k, mods, not_its_own) in [(Keymap::default(), CTRL | SHIFT | MOD3, CTRL | SHIFT), (Keymap::new(Some(MOD3)), CTRL | SHIFT, CTRL | SHIFT | MOD3)] {
            let with = |more: &[serde_json::Value]| {
                let others = [bind(mods, "t", 0), bind(mods, "", 38), bind(not_its_own, "u", 0), bind(CTRL, "u", 0), bind(SUPER, "", 0), bind(0, "", 0)];
                k.numbers_are_free(&serde_json::Value::Array([&others, more].concat()))
            };
            assert!(with(&[]));
            // By its name, by its code, by one that is not said, and any key.
            let any = serde_json::json!({"modmask": mods, "key": "", "keycode": 0, "mouse": false, "catch_all": true});
            for taken in [bind(mods, "U", 0), bind(mods, "", 30), bind(mods, "", 0), any] {
                assert!(!with(std::slice::from_ref(&taken)), "{taken}");
            }
        }
    }

    #[test]
    fn named_keys() {
        assert_eq!(named("return"), Some(28));
        assert_eq!(named("backspace"), Some(14));
        assert_eq!(named("delete"), Some(111));
        assert_eq!(named("f5"), Some(63));
        assert_eq!(named("f11"), Some(87));
        assert_eq!(named("numpad0"), Some(82));
        assert_eq!(named("numpad9"), Some(73));
        assert_eq!(named("a"), Some(30));
        assert_eq!(named("7"), Some(8));
        assert_eq!(named("win"), Some(125));
        assert_eq!(named("f13"), None);
        assert_eq!(named("ñ"), None);
    }
}
