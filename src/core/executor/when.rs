//! `click_when`: a click on something that the model has not seen yet, as soon as it comes up. The model says what it is by its
//! name, and accessibility says where. Nothing that only looks like it will do: it has to be one single control with exactly that
//! name, which was not there before, in the window that the model saw.

use super::*;
use crate::core::desktop::{Control, plain_name};
use crate::core::named;

/// The most that it waits for the screen to change.
const WAIT_MS: f64 = 2_000.0;
/// Accessibility can be a moment behind what is painted: if it does not find it, it is asked once more after this.
const ASK_AGAIN_MS: f64 = 120.0;
/// How alike the picture of a control and a place of another image have to be for it to be the same one, from 0 to 1. Measured
/// with letters: one that moves gives 0.81 or more, also when it falls between two pixels, and something else, 0.53 or less.
const SAME_PICTURE: f64 = 0.7;
/// How many of its pixels are compared, at most. They are more than those of a button.
const COMPARED: usize = 4_000;
/// The least contrast of something that can be read.
const LEAST_CONTRAST: f64 = 3.0;
/// To look for it in a whole image, first with this many of its pixels, that have to be this much alike: millions of places are
/// left out in some milliseconds, and in the few that remain all of it is compared.
const GLANCED: usize = 32;
const GLANCE: f32 = 0.5;
/// The edge of a control, and how different from what is behind it something that can be read is.
const EDGE: f64 = 3.0;
const READABLE: f64 = 24.0;
/// What is there to be clicked, as Windows calls it. A Mac has its own names for them (`named::CLICKABLE`). A text or an image with
/// that name can be anything.
const CLICKABLE: [&str; 9] =
    ["Button", "MenuItem", "Hyperlink", "SplitButton", "CheckBox", "RadioButton", "TabItem", "ListItem", "TreeItem"];

const NOT_THERE: &str = "not_there";

/// Where it is, and the image and the windows that say so.
struct Found {
    at: Point,
    frame: Arc<Frame>,
    windows: Vec<WindowStamp>,
}

/// The last `click_when` that clicked.
pub(super) struct Clicked {
    turn: usize,
    name: String,
    /// The image it was in.
    frame: Arc<Frame>,
}

fn centre(place: &Rect) -> Point {
    Point::new(place.x + place.w / 2.0, place.y + place.h / 2.0)
}

/// What a control looks like.
struct Picture {
    /// The size of the image that it is in.
    width: i64,
    height: i64,
    /// Where each one is, from the corner of the control, and how much brighter than the mean of all.
    pixels: Vec<(i64, i64, f64)>,
    /// The sum of the squares of those differences.
    spread: f64,
    corner: (i64, i64),
}

fn brightness(frame: &Frame, x: i64, y: i64) -> f64 {
    let i = (y as usize * frame.image.width as usize + x as usize) * 4;
    f64::from(frame.image.data[i..i + 3].iter().map(|c| u32::from(*c)).sum::<u32>()) / 3.0
}

impl Picture {
    /// None if there is nothing to be seen there.
    fn of(frame: &Frame, place: Rect) -> Option<Picture> {
        let (width, height) = (i64::from(frame.image.width), i64::from(frame.image.height));
        let (left, top) = (place.x.round().max(0.0) as i64, place.y.round().max(0.0) as i64);
        let (right, bottom) = ((place.max_x().round() as i64).min(width), (place.max_y().round() as i64).min(height));
        let all = ((right - left).max(0) * (bottom - top).max(0)) as usize;
        let step = (1..).find(|s| all / (s * s) <= COMPARED).unwrap_or(1);
        let rows = (top..bottom).step_by(step);
        let mut pixels: Vec<(i64, i64, f64)> =
            rows.flat_map(|y| (left..right).step_by(step).map(move |x| (x - left, y - top, brightness(frame, x, y)))).collect();
        let mean = pixels.iter().map(|p| p.2).sum::<f64>() / pixels.len().max(1) as f64;
        pixels.iter_mut().for_each(|p| p.2 -= mean);
        let spread = pixels.iter().map(|p| p.2 * p.2).sum::<f64>();
        let is_plain = spread <= LEAST_CONTRAST * LEAST_CONTRAST * pixels.len() as f64;
        (!is_plain).then_some(Picture { width, height, pixels, spread, corner: (left, top) })
    }

    /// Whether another image has it, there or anywhere in its row or its column: a page that makes room for something moves the
    /// rest. The colours do not count, since a button lights up.
    fn is_in(&self, other: &Frame) -> bool {
        if (i64::from(other.image.width), i64::from(other.image.height)) != (self.width, self.height) {
            return false;
        }
        let (left, top) = self.corner;
        let near = -2..=2;
        let down = near.clone().flat_map(|d| (0..self.height).map(move |y| (left + d, y)));
        let along = near.flat_map(|d| (0..self.width).map(move |x| (x, top + d)));
        down.chain(along).any(|(x, y)| self.is_at(other, x, y))
    }

    /// Only what can be read in it: a control that gets wider has its name in the middle.
    fn label(frame: &Frame, place: Rect) -> Option<Picture> {
        let (left, top) = ((place.x + EDGE).round().max(0.0) as i64, (place.y + EDGE).round().max(0.0) as i64);
        let right = ((place.max_x() - EDGE).round() as i64).min(i64::from(frame.image.width));
        let bottom = ((place.max_y() - EDGE).round() as i64).min(i64::from(frame.image.height));
        let all = || (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y, brightness(frame, x, y))));
        let mut levels = [0; 256];
        all().for_each(|(_, _, b)| levels[b as usize] += 1);
        let behind = (0..levels.len()).max_by_key(|&level| levels[level])? as f64;
        let edges = |(x0, y0, x1, y1): (i64, i64, i64, i64), (x, y, _)| (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        let nothing = (i64::MAX, i64::MAX, 0, 0);
        let (x0, y0, x1, y1) = all().filter(|(_, _, b)| (b - behind).abs() > READABLE).fold(nothing, edges);
        (x1 > x0).then(|| Rect::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64)).and_then(|r| Picture::of(frame, r))
    }

    /// All the places of another image that have it.
    fn places_in(&self, other: &Frame) -> Vec<(i64, i64)> {
        if (i64::from(other.image.width), i64::from(other.image.height)) != (self.width, self.height) {
            return vec![];
        }
        let some: Vec<&(i64, i64, f64)> = self.pixels.iter().step_by(self.pixels.len().div_ceil(GLANCED).max(1)).collect();
        let count = some.len() as f32;
        let mean = some.iter().map(|p| p.2 as f32).sum::<f32>() / count;
        let own = some.iter().map(|p| (p.2 as f32 - mean).powi(2)).sum::<f32>();
        let (wide, high) = self.pixels.iter().fold((0, 0), |(x, y), p| (x.max(p.0), y.max(p.1)));
        let grey: Vec<f32> = (0..self.height).flat_map(|y| (0..self.width).map(move |x| brightness(other, x, y) as f32)).collect();
        let across = (self.width - wide) as usize;
        let mut found = vec![];
        for top in 0..self.height - high {
            // Of each place of this row: the sum of its pixels, that of their squares, and that of their products with these ones.
            let (mut sums, mut squares, mut products) = (vec![0.0_f32; across], vec![0.0_f32; across], vec![0.0_f32; across]);
            for (x, y, difference) in &some {
                let from = ((top + y) * self.width + x) as usize;
                let difference = *difference as f32 - mean;
                let sums = sums.iter_mut().zip(&mut squares).zip(&mut products);
                for (((sum, square), product), there) in sums.zip(&grey[from..from + across]) {
                    *sum += there;
                    *square += there * there;
                    *product += there * difference;
                }
            }
            for (left, ((sum, square), product)) in sums.iter().zip(&squares).zip(&products).enumerate() {
                let spread = square - sum * sum / count;
                let is_alike = spread > 0.0 && product * product >= GLANCE * GLANCE * spread * own;
                if is_alike && self.is_at(other, left as i64, top) {
                    found.push((left as i64, top));
                }
            }
        }
        found
    }

    /// Whether the page brought it here from another place of an earlier image, or it was here with other edges. If what was in that
    /// place goes on there, this is another one with the same name. So it is if that was clicked: it is what brought this one.
    fn has_moved(&self, earlier: &Frame, now: &Frame, was_clicked: &dyn Fn(i64, i64) -> bool) -> bool {
        self.places_in(earlier).into_iter().any(|(x, y)| {
            let is_here = (x - self.corner.0).abs() <= 2 && (y - self.corner.1).abs() <= 2;
            is_here || !(self.is_at(now, x, y) || was_clicked(x, y))
        })
    }

    fn is_at(&self, other: &Frame, left: i64, top: i64) -> bool {
        let (Some(first), Some(last)) = (self.pixels.first(), self.pixels.last()) else { return false };
        if left + first.0 < 0 || top + first.1 < 0 || left + last.0 >= self.width || top + last.1 >= self.height {
            return false;
        }
        let (mut sum, mut squares, mut product) = (0.0, 0.0, 0.0);
        for (x, y, difference) in &self.pixels {
            let there = brightness(other, left + x, top + y);
            sum += there;
            squares += there * there;
            product += there * difference;
        }
        let count = self.pixels.len() as f64;
        let spread = squares - sum * sum / count;
        spread > LEAST_CONTRAST * LEAST_CONTRAST * count && product.abs() >= SAME_PICTURE * (spread * self.spread).sqrt()
    }
}

impl Executor {
    /// Waits for what has this name to come up after `seen`, and clicks it.
    pub(super) fn click_when(&mut self, step: &Step, name: &str, seen: &Arc<Frame>, ctx: &StepContext) -> Result<Outcome, Refusal> {
        let then = ctx.around.in_front.as_ref().map(|w| w.id);
        let deadline = now_ms() + WAIT_MS;
        let mut since = seen.clone();
        let found = loop {
            self.early_wakes = 0;
            self.wait((deadline - now_ms()).max(0.0) as u32, &since, ctx.around.in_front.as_ref())?;
            let mut found = self.came_up(name, seen, then, ctx);
            let is_missing = |found: &Result<Found, Refusal>| found.as_ref().is_err_and(|refusal| refusal.code == NOT_THERE);
            if self.woke_early && is_missing(&found) {
                sleep_ms(ASK_AGAIN_MS);
                self.user()?;
                found = self.came_up(name, seen, then, ctx);
            }
            // What was clicked lights up at once, and what it brings can take a while.
            let is_to_come = self.woke_early && is_missing(&found) && self.is_only_lit() && now_ms() < deadline;
            match self.latest(seen).filter(|_| is_to_come) {
                Some(latest) => since = latest,
                None => break found,
            }
        };
        (self.woke_early, self.early_wakes) = (false, 0);
        let Found { at, frame, windows } = found?;
        // From here on it is a click like any other one, with all its checks, by a model that has seen this image.
        let Point { x, y } = frame.geometry.to_image(at);
        let click = Step { name: "click".into(), command: Command::Click { x, y, kind: ClickKind::Left }, ..step.clone() };
        let outcome = self.run(&click, &StepContext { frame: frame.clone(), windows: Arc::new(windows), ..ctx.clone() })?;
        (self.found_at, self.unseen_click) = (Some(at), Some(ctx.turn));
        self.came_up = Some(Clicked { turn: ctx.turn, name: plain_name(name), frame });
        Ok(outcome)
    }

    /// What has this name and was not in `seen`, if there is no doubt. `then` is the window that was in front.
    fn came_up(&self, name: &str, seen: &Frame, then: Option<u64>, ctx: &StepContext) -> Result<Found, Refusal> {
        let doubt = |code: &str, message: &str| refuse(code, message, Rejection::NotThere);
        let Some(window) = self.desktop.front_window().filter(|w| then == Some(w.id)) else {
            let message = "another window came to the front; look at the new image";
            return Err(refuse("window_changed", message, Rejection::WindowChanged));
        };
        if let Some(app) = self.blocked_name(window.pid) {
            return Err(refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(Some(app)));
        }
        let Some(frame) = self.latest(seen).filter(|f| f.geometry == seen.geometry) else {
            return Err(Rejection::StreamStalled.into());
        };
        let wanted = plain_name(name);
        let is_clickable = |role: &str| CLICKABLE.contains(&role) || named::CLICKABLE.contains(&role);
        let is_it = |c: &Control| {
            plain_name(&c.name) == wanted && c.is_enabled && is_clickable(&c.element.role) && !c.bounds.is_empty()
        };
        let mut named = if wanted.is_empty() { Vec::new() } else { self.desktop.named(name) };
        named.retain(is_it);
        // The entry of a list and the link in it are the same thing.
        let is_around = |i: usize| named[i + 1..].iter().any(|inner| named[i].bounds.holds(&inner.bounds));
        let inner = (0..named.len()).filter(|i| !is_around(*i)).map(|i| &named[i]);
        // What was there already is not what it waits for, wherever it is now: neither what the model saw nor what this reply has
        // clicked, which can still be there while the next thing comes.
        let earlier = self.came_up.as_ref().filter(|c| c.turn == ctx.turn && c.name == wanted).map(|c| &*c.frame);
        let was_clicked = |c: &Control| self.clicks.iter().any(|(turn, at)| *turn == ctx.turn && c.bounds.contains(*at));
        let in_image = |c: &Control| {
            let (from, to) = (Point::new(c.bounds.x, c.bounds.y), Point::new(c.bounds.max_x(), c.bounds.max_y()));
            let (from, to) = (frame.geometry.to_image(from), frame.geometry.to_image(to));
            Rect::new(from.x, from.y, to.x - from.x, to.y - from.y)
        };
        let is_new = |c: &&Control| {
            match Picture::of(&frame, in_image(c)) {
                Some(p) => !was_clicked(c) && !p.is_in(seen) && earlier.is_none_or(|e| !p.is_in(e)),
                // It is not painted yet. If it is out of the screen, that is told below.
                None => !frame.geometry.display.contains(centre(&c.bounds)),
            }
        };
        let new: Vec<&Control> = inner.filter(is_new).collect();
        let control = match new[..] {
            [one] => one,
            [] => return Err(doubt(NOT_THERE, "nothing with exactly that name came up; look at the new image")),
            _ => return Err(doubt("not_alone", "several things have that name; look at the new image")),
        };
        let place = in_image(control);
        let has_moved = |label: Picture| {
            label.has_moved(seen, &frame, &|x, y| {
                let there = Rect::new(place.x + (x - label.corner.0) as f64, place.y + (y - label.corner.1) as f64, place.w, place.h);
                self.clicks.iter().any(|(turn, at)| *turn == ctx.turn && there.contains(frame.geometry.to_image(*at)))
            })
        };
        if Picture::label(&frame, place).is_some_and(has_moved) {
            return Err(doubt(NOT_THERE, "what has that name was there already; look at the new image"));
        }
        let at = centre(&control.bounds);
        // It is in that window or in a menu that it opened, and nothing covers it. Windows knows some menus by the kind of their
        // window. The others are windows that were not there, with entries of a menu in them: a notice has buttons.
        // On a Mac the menus have their own layer, and what is in the other ones can be seen through: the Dock can take up the
        // whole screen. If it does cover it, what is at the point says so below.
        let windows = self.desktop.windows();
        let is_see_through = |w: &WindowStamp| self.os == Os::Mac && w.layer > 0 && w.layer != MENU_LAYER;
        let over = windows.iter().find(|w| !w.is_own && !is_see_through(w) && w.bounds.contains(at));
        let was_there = |w: &WindowStamp| ctx.windows.iter().any(|b| b.id == w.id);
        let is_menu = |w: &WindowStamp| w.layer > 0 || control.element.role == "MenuItem" && !was_there(w);
        let is_there = over.is_some_and(|w| w.id == window.id || w.pid == window.pid && is_menu(w));
        // A menu can hang from two windows, and each of its entries is then found twice in the same place, maybe as two of them.
        let is_on_top = || {
            let under = self.desktop.target(at).lineage;
            named.iter().any(|c| c.bounds == control.bounds && under.contains(&c.element))
        };
        if !is_there || !frame.geometry.display.contains(at) || !is_on_top() {
            return Err(doubt("covered", "it is out of sight or something covers it; look at the new image"));
        }
        Ok(Found { at, frame, windows })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::core::screen::Bgra;
    use crate::core::testkit::{DISPLAY, FakeDesktop, Frames, Recorder, paint_control};

    /// The window of an app (pid 7), and a model that sees it empty.
    struct Page {
        exec: Executor,
        sent: Arc<Recorder>,
        desktop: Arc<FakeDesktop>,
        frames: Arc<Frames>,
        ctx: StepContext,
    }

    impl Page {
        fn new() -> Page {
            let (sent, desktop, frames) = (Arc::new(Recorder::default()), Arc::new(FakeDesktop::notepad(7)), Arc::new(Frames::grey()));
            let gate = Arc::new(Gate::new());
            let run = gate.advance(false, false);
            gate.accept(run);
            let (windows, frame) = (Arc::new(desktop.windows()), frames.frame());
            let around = Around { in_front: desktop.front_window(), ..Around::default() };
            let ctx = StepContext { run, turn: 1, frame, windows, front: Some(7), focus: None, around };
            let exec = Executor::new(sent.clone(), gate, desktop.clone(), frames.clone(), Os::Windows);
            Page { exec, sent, desktop, frames, ctx }
        }

        /// The model writes this line.
        fn does(&mut self, line: &str) -> Outcome {
            self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
        }

        /// The model looks at the screen as it is now.
        fn is_seen(&mut self) {
            paint(&self.desktop, &self.frames, &[]);
            self.ctx.frame = self.frames.frame();
        }

        /// A window of this process over the one of the app, which keeps the keyboard.
        fn above(&self, pid: Pid, layer: i32) {
            let window = WindowStamp { id: 5, pid, bounds: Rect::new(10.0, 40.0, 200.0, 120.0), is_own: false, layer };
            self.desktop.windows.lock().unwrap().insert(0, window);
            *self.desktop.keyboard_on.lock().unwrap() = Some(1);
        }

        /// Where it has clicked.
        fn clicks(&self) -> Vec<Point> {
            let at = |action: &InputAction| if let InputAction::Click(at, 1) = action { Some(*at) } else { None };
            self.sent.0.lock().unwrap().iter().filter_map(at).collect()
        }
    }

    /// The screen shows its controls, and something over them in these places.
    fn paint(desktop: &FakeDesktop, frames: &Frames, places: &[Rect]) {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        for control in desktop.controls.lock().unwrap().iter() {
            paint_control(&mut image, &control.name, control.bounds);
        }
        for place in places {
            image.fill_rect(*place, 40, 40, 40);
        }
        sleep_ms(2.0);
        *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }

    /// The place of each entry of a menu.
    fn entry(index: usize) -> Rect {
        Rect::new(20.0, 60.0 + 24.0 * index as f64, 120.0, 20.0)
    }

    /// A menu comes up with these entries.
    fn open(desktop: &FakeDesktop, frames: &Frames, names: &[&str]) {
        for (index, name) in names.iter().enumerate() {
            desktop.puts("MenuItem", name, entry(index));
        }
        paint(desktop, frames, &[]);
    }

    /// The button that opens the menu, and the first two entries of it.
    const BUTTON: Point = Point::new(40.0, 10.0);
    const FIRST: Point = Point::new(80.0, 70.0);
    const SECOND: Point = Point::new(80.0, 94.0);

    #[test]
    fn it_clicks_what_comes_up_with_that_name() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let menu = std::thread::spawn(move || {
            sleep_ms(80.0);
            open(&desktop, &frames, &["Save", "Save as…", "Print"]);
        });
        let outcome = page.does("click_when Save as");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, SECOND]);
        menu.join().unwrap();
    }

    #[test]
    fn a_name_is_the_same_whatever_surrounds_it() {
        for shown in ["Save as…", "Save As...", "save as", " Save as ", "Save as\tCtrl+Shift+S"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown]);
            assert!(page.does("click_when \"Save as\"").ran(), "{shown:?}");
            assert_eq!(page.clicks(), [FIRST], "{shown:?}");
        }
    }

    /// The model copies the name as it sees it, or as it expects it.
    #[test]
    fn a_button_is_found_however_its_name_is_written() {
        for (written, shown) in [("Save as...", "Save as"), ("Save as…", "Save as..."), ("save as", "Save as…"), (" Save as. ", "Save as")] {
            let mut page = Page::new();
            page.desktop.puts("Button", shown, entry(0));
            paint(&page.desktop, &page.frames, &[]);
            let outcome = page.does(&format!("click_when \"{written}\""));
            assert!(outcome.ran(), "{written:?} {shown:?}: {outcome:?}");
        }
    }

    #[test]
    fn a_name_with_nothing_in_it_is_no_name() {
        for name in ["...", "…", "\"\""] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &["", "…"]);
            assert_eq!(page.does(&format!("click_when {name}")).code(), Some("not_there"), "{name}");
            assert!(page.clicks().is_empty(), "{name}");
        }
    }

    #[test]
    fn nothing_that_only_looks_like_it_is_clicked() {
        for shown in ["Save as template", "Save", "Save a copy as", "Don't save as", "Save-as"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown, "Print"]);
            let outcome = page.does("click_when Save as");
            assert_eq!(outcome.code(), Some("not_there"), "{shown:?}");
            assert_eq!(outcome.for_model(), "not done: nothing with exactly that name came up; look at the new image");
            assert!(page.clicks().is_empty(), "{shown:?}");
        }
    }

    #[test]
    fn of_two_it_clicks_none() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Open", "Rename", "Open"]);
        assert_eq!(page.does("click_when Open").code(), Some("not_alone"));
        assert!(page.clicks().is_empty());
    }

    /// The entry of a list and the link that it is made of have the same name.
    #[test]
    fn a_control_inside_another_one_with_its_name_is_the_same() {
        for inner in [Rect::new(24.0, 62.0, 60.0, 16.0), entry(0)] {
            let mut page = Page::new();
            page.desktop.puts("ListItem", "Open", entry(0));
            page.desktop.puts("Hyperlink", "Open", inner);
            paint(&page.desktop, &page.frames, &[]);
            assert!(page.does("click_when Open").ran());
            assert_eq!(page.clicks(), [Point::new(inner.x + inner.w / 2.0, inner.y + inner.h / 2.0)]);
        }
    }

    /// The menus of the Explorer hang from two windows, and each entry is found in both of them.
    #[test]
    fn an_entry_that_is_found_twice_in_the_same_place_is_one() {
        let menu = |names: &[&str]| {
            let page = Page::new();
            page.desktop.is_found_twice.store(true, Ordering::SeqCst);
            open(&page.desktop, &page.frames, names);
            page
        };
        let mut page = menu(&["Open", "Rename"]);
        let outcome = page.does("click_when Rename");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [SECOND]);

        let mut two = menu(&["Open", "Rename", "Open"]);
        assert_eq!(two.does("click_when Open").code(), Some("not_alone"));
        let mut covered = menu(&["Open", "Rename"]);
        covered.desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0));
        assert_eq!(covered.does("click_when Rename").code(), Some("covered"));
        for page in [two, covered] {
            assert!(page.clicks().is_empty());
        }
    }

    /// A page with a Save button, and a dialog with another one that has not come up yet. The page can move its own to make room
    /// for something else, and light it up.
    #[test]
    fn what_the_model_saw_is_not_what_it_waits_for() {
        let bigger = Rect::new(18.0, 126.0, 124.0, 2.0);
        for (now, over) in [(entry(0), Rect::new(200.0, 60.0, 150.0, 80.0)), (entry(3), bigger), (Rect::new(180.0, 60.0, 120.0, 20.0), bigger)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.is_seen();
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[over]);
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert!(page.clicks().is_empty(), "{now:?}");
        }
        // White on black.
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", entry(0));
        page.is_seen();
        let mut image = page.frames.frame().image.clone();
        image.data.iter_mut().for_each(|value| *value = 255 - *value);
        *page.frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
        assert_eq!(page.does("click_when Save").code(), Some("not_there"));
        assert!(page.clicks().is_empty());
    }

    #[test]
    fn what_comes_up_is_told_apart_from_what_was_there_with_its_name() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", Rect::new(200.0, 10.0, 60.0, 20.0));
        page.is_seen();
        open(&page.desktop, &page.frames, &["Save"]);
        assert!(page.does("click_when Save").ran());
        assert_eq!(page.clicks(), [FIRST]);
    }

    /// A panel on the left and a notice on top push the page down and to the right at once.
    #[test]
    fn what_the_page_moves_has_not_come_up() {
        for now in [Rect::new(180.0, 132.0, 120.0, 20.0), Rect::new(60.0, 100.0, 120.0, 20.0), Rect::new(25.0, 65.0, 120.0, 20.0)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.is_seen();
            assert!(page.does("click 40 10").ran());
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[Rect::new(300.0, 160.0, 60.0, 30.0)]);
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON], "{now:?}");
        }
    }

    /// With an edge, and its name in the middle, as buttons have it.
    #[test]
    fn what_gets_bigger_has_not_come_up() {
        let shown = |place: Rect| {
            let mut image = Bgra::filled(400, 200, 200, 200, 200);
            image.fill_rect(place, 90, 90, 90);
            image.fill_rect(Rect::new(place.x + 2.0, place.y + 2.0, place.w - 4.0, place.h - 4.0), 230, 230, 230);
            let middle = centre(&place);
            paint_control(&mut image, "Save", Rect::new(middle.x - 14.0, middle.y - 8.0, 28.0, 16.0));
            sleep_ms(2.0);
            Arc::new(Frame::from_image(image, DISPLAY, now_ms()))
        };
        // In the third one its name does not move.
        for (x, y, w, h) in [(20.0, 60.0, 260.0, 20.0), (20.0, 60.0, 120.0, 32.0), (0.0, 54.0, 160.0, 32.0), (100.0, 130.0, 260.0, 40.0)] {
            let mut page = Page::new();
            page.desktop.puts("Button", "Save", entry(0));
            page.ctx.frame = shown(entry(0));
            *page.frames.0.lock().unwrap() = Some(page.ctx.frame.clone());
            assert!(page.does("click 40 10").ran());
            let now = Rect::new(x, y, w, h);
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            *page.frames.0.lock().unwrap() = Some(shown(now));
            assert_eq!(page.does("click_when Save").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON], "{now:?}");
        }
    }

    /// Delete, in a menu that closes, and the button of the dialog that asks whether to do it.
    #[test]
    fn what_was_clicked_can_bring_another_one_with_its_name() {
        let mut page = Page::new();
        page.desktop.puts("MenuItem", "Delete", entry(0));
        page.is_seen();
        assert!(page.does("click 80 70").ran());
        page.desktop.controls.lock().unwrap().clear();
        page.desktop.puts("Button", "Delete", Rect::new(200.0, 140.0, 80.0, 24.0));
        paint(&page.desktop, &page.frames, &[]);
        assert!(page.does("click_when Delete").ran());
        assert_eq!(page.clicks(), [FIRST, Point::new(240.0, 152.0)]);
    }

    /// Accessibility is ahead of what is painted.
    #[test]
    fn what_cannot_be_seen_yet_has_not_come_up() {
        let mut page = Page::new();
        paint(&page.desktop, &page.frames, &[Rect::new(10.0, 50.0, 200.0, 120.0)]);
        page.desktop.puts("MenuItem", "Save", entry(0));
        assert_eq!(page.does("click_when Save").code(), Some("not_there"));
        assert!(page.clicks().is_empty());
    }

    /// The pages of an installer: each one has a Next button in the same place. The one that was clicked is there until the next
    /// page comes, and it can look like something else in the meantime, or move.
    #[test]
    fn what_was_just_clicked_is_not_what_comes_up() {
        let busy = Rect::new(20.0, 70.0, 120.0, 10.0);
        let mut page = Page::new();
        page.desktop.puts("Button", "Next", entry(0));
        page.is_seen();
        assert!(page.does("click 80 70").ran());
        paint(&page.desktop, &page.frames, &[busy]);
        assert_eq!(page.does("click_when Next").code(), Some("not_there"));
        assert_eq!(page.clicks(), [FIRST]);

        for (now, over) in [(entry(0), busy), (entry(3), Rect::new(20.0, 60.0, 120.0, 40.0))] {
            let mut page = Page::new();
            assert!(page.does("click 40 10").ran());
            open(&page.desktop, &page.frames, &["Next"]);
            assert!(page.does("click_when Next").ran());
            page.desktop.controls.lock().unwrap()[0].bounds = now;
            paint(&page.desktop, &page.frames, &[over]);
            assert_eq!(page.does("click_when Next").code(), Some("not_there"), "{now:?}");
            assert_eq!(page.clicks(), [BUTTON, FIRST], "{now:?}");
        }
    }

    /// Two things of the same dialog, which came up together.
    #[test]
    fn one_after_the_other() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        open(&page.desktop, &page.frames, &["As a copy", "Save"]);
        assert!(page.does("click_when As a copy").ran());
        assert!(page.does("click_when Save").ran());
        assert_eq!(page.clicks(), [BUTTON, FIRST, SECOND]);
    }

    /// The button lights up at once, or the whole row of a list, and what it brings takes its time.
    #[test]
    fn it_waits_while_only_what_was_clicked_has_changed() {
        let lit = Rect::new(0.0, 5.0, 400.0, 13.0);
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let menu = std::thread::spawn(move || {
            paint(&desktop, &frames, &[lit]);
            sleep_ms(900.0);
            open(&desktop, &frames, &["Continue"]);
        });
        let outcome = page.does("click_when Continue");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, FIRST]);
        menu.join().unwrap();
        // Something else came up: there is no more to wait for.
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        open(&page.desktop, &page.frames, &["Open", "Print"]);
        let start = now_ms();
        assert_eq!(page.does("click_when Continue").code(), Some("not_there"));
        assert!(now_ms() - start < 900.0, "{} ms", now_ms() - start);
    }

    #[test]
    fn it_has_to_work_and_to_be_in_sight() {
        let mut off = Page::new();
        open(&off.desktop, &off.frames, &["Next"]);
        off.desktop.controls.lock().unwrap()[0].is_enabled = false;
        assert_eq!(off.does("click_when Next").code(), Some("not_there"));

        let mut heading = Page::new();
        heading.desktop.puts("Text", "Next", entry(0));
        paint(&heading.desktop, &heading.frames, &[]);
        assert_eq!(heading.does("click_when Next").code(), Some("not_there"));

        let mut covered = Page::new();
        open(&covered.desktop, &covered.frames, &["Next"]);
        covered.desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0));
        assert_eq!(covered.does("click_when Next").code(), Some("covered"));

        let mut away = Page::new();
        away.desktop.puts("Button", "Next", Rect::new(20.0, 400.0, 120.0, 20.0));
        paint(&away.desktop, &away.frames, &[entry(0)]);
        assert_eq!(away.does("click_when Next").code(), Some("covered"));

        for page in [off, heading, covered, away] {
            assert!(page.clicks().is_empty());
        }
    }

    #[test]
    fn a_window_that_the_model_has_not_seen_is_left_alone() {
        // A dialog comes to the front.
        let mut dialog = Page::new();
        open(&dialog.desktop, &dialog.frames, &["Delete"]);
        dialog.desktop.bring(5, 7, "notepad", Rect::new(10.0, 40.0, 200.0, 120.0));
        assert_eq!(dialog.does("click_when Delete").code(), Some("window_changed"));

        // Another app shows a notice over the window, and the keyboard stays where it was.
        let mut notice = Page::new();
        open(&notice.desktop, &notice.frames, &["Delete"]);
        notice.above(8, 3);
        assert_eq!(notice.does("click_when Delete").code(), Some("covered"));

        for page in [dialog, notice] {
            assert!(page.clicks().is_empty());
        }
    }

    /// The menus of Windows are windows too. They belong to the one that opens them.
    #[test]
    fn a_menu_belongs_to_the_window_that_opens_it() {
        // Windows knows some of them by their kind. The ones of a browser are like any other window, but they do not take the
        // keyboard.
        for layer in [3, 0] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &["Open", "Rename"]);
            page.above(7, layer);
            let outcome = page.does("click_when Rename");
            assert!(outcome.ran(), "{layer}: {outcome:?}");
            assert_eq!(page.clicks(), [SECOND]);
        }
    }

    /// A browser asks whether to keep a password: the page can have a button with the same name.
    #[test]
    fn what_an_app_shows_over_its_window_is_not_a_menu() {
        let mut notice = Page::new();
        notice.desktop.puts("Button", "Save", entry(0));
        paint(&notice.desktop, &notice.frames, &[]);
        notice.above(7, 0);
        assert_eq!(notice.does("click_when Save").code(), Some("covered"));

        // Another window of the app, with its own menu, that was there when the model looked.
        let mut other = Page::new();
        other.above(7, 0);
        (other.ctx.windows, other.ctx.around.in_front) = (Arc::new(other.desktop.windows()), other.desktop.front_window());
        open(&other.desktop, &other.frames, &["Save"]);
        assert_eq!(other.does("click_when Save").code(), Some("covered"));

        for page in [notice, other] {
            assert!(page.clicks().is_empty());
        }
    }

    /// On a Mac some windows of the system are over everything and can be seen through: the one of the Dock can take up the whole
    /// screen. What really is at a point is told there by accessibility.
    #[test]
    fn what_can_be_seen_through_does_not_cover_it_on_a_mac() {
        // What comes up, the windows over the one of the app (whose they are and in which layer) and what is at the point.
        for (role, over, on_top, is_clicked) in [
            ("AXButton", vec![(9, 20)], None, true),
            ("AXMenuItem", vec![(9, 20), (7, MENU_LAYER)], None, true),
            // The Dock itself, or a panel that the app has over its window.
            ("AXButton", vec![(9, 20)], Some("AXDockItem"), false),
            ("AXButton", vec![(7, 3)], Some("AXGroup"), false),
            // A window or a menu of another app, and another window of this one.
            ("AXButton", vec![(8, 0)], None, false),
            ("AXButton", vec![(8, MENU_LAYER)], None, false),
            ("AXButton", vec![(7, 0)], None, false),
        ] {
            let mut page = Page::new();
            page.exec.os = Os::Mac;
            page.desktop.puts(role, "Rename", entry(0));
            paint(&page.desktop, &page.frames, &[]);
            for (index, (pid, layer)) in over.iter().enumerate() {
                let window = WindowStamp { id: 5 + index as u64, pid: *pid, bounds: DISPLAY, is_own: false, layer: *layer };
                page.desktop.windows.lock().unwrap().insert(0, window);
            }
            *page.desktop.keyboard_on.lock().unwrap() = Some(1);
            if let Some(role) = on_top {
                page.desktop.puts(role, "", Rect::new(60.0, 40.0, 200.0, 100.0));
            }
            let outcome = page.does("click_when Rename");
            assert_eq!(outcome.code(), (!is_clicked).then_some("covered"), "{role} {over:?} {on_top:?}: {outcome:?}");
            assert_eq!(page.clicks(), if is_clicked { vec![FIRST] } else { vec![] }, "{role} {over:?} {on_top:?}");
        }
    }

    #[test]
    fn nothing_is_typed_after_it_without_a_new_image() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        for line in ["type notes", "key return"] {
            let outcome = page.does(line);
            assert_eq!(outcome.code(), Some("unseen"), "{line}");
            assert_eq!(outcome.for_model(), "not done: you have not seen what click_when opened; look at the new image before you write");
        }
        // It clicks on something that it did see, and writes there.
        assert!(page.does("click 300 100").ran());
        assert!(page.does("type notes").ran());
        // With another image, it has seen it.
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        (page.ctx.turn, page.ctx.frame) = (2, page.frames.frame());
        assert!(page.does("type notes").ran());
    }

    #[test]
    fn the_apps_that_are_off_limits_stay_so() {
        let mut page = Page::new();
        page.desktop.bring(1, 9, "keepassxc", DISPLAY);
        (page.ctx.front, page.ctx.windows) = (Some(9), Arc::new(page.desktop.windows()));
        open(&page.desktop, &page.frames, &["Copy password"]);
        assert_eq!(page.does("click_when Copy password").code(), Some("blocked_app"));
        assert!(page.clicks().is_empty());
    }
}
