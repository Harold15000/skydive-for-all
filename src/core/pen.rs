//! What the marks on the screen are drawn with: the colour and the thickness that the user has chosen.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    /// Red, green and blue.
    pub color: [u8; 3],
    /// The thickness of a line, in points.
    pub width: f64,
}

/// The colours with a name, the usual one first.
pub const COLORS: [(&str, [u8; 3]); 5] = [
    ("red", [255, 59, 48]),
    ("yellow", [255, 196, 0]),
    ("green", [25, 179, 91]),
    ("blue", [23, 135, 255]),
    ("orange", [255, 106, 10]),
];

/// From a line that is only just seen to one that is seen from the sofa.
pub const WIDTHS: std::ops::RangeInclusive<f64> = 2.0..=11.0;

/// A colour in hexadecimal: `#ff3b30`.
pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl Default for Pen {
    fn default() -> Pen {
        Pen { color: COLORS[0].1, width: 3.5 }
    }
}

impl Pen {
    /// A name, or six hexadecimal digits (without `#`, which starts a comment in the settings file).
    pub fn parse_color(value: &str) -> Option<[u8; 3]> {
        if let Some((_, color)) = COLORS.iter().find(|(name, _)| name.eq_ignore_ascii_case(value)) {
            return Some(*color);
        }
        let hex = value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit());
        let number = hex.then(|| u32::from_str_radix(value, 16).ok()).flatten()?;
        let [_, r, g, b] = number.to_be_bytes();
        Some([r, g, b])
    }

    pub fn parse_width(value: &str) -> Option<f64> {
        value.replace(',', ".").parse::<f64>().ok().filter(|w| WIDTHS.contains(w))
    }

    /// The colour, as the settings file writes it.
    pub fn color_word(&self) -> String {
        match COLORS.iter().find(|(_, color)| *color == self.color) {
            Some((name, _)) => name.to_string(),
            None => hex(self.color)[1..].to_string(),
        }
    }

    /// Whether what is written on top of the colour has to be dark.
    pub fn is_light(&self) -> bool {
        let [r, g, b] = self.color.map(f64::from);
        0.299 * r + 0.587 * g + 0.114 * b > 170.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_have_a_name_or_a_number() {
        for (name, color) in COLORS {
            assert_eq!(Pen::parse_color(name), Some(color));
            assert_eq!(Pen { color, width: 5.0 }.color_word(), name);
        }
        assert_eq!(Pen::parse_color("Green"), Some([25, 179, 91]));
        let own = Pen { color: Pen::parse_color("0a141E").unwrap(), width: 5.0 };
        assert_eq!((own.color, own.color_word().as_str()), ([10, 20, 30], "0a141e"));
        for wrong in ["", "#ff0000", "ff00", "ff00000", "+f0000", "ñññ", "pink"] {
            assert_eq!(Pen::parse_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_line_is_never_too_thin_nor_too_thick() {
        assert_eq!(Pen::parse_width("3.5"), Some(3.5));
        assert_eq!(Pen::parse_width("6,5"), Some(6.5));
        for wrong in ["", "1", "12", "NaN", "inf", "thick"] {
            assert_eq!(Pen::parse_width(wrong), None, "{wrong}");
        }
        assert!(WIDTHS.contains(&Pen::default().width));
    }

    #[test]
    fn only_on_yellow_the_letters_are_dark() {
        let light: Vec<&str> = COLORS.iter().filter(|(_, color)| Pen { color: *color, width: 5.0 }.is_light()).map(|(n, _)| *n).collect();
        assert_eq!(light, ["yellow"]);
    }
}
