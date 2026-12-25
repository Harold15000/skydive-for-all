//! What a place with nothing in it is on, such as the paper of a page, and what is written there around it.

use super::is_bare;
use super::print::{self, By, Edge, Seen, Skips, THROUGH};
use crate::core::geometry::Rect;
use crate::core::screen::Bgra;

/// How different a brightness is, of 255, when it is another one.
pub const ANOTHER: i32 = 12;
/// In each side of the image, the points that are looked at to know where the sheet is.
const ACROSS: i32 = 240;
/// The edges that are looked at in all the image to know what is around a place.
const WRITTEN: usize = 2_000;
/// What goes up and down takes what is above and below it, and what goes to a side, what is beside it. The rest is as if it was this many
/// times further.
const ASIDE: f64 = 3.0;
/// If it goes away from the place, a line may have been added in between, or a part of the page has opened: it counts this much less.
const AWAY: f64 = 0.5;

/// From a place there is a way all over its sheet without going over anything. What the app has painted is not in the way.
pub struct Sheet<'a> {
    image: &'a Bgra,
    seen: Seen<'a>,
    /// It is known every these many pixels.
    every: i32,
    size: By,
    /// How bright it is at each one, if something of it had been seen by then. None: it is not the sheet.
    cells: Vec<Option<Option<i32>>>,
}

impl<'a> Sheet<'a> {
    /// The one that there is in a pixel.
    pub fn of(image: &'a Bgra, (x, y): (i32, i32), seen: Seen<'a>) -> Sheet<'a> {
        let every = (image.width as i32 / ACROSS).max(1);
        let (nx, ny) = ((image.width as i32 - 1) / every + 1, (image.height as i32 - 1) / every + 1);
        let (x, y) = (x.clamp(0, image.width as i32 - 1), y.clamp(0, image.height as i32 - 1));
        let at = |(x, y): (i32, i32)| (y * nx + x) as usize;
        let mut cells = vec![None; (nx * ny) as usize];
        let (from, light) = ((x / every, y / every), is_bare(seen(x, y)).then(|| print::light(image, x, y)));
        cells[at(from)] = Some(light);
        let mut next = vec![(from, light)];
        while let Some(((x, y), light)) = next.pop() {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = (x + dx, y + dy);
                if to.0 < 0 || to.1 < 0 || to.0 >= nx || to.1 >= ny || cells[at(to)].is_some() {
                    continue;
                }
                let mut here = light;
                let is_clear = (1..=every).all(|i| {
                    let (x, y) = (x * every + dx * i, y * every + dy * i);
                    let now = is_bare(seen(x, y)).then(|| print::light(image, x, y));
                    let is_even = now.zip(here).is_none_or(|(now, here)| (now - here).abs() < ANOTHER);
                    here = here.or(now);
                    is_even
                });
                if is_clear {
                    // It may be a bit brighter in one part than in another one.
                    let now = is_bare(seen(to.0 * every, to.1 * every)).then(|| print::light(image, to.0 * every, to.1 * every));
                    cells[at(to)] = Some(now.or(here));
                    next.push((to, now.or(here)));
                }
            }
        }
        Sheet { image, seen, every, size: (nx, ny), cells }
    }

    /// It is written there: one of its two sides is the sheet itself.
    pub fn has(&self, edge: &Edge) -> bool {
        edge.sides().into_iter().any(|side| self.is_at(side))
    }

    /// From the nearest points of the sheet there is nothing until there.
    fn is_at(&self, (x, y): (i32, i32)) -> bool {
        let (every, (nx, ny)) = (self.every, self.size);
        let is_near = |(dx, dy): (i32, i32)| {
            let (i, j) = (x / every + dx, y / every + dy);
            let is_in = i >= 0 && j >= 0 && i < nx && j < ny;
            let Some(light) = is_in.then(|| self.cells[(j * nx + i) as usize]).flatten().flatten() else { return false };
            let from = (i * every, j * every);
            let long = (x - from.0).abs().max((y - from.1).abs());
            (1..=long).all(|k| {
                let (x, y) = (from.0 + (x - from.0) * k / long, from.1 + (y - from.1) * k / long);
                (print::light(self.image, x, y) - light).abs() < ANOTHER || !is_bare((self.seen)(x, y))
            })
        };
        [(0, 0), (1, 0), (0, 1), (1, 1), (-1, 0), (0, -1)].into_iter().any(is_near)
    }
}

/// What is written around a place, on its same sheet: how much of it is not where it was, and how much is. As seen from the place: what
/// is twice as far looks four times smaller.
#[derive(Clone, Copy, Debug, Default)]
pub struct Around {
    pub goes: f64,
    pub stays: f64,
    /// How many edges there are of each, however far they are.
    pub all: (usize, usize),
}

impl Around {
    /// `image`: what comes after the sheet. `way`: where what goes has gone. None: there is something else instead.
    pub fn of(sheet: &Sheet, image: &Bgra, place: Rect, way: Option<By>) -> Around {
        let before = sheet.image;
        let goes = |e: &Edge| match (e.is_exactly_at(before, image, (0, 0)), way) {
            (false, _) => Some(true),
            // The same thing is also there: nobody can say.
            (true, Some(way)) if e.is_exactly_at(before, image, way) => None,
            (true, _) => Some(false),
        };
        let skips: Skips = &|x, y| (sheet.seen)(x, y).is_none_or(|k| k < THROUGH);
        let written = print::edges(before, &print::whole(before), WRITTEN, 2, |e| !e.is_of_the_app(skips) && sheet.has(e) && goes(e).is_some());
        let (aside, close) = (|way: i32, other: i32| if way == 0 && other != 0 { ASIDE } else { 1.0 }, place.w.min(place.h) / 2.0);
        let way = way.unwrap_or_default();
        let mut out = Around::default();
        for e in written {
            // How far from its border it is, to each side.
            let beyond = |at: i32, from: f64, to: f64| (f64::from(at) - to).max(0.0) - (from - f64::from(at)).max(0.0);
            let (dx, dy) = (beyond(e.x, place.x, place.max_x()), beyond(e.y, place.y, place.max_y()));
            let size = 1.0 / ((dx * aside(way.0, way.1)).powi(2) + (dy * aside(way.1, way.0)).powi(2) + close * close);
            if goes(&e) == Some(true) {
                let is_away = dx * f64::from(way.0) + dy * f64::from(way.1) > 0.0;
                (out.goes, out.all.0) = (out.goes + if is_away { AWAY * size } else { size }, out.all.0 + 1);
            } else {
                (out.stays, out.all.1) = (out.stays + size, out.all.1 + 1);
            }
        }
        out
    }
}
