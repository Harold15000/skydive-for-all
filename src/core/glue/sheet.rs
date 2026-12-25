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
/// The border of something big, such as a photo or a note that is always there over the page, has to be compared with the letters of the
/// page, that are thin and many: it counts this much less.
const BORDER: f64 = 0.02;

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
        let is_in = |(x, y): By| x >= 0 && y >= 0 && x < nx && y < ny;
        let mut cells = vec![None; (nx * ny) as usize];
        let (from, light) = ((x / every, y / every), is_bare(seen(x, y)).then(|| print::light(image, x, y)));
        // It is slow to ask what the app has painted: only where it matters.
        let shades: Vec<Option<f64>> = (0..nx * ny).map(|i| seen(i % nx * every, i / nx * every)).collect();
        // From one to the next one: how bright it is there, and if all of it is seen. None: there is something in the way.
        let goes = |(x, y): By, (dx, dy): By, light: Option<i32>| {
            let shade = shades[at((x + dx, y + dy))];
            if !is_bare(shade) && shade == shades[at((x, y))] {
                return Some((light, false));
            }
            let (mut here, mut is_all_seen) = (light, true);
            for i in 1..=every {
                let (x, y) = (x * every + dx * i, y * every + dy * i);
                let now = print::light(image, x, y);
                let is_as_here = here.is_some_and(|here| (now - here).abs() < ANOTHER);
                if is_as_here && i < every {
                    continue;
                }
                if !is_bare(if i == every { shade } else { seen(x, y) }) {
                    is_all_seen = false;
                } else if is_as_here || here.is_none() {
                    // It may be a bit brighter in one part than in another one.
                    here = Some(now);
                } else {
                    return None;
                }
            }
            Some((here, is_all_seen))
        };
        cells[at(from)] = Some(light);
        let mut next = vec![(from, light)];
        while let Some(((x, y), light)) = next.pop() {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = (x + dx, y + dy);
                if !is_in(to) || cells[at(to)].is_some() {
                    continue;
                }
                let Some((now, is_all_seen)) = goes((x, y), (dx, dy), light) else { continue };
                // The app may have painted over a border: beside there it is seen.
                let is_clear = |(x, y): By| !is_in((x, y)) || !is_in((x + dx, y + dy)) || goes((x, y), (dx, dy), light).is_some();
                if is_all_seen || is_clear((x + dy, y + dx)) && is_clear((x - dy, y - dx)) {
                    cells[at(to)] = Some(now);
                    next.push((to, now));
                }
            }
        }
        Sheet { image, seen, every, size: (nx, ny), cells }
    }

    /// The part of the image that has all of it.
    pub fn area(&self) -> Rect {
        let nx = self.size.0;
        let all = self.cells.iter().enumerate().filter(|(_, cell)| cell.is_some()).map(|(i, _)| (i as i32 % nx, i as i32 / nx));
        let (a, b) = all.fold((self.size, (0, 0)), |(a, b), (x, y)| ((a.0.min(x), a.1.min(y)), (b.0.max(x), b.1.max(y))));
        let [x, y, w, h] = [a.0, a.1, b.0 - a.0 + 1, b.1 - a.1 + 1].map(|cells| f64::from(cells * self.every));
        Rect::new(x, y, w, h)
    }

    /// It is not the one that was there, but something that is over it, or that was behind it: one of the two is much smaller, and it ends
    /// somewhere else. One of its sides may be of something that was there, such as the bar that a menu hangs from.
    pub fn is_another(&self, was: Rect) -> bool {
        let (now, cell) = (self.area(), f64::from(self.every));
        let sides = [now.x - was.x, now.y - was.y, now.max_x() - was.max_x(), now.max_y() - was.max_y()];
        let (big, small) = ((now.w * now.h).max(was.w * was.h), (now.w * now.h).min(was.w * was.h));
        2.0 * small < big && sides.into_iter().filter(|far| far.abs() >= cell).count() >= 3
    }

    /// How much of a part of the image is the sheet itself, from 0 to 1: between the letters that are written on it there is a lot of it,
    /// and in a window that is over it, nothing.
    pub fn share_in(&self, area: &Rect) -> f64 {
        let ((nx, ny), every) = (self.size, f64::from(self.every));
        let within = |from: f64, to: f64, most: i32| ((from / every).ceil().max(0.0) as i32)..(((to / every).floor() as i32 + 1).min(most));
        let (across, down) = (within(area.x, area.max_x(), nx), within(area.y, area.max_y(), ny));
        let all = across.len() * down.len();
        let of_it = down.flat_map(|y| across.clone().map(move |x| (x, y))).filter(|cell| self.is_of(*cell)).count();
        of_it as f64 / all.max(1) as f64
    }

    fn is_of(&self, (i, j): (i32, i32)) -> bool {
        i >= 0 && j >= 0 && i < self.size.0 && j < self.size.1 && self.cells[(j * self.size.0 + i) as usize].is_some()
    }

    /// It is the border of something big that is over the sheet, such as a photo or a window, and not of a letter: there is nothing of the
    /// sheet for a while after it.
    pub fn is_border(&self, edge: &Edge) -> bool {
        let [a, b] = edge.sides();
        let (from, to) = match (self.is_at(a), self.is_at(b)) {
            (true, false) => (a, b),
            (false, true) => (b, a),
            _ => return false,
        };
        let (dx, dy) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
        let (i, j) = (to.0 / self.every, to.1 / self.every);
        !(1..=3).any(|far| self.is_of((i + dx * far, j + dy * far)))
    }

    /// It is written there: one of its two sides is the sheet itself.
    pub fn has(&self, edge: &Edge) -> bool {
        edge.sides().into_iter().any(|side| self.is_at(side))
    }

    /// From the nearest points of the sheet there is nothing until there.
    fn is_at(&self, (x, y): (i32, i32)) -> bool {
        if x < 0 || y < 0 || x >= self.image.width as i32 || y >= self.image.height as i32 {
            return false;
        }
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

/// If something of an image is not where it was in the other one. None: the same thing is there and also that `way`, and nobody can say.
pub fn goes(before: &Bgra, image: &Bgra, way: Option<By>) -> impl Fn(&Edge) -> Option<bool> {
    move |e| match e.is_exactly_at(before, image, (0, 0)) {
        true if way.is_some_and(|way| e.is_exactly_at(before, image, way)) => None,
        is_there => Some(!is_there),
    }
}

/// How much each edge of what is written on a sheet counts. None: it is not there.
fn says(sheet: &Sheet) -> impl Fn(&Edge) -> Option<f64> {
    // Where all of it ends is the border of its window, that says nothing of what is there.
    let (all, cell) = (sheet.area(), f64::from(sheet.every));
    let is_in = move |(x, y): By| {
        let (x, y) = (f64::from(x), f64::from(y));
        x >= all.x && y >= all.y && x <= all.max_x() - cell && y <= all.max_y() - cell
    };
    move |e| (sheet.has(e) && e.sides().into_iter().all(is_in)).then(|| if sheet.is_border(e) { BORDER } else { 1.0 })
}

/// What there is around a place: how much of it is not where it was, and how much is. As seen from the place: what is twice as far looks
/// four times smaller.
#[derive(Clone, Copy, Debug, Default)]
pub struct Around {
    pub goes: f64,
    pub stays: f64,
    /// How many edges there are of each, however far they are.
    pub all: (usize, usize),
}

impl Around {
    /// What is written on its same sheet, in a part of it. `image`: the other one that it is compared with. `way`: where what goes has gone.
    pub fn on(sheet: &Sheet, image: &Bgra, part: &Rect, place: Rect, way: By) -> Around {
        Around::with_on(sheet, part, place, way, goes(sheet.image, image, Some(way)))
    }

    /// All that is written on its same sheet, with something else in an area of the other image: in all of it, and in some places beside it.
    pub fn without(sheet: &Sheet, image: &Bgra, area: Rect, place: Rect) -> Around {
        let goes = |e: &Edge| Some(area.contains(e.point()) || !e.is_exactly_at(sheet.image, image, (0, 0)));
        Around::of(sheet.image, &print::whole(image), place, (0, 0), sheet.seen, goes, says(sheet))
    }

    /// Whatever there is in a part of the image. `way`: None if there is something else instead.
    pub fn within(before: &Bgra, image: &Bgra, part: &Rect, place: Rect, way: Option<By>, seen: Seen) -> Around {
        Around::of(before, part, place, way.unwrap_or_default(), seen, goes(before, image, way), |_| Some(1.0))
    }

    /// Of what is written on its same sheet, in a part of it, how much `goes` with something that went that `way`, and how much not.
    pub fn with_on(sheet: &Sheet, part: &Rect, place: Rect, way: By, goes: impl Fn(&Edge) -> Option<bool>) -> Around {
        Around::of(sheet.image, part, place, way, sheet.seen, goes, says(sheet))
    }

    /// The same, whatever there is in a part of the image.
    pub fn with_in(before: &Bgra, part: &Rect, place: Rect, way: By, seen: Seen, goes: impl Fn(&Edge) -> Option<bool>) -> Around {
        Around::of(before, part, place, way, seen, goes, |_| Some(1.0))
    }

    /// `goes`: if each edge has gone. None: nobody can say. `says`: how much it counts. None: it does not.
    fn of(
        before: &Bgra,
        part: &Rect,
        place: Rect,
        way: By,
        seen: Seen,
        goes: impl Fn(&Edge) -> Option<bool>,
        says: impl Fn(&Edge) -> Option<f64>,
    ) -> Around {
        let skips: Skips = &|x, y| seen(x, y).is_none_or(|k| k < THROUGH);
        let written = print::edges(before, part, WRITTEN, 2, |e| !e.is_of_the_app(skips) && says(e).is_some() && goes(e).is_some());
        let (aside, close) = (|way: i32, other: i32| if way == 0 && other != 0 { ASIDE } else { 1.0 }, place.w.min(place.h) / 2.0);
        let mut out = Around::default();
        for e in written {
            // How far from its border it is, to each side.
            let beyond = |at: i32, from: f64, to: f64| (f64::from(at) - to).max(0.0) - (from - f64::from(at)).max(0.0);
            let (dx, dy) = (beyond(e.x, place.x, place.max_x()), beyond(e.y, place.y, place.max_y()));
            let far = (dx * aside(way.0, way.1)).powi(2) + (dy * aside(way.1, way.0)).powi(2) + close * close;
            let size = says(&e).unwrap_or_default() / far;
            if goes(&e) == Some(true) {
                let is_away = dx * f64::from(way.0) + dy * f64::from(way.1) > 0.0;
                (out.goes, out.all.0) = (out.goes + if is_away { AWAY * size } else { size }, out.all.0 + 1);
            } else {
                (out.stays, out.all.1) = (out.stays + size, out.all.1 + 1);
            }
        }
        out
    }

    /// How much of it has stayed, from 0 to 1, however far it is. None: there is nothing that says it.
    pub fn stayed(&self) -> Option<f64> {
        let (goes, stays) = self.all;
        (goes + stays > 0).then(|| stays as f64 / (goes + stays) as f64)
    }
}
