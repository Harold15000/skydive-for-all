//! The monitors of the desktop: how they are numbered, where each one is, which one a window is on, and which of them the
//! app may see. Only numbers and names: the system gives the list and `FrameSource`, the images.

use std::sync::Arc;

use super::geometry::{Point, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// The name the system gives it, the same after restarting: it is what `screens` and `open_on` store.
    pub id: String,
    /// The one people know it by.
    pub name: String,
    /// Its place on the desktop, in the coordinates of the system.
    pub rect: Rect,
    /// Its physical pixels.
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

/// A monitor as the user sees it in a list.
#[derive(Clone, Debug, PartialEq)]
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
        let across = position(across.0, across.1, "left", "right");
        let down = position(down.0, down.1, "top", "bottom");
        match (down.as_str(), across.as_str()) {
            ("middle", "middle") => "center".to_string(),
            _ => [down, across].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "),
        }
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
}

impl Seen {
    pub fn parse(value: &str) -> Seen {
        let ids: Vec<String> = value.split(',').map(str::trim).filter(|v| !v.is_empty()).map(str::to_string).collect();
        if ids.is_empty() || ids.iter().any(|id| id.eq_ignore_ascii_case("all")) { Seen::All } else { Seen::Only(ids) }
    }

    pub fn allows(&self, id: &str) -> bool {
        match self {
            Seen::All => true,
            Seen::Only(ids) => ids.iter().any(|i| i.eq_ignore_ascii_case(id)),
        }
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
    fn which_screens_it_may_see() {
        assert_eq!(Seen::parse("all"), Seen::All);
        assert_eq!(Seen::parse("  "), Seen::All);
        let some = Seen::parse("DP-1, hdmi-a-1 ,");
        assert_eq!(some, Seen::Only(vec!["DP-1".into(), "hdmi-a-1".into()]));
        assert!(some.allows("DP-1") && some.allows("HDMI-A-1") && !some.allows("DP-2"));
        assert!(Seen::All.allows("DP-2"));
    }

    #[test]
    fn where_apps_open() {
        assert_eq!(OpenOn::parse("usual"), OpenOn::Usual);
        assert_eq!(OpenOn::parse(""), OpenOn::Usual);
        assert_eq!(OpenOn::parse("Pointer"), OpenOn::Pointer);
        assert_eq!(OpenOn::parse("DP-2"), OpenOn::Screen("DP-2".into()));
    }
}
