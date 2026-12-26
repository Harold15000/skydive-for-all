//! The commands that draw any figure, letters, a spotlight, a magnifier or a countdown, the one that moves what is drawn, and the
//! one with which the user changes how everything is drawn by asking for it. And the options that any drawing can have: colour,
//! thickness, fill, size, animation, how long it stays and what it stays with.

use super::{
    BAD_NUMBER, Command, CommandError, CommandSpec, Kind, MISSING_VALUE, Param, Step, UNSUPPORTED_VALUE, err, mark_id, unescape,
    unquote,
};
use crate::core::geometry::{Point, Rect};
use crate::core::marks::{Join, Shape};
use crate::core::pen::{PenChange, parse_option};
use crate::core::style::{REST_MS, Style, is_option};

/// The ones that are read here.
pub const OWN: [&str; 10] = ["line", "path", "polygon", "ellipse", "text", "spotlight", "zoom", "countdown", "glide", "pen"];
/// The ones that do not leave a mark of their own, and so have no name.
const NAMELESS: [&str; 2] = ["glide", "pen"];
/// Points in a line, at most: a stroke by hand has fewer.
const MOST_POINTS: usize = 200;
/// What a glide takes, if it does not say.
const GLIDE_MS: f64 = 2_000.0;
/// How many times bigger a zoom is, if it does not say.
const ZOOM: f64 = 2.5;

/// Whether that command makes a mark, which can have a name (`path@heart`).
pub fn can_be_named(name: &str) -> bool {
    OWN.contains(&name) && !NAMELESS.contains(&name)
}

/// What the model is told of them, before the ones of the guides.
pub fn specs() -> Vec<CommandSpec> {
    let number = |name: &'static str| Param { name, kind: Kind::Number, optional: false, help: "" };
    let rest = |name: &'static str| Param { name, kind: Kind::Rest, optional: false, help: "" };
    let maybe = |param: Param| Param { optional: true, ..param };
    let spec = |name: &'static str, help: &str, params: Vec<Param>| CommandSpec { name, help: help.to_string(), params };
    let xy = || vec![number("x"), number("y")];
    let area = || vec![number("x"), number("y"), number("w"), number("h")];
    let with = |mut first: Vec<Param>, more: Vec<Param>| {
        first.extend(more);
        first
    };
    vec![
        spec("line", "Straight lines from point to point: x y of each one.", vec![rest("points")]),
        spec("path", "A smooth stroke through the points, which rounds them all: a heart, a wave, a signature. x y of each one, as many as it needs. What has corners, such as a house, is made of line and polygon, also when it is drawn by hand.", vec![rest("points")]),
        spec("polygon", "A closed figure with a corner at each point, such as a triangle or a star.", vec![rest("points")]),
        spec("ellipse", "An ellipse centred at x y.", with(xy(), vec![number("rx"), number("ry")])),
        spec("text", "Letters alone, with no box, right where you want them: their top left corner at x y.", with(xy(), vec![rest("text")])),
        spec("spotlight", "Darken the whole screen but this area, to make the user look at it.", area()),
        spec("zoom", "Show this area bigger beside it, like a magnifying glass, to read or see something small.", with(area(), vec![maybe(number("times"))])),
        spec("countdown", "Count down seconds in a ring centred at x y, with an optional text below it.", with(xy(), vec![number("seconds"), maybe(rest("text"))])),
        spec("glide", "Move the mark with that id through the points, x y of each one, in time= seconds; with repeat=yes, again and again.", vec![rest("id"), rest("points")]),
        spec("pen", "Change how everything is drawn from now on, also what is on the screen, and keep it for the next days: color=, width= (2 to 11, thicker or thinner), size= of the letters (bigger, smaller or a number, 1 is usual), seconds= that drawings stay (or longer, shorter) and follow=yes|no (drawings move with the page). pen undo, when the user wants them back the way they were, undoes the last change; pen reset leaves everything as the app came when it was new. Only when the user asks for it.", vec![rest("changes")]),
    ]
}

/// The options of a drawing, which can be anywhere among its numbers, and the rest as it was written. From the first word that
/// is neither, it is its text, whatever it says.
pub fn options(rest: &str) -> (String, Style) {
    let mut style = Style::default();
    let mut plain: Vec<&str> = Vec::new();
    let mut left = rest.trim_start_matches(' ');
    while !left.is_empty() {
        let end = left.find(' ').unwrap_or(left.len());
        let word = &left[..end];
        if is_option(word) {
            style.read(word);
        } else if is_numbers(word) {
            plain.push(word);
        } else {
            plain.push(left);
            break;
        }
        left = left[end..].trim_start_matches(' ');
    }
    (plain.join(" "), style)
}

fn as_number(word: &str) -> Option<f64> {
    word.trim_matches(|c| ",();[]".contains(c)).parse::<f64>().ok().filter(|v| v.is_finite())
}

/// What separates the numbers of a list of points, besides spaces.
fn is_between(c: char) -> bool {
    " ,;()[]".contains(c)
}

/// Whether a word is only numbers: `10`, or `(10,20),`.
fn is_numbers(word: &str) -> bool {
    let mut any = word.split(is_between).filter(|w| !w.is_empty()).peekable();
    any.peek().is_some() && any.all(|w| as_number(w).is_some())
}

/// The numbers of a list of points, with or without commas and brackets.
fn numbers(name: &str, text: &str) -> Result<Vec<f64>, CommandError> {
    text.split(is_between)
        .filter(|w| !w.is_empty())
        .map(|w| w.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| err(format!("{name}: only numbers go there"), BAD_NUMBER)))
        .collect()
}

fn points(name: &str, numbers: &[f64], least: usize) -> Result<Vec<Point>, CommandError> {
    let pts: Vec<Point> = numbers.chunks_exact(2).map(|p| Point::new(p[0], p[1])).take(MOST_POINTS).collect();
    if pts.len() < least {
        return Err(err(format!("{name}: it needs x y of {least} points or more"), MISSING_VALUE));
    }
    Ok(pts)
}

/// An arrow with more than two points goes through all of them.
pub fn bent_arrow(rest: &str) -> Option<Shape> {
    let numbers = numbers("arrow", rest).ok().filter(|n| n.len() >= 6)?;
    Some(Shape::Stroke { pts: points("arrow", &numbers, 3).ok()?, join: Join::Arrow })
}

/// Reads one of `OWN`. None if it is prose that starts with that word.
pub fn read(name: &str, rest: &str, id: Option<String>) -> Result<Option<Step>, CommandError> {
    let step = |command: Command, style: Style| Ok(Some(Step { name: name.to_string(), command, id: id.clone(), style }));
    if name == "pen" {
        return match pen(rest)? {
            Some(change) => step(Command::Pen(change), Style::default()),
            None => Ok(None),
        };
    }
    if name == "glide" {
        return match glide(rest)? {
            Some(command) => step(command, Style::default()),
            None => Ok(None),
        };
    }
    let (plain, style) = options(rest);
    if !plain.split(' ').next().is_some_and(is_numbers) {
        return Ok(None);
    }
    if matches!(name, "line" | "path" | "polygon") {
        let (join, least) = match name {
            "line" => (Join::Line, 2),
            "path" => (Join::Path, 2),
            _ => (Join::Polygon, 3),
        };
        let pts = points(name, &numbers(name, &plain)?, least)?;
        return step(Command::Mark(Shape::Stroke { pts, join }), style);
    }
    let needed = match name {
        "text" => 2,
        "countdown" => 3,
        _ => 4,
    };
    let mut words = plain.splitn(needed + 1, ' ');
    let mut n = Vec::new();
    for _ in 0..needed {
        let word = words.next().ok_or_else(|| err(format!("{name}: a number is missing"), MISSING_VALUE))?;
        n.push(as_number(word).ok_or_else(|| err(format!("{name}: a number is missing"), BAD_NUMBER))?);
    }
    let more = words.next().map(|w| unquote(&unescape(w.trim_matches(' ')))).filter(|w| !w.is_empty());
    let shape = match name {
        "ellipse" => Shape::Ellipse { center: Point::new(n[0], n[1]), rx: n[2], ry: n[3] },
        "spotlight" => Shape::Spotlight(Rect::new(n[0], n[1], n[2], n[3])),
        "zoom" => {
            let by = more.as_deref().and_then(as_number).filter(|v| *v > 1.0).map_or(ZOOM, |v| v.min(12.0));
            Shape::Zoom { area: Rect::new(n[0], n[1], n[2], n[3]), by }
        }
        "countdown" if n[2] > 0.0 => Shape::Countdown { at: Point::new(n[0], n[1]), seconds: n[2].min(3600.0), text: more },
        "countdown" => return Err(err(format!("{name}: seconds must be more than 0"), UNSUPPORTED_VALUE)),
        _ => {
            let text = more.ok_or_else(|| err(format!("{name}: text is missing"), MISSING_VALUE))?;
            Shape::Text { at: Point::new(n[0], n[1]), text }
        }
    };
    step(Command::Mark(shape), style)
}

/// `glide <id> x y … time=3 repeat=yes`.
fn glide(rest: &str) -> Result<Option<Command>, CommandError> {
    let (id, rest) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
    let (mut ms, mut repeats) = (GLIDE_MS, false);
    let mut plain = Vec::new();
    for word in rest.split(' ').filter(|w| !w.is_empty()) {
        match word.split_once('=') {
            Some(("time" | "seconds" | "anim_time", value)) => {
                if let Some(s) = value.trim_end_matches('s').parse::<f64>().ok().filter(|s| *s > 0.0) {
                    ms = (s * 1000.0).clamp(100.0, REST_MS);
                }
            }
            Some(("repeat", value)) => repeats = matches!(value, "yes" | "true" | "on" | "forever"),
            Some(_) => {}
            None => plain.push(word),
        }
    }
    if !plain.first().is_some_and(|w| is_numbers(w)) {
        return Ok(None);
    }
    let Some(id) = mark_id(id) else { return Ok(None) };
    let path = points("glide", &numbers("glide", &plain.join(" "))?, 1)?;
    Ok(Some(Command::Glide { id, path, ms, repeats }))
}

/// `pen color=red width=thicker`, `pen undo` or `pen reset`. There is nothing else that can be changed like this.
fn pen(rest: &str) -> Result<Option<PenChange>, CommandError> {
    let words: Vec<&str> = rest.split(' ').filter(|w| !w.is_empty()).collect();
    let Some(first) = words.first().map(|w| w.trim_matches(|c| ",;.".contains(c)).to_lowercase()) else { return Ok(None) };
    match first.as_str() {
        "undo" | "back" | "before" | "previous" => return Ok(Some(PenChange::Undo(1))),
        "reset" | "default" | "defaults" | "usual" => return Ok(Some(PenChange::Usual)),
        _ => {}
    }
    // «Pen and paper» is not an order.
    if !first.contains('=') && parse_option(&first).is_none() {
        return Ok(None);
    }
    let mut asked = Vec::new();
    for word in &words {
        match parse_option(word) {
            Some(option) => asked.push(option),
            None => {
                let key: String = word.chars().take_while(|c| *c != '=').take(20).collect();
                let help = "color= a name or six hexadecimal digits, width=, size=, seconds= and follow=";
                return Err(err(format!("pen: not done, {key} is not understood; it takes {help}"), UNSUPPORTED_VALUE));
            }
        }
    }
    Ok(Some(PenChange::Set(asked)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::NOT_A_COMMAND;
    use crate::core::pen::{Amount, PenOption};
    use crate::core::style::{Anim, Fill, Stick};

    fn parsed(line: &str) -> Step {
        Step::parse(line).unwrap_or_else(|e| panic!("{line}: {e:?}"))
    }

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn any_drawing_takes_options_before_its_text() {
        let step = parsed("circle@boton 640 400 60 color=green width=6 fill=soft anim=pulse");
        assert_eq!(step.command, Command::Mark(Shape::Circle { center: p(640.0, 400.0), r: 60.0 }));
        assert_eq!(step.id.as_deref(), Some("boton"));
        let style = step.style;
        assert_eq!((style.color, style.width, style.fill, style.anim), (Some([25, 179, 91]), Some(6.0), Some(Fill::Soft), Some(Anim::Pulse)));
        // Also before the numbers or among them, and then the text goes on as it is.
        let step = parsed("callout color=blue 10 stay=20 20 Escribe color=red y pulsa");
        assert_eq!(step.command, Command::Mark(Shape::Callout { at: p(10.0, 20.0), text: "Escribe color=red y pulsa".into() }));
        assert_eq!((step.style.color, step.style.stay), (Some([15, 111, 255]), Some(20_000.0)));
        assert_eq!(parsed("card 10 20 3 cosas").command, Command::Mark(Shape::Card { at: p(10.0, 20.0), text: "3 cosas".into() }));
        assert_eq!(parsed("box 1 2 30 40 stick=object").style.stick, Some(Stick::Object));
        // What is not understood is not a reason not to draw.
        assert_eq!(parsed("box 1 2 30 40 color=nice").style, Style::default());
        assert_eq!(parsed("box 1 2 30 40").style, Style::default());
    }

    #[test]
    fn lines_strokes_and_figures_have_as_many_points_as_they_need() {
        let stroke = |line: &str| match parsed(line).command {
            Command::Mark(Shape::Stroke { pts, join }) => (pts.len(), join),
            other => panic!("{other:?}"),
        };
        assert_eq!(stroke("line 1 2 30 40"), (2, Join::Line));
        assert_eq!(stroke("path color=pink 1 2 30 40 50 60 70 80"), (4, Join::Path));
        assert_eq!(stroke("polygon (1,2) (30,40), (50,60)"), (3, Join::Polygon));
        assert_eq!(stroke("arrow 1 2 30 40 50 60"), (3, Join::Arrow));
        assert_eq!(parsed("arrow 1 2 30 40").command, Command::Mark(Shape::Arrow { from: p(1.0, 2.0), to: p(30.0, 40.0) }));
        for wrong in ["line 1 2", "polygon 1 2 3 4", "path 1 2 3 cuatro"] {
            assert!(Step::parse(wrong).is_err_and(|e| e.code != NOT_A_COMMAND), "{wrong}");
        }
    }

    #[test]
    fn letters_a_spotlight_a_magnifier_and_a_countdown() {
        assert_eq!(parsed("text 10 20 size=40 «Hola»\\nahí").command, Command::Mark(Shape::Text { at: p(10.0, 20.0), text: "«Hola»\nahí".into() }));
        assert_eq!(parsed("text 10 20 3 horas").command, Command::Mark(Shape::Text { at: p(10.0, 20.0), text: "3 horas".into() }));
        let area = Rect::new(1.0, 2.0, 30.0, 40.0);
        assert_eq!(parsed("spotlight 1 2 30 40").command, Command::Mark(Shape::Spotlight(area)));
        assert_eq!(parsed("zoom 1 2 30 40").command, Command::Mark(Shape::Zoom { area, by: 2.5 }));
        assert_eq!(parsed("zoom 1 2 30 40 4").command, Command::Mark(Shape::Zoom { area, by: 4.0 }));
        let count = |line: &str| parsed(line).command;
        assert_eq!(count("countdown 5 6 10"), Command::Mark(Shape::Countdown { at: p(5.0, 6.0), seconds: 10.0, text: None }));
        assert_eq!(count("countdown 5 6 3 Prepárate"), Command::Mark(Shape::Countdown { at: p(5.0, 6.0), seconds: 3.0, text: Some("Prepárate".into()) }));
        assert_eq!(count("ellipse 5 6 30 20"), Command::Mark(Shape::Ellipse { center: p(5.0, 6.0), rx: 30.0, ry: 20.0 }));
    }

    #[test]
    fn a_mark_goes_along_a_path_also_in_a_cue() {
        let glide = |path: Vec<Point>, ms: f64, repeats: bool| Command::Glide { id: "bola".into(), path, ms, repeats };
        assert_eq!(parsed("glide bola 1 2 3 4 time=3 repeat=yes").command, glide(vec![p(1.0, 2.0), p(3.0, 4.0)], 3000.0, true));
        // One point can come in a single word.
        for line in ["glide bola 10,20 30,40", "glide bola (10,20) (30,40)", "glide bola 10, 20, 30, 40"] {
            assert_eq!(parsed(line).command, glide(vec![p(10.0, 20.0), p(30.0, 40.0)], 2000.0, false), "{line}");
        }
        assert_eq!(parsed("glide bola 5 6").command, glide(vec![p(5.0, 6.0)], 2000.0, false));
        let Command::Cue(_, inner) = parsed("after_ms 500 glide bola 5 6").command else { panic!() };
        assert_eq!(inner.command, glide(vec![p(5.0, 6.0)], 2000.0, false));
        assert!(Step::parse("after_ms 500 pen color=red").is_err());
    }

    #[test]
    fn the_pen_is_changed_by_asking_and_nothing_else_is() {
        let pen = |line: &str| match parsed(line).command {
            Command::Pen(change) => change,
            other => panic!("{other:?}"),
        };
        assert_eq!(pen("pen color=red width=thicker"), PenChange::Set(vec![PenOption::Color([255, 59, 48]), PenOption::Width(Amount::More)]));
        assert_eq!(pen("pen green, thicker"), PenChange::Set(vec![PenOption::Color([25, 179, 91]), PenOption::Width(Amount::More)]));
        assert_eq!(pen("pen seconds=longer follow=no"), PenChange::Set(vec![PenOption::Seconds(Amount::More), PenOption::Follows(false)]));
        assert_eq!((pen("pen undo"), pen("pen reset")), (PenChange::Undo(1), PenChange::Usual));
        // The key, the spending limit and the addresses are not among what it can say, however it is written.
        for wrong in ["pen budget_usd=100", "pen color=red budget_usd=100", "pen base_url=http://example.com", "pen openai_api_key=sk-1", "pen tier=fast"] {
            let error = Step::parse(wrong).unwrap_err();
            assert!(error.code == UNSUPPORTED_VALUE && error.message.contains("not done"), "{wrong}: {error:?}");
        }
        let error = Step::parse("pen openai_api_key=sk-secret").unwrap_err();
        assert!(!error.message.contains("sk-secret"));
    }

    #[test]
    fn prose_that_starts_with_one_of_their_names_is_not_an_order() {
        for prose in ["line of text", "text the user", "path to the file", "pen and paper", "zoom in on it", "glide over it", "countdown to zero", "pen"] {
            assert_eq!(Step::parse(prose).unwrap_err().code, NOT_A_COMMAND, "{prose}");
        }
    }
}
