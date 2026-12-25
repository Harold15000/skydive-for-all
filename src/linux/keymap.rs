//! The keymap of the virtual keyboard: a US layout on its evdev codes (like a real keyboard, so that the shortcuts of
//! the apps work), plus the characters that are not in it (á, ñ, €, emojis…), two per code, on codes that the keymap
//! of the compositor leaves without a symbol. When a text has new characters, the keymap is made again and goes in a
//! new keyboard.

use crate::core::commands::{KeyChord, Modifier};

/// Masks for real XKB modifiers (Shift, Control, Mod1 = Alt, Mod4 = Super).
pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
pub const SUPER: u32 = 64;

pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_LEFTMETA: u32 = 125;
pub const KEY_ENTER: u32 = 28;
pub const KEY_TAB: u32 = 15;
pub const KEY_ESC: u32 = 1;
pub const KEY_RIGHTCTRL: u32 = 97;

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

/// The highest evdev code that fits in XKB (255 − 8).
const HIGHEST: u32 = 247;

/// Evdev codes with no symbol in the us, es and latam layouts of xkeyboard-config (with `xkbcli compile-keymap`), for
/// when the compositor map cannot be read. Hyprland looks up shortcuts by the symbol the code has in its own map, not
/// the virtual keyboard's: a character in a code with a symbol (XF86AudioMicMute, XF86Calculator…) triggers that
/// key's shortcut and does not type.
pub const FALLBACK_FREE: [u32; 14] = [89, 95, 112, 124, 141, 146, 160, 170, 175, 176, 211, 214, 222, 240];

/// The two levels of a code: without and with uppercase.
pub const BOTH_LEVELS: [bool; 2] = [false, true];

/// A press: the evdev code and whether it has uppercase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub code: u32,
    pub shift: bool,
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

/// Characters not in the US layout, most used in Spanish first. Those that fit go in the map from the start, because
/// Hyprland only reads a virtual keyboard's map when it becomes active and changing it mid-text forces creating
/// another keyboard; the rest enters when text requests it.
const COMMON: &str = "ñáéíóú¿¡ÑÁÉÍÓÚü€«»—…“”ºª°Ü‘’·çÇàèìòùÀÈÌÒÙâêîôûÂÊÎÔÛäëïöÄËÏÖ";

fn in_layout(c: char) -> bool {
    c != '\0' && US.iter().any(|k| k.3 == c || k.4 == c)
}

/// A code that the app can use for a character: fits in XKB and is not from the distribution or extra keys.
fn is_spare(code: u32) -> bool {
    (1..=HIGHEST).contains(&code) && !US.iter().any(|k| k.0 == code) && !EXTRA.iter().any(|k| k.0 == code)
}

pub struct Keymap {
    /// The evdev codes for characters outside the distribution.
    slots: Vec<u32>,
    /// The levels usable in those codes, in order: false for no shift, true for shift.
    levels: Vec<bool>,
    /// Those characters: the i goes in `slots[i / niveles]`, at level `levels[i % niveles]`.
    dynamic: Vec<char>,
    /// When each of them was last typed, counting them: 0, never.
    used: Vec<u64>,
    /// How many of them have been typed.
    typed: u64,
}

impl Default for Keymap {
    fn default() -> Keymap {
        Keymap::new(FALLBACK_FREE.to_vec(), &BOTH_LEVELS)
    }
}

impl Keymap {
    /// A map with characters in `free` (codes without a symbol in the compositor map) and in `levels`, with the
    /// common ones that fit.
    pub fn new(free: Vec<u32>, levels: &[bool]) -> Keymap {
        let mut slots: Vec<u32> = free.into_iter().filter(|c| is_spare(*c)).collect();
        slots.sort_unstable();
        slots.dedup();
        let mut keymap = Keymap { slots, levels: levels.to_vec(), dynamic: Vec::new(), used: Vec::new(), typed: 0 };
        keymap.levels.dedup();
        keymap.dynamic = COMMON.chars().take(keymap.capacity()).collect();
        keymap.used = vec![0; keymap.dynamic.len()];
        keymap
    }

    /// How many codes it has for characters outside the distribution.
    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// The levels it uses in those codes (false for no shift, true for shift).
    pub fn levels(&self) -> &[bool] {
        &self.levels
    }

    /// The codes and levels for characters outside the distribution, in one line.
    pub fn describe(&self) -> String {
        let codes: Vec<String> = self.slots.iter().map(u32::to_string).collect();
        let levels: Vec<&str> = self.levels.iter().map(|shift| if *shift { "with shift" } else { "without shift" }).collect();
        format!(
            "free codes: {} ({}); levels: {}; room for {} characters",
            self.slots.len(),
            codes.join(" "),
            if levels.is_empty() { "none".to_string() } else { levels.join(" and ") },
            self.capacity()
        )
    }

    fn capacity(&self) -> usize {
        self.slots.len() * self.levels.len()
    }

    /// How to type `c` with the current map.
    pub fn stroke(&self, c: char) -> Option<Stroke> {
        if c != '\0' {
            if let Some(k) = US.iter().find(|k| k.3 == c) {
                return Some(Stroke { code: k.0, shift: false });
            }
            if let Some(k) = US.iter().find(|k| k.4 == c) {
                return Some(Stroke { code: k.0, shift: true });
            }
        }
        let per_code = self.levels.len();
        self.dynamic.iter().position(|d| *d == c).map(|i| Stroke { code: self.slots[i / per_code], shift: self.levels[i % per_code] })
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

    /// The map in XKB text format.
    pub fn text(&self) -> String {
        let mut keys: Vec<(u32, String)> = Vec::new();
        for &(code, low, high, _, _) in US {
            let syms = if high.is_empty() { low.to_string() } else { format!("{low}, {high}") };
            keys.push((code, format!("[ {syms} ]")));
        }
        for (code, sym) in EXTRA {
            keys.push((code, format!("[ {sym} ]")));
        }
        // Two fixed levels: shift gives the second, regardless of the character. The unused level stays empty.
        if !self.levels.is_empty() {
            for (i, chars) in self.dynamic.chunks(self.levels.len()).enumerate() {
                let mut syms = [String::from("NoSymbol"), String::from("NoSymbol")];
                for (c, shift) in chars.iter().zip(&self.levels) {
                    syms[*shift as usize] = keysym_name(*c);
                }
                keys.push((self.slots[i], format!("type= \"TWO_LEVEL\", symbols[Group1]= [ {}, {} ]", syms[0], syms[1])));
            }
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
        out.push_str("};\n};\n");
        out
    }
}

/// If an XKB map in text is one of the app (`Keymap::text`), perhaps copied by another program.
pub fn is_ours(keymap: &str) -> bool {
    keymap.contains(concat!("xkb_keycodes \"", tech_name!(), "\""))
}

/// The part of an XKB text map that starts at the `name` section, up to the next section.
fn section<'a>(keymap: &'a str, name: &str) -> Option<&'a str> {
    let start = keymap.find(name)?;
    let rest = &keymap[start + name.len()..];
    let end = ["xkb_keycodes", "xkb_types", "xkb_compat", "xkb_symbols", "xkb_geometry"]
        .iter()
        .filter_map(|n| rest.find(n))
        .min()
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// The evdev codes that a text XKB map (from the compositor) leaves without any symbol, which the app can use. Empty
/// if the text is unreadable.
pub fn free_codes(keymap: &str) -> Vec<u32> {
    use std::collections::{HashMap, HashSet};
    let (Some(keycodes), Some(symbols)) = (section(keymap, "xkb_keycodes"), section(keymap, "xkb_symbols")) else {
        return Vec::new();
    };
    fn name_of(line: &str) -> Option<(String, &str)> {
        let (_, rest) = line.split_once('<')?;
        let (name, rest) = rest.split_once('>')?;
        Some((name.to_string(), rest))
    }
    let mut codes: HashMap<String, u32> = HashMap::new();
    let mut aliases: HashMap<String, String> = HashMap::new();
    for line in keycodes.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("alias") {
            if let Some((alias, r)) = name_of(rest) {
                if let Some((real, _)) = name_of(r) {
                    aliases.insert(alias, real);
                }
            }
        } else if line.starts_with('<') {
            if let Some((name, r)) = name_of(line) {
                if let Ok(code) = r.trim_start_matches([' ', '\t', '=']).trim_end_matches(';').trim().parse::<u32>() {
                    codes.insert(name, code);
                }
            }
        }
    }
    if codes.is_empty() {
        return Vec::new();
    }
    let mut used: HashSet<u32> = HashSet::new();
    let mut rest = symbols;
    while let Some(at) = rest.find("key <") {
        rest = &rest[at + 5..];
        let Some(close) = rest.find('>') else { break };
        let name = &rest[..close];
        let (Some(open), Some(end)) = (rest.find('{'), rest.find('}')) else { break };
        if end < open {
            break;
        }
        let body = &rest[open + 1..end];
        let has_symbol = body.split('[').skip(1).any(|list| {
            list.split(']').next().unwrap_or("").split(',').map(str::trim).any(|s| !s.is_empty() && s != "NoSymbol")
        });
        if has_symbol {
            let real = aliases.get(name).map_or(name, String::as_str);
            if let Some(code) = codes.get(real) {
                used.insert(*code);
            }
        }
        rest = &rest[end..];
    }
    (9..=HIGHEST + 8).filter(|code| !used.contains(code)).map(|code| code - 8).filter(|code| is_spare(*code)).collect()
}

/// What Hyprland shortcuts leave for characters outside the distribution.
#[derive(Debug, PartialEq, Eq)]
pub struct BindRoom {
    /// The levels that no shortcut can take: false without caps, true with them.
    pub levels: Vec<bool>,
    /// The evdev codes with a dedicated shortcut (the `code:N` entries in the classic configuration).
    pub codes: Vec<u32>,
}

/// Reads the Hyprland shortcut list (`j/binds`). Characters are in codes without a symbol in their map, and Hyprland
/// 0.56 stores each shortcut by configuration code in Lua (`code:N`) as the pair (NoSymbol, N): when comparing, it
/// only needs the symbol to match, so a key without a symbol triggers all code-based shortcuts that have its same
/// modifiers (`KeybindManager.cpp`). In the list, they appear with an empty key and code 0. A level with one of them
/// in its modifiers (none, or Shift) is not used. Blocked modifiers do not count.
pub fn bind_room(binds: &serde_json::Value) -> BindRoom {
    let mut taken = [false, false];
    let mut codes = Vec::new();
    for bind in binds.as_array().into_iter().flatten() {
        if bind["mouse"].as_bool().unwrap_or(false) || bind["catch_all"].as_bool().unwrap_or(false) {
            continue;
        }
        let keycode = bind["keycode"].as_u64().unwrap_or(0) as u32;
        if keycode > 8 {
            codes.push(keycode - 8);
        } else if bind["key"].as_str().is_some_and(str::is_empty) {
            match bind["modmask"].as_u64() {
                Some(0) => taken[0] = true,
                Some(m) if m == SHIFT as u64 => taken[1] = true,
                _ => {}
            }
        }
    }
    let levels = BOTH_LEVELS.into_iter().filter(|shift| !taken[*shift as usize]).collect();
    BindRoom { levels, codes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_uses_the_us_layout() {
        let k = Keymap::default();
        assert_eq!(k.stroke('a'), Some(Stroke { code: 30, shift: false }));
        assert_eq!(k.stroke('A'), Some(Stroke { code: 30, shift: true }));
        assert_eq!(k.stroke('?'), Some(Stroke { code: 53, shift: true }));
        assert_eq!(k.stroke('\n'), Some(Stroke { code: 28, shift: false }));
        assert_eq!(k.stroke(' '), Some(Stroke { code: 57, shift: false }));
    }

    /// The code of a real keyboard, and its symbol, which is what the shortcuts of the compositor look for.
    #[test]
    fn print_screen_is_the_one_of_a_real_keyboard() {
        assert_eq!(named("printscreen"), Some(99));
        assert!(Keymap::default().text().contains("key <I107> { [ Print ] };"));
    }

    #[test]
    fn spanish_is_in_the_map_from_the_start() {
        let k = Keymap::default();
        // Two per code: the second, with caps.
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 89, shift: false }));
        assert_eq!(k.stroke('á'), Some(Stroke { code: 89, shift: true }));
        for c in "ñandú € ¿qué tal? «Él» — Ñ á é í ó ú ü".chars() {
            assert!(k.stroke(c).is_some(), "{c}");
        }
        let text = k.text();
        assert!(text.contains("key <I97> { type= \"TWO_LEVEL\", symbols[Group1]= [ U00F1, U00E1 ] };"), "{text}");
        assert!(text.contains("key <I38> { [ a, A ] };"));
        assert!(text.contains("modifier_map Control { <I37>, <I105> };"));
    }

    #[test]
    fn the_rest_of_a_text_gets_room_at_once() {
        let mut k = Keymap::default();
        let text: Vec<char> = "ßx łß Ω".chars().collect();
        assert!(k.make_room_for(&text));
        // Where the least common ones were, which nobody had typed. The others do not move.
        assert_eq!(k.stroke('ß'), Some(Stroke { code: 240, shift: true }));
        assert_eq!(k.stroke('ł'), Some(Stroke { code: 240, shift: false }));
        assert_eq!(k.stroke('Ω'), Some(Stroke { code: 222, shift: true }));
        assert_eq!((k.stroke('’'), k.stroke('‘'), k.stroke('Ü')), (None, None, None));
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 89, shift: false }));
        // What can already be typed does not change the map.
        assert!(!k.make_room_for(&text));
        assert!(!k.make_room_for(&['x', 'Ж']));
        assert!(!k.make_room_for(&[]));
        assert!(k.text().contains("key <I230> { type= \"TWO_LEVEL\", symbols[Group1]= [ U00B0, U03A9 ] };"), "{}", k.text());
    }

    /// An X11 window looks for a key in the map that there is when it gets to it, which can already be the next one. What was typed just
    /// before has to be the same in both.
    #[test]
    fn a_new_map_leaves_what_was_just_typed_where_it_was() {
        let text: Vec<char> = "¿Qué? 🇪🇸🇫🇷🇪🇸 ñandú «ß» 🐶🐱🐭🐹🐰🦊🐻🐼🐨🐯🦁🐮 ¡Ángel! 🍎🍌🍇🍓🥑🌶🍕🍩🍪🎂🍫🍿 5 €".chars().collect();
        for levels in [&BOTH_LEVELS[..], &[true]] {
            let mut k = Keymap::new(FALLBACK_FREE.to_vec(), levels);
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
    }

    #[test]
    fn a_long_text_takes_the_map_in_turns() {
        let mut k = Keymap::default();
        let room = FALLBACK_FREE.len() * 2;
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

    #[test]
    fn only_codes_without_a_symbol_in_the_compositor_map_are_used() {
        // The Omarchy (latam) map, extracted with `xkbcli compile-keymap --layout latam` (xkeyboard-config, MIT).
        let latam = include_str!("testdata/latam.xkb");
        assert_eq!(free_codes(latam), FALLBACK_FREE.to_vec());
        // A manual map: with aliases, NoSymbol, and keys on multiple lines.
        let small = "xkb_keymap {\nxkb_keycodes \"test\" {\n\tminimum = 8;\n\tmaximum = 255;\n\t<ESC> = 9;\n\t<I97> = 97;\n\
\t<I149> = 149;\n\t<I198> = 198;\n\t<FK21> = 199;\n\talias <MICM> = <I198>;\n\tindicator 1 = \"Caps Lock\";\n};\n\
xkb_types \"complete\" { };\nxkb_compatibility \"complete\" { };\nxkb_symbols \"pc+us\" {\n\
\tkey <ESC> {\t[ Escape ] };\n\tkey <I149> {\t[ NoSymbol ] };\n\tkey <MICM> {\t[ XF86AudioMicMute ] };\n\
\tkey <FK21> {\n\t\ttype= \"ONE_LEVEL\",\n\t\tsymbols[Group1]= [ XF86TouchpadToggle ]\n\t};\n\
\tmodifier_map Mod4 { <I149> };\n};\n};\n";
        let free = free_codes(small);
        assert!(free.contains(&89) && free.contains(&141), "{free:?}");
        assert!(!free.contains(&190) && !free.contains(&191), "{free:?}");
        assert!(!free.contains(&1), "Esc belongs to the layout");
        assert_eq!(free_codes("not a map"), Vec::<u32>::new());
        // The map of the app keyboard is not the compositor's.
        assert!(is_ours(&Keymap::default().text()));
        assert!(!is_ours(latam));
        // With the compositor's free codes, the map uses them in order.
        let k = Keymap::new(vec![141, 89, 1, 300], &BOTH_LEVELS);
        assert_eq!(k.slots(), 2);
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 89, shift: false }));
    }

    #[test]
    fn a_level_that_a_bind_by_code_could_take_is_not_used() {
        // Like in Omarchy: Lua shortcuts by code (empty key, code 0), with Super and nothing else; one by name with
        // nothing else, one from the mouse, and one from the classic configuration code.
        let binds = serde_json::json!([
            {"modmask": 64, "key": "", "keycode": 0, "mouse": false, "catch_all": false, "submap": ""},
            {"modmask": 0, "key": "", "keycode": 0, "mouse": false, "catch_all": false, "submap": ""},
            {"modmask": 0, "key": "XF86AudioMicMute", "keycode": 0, "mouse": false, "catch_all": false, "submap": ""},
            {"modmask": 1, "key": "mouse:272", "keycode": 0, "mouse": true, "catch_all": false, "submap": ""},
            {"modmask": 1, "key": "", "keycode": 105, "mouse": false, "catch_all": false, "submap": ""}
        ]);
        let room = bind_room(&binds);
        assert_eq!(room, BindRoom { levels: vec![true], codes: vec![97] });
        // Uppercase only: one character per code, on the second level.
        let k = Keymap::new(FALLBACK_FREE.to_vec(), &room.levels);
        assert_eq!(k.stroke('ñ'), Some(Stroke { code: 89, shift: true }));
        assert_eq!(k.stroke('á'), Some(Stroke { code: 95, shift: true }));
        assert!(k.text().contains("key <I97> { type= \"TWO_LEVEL\", symbols[Group1]= [ NoSymbol, U00F1 ] };"), "{}", k.text());
        let mut k = k;
        let many: Vec<char> = (0..40).map(|i| char::from_u32(0x4E00 + i).unwrap()).collect();
        assert!(k.make_room_for(&many));
        assert!(k.stroke(many[13]).is_some());
        assert_eq!(k.stroke(many[14]), None);
        // Without such shortcuts, both levels; with both taken, none.
        assert_eq!(bind_room(&serde_json::json!([])).levels, BOTH_LEVELS.to_vec());
        let both = serde_json::json!([{"modmask": 0, "key": "", "keycode": 0}, {"modmask": 1, "key": "", "keycode": 0}]);
        let k = Keymap::new(FALLBACK_FREE.to_vec(), &bind_room(&both).levels);
        assert_eq!(k.stroke('ñ'), None);
        assert!(k.text().contains("key <I38> { [ a, A ] };"));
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
