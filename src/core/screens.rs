//! The monitors of the desktop: how they are numbered, where each one is, which one a window is on, and which of them the
//! app may see. Only numbers and names: the system gives the list and `FrameSource`, the images.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use super::geometry::{Point, Rect};
use crate::locale::{Locale, ui};

/// What the app calls the screen of a laptop if the system has no name for it, in English and in Spanish.
const BUILT_IN: [&str; 2] = ["Built-in screen", "Pantalla integrada"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitor {
    /// The name the system gives it, the same after restarting: it is what `screens` and `open_on` store.
    pub id: String,
    /// The one people know it by. Empty until the system says it, that can take a moment with one that has just been plugged in.
    pub name: String,
    /// Its place on the desktop, in the coordinates of the system.
    pub rect: Rect,
    /// Its physical pixels.
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

impl Monitor {
    /// The same one, as it was: a capture of it is still good. What people call it does not matter, and it can come later.
    pub fn is_as(&self, other: &Monitor) -> bool {
        let look = |m: &Monitor| (m.rect, m.width, m.height, m.scale);
        self.id == other.id && look(self) == look(other)
    }

    /// Whether `name` can mean this one: it is its id or the name people know it by, or some words of one, however they write it.
    /// Until its own name is known, it can be any.
    fn can_be(&self, name: &str) -> bool {
        let written = words(name);
        let is_in = |own: Vec<String>| own.concat() == written.concat() || own.windows(written.len()).any(|some| some == written);
        // Whoever left it out by the name it had in one language did not let it be seen in the other.
        let others = BUILT_IN.iter().filter(|_| BUILT_IN.contains(&self.name.as_str())).copied();
        let mut own = [self.id.as_str(), &self.name].into_iter().chain(others);
        !written.is_empty() && (self.name.is_empty() || own.any(|own| is_in(words(own))))
    }
}

/// What a monitor is called: `told` is what the system says, None if it has not said anything yet and empty if it has no name for it.
pub fn name_of(told: Option<&str>, is_built_in: bool, id: &str) -> String {
    match told {
        None => String::new(),
        Some("") if is_built_in => ui().text(BUILT_IN[0], BUILT_IN[1]).to_string(),
        Some("") => id.to_string(),
        Some(name) => name.to_string(),
    }
}

/// The words of a name, however they are joined.
fn words(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The ones that a name in the settings means: the one with that id or, if there is none, all those that can be called so. None
/// if it only says where it is or its number: when another one is plugged in, that can be the place or the number of another.
fn called<'a>(name: &str, monitors: &'a [Monitor]) -> Option<Vec<&'a Monitor>> {
    if let Some(one) = monitors.iter().find(|m| m.id.eq_ignore_ascii_case(name)) {
        return Some(vec![one]);
    }
    (!is_place(name)).then(|| monitors.iter().filter(|m| m.can_be(name)).collect())
}

/// Whether it is all words of the places that the app tells, in any of its languages («right», «Abajo a la derecha»), or a number.
fn is_place(name: &str) -> bool {
    static TOLD: LazyLock<HashSet<String>> = LazyLock::new(|| {
        // With more monitors at each side than the ones that have a word.
        let all = |first, last| (0..9).flat_map(|n| [(n, 0), (n, 1), (n, 2)]).map(move |(n, m)| position(n, m, first, last));
        let told = all("top", "bottom").flat_map(|down| all("left", "right").map(move |across| in_both(&down, &across)));
        let told = told.flat_map(|place| [Locale::En, Locale::Es].map(|lang| lang.place(&place))).flatten();
        // Also the whole of it in one word: «bottomright».
        told.map(|place| words(&place)).flat_map(|words| [words.clone(), vec![words.concat()]].concat()).collect()
    });
    let words = words(name);
    let is_number = words.len() == 1 && words[0].chars().all(|c| c.is_ascii_digit());
    is_number || !words.is_empty() && words.iter().all(|word| TOLD.contains(word))
}

/// A monitor as the user sees it in a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub monitor: Monitor,
    /// «left», «bottom right». Empty if it is the only one.
    pub place: String,
    /// The one the user is on.
    pub has_user: bool,
    /// The app may see it.
    pub is_seen: bool,
}

/// The monitors in the order they are numbered, without the ones that show what another one shows (a projector that copies
/// the laptop) nor those that are off.
pub fn in_order(list: Vec<Monitor>) -> Vec<Monitor> {
    let covers = |a: &Rect, b: &Rect| a.x <= b.x && a.y <= b.y && a.max_x() >= b.max_x() && a.max_y() >= b.max_y();
    let own: Vec<bool> = (0..list.len())
        .map(|i| {
            let rect = &list[i].rect;
            !rect.is_empty()
                && !list.iter().enumerate().any(|(j, o)| j != i && covers(&o.rect, rect) && (o.rect != *rect || j < i))
        })
        .collect();
    let mut kept: Vec<Option<Monitor>> = list.into_iter().zip(own).filter(|(_, own)| *own).map(|(m, _)| Some(m)).collect();
    let rects: Vec<Rect> = kept.iter().flatten().map(|m| m.rect).collect();
    reading_order(&rects).into_iter().filter_map(|i| kept[i].take()).collect()
}

/// Names for the monitors that can be written in the settings, where a comma separates them and a # starts a comment: none is
/// repeated nor is one of the words that mean something there. `raw` is how the system tells them apart. If it does not, the
/// equal ones say how many they are too: when one goes, no other gets its name, that may be of one the user lets the app see.
pub fn ids(raw: &[String]) -> Vec<String> {
    let clean = |raw: &String| {
        let words: Vec<&str> = raw.split(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c)).filter(|w| !w.is_empty()).collect();
        match words.join("-").as_str() {
            "" => "screen".to_string(),
            word if word.starts_with('-') => format!("screen{word}"),
            word if ["all", "usual", "pointer"].iter().any(|taken| taken.eq_ignore_ascii_case(word)) => format!("screen-{word}"),
            id => id.to_string(),
        }
    };
    let all: Vec<String> = raw.iter().map(clean).collect();
    let equal = |list: &[String], id: &str| list.iter().filter(|other| other.eq_ignore_ascii_case(id)).count();
    let one = |(i, id): (usize, &String)| match equal(&all, id) {
        1 => id.clone(),
        total => format!("{id}-{}of{total}", equal(&all[..=i], id)),
    };
    all.iter().enumerate().map(one).collect()
}

/// The model of a monitor, its graphics card and its output, from what Windows calls its interface
/// (`\\?\DISPLAY#DELA0B1#5&2c3a1f0b&0&UID4353#{…}`): it is the same after restarting, and no other one has it.
pub fn id_of_interface(path: &str) -> Option<String> {
    let mut parts = path.split('#').skip(1);
    let model = parts.next().filter(|model| !model.is_empty())?;
    let place = parts.next().filter(|place| !place.is_empty())?;
    Some(format!("{model}-{place}"))
}

/// What a monitor has for the windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub monitor: Rect,
    /// Without the taskbar or the menu bar.
    pub free: Rect,
    /// How big things are drawn on it.
    pub scale: f64,
}

impl Room {
    /// Where on the desktop a maximized window goes back to: Windows says it as if the monitor began where its free space does.
    pub fn on_desktop(&self, place: &Rect) -> Rect {
        Rect { x: place.x + self.free.x - self.monitor.x, y: place.y + self.free.y - self.monitor.y, ..*place }
    }
}

/// Where a window goes when it is taken to another monitor: as big as it was, if it fits, and at the same place of the free space.
/// One that covers its whole monitor covers the other one, and one that fills the free space fills the other.
pub fn moved(window: &Rect, from: &Room, to: &Room) -> Rect {
    if window.intersection(&from.monitor) == Some(from.monitor) {
        return to.monitor;
    }
    let sides = |r: &Rect| [r.x, r.y, r.max_x(), r.max_y()];
    if sides(window).iter().zip(sides(&from.free)).all(|(at, end)| (at - end).abs() <= 10.0 * from.scale) {
        return to.free;
    }
    let scale = to.scale / from.scale;
    let (w, h) = ((window.w * scale).min(to.free.w), (window.h * scale).min(to.free.h));
    // From 0, against the top or the left, to 1, against the other side.
    let place = |at: f64, room: f64| if room > 0.0 { (at / room).clamp(0.0, 1.0) } else { 0.0 };
    let across = place(window.x - from.free.x, from.free.w - window.w);
    let down = place(window.y - from.free.y, from.free.h - window.h);
    Rect::new(to.free.x + across * (to.free.w - w), to.free.y + down * (to.free.h - h), w, h)
}

/// How much of the shorter one two stretches share, from 0 to 1.
fn shared(a: (f64, f64), b: (f64, f64)) -> f64 {
    let common = a.1.min(b.1) - a.0.max(b.0);
    common / (a.1 - a.0).min(b.1 - b.0).max(1.0)
}

/// Side by side: they share at least half the height of the shorter one.
fn beside(a: &Rect, b: &Rect) -> bool {
    shared((a.y, a.max_y()), (b.y, b.max_y())) >= 0.5
}

/// One above the other: they share at least half the width of the narrower one.
fn stacked(a: &Rect, b: &Rect) -> bool {
    shared((a.x, a.max_x()), (b.x, b.max_x())) >= 0.5
}

fn middle(r: &Rect) -> Point {
    Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// Rows from top to bottom, and each row from left to right.
pub fn reading_order(rects: &[Rect]) -> Vec<usize> {
    let mut left: Vec<usize> = (0..rects.len()).collect();
    left.sort_by(|&a, &b| rects[a].y.total_cmp(&rects[b].y).then(rects[a].x.total_cmp(&rects[b].x)));
    let mut order = Vec::with_capacity(rects.len());
    while let Some(&first) = left.first() {
        let (mut row, rest): (Vec<usize>, Vec<usize>) = left.iter().partition(|&&i| i == first || beside(&rects[first], &rects[i]));
        row.sort_by(|&a, &b| rects[a].x.total_cmp(&rects[b].x));
        order.append(&mut row);
        left = rest;
    }
    order
}

/// Its place among those of its row or its column: «left», «middle», «third from the left». Empty if it is alone there.
fn position(before: usize, after: usize, first: &str, last: &str) -> String {
    match (before, after) {
        (0, 0) => String::new(),
        (0, _) => first.to_string(),
        (_, 0) => last.to_string(),
        (1, 1) => "middle".to_string(),
        (n, _) => {
            let nth = ["second", "third", "fourth", "fifth", "sixth", "seventh"].get(n - 1).copied().unwrap_or("next");
            format!("{nth} from the {first}")
        }
    }
}

/// Its place in its column and in its row, together.
fn in_both(down: &str, across: &str) -> String {
    match (down, across) {
        ("middle", "middle") => "center".to_string(),
        _ => [down, across].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "),
    }
}

/// Where each one is, in words for the model: «left», «bottom right». Empty if there is only one.
pub fn places(rects: &[Rect]) -> Vec<String> {
    let place = |i: usize| {
        let (me, at) = (&rects[i], middle(&rects[i]));
        let others = || rects.iter().enumerate().filter(move |(j, _)| *j != i).map(|(_, r)| r);
        let count = |among: &dyn Fn(&Rect) -> bool, before: &dyn Fn(Point) -> bool| {
            let (a, b): (Vec<&Rect>, Vec<&Rect>) = others().filter(|r| among(r)).partition(|r| before(middle(r)));
            (a.len(), b.len())
        };
        let mut across = count(&|r| beside(me, r) && !stacked(me, r), &|p| p.x < at.x);
        let mut down = count(&|r| stacked(me, r) && !beside(me, r), &|p| p.y < at.y);
        // It only touches the rest at a corner: against all of them, by their centers.
        if across == (0, 0) && down == (0, 0) {
            across = count(&|_| true, &|p| p.x < at.x);
            down = count(&|_| true, &|p| p.y < at.y);
        }
        in_both(&position(down.0, down.1, "top", "bottom"), &position(across.0, across.1, "left", "right"))
    };
    (0..rects.len()).map(place).collect()
}

/// The one with most of this window. None if it is outside all of them (minimized), or if it covers several whole ones:
/// that is the desktop.
pub fn holding(rects: &[Rect], window: &Rect) -> Option<usize> {
    let area = |r: &Rect| r.intersection(window).map_or(0.0, |o| o.w * o.h);
    if rects.iter().filter(|r| !r.is_empty() && r.intersection(window) == Some(**r)).count() > 1 {
        return None;
    }
    let most = (0..rects.len()).max_by(|&a, &b| area(&rects[a]).total_cmp(&area(&rects[b])))?;
    (area(&rects[most]) > 0.0).then_some(most)
}

pub fn containing(rects: &[Rect], p: Point) -> Option<usize> {
    rects.iter().position(|r| r.contains(p))
}

/// The smallest rectangle with all of them in it.
pub fn outline(rects: &[Rect]) -> Rect {
    let all = |a: Rect, b: &Rect| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect::new(x, y, a.max_x().max(b.max_x()) - x, a.max_y().max(b.max_y()) - y)
    };
    rects.iter().fold(None, |sum, r| Some(sum.map_or(*r, |s| all(s, r)))).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
}

/// `screens`: the ones the app may see and use.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Seen {
    #[default]
    All,
    /// By `Monitor::id`.
    Only(Vec<String>),
    /// All of them, also the ones that are plugged in later, but these.
    But(Vec<String>),
}

impl Seen {
    /// `all`, their names, or `all` and the ones to leave out with a - before: `all, -DP-2`. With `-all`, none.
    pub fn parse(value: &str) -> Seen {
        Seen::read(value).0
    }

    /// The same, and the words that say nothing. If one of them may be there to leave out a screen, it sees none: nobody
    /// would know that the screen they wanted to hide goes out.
    pub fn read(value: &str) -> (Seen, Vec<String>) {
        /// Editors and phones put another one in its place, also inside the names.
        const DASHES: [char; 10] = [
            '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}', '\u{2212}', '\u{fe58}', '\u{fe63}', '\u{ff0d}',
        ];
        // See `ids`.
        let is_name = |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        let is_in = |ids: &[String], id: &str| ids.iter().any(|i| i.eq_ignore_ascii_case(id));
        let (mut names, mut out, mut odd) = (vec![], vec![], vec![]);
        let plain = value.replace(DASHES, "-");
        for (word, written) in plain.split(',').zip(value.split(',')).map(|(w, v)| (w.trim(), v.trim())).filter(|(w, _)| !w.is_empty()) {
            let name = word.trim_start_matches(['-', ' ']);
            if !is_name(name) {
                odd.push(written.to_string());
            }
            let list = if word.starts_with('-') { &mut out } else { &mut names };
            list.push(name.to_string());
        }
        let has_all = is_in(&names, "all");
        names.retain(|id| !id.eq_ignore_ascii_case("all"));
        // With all of them in, the only thing left to say of a screen is that it stays out.
        let can_hide = is_in(&out, "all") || out.iter().any(|id| !is_name(id)) || has_all && !names.is_empty();
        if has_all {
            odd.extend(names.drain(..).filter(|id| is_name(id)));
        }
        let seen = if can_hide || !names.is_empty() {
            Seen::Only(names.into_iter().filter(|id| !is_in(&out, id)).collect())
        } else if out.is_empty() {
            Seen::All
        } else {
            Seen::But(out)
        };
        (seen, odd)
    }

    /// As it is written in the settings.
    pub fn text(&self) -> String {
        match self {
            Seen::All => "all".into(),
            // Nothing written would be all of them.
            Seen::Only(ids) if ids.is_empty() => "-all".into(),
            Seen::Only(ids) => ids.join(", "),
            Seen::But(ids) => ids.iter().fold("all".into(), |text, id| format!("{text}, -{id}")),
        }
    }

    /// The same, also with the ids of the monitors that are left out by something else: the name that people know one by, or
    /// `DP2` for `DP-2`. Whoever wrote it believes that it is not seen, so if it does not say which one it is, none is, as in
    /// `read`. `monitors` are all the ones there are now.
    pub fn by_id(&self, monitors: &[Monitor]) -> Seen {
        let Seen::But(names) = self else { return self.clone() };
        let meant: Option<Vec<_>> = names.iter().map(|name| called(name, monitors)).collect();
        let Some(meant) = meant else { return Seen::Only(vec![]) };
        Seen::But(names.iter().cloned().chain(meant.into_iter().flatten().map(|m| m.id.clone())).collect())
    }

    /// What is left out by a name that none of these monitors has, or that does not say which one it is.
    pub fn unknown(&self, monitors: &[Monitor]) -> Vec<&str> {
        let Seen::But(names) = self else { return vec![] };
        names.iter().map(String::as_str).filter(|name| called(name, monitors).is_none_or(|some| some.is_empty())).collect()
    }

    pub fn allows(&self, id: &str) -> bool {
        let is_in = |ids: &[String]| ids.iter().any(|i| i.eq_ignore_ascii_case(id));
        match self {
            Seen::All => true,
            Seen::Only(ids) => is_in(ids),
            Seen::But(ids) => !is_in(ids),
        }
    }

    /// The same with this one allowed or not. The ones that are not connected now stay as they were.
    pub fn with(&self, id: &str, allowed: bool) -> Seen {
        let without = |ids: &[String]| ids.iter().filter(|i| !i.eq_ignore_ascii_case(id)).cloned().collect::<Vec<_>>();
        let and = |ids: &[String]| [without(ids), vec![id.to_string()]].concat();
        match self {
            Seen::All if allowed => Seen::All,
            Seen::All => Seen::But(vec![id.into()]),
            Seen::Only(ids) => Seen::Only(if allowed { and(ids) } else { without(ids) }),
            Seen::But(ids) if !allowed => Seen::But(and(ids)),
            Seen::But(ids) => Some(without(ids)).filter(|left| !left.is_empty()).map_or(Seen::All, Seen::But),
        }
    }

    /// The same with this one allowed, among the ones there are now: also if it is left out by the name that people know it by.
    /// The others that have that name stay out, each by its id. None if it would let in another one that is not seen now: the
    /// name of one that has just been plugged in can take a moment, and a list shows its id until then.
    pub fn allowing(&self, id: &str, there: &[Listed]) -> Option<Seen> {
        let Seen::But(names) = self else { return Some(self.with(id, true)) };
        let is_it = |m: &Monitor| m.id.eq_ignore_ascii_case(id);
        let monitors: Vec<Monitor> = there.iter().map(|one| one.monitor.clone()).collect();
        let mut left: Vec<String> = vec![];
        for name in names {
            // Nobody knew which ones it left out, and none was seen.
            let Some(meant) = called(name, &monitors) else { return Some(Seen::Only(vec![id.into()])) };
            let out = if meant.iter().any(|m| is_it(m)) { meant.iter().map(|m| &m.id).collect() } else { vec![name] };
            for one in out {
                if !left.contains(one) {
                    left.push(one.clone());
                }
            }
        }
        let after = Seen::But(left).with(id, true);
        let would_see = after.by_id(&monitors);
        let is_let_in = |one: &Listed| !one.is_seen && !is_it(&one.monitor) && would_see.allows(&one.monitor.id);
        (!there.iter().any(is_let_in)).then_some(after)
    }
}

/// `open_on`: where the apps it opens go, when the user does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum OpenOn {
    /// Where each one usually opens.
    #[default]
    Usual,
    /// Where the pointer is.
    Pointer,
    /// By `Monitor::id`.
    Screen(String),
}

/// What the user says about their monitors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub seen: Seen,
    pub open_on: OpenOn,
}

/// Each order asks for the ones there are when it starts.
pub type ReadRules = Arc<dyn Fn() -> Rules + Send + Sync>;

/// Where the app that is opened now has to end up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenAt {
    /// The rectangle of the monitor.
    pub display: Rect,
    /// The user named that screen: a window that the app already has goes there too, if it does not open another one.
    pub is_asked: bool,
}

impl OpenOn {
    pub fn parse(value: &str) -> OpenOn {
        match value.trim() {
            "" => OpenOn::Usual,
            v if v.eq_ignore_ascii_case("usual") => OpenOn::Usual,
            v if v.eq_ignore_ascii_case("pointer") => OpenOn::Pointer,
            v => OpenOn::Screen(v.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: (f64, f64) = (1920.0, 1080.0);

    fn at(x: f64, y: f64) -> Rect {
        Rect::new(x, y, FULL_HD.0, FULL_HD.1)
    }

    #[test]
    fn monitors_in_a_row_go_from_left_to_right() {
        // The system lists them as they were plugged in, and the main one does not have to be the first on the left.
        let rects = [at(0.0, 0.0), at(1920.0, 0.0), at(-1920.0, 0.0)];
        assert_eq!(reading_order(&rects), vec![2, 0, 1]);
        assert_eq!(places(&rects), ["middle", "right", "left"]);
        assert_eq!(places(&rects[..2]), ["left", "right"]);
        assert_eq!(places(&rects[..1]), [""]);
    }

    #[test]
    fn monitors_of_different_heights_are_still_a_row() {
        // A 27-inch one, a laptop lined up at the bottom and one on its side.
        let rects = [Rect::new(0.0, 0.0, 2560.0, 1440.0), Rect::new(2560.0, 576.0, 1536.0, 864.0), Rect::new(-1080.0, -300.0, 1080.0, 1920.0)];
        assert_eq!(reading_order(&rects), vec![2, 0, 1]);
        assert_eq!(places(&rects), ["middle", "right", "left"]);
    }

    #[test]
    fn four_in_a_row_are_told_apart() {
        let rects = [at(0.0, 0.0), at(1920.0, 0.0), at(3840.0, 0.0), at(5760.0, 0.0)];
        assert_eq!(places(&rects), ["left", "second from the left", "third from the left", "right"]);
    }

    #[test]
    fn monitors_one_above_the_other_go_from_top_to_bottom() {
        let rects = [at(0.0, 0.0), at(300.0, -1080.0)];
        assert_eq!(reading_order(&rects), vec![1, 0]);
        assert_eq!(places(&rects), ["bottom", "top"]);
        assert_eq!(places(&[at(0.0, 0.0), at(0.0, 1080.0), at(0.0, 2160.0)]), ["top", "middle", "bottom"]);
    }

    #[test]
    fn one_above_two_and_a_square() {
        let rects = [at(0.0, 0.0), at(1920.0, 0.0), at(960.0, -1080.0)];
        assert_eq!(reading_order(&rects), vec![2, 0, 1]);
        assert_eq!(places(&rects), ["bottom left", "bottom right", "top"]);
        let square = [at(1920.0, 1080.0), at(0.0, 1080.0), at(1920.0, 0.0), at(0.0, 0.0)];
        assert_eq!(reading_order(&square), vec![3, 2, 1, 0]);
        assert_eq!(places(&square), ["bottom right", "bottom left", "top right", "top left"]);
    }

    #[test]
    fn two_that_only_touch_at_a_corner() {
        assert_eq!(places(&[at(0.0, 0.0), at(1920.0, 1080.0)]), ["top left", "bottom right"]);
    }

    #[test]
    fn two_stacked_beside_a_tall_one() {
        let rects = [at(0.0, 0.0), at(0.0, 1080.0), Rect::new(1920.0, 0.0, 1080.0, 1920.0)];
        assert_eq!(places(&rects), ["top left", "bottom left", "right"]);
    }

    #[test]
    fn a_window_is_where_most_of_it_is() {
        let rects = [at(-1920.0, 0.0), at(0.0, 0.0)];
        assert_eq!(holding(&rects, &Rect::new(-1000.0, 100.0, 1200.0, 500.0)), Some(0));
        assert_eq!(holding(&rects, &Rect::new(-100.0, 100.0, 1200.0, 500.0)), Some(1));
        // A maximized window on Windows sticks out some pixels on each side.
        assert_eq!(holding(&rects, &Rect::new(-8.0, -8.0, 1936.0, 1096.0)), Some(1));
        // A minimized one is far away from all of them.
        assert_eq!(holding(&rects, &Rect::new(-32000.0, -32000.0, 160.0, 28.0)), None);
        // What covers several whole ones is the desktop, not a window of any of them.
        assert_eq!(holding(&rects, &Rect::new(-1920.0, 0.0, 3840.0, 1080.0)), None);
        // With one, what covers it is on it.
        assert_eq!(holding(&rects[1..], &Rect::new(-10.0, -10.0, 3000.0, 2000.0)), Some(0));
    }

    #[test]
    fn a_point_is_on_the_one_that_contains_it() {
        let rects = [at(-1920.0, -200.0), at(0.0, 0.0)];
        assert_eq!(containing(&rects, Point::new(-1.0, 0.0)), Some(0));
        assert_eq!(containing(&rects, Point::new(0.0, 0.0)), Some(1));
        assert_eq!(containing(&rects, Point::new(-5.0, 1000.0)), None);
    }

    #[test]
    fn the_outline_has_all_of_them() {
        let rects = [at(-1920.0, -200.0), at(0.0, 0.0), Rect::new(1920.0, 300.0, 1280.0, 1024.0)];
        assert_eq!(outline(&rects), Rect::new(-1920.0, -200.0, 5120.0, 1524.0));
        assert_eq!(outline(&rects[1..2]), rects[1]);
        assert!(outline(&[]).is_empty());
    }

    #[test]
    fn mirrored_and_empty_monitors_do_not_count() {
        let monitor = |id: &str, rect: Rect| Monitor { id: id.into(), name: id.into(), rect, width: 1920, height: 1080, scale: 1.0 };
        let list = in_order(vec![
            monitor("right", at(1920.0, 0.0)),
            monitor("off", Rect::new(0.0, 0.0, 0.0, 0.0)),
            monitor("left", at(0.0, 0.0)),
            monitor("copy", at(0.0, 0.0)),
            monitor("smaller copy", Rect::new(1920.0, 0.0, 1280.0, 720.0)),
        ]);
        assert_eq!(list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["left", "right"]);
    }

    #[test]
    fn ids_can_be_written_in_the_settings_and_are_all_different() {
        let ids = |raw: &[&str]| ids(&raw.iter().map(|r| r.to_string()).collect::<Vec<_>>());
        assert_eq!(ids(&["DELA0B1-UID4353", "eDP-1"]), ["DELA0B1-UID4353", "eDP-1"]);
        // Several go with commas between them, and what is after a # is a comment.
        assert_eq!(ids(&["610,41024 #3", " HDMI/2 "]), ["610-41024-3", "HDMI-2"]);
        // The words of the settings are not names.
        assert_eq!(ids(&["all", "Pointer", "usual", ""]), ["screen-all", "screen-Pointer", "screen-usual", "screen"]);
    }

    /// Equal ones that the system does not tell apart, of which the user hides one: if another one goes, the hidden one is not
    /// called like the one that the app may see.
    #[test]
    fn no_monitor_gets_the_name_that_another_one_had() {
        let ids = |raw: &[&str]| ids(&raw.iter().map(|r| r.to_string()).collect::<Vec<_>>());
        let of = |count: usize| ids(&vec!["610-41024-0"; count]);
        assert_eq!(of(3), ["610-41024-0-1of3", "610-41024-0-2of3", "610-41024-0-3of3"]);
        let all: Vec<String> = (1..=4).flat_map(of).collect();
        let different: std::collections::HashSet<&String> = all.iter().collect();
        assert_eq!(different.len(), all.len(), "{all:?}");
        // In the settings, big and small letters are the same.
        assert_eq!(ids(&["a", "b", "A"]), ["a-1of2", "b", "A-2of2"]);
    }

    #[test]
    fn a_monitor_of_windows_is_named_as_windows_does() {
        // Two of the same model, on the same output of two graphics cards.
        let dell = |card: &str| format!(r"\\?\DISPLAY#DELA0B1#5&{card}&0&UID4353#{{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}}");
        let raw = ["2c3a1f0b", "7d00e1"].map(|card| id_of_interface(&dell(card)).unwrap());
        assert_eq!(ids(&raw), ["DELA0B1-5-2c3a1f0b-0-UID4353", "DELA0B1-5-7d00e1-0-UID4353"]);
        assert_eq!(id_of_interface(r"\\.\DISPLAY1"), None);
        assert_eq!(id_of_interface(""), None);
    }

    #[test]
    fn a_window_taken_to_another_monitor_keeps_its_size_and_its_place() {
        // With a taskbar at the bottom of each one.
        let room = |monitor: Rect, scale| Room { monitor, free: Rect::new(monitor.x, monitor.y, monitor.w, monitor.h - 48.0), scale };
        let (small, big) = (room(at(-1920.0, 0.0), 1.0), room(Rect::new(0.0, 0.0, 2560.0, 1440.0), 1.0));
        // In the middle, against the right edge and in the top left corner.
        assert_eq!(moved(&Rect::new(-1360.0, 116.0, 800.0, 800.0), &small, &big), Rect::new(880.0, 296.0, 800.0, 800.0));
        assert_eq!(moved(&Rect::new(-800.0, 232.0, 800.0, 800.0), &small, &big), Rect::new(1760.0, 592.0, 800.0, 800.0));
        assert_eq!(moved(&Rect::new(-1920.0, 0.0, 800.0, 800.0), &small, &big), Rect::new(0.0, 0.0, 800.0, 800.0));
        // One that is partly outside ends up inside, and one that does not fit is as big as the free space.
        assert_eq!(moved(&Rect::new(-2100.0, -20.0, 800.0, 800.0), &small, &big), Rect::new(0.0, 0.0, 800.0, 800.0));
        assert_eq!(moved(&Rect::new(100.0, 20.0, 2000.0, 1300.0), &big, &small), small.free);
        assert_eq!(moved(&big.free, &big, &small), small.free);
        // A video that covers its monitor covers the other one, and one that fills the free space fills that one too: macOS has no
        // maximized windows, and leaves 8 points around the ones it tiles.
        assert_eq!(moved(&big.monitor, &big, &small), small.monitor);
        assert_eq!(moved(&small.free, &small, &big), big.free);
        assert_eq!(moved(&Rect::new(-1912.0, 8.0, 1904.0, 1016.0), &small, &big), big.free);
        assert_eq!(moved(&Rect::new(-1920.0, 0.0, 1920.0, 1000.0), &small, &big), Rect::new(0.0, 0.0, 1920.0, 1000.0));
        // Where things are drawn bigger, the same window takes more pixels.
        let fine = room(Rect::new(0.0, 0.0, 3840.0, 2160.0), 1.5);
        assert_eq!(moved(&Rect::new(-1920.0, 0.0, 800.0, 800.0), &small, &fine), Rect::new(0.0, 0.0, 1200.0, 1200.0));
        assert_eq!(moved(&Rect::new(0.0, 0.0, 1200.0, 1200.0), &fine, &small), Rect::new(-1920.0, 0.0, 800.0, 800.0));
        // On Windows, one that fills the free space sticks out: it has borders that nobody sees, wider at a bigger scale.
        let laptop = room(Rect::new(0.0, 1440.0, 2880.0, 1800.0), 2.0);
        assert_eq!(moved(&Rect::new(-14.0, 1440.0, 2908.0, 1766.0), &laptop, &big), big.free);
    }

    /// With the taskbar on the left and another bar at the top, on a monitor that is on the left of the main one.
    #[test]
    fn a_maximized_window_goes_back_to_a_place_of_the_free_space() {
        let free = Rect::new(-1860.0, 40.0, 1860.0, 1040.0);
        let room = Room { monitor: at(-1920.0, 0.0), free, scale: 1.0 };
        assert_eq!(room.on_desktop(&Rect::new(-1920.0, 0.0, 800.0, 600.0)), Rect::new(-1860.0, 40.0, 800.0, 600.0));
        assert_eq!(room.on_desktop(&Rect::new(-1000.0, 200.0, 800.0, 600.0)), Rect::new(-940.0, 240.0, 800.0, 600.0));
    }

    #[test]
    fn which_screens_it_may_see() {
        assert_eq!(Seen::parse("all"), Seen::All);
        assert_eq!(Seen::parse("  "), Seen::All);
        let some = Seen::parse("DP-1, hdmi-a-1 ,");
        assert_eq!(some, Seen::Only(vec!["DP-1".into(), "hdmi-a-1".into()]));
        assert!(some.allows("DP-1") && some.allows("HDMI-A-1") && !some.allows("DP-2"));
        assert!(Seen::All.allows("DP-2"));
        let but = Seen::parse("all, -DP-2,- hdmi-a-1");
        assert_eq!(but, Seen::But(vec!["DP-2".into(), "hdmi-a-1".into()]));
        assert!(but.allows("DP-1") && !but.allows("dp-2") && !but.allows("HDMI-A-1"));
        assert_eq!((but.text().as_str(), Seen::parse("-DP-2")), ("all, -DP-2, -hdmi-a-1", Seen::But(vec!["DP-2".into()])));
        // With names, they are the only ones: what is left out besides changes nothing.
        assert_eq!(Seen::parse("DP-1, -DP-2"), Seen::Only(vec!["DP-1".into()]));
        assert_eq!(ids(&["-1".into()]), ["screen-1"]);
    }

    /// Whoever writes one of these believes that a screen is left out: it is, or the app sees none until the list is right.
    #[test]
    fn what_is_left_out_by_hand_is_not_seen() {
        let sees = |value: &str| ["DP-1", "DP-2"].map(|id| Seen::parse(value).allows(id));
        for none in ["-all", "- ALL", "\u{2014}all", "all, -all", "-all, -DP-1", "-DP-1, -all", "-all, all"] {
            assert_eq!(sees(none), [false, false], "{none}");
            // An empty list would be all of them.
            assert_eq!(Seen::parse(none).text(), "-all", "{none}");
        }
        assert_eq!(sees("-all, DP-1"), [true, false]);
        for dash in "-\u{2010}\u{2011}\u{2012}\u{2013}\u{2014}\u{2015}\u{2212}\u{fe58}\u{fe63}\u{ff0d}".chars() {
            // The editor may have changed the one in the name too.
            for list in [format!("all, {dash}DP-2"), format!("all, {dash} DP{dash}2"), format!("DP{dash}1")] {
                assert_eq!(sees(&list), [true, false], "U+{:04X} {list}", dash as u32);
            }
        }
        assert_eq!(sees("all, --DP-2"), [true, false]);
        assert_eq!(sees("DP-1, DP-2, -DP-2"), [true, false]);
        for (list, odd) in [
            ("all, !DP-2", vec!["!DP-2"]),
            ("all, not DP-2", vec!["not DP-2"]),
            ("all but DP-2", vec!["all but DP-2"]),
            ("all -DP-2", vec!["all -DP-2"]),
            ("all, -Dell U2720Q", vec!["-Dell U2720Q"]),
            ("all, -", vec!["-"]),
            // With all of them in, there is only one thing left to say of a screen.
            ("all, DP-2", vec!["DP-2"]),
            ("DP-2, all", vec!["DP-2"]),
            ("all, no-DP-2", vec!["no-DP-2"]),
            ("all, -DP-1, DP-2", vec!["DP-2"]),
        ] {
            assert_eq!((sees(list), Seen::read(list).1), ([false, false], odd.iter().map(|w| w.to_string()).collect()), "{list}");
        }
        for good in ["", "all", "ALL,", "DP-1, hdmi-a-1", "all, -DP-2", "-all", "-all, DP-1", "DP-1, -DP-2"] {
            assert!(Seen::read(good).1.is_empty(), "{good}");
        }
    }

    fn named(id: &str, name: &str) -> Monitor {
        Monitor { id: id.into(), name: name.into(), rect: Rect::new(0.0, 0.0, 100.0, 100.0), width: 100, height: 100, scale: 1.0 }
    }

    /// Which of these it sees with this in the settings.
    fn seen_of(there: &[Monitor], value: &str) -> Vec<bool> {
        let seen = Seen::parse(value).by_id(there);
        there.iter().map(|m| seen.allows(&m.id)).collect()
    }

    /// The app shows two names of each monitor, and which one is for the settings is easy to miss. To let it see one, it has to be the id.
    #[test]
    fn what_is_left_out_by_another_name_is_not_seen_either() {
        let all = [named("DP-1", "Dell U2720Q (DP-1)"), named("DP-12", "Dell U2720Q (DP-12)"), named("HDMI-A-1", "LG ULTRAGEAR")];
        let sees = |value: &str| seen_of(&all, value);
        for lg in ["-LG", "-ultragear", "-LG-UltraGear", "-lgultragear", "-HDMI", "-hdmi_a_1"] {
            assert_eq!(sees(&format!("all, {lg}")), [true, true, false], "{lg}");
        }
        assert_eq!(sees("all, -Dell"), [false, false, true]);
        // The id of one is only that one.
        assert_eq!(sees("all, -DP-1"), [false, true, true]);
        assert_eq!(sees("all, -DP12"), [true, false, true]);
        // One that is not plugged in, and nothing at all.
        for other in ["-DP-3", "-BANK", "-_", "-."] {
            assert_eq!(sees(&format!("all, {other}")), [true, true, true], "{other}");
        }
        assert_eq!(sees("LG"), [false, false, false]);
        assert_eq!(sees("all"), [true, true, true]);
    }

    /// The settings and `ctl screens` show where each one is, and tomorrow another one can be there: that does not say which one stays
    /// out, so none is seen, and it is told as what is not understood.
    #[test]
    fn a_place_or_a_number_does_not_say_which_one_is_left_out() {
        let there = [named("DP-1", "LG"), named("DP-2", "LG")];
        // Every place that the app can tell, in each language.
        let desks = [
            (0..9).map(|n| at(1920.0 * f64::from(n), 0.0)).collect::<Vec<_>>(),
            (0..9).map(|n| at(0.0, 1080.0 * f64::from(n))).collect(),
            (0..9).map(|n| at(1920.0 * f64::from(n % 3), 1080.0 * f64::from(n / 3))).collect(),
        ];
        let told = desks.iter().flat_map(|rects| places(rects)).flat_map(|p| [Locale::En, Locale::Es].map(|lang| lang.place(&p)));
        let mut written: Vec<String> = told.flatten().flat_map(|p| ["-", "_", "."].map(|space| p.replace(' ', space))).collect();
        assert!(["Bottom-right", "Abajo_a_la_derecha", "Next.from.the.left", "Izquierda"].iter().all(|p| written.iter().any(|w| w == p)));
        // The way people cut them short, and the numbers.
        written.extend(["arriba-derecha", "a-la-derecha", "segunda", "DERECHA", "2", "02", "17"].map(str::to_string));
        for place in &written {
            for list in [format!("all, -{place}"), format!("-{place}"), format!("all, \u{2013}{place}"), format!("all, -DP-1, -{place}")] {
                assert_eq!(seen_of(&there, &list), [false, false], "{list}");
                assert!(Seen::parse(&list).unknown(&there).contains(&place.as_str()), "{list}: nobody would know");
            }
        }
        // One that is called so is that one.
        let odd = [named("Right", ""), named("2", "LG"), named("DP-3", "LG")];
        assert_eq!(seen_of(&odd, "all, -right"), [false, true, true]);
        assert_eq!(seen_of(&odd, "all, -2"), [true, false, true]);
        assert!(Seen::parse("all, -right, -2").unknown(&odd).is_empty());
        // What looks like a name can be of one that is not plugged in: the others are seen.
        for gone in ["DP-3", "610-41024-3", "BANK", "right-one", "C27"] {
            assert_eq!(seen_of(&there, &format!("all, -{gone}")), [true, true], "{gone}");
        }
    }

    /// The system can take a moment to say what one that has just been plugged in is called.
    #[test]
    fn one_without_a_name_yet_can_be_the_one_left_out() {
        let there = [named("DP-1", "Dell"), named("DP-2", "LG"), named("DP-3", "")];
        // It can be another LG, and also one that is not there.
        for lg in ["all, -LG", "all, -lg", "all, \u{2013}LG", "-LG", "all, -DP-2, -LG"] {
            assert_eq!(seen_of(&there, lg), [true, false, false], "{lg}");
        }
        assert_eq!(seen_of(&there, "all, -BANK"), [true, true, false]);
        assert!(Seen::parse("all, -BANK").unknown(&there).is_empty(), "nobody knows yet");
        // The id of one that is there is only that one, and whoever leaves out none sees them all.
        assert_eq!(seen_of(&there, "all, -DP-2"), [true, false, true]);
        assert_eq!(seen_of(&there, "all"), [true, true, true]);
        // One that never has a name goes by its id. Then the ones left out are others.
        assert_eq!([None, Some(""), Some("LG")].map(|told| name_of(told, false, "DP-3")), ["", "DP-3", "LG"]);
        assert_eq!([None, Some("Color LCD")].map(|told| name_of(told, true, "eDP-1")), ["", "Color LCD"]);
        assert!(BUILT_IN.contains(&name_of(Some(""), true, "eDP-1").as_str()));
        assert_eq!(seen_of(&[named("DP-3", "DP-3")], "all, -LG"), [true]);
    }

    /// Any list written by hand, of up to three words.
    #[test]
    fn a_change_leaves_a_list_written_by_hand_as_it_was() {
        const WORDS: [&str; 16] = [
            "all", "ALL", "DP-1", "dp-1", "-DP-1", "- dp-1", "DP-2", "-DP-2", "--DP-2", "-", "", "-all", "all -DP-2", "–DP-2", "GONE", "-GONE",
        ];
        let ids = ["DP-1", "DP-2", "GONE", "NEW"];
        for n in 0..WORDS.len().pow(3) {
            let value = [n / 256, n / 16 % 16, n % 16].map(|i| WORDS[i]).join(",");
            let before = Seen::parse(&value);
            for (id, on) in ids.iter().flat_map(|id| [(*id, true), (*id, false)]) {
                let text = before.with(id, on).text();
                let after = Seen::parse(&text);
                assert!(ids.iter().all(|i| after.allows(i) == if *i == id { on } else { before.allows(i) }), "{value:?} {id} {on}: {text:?}");
            }
        }
        assert!(!Seen::parse("all, –DP-2").allows("DP-2"), "with the dash of an editor");
    }

    #[test]
    fn a_screen_is_left_out_or_allowed_without_changing_the_others() {
        let after = |value: &str, id: &str, allowed: bool| Seen::parse(value).with(id, allowed).text();
        assert_eq!(after("all", "DP-1", false), "all, -DP-1");
        assert_eq!(after("all", "DP-1", true), "all");
        assert_eq!(after("all, -DP-1", "DP-2", false), "all, -DP-1, -DP-2");
        assert_eq!(after("all, -DP-1, -DP-2", "dp-2", true), "all, -DP-1");
        assert_eq!(after("all, -DP-1", "DP-1", true), "all");
        assert_eq!(after("DP-1, DP-2", "dp-2", false), "DP-1");
        assert_eq!(after("DP-1", "DP-2", true), "DP-1, DP-2");
    }

    /// Whoever lets one in with a click does not know what the list says: from then on it is seen, and nothing else changes.
    #[test]
    fn one_that_is_allowed_is_not_left_out_by_any_of_its_names() {
        const WORDS: [&str; 16] =
            ["all", "", "-LG", "-lg", "\u{2013}LG", "-Dell", "-DP-2", "-dp2", "-HDMI", "-BANK", "-DP-9", "-right", "-2", "-all", "DP-1", "LG"];
        // The last one is not plugged in when it is allowed.
        let all = [named("DP-1", "Dell"), named("DP-2", "LG"), named("HDMI-A-1", "LG"), named("DP-9", "BANK")];
        let after = |value: &str, id: &str| {
            let there = all[..3].iter().zip(seen_of(&all[..3], value));
            let there: Vec<_> = there.map(|(m, is_seen)| Listed { monitor: m.clone(), is_seen, ..Listed::default() }).collect();
            Seen::parse(value).allowing(id, &there).expect("all their names are known").text()
        };
        for n in 0..WORDS.len().pow(3) {
            let value = [n / 256, n / 16 % 16, n % 16].map(|i| WORDS[i]).join(",");
            for (i, one) in all[..3].iter().enumerate() {
                let text = after(&value, &one.id);
                let mut wanted = seen_of(&all, &value);
                wanted[i] = true;
                assert_eq!(seen_of(&all, &text), wanted, "{value:?} with {}: {text:?}", one.id);
            }
        }
        assert_eq!(after("all, -LG", "DP-2"), "all, -HDMI-A-1");
        assert_eq!(after("all, -LG, -HDMI-A-1", "DP-2"), "all, -HDMI-A-1");
        // The rest is as it was written: a name also leaves out the ones that are plugged in later.
        assert_eq!(after("all, -Dell, -LG, -BANK", "DP-1"), "all, -LG, -BANK");
    }

    /// Until the system says what it is called, nobody sees it and a list shows its id.
    #[test]
    fn one_without_a_name_yet_is_not_let_in_with_another() {
        let after = |value: &str, id: &str, name: &str, is_seen: bool| {
            let all = [("DP-1", "Dell", true), ("DP-2", "LG", false), ("DP-3", name, is_seen)];
            let there = all.map(|(id, name, is_seen)| Listed { monitor: named(id, name), is_seen, ..Listed::default() });
            Seen::parse(value).allowing(id, &there).map(|seen| seen.text())
        };
        let text = |text: &str| Some(text.to_string());
        assert_eq!(after("all, -LG", "DP-2", "DP-3", false), None);
        assert_eq!(after("all, -LG", "DP-2", "LG", false), text("all, -DP-3"));
        assert_eq!(after("all, -LG", "DP-2", "BenQ", true), text("all"));
        // It is let in itself, but not by the name that it can have.
        assert_eq!(after("all, -LG, -DP-3", "DP-3", "DP-3", false), text("all, -LG"));
    }

    #[test]
    fn where_apps_open() {
        assert_eq!(OpenOn::parse("usual"), OpenOn::Usual);
        assert_eq!(OpenOn::parse(""), OpenOn::Usual);
        assert_eq!(OpenOn::parse("Pointer"), OpenOn::Pointer);
        assert_eq!(OpenOn::parse("DP-2"), OpenOn::Screen("DP-2".into()));
    }
}
