//! A window that is dragged goes all together over what stays behind it. What was beside it is under it now, and it is missing around the thing
//! that a mark is on, but not because that is another one like it: with the same button of another card, what was in the card is missing, and
//! something else has come in its place. So it is looked at both ways, from one image to the next one and back: each thing has gone with it,
//! or is where it was, or is under what has gone.

use super::print::{By, CLEAR, Coats, Edge, FEWEST_EDGES, edges, is_clean, is_in_view, is_near, reach};
use crate::core::geometry::Rect;
use crate::core::screen::Bgra;

/// How far around it, in points, and how many edges: what says which one of a list it is can be at the other side of its window.
const AROUND: f64 = 800.0;
const EDGES: usize = 960;
/// The same for what is right beside it, as the name of a product and its price.
const BESIDE: f64 = 60.0;
/// Of what would have gone with it, no more than this part is somewhere else when it is that one, as letters do that fall between two pixels.
const ODD: f64 = 0.15;
/// With any other one like it, there is at least this much more.
const MORE: f64 = 0.25;

/// How far something reaches to each side: to the left, up, to the right and down.
type Reach = [i32; 4];

/// Something in an image and all that there is around it, to know if in the next one it has gone somewhere with its window.
pub struct Window<'a> {
    before: &'a Bgra,
    image: &'a Bgra,
    /// What the app has painted in the next one.
    coats: &'a Coats,
    core: Rect,
    scale: f64,
    /// How far around it, in points.
    far: f64,
    around: Vec<Edge>,
}

/// How it would have gone.
#[derive(Clone, Copy, Debug)]
pub struct Went {
    /// How many edges have gone with it.
    edges: usize,
    /// How many are not where they should, for each one of those and of these. What just stays where it was says nothing.
    odd: f64,
}

impl Went {
    pub fn is_sure(&self) -> bool {
        self.edges >= FEWEST_EDGES && self.odd <= ODD
    }

    /// It is not clear that it is this one and not the other one.
    pub fn may_be(&self, other: &Went) -> bool {
        other.odd < self.odd + MORE
    }
}

impl<'a> Window<'a> {
    pub fn of(before: &'a Bgra, image: &'a Bgra, coats: &'a Coats, core: Rect, scale: f64) -> Window<'a> {
        Window::within(AROUND, before, image, coats, core, scale)
    }

    /// Only with what is right beside it.
    pub fn beside(before: &'a Bgra, image: &'a Bgra, coats: &'a Coats, core: Rect, scale: f64) -> Window<'a> {
        Window::within(BESIDE, before, image, coats, core, scale)
    }

    fn within(far: f64, before: &'a Bgra, image: &'a Bgra, coats: &'a Coats, core: Rect, scale: f64) -> Window<'a> {
        Window { before, image, coats, core, scale, far, around: around(before, &core, far * scale, scale) }
    }

    /// If it is `by` further now.
    pub fn went(&self, by: By) -> Went {
        self.went_within(by, ODD + MORE)
    }

    /// It is not clear that it is where it would have gone as `sure`, and not `by` further.
    pub fn may_be(&self, sure: &Went, by: By) -> bool {
        sure.may_be(&self.went_within(by, sure.odd + MORE))
    }

    /// With more than `most` that is odd on the way there, nothing is looked at on the way back, which is the slow one.
    fn went_within(&self, by: By, most: f64) -> Went {
        let is_seen = |e: &Edge, by: By| is_clean(e, self.coats, by);
        let forth = goes(self.around.iter().filter(|e| is_seen(e, (0, 0)) && is_seen(e, by)), self.image, &self.core, by);
        if forth.odd > most {
            return forth;
        }
        let there = Rect { x: self.core.x + f64::from(by.0), y: self.core.y + f64::from(by.1), ..self.core };
        let come = around(self.image, &there, self.far * self.scale, self.scale);
        let back = goes(come.iter().filter(|e| is_seen(e, (0, 0))), self.before, &there, (-by.0, -by.1));
        Went { edges: forth.edges.min(back.edges), odd: forth.odd.max(back.odd) }
    }
}

/// If what is known since it was drawn, when it was at `core`, says too that it is `by` further from there. In the last image there may be
/// nothing left of what says which one of a list it is: the title of a card goes out of view before its button.
pub fn agrees(known: &[Edge], image: &Bgra, coats: &Coats, core: &Rect, by: By) -> bool {
    let is_seen = |e: &&Edge| is_clean(e, coats, (0, 0)) && is_clean(e, coats, by);
    goes(known.iter().filter(is_seen), image, core, by).is_sure()
}

/// Only what is clear: a window that is lit a bit more is still the same. `far`: in pixels.
fn around(image: &Bgra, core: &Rect, far: f64, scale: f64) -> Vec<Edge> {
    edges(image, &core.inset(-far), EDGES, reach(scale), |e| e.is_clear(CLEAR) && !core.contains(e.point()))
}

/// An edge, whether it has gone with it, and whether it is where it was.
struct One<'a> {
    edge: &'a Edge,
    goes: bool,
    stays: bool,
}

/// How what there is around `core` in one image would have gone with it in the other one.
fn goes<'a>(edges: impl Iterator<Item = &'a Edge>, to: &Bgra, core: &Rect, by: By) -> Went {
    let of = |edge: &'a Edge| One { edge, goes: is_near(edge, to, by), stays: is_near(edge, to, (0, 0)) };
    let all: Vec<One> = edges.filter(|e| is_in_view(e, to, by)).map(of).collect();
    let area = grown(&all, [-core.x as i32, -core.y as i32, core.max_x() as i32, core.max_y() as i32]);
    // It ends somewhere before the first thing that has not gone.
    let mut until = area;
    for (side, until) in until.iter_mut().enumerate() {
        *until = beyond(&all, &area, side).filter(|(_, one)| !one.goes).map(|(far, _)| far - 1).min().unwrap_or(i32::MAX);
    }
    let (mut went, mut odd) = (0, 0);
    for one in &all {
        let sides = one.edge.sides();
        let is_under = |area: &Reach| one.edge.back(by).sides().iter().any(|side| is_in(*side, area));
        let is_so = if sides.iter().all(|side| is_in(*side, &area)) {
            one.goes
        } else if sides.iter().any(|side| is_in(*side, &until)) || !one.goes && !one.stays && is_under(&until) {
            // Nobody knows if it is of it, or it is under it.
            continue;
        } else {
            one.goes || one.stays && !is_under(&area)
        };
        went += usize::from(one.goes && !one.stays);
        odd += usize::from(!is_so);
    }
    Went { edges: went, odd: odd as f64 / (went + odd).max(1) as f64 }
}

fn is_in((x, y): (i32, i32), area: &Reach) -> bool {
    [-x, -y, x, y].iter().zip(area).all(|(far, until)| far <= until)
}

/// What there is beyond one side of an area, across all of it, and how far.
fn beyond<'a>(all: &'a [One<'a>], area: &Reach, side: usize) -> impl Iterator<Item = (i32, &'a One<'a>)> {
    let (from, mut wide) = (area[side], *area);
    wide[side] = i32::MAX;
    all.iter().filter_map(move |one| {
        let sides = one.edge.sides();
        let far = sides.iter().map(|(x, y)| [-x, -y, *x, *y][side]).max()?;
        (far > from && sides.iter().all(|at| is_in(*at, &wide))).then_some((far, one))
    })
}

/// As far to each side as there is more of what has gone than of what has not. Some of what stays behind it looks by chance as if it had gone
/// too: it does not reach further for a couple of them.
fn grown(all: &[One], mut area: Reach) -> Reach {
    const BY_CHANCE: i32 = 2;
    loop {
        let was = area;
        for side in 0..4 {
            let weight = |one: &One| if one.goes { i32::from(!one.stays) } else { -1 };
            let mut there: Vec<(i32, i32)> = beyond(all, &area, side).map(|(far, one)| (far, weight(one))).collect();
            there.sort_unstable();
            let mut sum = 0;
            for (_, more) in &mut there {
                sum += *more;
                *more = sum;
            }
            let enough = there.iter().map(|(_, sum)| *sum).max().unwrap_or(0) - BY_CHANCE;
            if let Some((far, _)) = there.iter().find(|(_, sum)| enough > 0 && *sum >= enough) {
                area[side] = *far;
            }
        }
        if area == was {
            return area;
        }
    }
}
