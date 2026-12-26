//! What the marks on the screen are drawn with when a drawing does not say otherwise, as the user has chosen it: in the settings or
//! by asking for it («the lines in green and thicker»).

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    /// Red, green and blue.
    pub color: [u8; 3],
    /// The thickness of a line, in points.
    pub width: f64,
    /// How big the letters are: 1 is the usual size.
    pub text: f64,
    /// How long a drawing stays, in seconds.
    pub seconds: f64,
    /// A drawing goes with what it points at when the page scrolls or the window moves.
    pub follows: bool,
}

/// The colours that can be chosen by name in the settings, the usual one first: the blue of the app.
pub const COLORS: [(&str, [u8; 3]); 5] = [
    ("blue", [15, 111, 255]),
    ("red", [255, 59, 48]),
    ("yellow", [255, 196, 0]),
    ("green", [25, 179, 91]),
    ("orange", [255, 106, 10]),
];

/// The rest of the ones that have a name when they are asked for in words, and how the model can write the first ones in the
/// language of the user.
const NAMES: [(&str, [u8; 3]); 52] = [
    ("azul", COLORS[0].1),
    ("rojo", COLORS[1].1),
    ("amarillo", COLORS[2].1),
    ("verde", COLORS[3].1),
    ("naranja", COLORS[4].1),
    ("white", [255, 255, 255]),
    ("blanco", [255, 255, 255]),
    ("black", [16, 16, 18]),
    ("negro", [16, 16, 18]),
    ("gray", [142, 142, 147]),
    ("grey", [142, 142, 147]),
    ("gris", [142, 142, 147]),
    ("silver", [199, 199, 204]),
    ("pink", [255, 105, 180]),
    ("rosa", [255, 105, 180]),
    ("fuchsia", [235, 40, 170]),
    ("fucsia", [235, 40, 170]),
    ("magenta", [235, 40, 170]),
    ("purple", [160, 80, 230]),
    ("violet", [160, 80, 230]),
    ("morado", [160, 80, 230]),
    ("violeta", [160, 80, 230]),
    ("lila", [190, 140, 245]),
    ("lilac", [190, 140, 245]),
    ("lavender", [190, 140, 245]),
    ("indigo", [88, 86, 214]),
    ("brown", [162, 110, 60]),
    ("marron", [162, 110, 60]),
    ("marrón", [162, 110, 60]),
    ("beige", [225, 205, 165]),
    ("cyan", [50, 200, 240]),
    ("cian", [50, 200, 240]),
    ("celeste", [120, 200, 255]),
    ("lightblue", [120, 200, 255]),
    ("skyblue", [120, 200, 255]),
    ("turquoise", [30, 205, 190]),
    ("turquesa", [30, 205, 190]),
    ("teal", [0, 150, 145]),
    ("lime", [150, 225, 40]),
    ("lightgreen", [130, 225, 130]),
    ("darkgreen", [0, 110, 55]),
    ("olive", [130, 130, 30]),
    ("mint", [120, 230, 190]),
    ("navy", [20, 45, 130]),
    ("darkblue", [20, 45, 130]),
    ("darkred", [160, 20, 20]),
    ("maroon", [130, 20, 40]),
    ("granate", [130, 20, 40]),
    ("coral", [255, 127, 90]),
    ("salmon", [255, 140, 120]),
    ("gold", [230, 175, 40]),
    ("dorado", [230, 175, 40]),
];

/// From a line that is only just seen to one that is seen from the sofa.
pub const WIDTHS: std::ops::RangeInclusive<f64> = 2.0..=11.0;
/// From small print to letters that are read from the sofa.
pub const TEXTS: std::ops::RangeInclusive<f64> = 0.7..=3.0;
/// From a glance to ten minutes.
pub const SECONDS: std::ops::RangeInclusive<f64> = 2.0..=600.0;

/// Where «thicker», «bigger» and «longer» go from each value, and back.
const WIDTH_STEPS: [f64; 5] = [2.0, 3.5, 5.5, 8.0, 11.0];
const TEXT_STEPS: [f64; 6] = [0.7, 1.0, 1.3, 1.7, 2.2, 3.0];
const SECONDS_STEPS: [f64; 7] = [2.0, 4.0, 8.0, 20.0, 60.0, 180.0, 600.0];

/// A colour in hexadecimal: `#ff3b30`.
pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A colour as it is asked for in words: any name it knows, or six hexadecimal digits with or without `#`.
pub fn any_color(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().trim_start_matches('#').to_lowercase().replace([' ', '-', '_'], "");
    Pen::parse_color(&value).or_else(|| NAMES.iter().find(|(name, _)| *name == value).map(|(_, color)| *color))
}

/// Whether what is written on top of a colour has to be dark.
pub fn is_light([r, g, b]: [u8; 3]) -> bool {
    0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b) > 170.0
}

/// How much of something is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    To(f64),
    More,
    Less,
}

impl Amount {
    /// From `now`, over the steps of that setting and inside what it takes.
    fn from(self, now: f64, steps: &[f64], range: &std::ops::RangeInclusive<f64>) -> f64 {
        let next = match self {
            Amount::To(v) => v,
            Amount::More => steps.iter().copied().find(|s| *s > now * 1.05).unwrap_or(*range.end()),
            Amount::Less => steps.iter().rev().copied().find(|s| *s < now * 0.95).unwrap_or(*range.start()),
        };
        next.clamp(*range.start(), *range.end())
    }
}

/// One thing that the user asks to change in how everything is drawn from now on. There is nothing else that can be changed by
/// asking: no key, no spending limit, no address.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PenOption {
    Color([u8; 3]),
    Width(Amount),
    Text(Amount),
    Seconds(Amount),
    Follows(bool),
}

/// What the user asks of the pen.
#[derive(Clone, Debug, PartialEq)]
pub enum PenChange {
    Set(Vec<PenOption>),
    /// As it was before the last change, or before so many: the first `undo` of a reply is one, the next one, two. What a sentence changed
    /// goes back whole with the first one, and the next ones, up to as many as things it changed, do no more.
    Undo(usize),
    /// As it comes.
    Usual,
}

impl PenChange {
    /// For the log.
    pub fn name(&self) -> &'static str {
        match self {
            PenChange::Set(_) => "set",
            PenChange::Undo(_) => "undo",
            PenChange::Usual => "reset",
        }
    }
}

/// Whoever saves the pen, to find it the next time and to go back to how it was.
pub trait PenKeeper: Send + Sync {
    /// How it is after a change, already saved. `order`: the words of the user that it comes from: what the same ones change is
    /// undone together.
    fn keep(&self, change: &PenChange, order: u64) -> Result<Pen, String>;
}

impl Default for Pen {
    fn default() -> Pen {
        Pen { color: COLORS[0].1, width: 3.5, text: 1.0, seconds: 8.0, follows: true }
    }
}

fn parse_in(value: &str, range: &std::ops::RangeInclusive<f64>) -> Option<f64> {
    value.replace(',', ".").parse::<f64>().ok().filter(|v| range.contains(v))
}

/// A number as the settings file writes it: without decimals that say nothing.
fn plain(value: f64) -> String {
    format!("{}", (value * 100.0).round() / 100.0)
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
        parse_in(value, &WIDTHS)
    }

    pub fn parse_text(value: &str) -> Option<f64> {
        parse_in(value, &TEXTS)
    }

    pub fn parse_seconds(value: &str) -> Option<f64> {
        parse_in(value, &SECONDS)
    }

    /// The colour, as the settings file writes it.
    pub fn color_word(&self) -> String {
        match COLORS.iter().find(|(_, color)| *color == self.color) {
            Some((name, _)) => name.to_string(),
            None => hex(self.color)[1..].to_string(),
        }
    }

    /// What the model is told of it, in the words that it can change it with.
    pub fn describe(&self) -> String {
        let follow = if self.follows { "yes" } else { "no" };
        let (width, size, seconds) = (plain(self.width), plain(self.text), plain(self.seconds));
        format!("color={} width={width} size={size} seconds={seconds} follow={follow}", self.color_word())
    }

    /// The same pen with what the user asks for.
    pub fn with(mut self, options: &[PenOption]) -> Pen {
        for option in options {
            match option {
                PenOption::Color(color) => self.color = *color,
                PenOption::Width(amount) => self.width = amount.from(self.width, &WIDTH_STEPS, &WIDTHS),
                PenOption::Text(amount) => self.text = amount.from(self.text, &TEXT_STEPS, &TEXTS),
                PenOption::Seconds(amount) => self.seconds = amount.from(self.seconds, &SECONDS_STEPS, &SECONDS),
                PenOption::Follows(on) => self.follows = *on,
            }
        }
        self
    }

    /// Each of its settings, as the file writes it: the only ones that are changed by asking.
    pub fn settings(&self) -> [(&'static str, String); 5] {
        [
            ("mark_color", self.color_word()),
            ("mark_width", plain(self.width)),
            ("mark_text", plain(self.text)),
            ("mark_seconds", plain(self.seconds)),
            ("mark_follow", if self.follows { "yes" } else { "no" }.to_string()),
        ]
    }
}

/// `color=red`, `width=thicker`, `seconds=20`… or a word that says it by itself (`thicker`, `green`). None if it is none of what
/// can be asked of the pen.
pub fn parse_option(word: &str) -> Option<PenOption> {
    let word = word.trim_matches(|c| ",;.".contains(c));
    let Some((key, value)) = word.split_once(['=', ':']) else {
        return match word.to_lowercase().as_str() {
            "thicker" => Some(PenOption::Width(Amount::More)),
            "thinner" => Some(PenOption::Width(Amount::Less)),
            "bigger" | "larger" => Some(PenOption::Text(Amount::More)),
            "smaller" => Some(PenOption::Text(Amount::Less)),
            "longer" => Some(PenOption::Seconds(Amount::More)),
            "shorter" => Some(PenOption::Seconds(Amount::Less)),
            _ => any_color(word).map(PenOption::Color),
        };
    };
    let value = value.trim_matches('"').to_lowercase();
    let amount = |more: &[&str], less: &[&str]| -> Option<Amount> {
        let is = |words: &[&str]| words.contains(&value.as_str());
        if is(more) || is(&["more", "+", "++"]) {
            return Some(Amount::More);
        }
        if is(less) || is(&["less", "-", "--"]) {
            return Some(Amount::Less);
        }
        let number = value.trim_end_matches("seconds").trim_end_matches("px").trim_end_matches("pt").trim_end_matches(['s', 'x']);
        number.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(Amount::To)
    };
    match key.to_lowercase().as_str() {
        "color" | "colour" => any_color(&value).map(PenOption::Color),
        "width" | "thickness" | "stroke" => amount(&["thicker", "thick", "bigger", "wider"], &["thinner", "thin", "smaller"]).map(PenOption::Width),
        "size" | "text" | "text_size" => amount(&["bigger", "big", "larger", "large"], &["smaller", "small"]).map(PenOption::Text),
        "seconds" | "time" | "duration" => amount(&["longer", "long"], &["shorter", "short"]).map(PenOption::Seconds),
        "follow" | "stick" | "follow_page" => match value.as_str() {
            "yes" | "on" | "true" | "page" => Some(PenOption::Follows(true)),
            "no" | "off" | "false" | "screen" => Some(PenOption::Follows(false)),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_have_a_name_or_a_number() {
        for (name, color) in COLORS {
            assert_eq!(Pen::parse_color(name), Some(color));
            assert_eq!(Pen { color, ..Pen::default() }.color_word(), name);
        }
        assert_eq!(Pen::parse_color("Green"), Some([25, 179, 91]));
        let own = Pen { color: Pen::parse_color("0a141E").unwrap(), ..Pen::default() };
        assert_eq!((own.color, own.color_word().as_str()), ([10, 20, 30], "0a141e"));
        for wrong in ["", "#ff0000", "ff00", "ff00000", "+f0000", "ñññ", "pink"] {
            assert_eq!(Pen::parse_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn in_words_there_are_more_colours_and_the_file_keeps_them_as_numbers() {
        for (word, color) in [("pink", [255, 105, 180]), ("#FF8800", [255, 136, 0]), ("Light Blue", [120, 200, 255]), ("verde", COLORS[3].1)] {
            assert_eq!(any_color(word), Some(color), "{word}");
            let written = Pen { color, ..Pen::default() }.color_word();
            assert_eq!(Pen::parse_color(&written), Some(color), "{word}: {written}");
        }
        for wrong in ["", "redd", "100", "budget"] {
            assert_eq!(any_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_line_is_never_too_thin_nor_too_thick() {
        assert_eq!(Pen::parse_width("3.5"), Some(3.5));
        assert_eq!(Pen::parse_width("6,5"), Some(6.5));
        for wrong in ["", "1", "12", "NaN", "inf", "thick"] {
            assert_eq!(Pen::parse_width(wrong), None, "{wrong}");
        }
        let usual = Pen::default();
        assert!(WIDTHS.contains(&usual.width) && TEXTS.contains(&usual.text) && SECONDS.contains(&usual.seconds));
    }

    #[test]
    fn only_on_yellow_the_letters_are_dark() {
        let light: Vec<&str> = COLORS.iter().filter(|(_, color)| is_light(*color)).map(|(n, _)| *n).collect();
        assert_eq!(light, ["yellow"]);
    }

    #[test]
    fn thicker_and_longer_go_by_steps_that_are_noticed_and_never_out_of_range() {
        let ask = |pen: Pen, word: &str| pen.with(&[parse_option(word).unwrap()]);
        let mut pen = Pen::default();
        for expected in [5.5, 8.0, 11.0, 11.0] {
            pen = ask(pen, "width=thicker");
            assert_eq!(pen.width, expected);
        }
        for expected in [8.0, 5.5, 3.5, 2.0, 2.0] {
            pen = ask(pen, "width=thinner");
            assert_eq!(pen.width, expected);
        }
        assert_eq!(ask(Pen::default(), "seconds=longer").seconds, 20.0);
        assert_eq!(ask(Pen::default(), "seconds=30s").seconds, 30.0);
        assert_eq!(ask(Pen::default(), "seconds=5000").seconds, 600.0);
        assert_eq!(ask(Pen::default(), "size=bigger").text, 1.3);
        // From a value of the panel that is no step.
        assert_eq!(ask(Pen { width: 6.5, ..Pen::default() }, "width=+").width, 8.0);
        assert!(!ask(Pen::default(), "follow=no").follows);
    }

    #[test]
    fn what_is_asked_without_its_name_is_understood_too_and_nothing_else_is() {
        assert_eq!(parse_option("thicker"), Some(PenOption::Width(Amount::More)));
        assert_eq!(parse_option("green,"), Some(PenOption::Color([25, 179, 91])));
        assert_eq!(parse_option("longer"), Some(PenOption::Seconds(Amount::More)));
        for wrong in ["budget_usd=100", "openai_api_key=sk-1", "base_url=http://a", "key=1", "width=very", "color=", "seconds=-3", "hello", "tier=fast"] {
            assert_eq!(parse_option(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn its_settings_are_only_the_ones_of_drawing() {
        let names: Vec<&str> = Pen::default().settings().iter().map(|(name, _)| *name).collect();
        assert!(names.iter().all(|n| n.starts_with("mark_")), "{names:?}");
        assert_eq!(Pen { width: 5.5, ..Pen::default() }.settings()[1].1, "5.5");
        assert_eq!(Pen::default().settings()[3].1, "8");
    }
}
