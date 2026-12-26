//! Whether the screen has answered to the last thing that was sent, before the model looks at it. It is not a check: it is what
//! a person sees when they click and something happens.

use std::cell::{Cell, RefCell};

use super::*;
use crate::core::screen::{SIGNATURE_CELLS, SIGNATURE_COLUMNS, SIGNATURE_ROWS, cell_of, is_in, monitor_of, place_of};
use crate::core::screens::Monitor;

/// How much of the screen has to change, in cells. A word that shows up is enough.
const ANSWER_CELLS: usize = 2;
/// How far from the pointer the label of a button comes out: above it or below, and centred on it, or from the pointer to the right if
/// it is the one of the system. And how far it begins, at most.
#[derive(Clone, Copy)]
struct Label {
    left: f64,
    right: f64,
    high: f64,
    begins: f64,
}

impl Label {
    /// In units. Measured with the styles that Bootstrap, MUI, Ant Design, shadcn/ui and Primer publish: with two lines it ends within 84
    /// of the middle of the button. It is right next to it, and the buttons that float over a page are the tallest, with 56. A menu takes
    /// more than that.
    const UNITS: Label = Label { left: 225.0, right: 420.0, high: 100.0, begins: 42.0 };
    /// The most that it may take, in cells: what it does on a screen of 1080 where all is half as big again, as in many laptops.
    const AT_MOST: Label = Label { left: 8.0, right: 14.0, high: 5.0, begins: 3.0 };

    /// In cells of this monitor. The larger it is, the fewer they are.
    fn on(monitor: Option<Monitor>) -> Label {
        let (units, most) = (Label::UNITS, Label::AT_MOST);
        let Some(m) = monitor.filter(|m| m.scale > 0.0) else { return most };
        let column = f64::from(m.width) / m.scale / SIGNATURE_COLUMNS as f64;
        let row = f64::from(m.height) / m.scale / SIGNATURE_ROWS as f64;
        Label {
            left: (units.left / column).ceil().min(most.left),
            right: (units.right / column).ceil().min(most.right),
            high: (units.high / row).ceil().min(most.high),
            begins: (units.begins / row).ceil().min(most.begins),
        }
    }

    fn reaches(&self, p: Point) -> bool {
        p.y.abs() <= self.high && p.x >= -self.left && p.x <= self.right
    }
}

/// What the commands of a reply had still to show when the next one was sent. If it is anything, what comes up can be theirs.
#[derive(Clone, Copy, PartialEq)]
enum Owed {
    Nothing,
    /// The last one has shown nothing, but it can have been only to write there.
    Perhaps,
    Answer,
}

/// The last thing that was sent. The places are in cells of the image.
pub(super) struct Sent {
    /// The image from right before it.
    before: Arc<Frame>,
    at: f64,
    turn: usize,
    /// What the ones before it in the same turn had still to show.
    owed: Owed,
    /// The monitors where this turn has sent something, up to this one.
    monitors: Vec<Rect>,
    /// It sends, closes or deletes something: what is written after it is not in the same place.
    commits: bool,
    /// What changes whatever comes of it: the button that is clicked, which the pointer alone lights up, and the line that is
    /// written in. Those of the commands right before it too, since that image may not show them yet.
    echoes: Vec<Rect>,
    /// Where the pointer has been meanwhile. What it does by being there can be wider: see `piece_at`.
    touched: Vec<Point>,
    label: Label,
    /// Where the pointer is. What is there stops being lit as soon as the pointer goes somewhere else.
    under: Option<Point>,
    /// The answer to a text is to see it written.
    is_text: bool,
    /// Where the windows of the app have been, on the desktop: an image can be from before they changed.
    own: Vec<Rect>,
    /// The same of what it draws, where that comes out in the captures.
    drawn: RefCell<Vec<Rect>>,
    /// The image of the model, when the one from before it can have marks that are gone: they go before anything is sent.
    seen: Option<Arc<Frame>>,
    /// The last image that was compared, and whether it had an answer.
    looked: Cell<(u64, bool)>,
}

/// A key that leaves the keyboard where it is, to write there.
fn is_for_the_field(command: &Command) -> bool {
    matches!(command, Command::Key(chord) if keeps_focus(chord))
}

/// The button that is there, if it is not a wide one.
fn button_at(pointer: Point) -> Rect {
    Rect::new(pointer.x - 3.0, pointer.y - 1.0, 7.0, 3.0)
}

/// Out of the cells that have changed, the ones that the pointer alone can change by being there, or by going away. The button lights
/// up, however wide it is, and its label comes out. All of it is in one piece with what is right over the pointer or under it, and what
/// a page writes next to a button is not.
fn piece_at(pointer: Point, label: Label, changed: &[usize]) -> Vec<usize> {
    let from_pointer = |cell: usize| (cell, Point::new(place_of(cell).x - pointer.x, place_of(cell).y - pointer.y));
    let mut rest: Vec<(usize, Point)> = changed.iter().map(|cell| from_pointer(*cell)).collect();
    rest.retain(|(_, p)| p.y.abs() <= 1.0 || label.reaches(*p));
    let mut piece: Vec<(usize, Point)> = rest.extract_if(.., |(_, p)| p.x.abs() <= 1.0 && p.y.abs() <= label.begins).collect();
    let mut done = 0;
    while let Some((_, p)) = piece.get(done).copied() {
        piece.extend(rest.extract_if(.., |(_, next)| (next.x - p.x).abs() <= 1.0 && (next.y - p.y).abs() <= 1.0));
        done += 1;
    }
    piece.into_iter().map(|(cell, _)| cell).collect()
}

impl Executor {
    /// `step` has just been sent. `before` is the newest image from before it, `own`, where that one can have the windows of the app, and
    /// `was_holding`, whether the button was already held.
    pub(super) fn note_sent(
        &mut self,
        step: &Step,
        ctx: &StepContext,
        before: Option<Arc<Frame>>,
        mut own: Vec<Rect>,
        was_holding: bool,
    ) {
        let (seen, turn) = (&ctx.frame, ctx.turn);
        let at = self.posted.map_or_else(now_ms, |(at, _)| at);
        let owed = before.as_ref().map(|now| self.still_owed(&step.command, ctx, now, was_holding));
        let earlier = self.sent.take();
        let (Some(before), Some(owed)) = (before, owed) else { return };
        let mut monitors = earlier.as_ref().filter(|s| s.turn == turn).map_or(vec![], |s| s.monitors.clone());
        monitors.push(before.geometry.display);
        let earlier = earlier.filter(|s| before.geometry == s.before.geometry);
        let mut under = earlier.as_ref().and_then(|s| s.under);
        // After another command of the same reply, there were no marks any more.
        let is_after_another = earlier.as_ref().is_some_and(|s| s.at > seen.captured_at && before.captured_at > s.at);
        let can_have_marks = !is_after_another && (self.drawn)(before.geometry.display).is_some();
        let seen = (can_have_marks && seen.geometry == before.geometry).then(|| seen.clone());
        let may_not_show = |s: &Sent| before.captured_at < s.at + ECHO_MS;
        let (mut echoes, mut touched) = match earlier.filter(may_not_show) {
            Some(earlier) => {
                own.extend(earlier.own);
                (earlier.echoes, earlier.touched)
            }
            None => under.map(|pointer| (button_at(pointer), pointer)).into_iter().unzip(),
        };
        match &step.command {
            // Without a click, nobody knows where it is written.
            Command::Type(text) => {
                if let Some(field) = echoes.last().copied() {
                    let more = text.lines().count().saturating_sub(1) as f64;
                    echoes.push(Rect::new(0.0, field.y, SIGNATURE_COLUMNS as f64, field.h + more));
                }
            }
            command if command.is_pointer() || command.is_scroll() => {
                if let Some(point) = step.coordinates().last() {
                    let pointer = cell_of(&before, *point);
                    echoes.push(button_at(pointer));
                    touched.push(pointer);
                    under = Some(pointer);
                }
            }
            _ => {}
        }
        let is_text = matches!(step.command, Command::Type(_));
        let commits = step.command.commits() && !is_for_the_field(&step.command);
        let label = Label::on(monitor_of(&self.frames, before.geometry.display));
        let (drawn, looked) = (RefCell::default(), Cell::default());
        self.sent =
            Some(Sent { before, at, turn, owed, monitors, commits, echoes, touched, label, under, is_text, own, drawn, seen, looked });
    }

    /// What the commands of this turn have still to show in `now`, when this one is sent. A text needs no answer, nor does what is only
    /// there to write it: the click on a field, or the keys that select what it had. Until the text comes, nobody knows what they were
    /// for.
    fn still_owed(&self, command: &Command, ctx: &StepContext, now: &Arc<Frame>, was_holding: bool) -> Owed {
        let Some(earlier) = self.sent.as_ref().filter(|s| s.turn == ctx.turn) else { return Owed::Nothing };
        // `click_when` goes by an image from after it: the one with what it brought.
        let has_come_up = ctx.frame.captured_at > earlier.at;
        // What is done on a monitor shows on that one. Back on it, nobody knows if what was sent there before had shown anything.
        let monitor = now.geometry.display;
        let is_elsewhere = earlier.before.geometry.display != monitor;
        let is_back = is_elsewhere && earlier.monitors.contains(&monitor);
        // Holding the button, moving it and letting it go are one thing.
        let needs_answer = !was_holding && (!earlier.is_text || earlier.commits);
        let is_due = !has_come_up && (is_back || needs_answer && !is_elsewhere && !self.shows_answer(earlier, now));
        let can_be_to_write = !(is_due && earlier.commits);
        match (command, earlier.owed) {
            (_, Owed::Answer) => Owed::Answer,
            (Command::Type(_), _) if can_be_to_write => Owed::Nothing,
            (_, Owed::Perhaps) if has_come_up => Owed::Nothing,
            (command, owed) if can_be_to_write && is_for_the_field(command) => if is_due { Owed::Perhaps } else { owed },
            (_, owed) => if is_due || owed == Owed::Perhaps { Owed::Answer } else { Owed::Nothing },
        }
    }

    /// The last thing that was sent has its answer on the screen: something new that can only be of it. If another command of the same
    /// reply had shown nothing by then, nobody knows which one it is of.
    pub fn has_answered(&self) -> bool {
        self.sent.as_ref().is_some_and(|sent| sent.owed == Owed::Nothing) && self.has_reacted()
    }

    /// The screen shows something new since the last thing that was sent, of that or of what was sent before it.
    pub fn has_reacted(&self) -> bool {
        self.sent.as_ref().is_some_and(|sent| self.latest(&sent.before).is_some_and(|now| self.shows_answer(sent, &now)))
    }

    /// If this image has something new since that was sent, however little, that is not there whatever came of it. What moves on its own
    /// answers nothing, nor do the windows of the app and what it draws, which show in the captures of some systems.
    fn shows_answer(&self, sent: &Sent, now: &Arc<Frame>) -> bool {
        if now.captured_at <= sent.at || now.geometry != sent.before.geometry {
            return false;
        }
        let (looked, was_answer) = sent.looked.get();
        if looked == now.id {
            return was_answer;
        }
        let moving = self.moving_since(&sent.before);
        let mut changed: Vec<usize> = moving.cells_changed(&sent.before, now).collect();
        // Where there was a mark, the screen goes back to how the model saw it.
        if let Some(seen) = &sent.seen {
            let new_to_model: Vec<usize> = moving.cells_changed(seen, now).collect();
            changed.retain(|c| new_to_model.binary_search(c).is_ok());
        }
        if !sent.is_text {
            let by_pointer: Vec<usize> = sent.touched.iter().flat_map(|pointer| piece_at(*pointer, sent.label, &changed)).collect();
            changed.retain(|c| !is_in(&sent.echoes, *c) && !by_pointer.contains(c));
        }
        // The app is only asked where it is when something has changed: this is called over and over.
        if changed.len() >= ANSWER_CELLS {
            let app = [self.own_places(now), self.drawn_places(now)].concat();
            changed.retain(|c| !is_in(&app, *c));
        }
        let is_answer = changed.len() >= ANSWER_CELLS;
        sent.looked.set((now.id, is_answer));
        is_answer
    }

    /// Whether all that has changed since the last thing that was sent is in line with what was clicked: a button that lights up,
    /// or the row of a list. What a click brings takes more than that.
    pub(super) fn is_only_lit(&self) -> bool {
        let Some(sent) = &self.sent else { return false };
        let Some(now) = self.latest(&sent.before).filter(|f| f.geometry == sent.before.geometry) else { return false };
        let rows = sent.echoes.iter().map(|e| Rect::new(0.0, e.y, SIGNATURE_COLUMNS as f64, e.h));
        let hidden: Vec<Rect> = rows.chain(self.own_places(&now)).collect();
        self.cells_changed(&sent.before, &now, &hidden) < MATERIAL_CELLS
    }

    /// Nobody has done anything on that screen since the image. A clock does not count, nor what the app draws. If that covers much
    /// of the screen, as the dark of a spotlight does, nobody can tell. It can wait for an image of now.
    pub fn is_as_seen(&self, seen: &Frame) -> bool {
        if !self.watch(seen) {
            return false;
        }
        let Some(now) = self.latest(seen).filter(|f| f.geometry == seen.geometry) else { return false };
        let drawn = self.drawn_places(&now);
        let covered = (0..SIGNATURE_CELLS).filter(|c| is_in(&drawn, *c)).count();
        let hidden = [self.own_places(&now), drawn].concat();
        covered < SIGNATURE_CELLS / 4 && self.cells_changed(seen, &now, &hidden) < MATERIAL_CELLS
    }

    /// Something has come up on that screen since the image. What was moving on its own by then does not count, and only that: what
    /// comes up where a menu was can be the third change of that place.
    pub fn has_news(&self, seen: &Frame) -> bool {
        let Some(now) = self.latest(seen).filter(|now| now.id != seen.id) else { return false };
        let hidden = [self.own_places(&now), self.drawn_places(&now)].concat();
        Self::cells_but(&self.moving_by(seen, seen.captured_at), seen, &now, &hidden).count() >= MATERIAL_CELLS
    }

    /// Where the windows of the app were by the last thing that was sent.
    pub fn own_then(&self) -> Vec<Rect> {
        self.sent.as_ref().map(|s| s.own.clone()).unwrap_or_default()
    }

    pub(super) fn own_windows(&self) -> Vec<Rect> {
        self.desktop.windows().iter().filter(|w| w.is_own).map(|w| w.bounds).collect()
    }

    /// These are the windows by the image that the model is about to look at.
    pub fn note_own(&mut self, windows: &[WindowStamp]) {
        self.own_seen = windows.iter().filter(|w| w.is_own).map(|w| w.bounds).collect();
    }

    /// What the windows of the app cover in this image, if it has them: as they are now, as they were by the last thing that was sent, and
    /// as they were by the image of the model. The capsule closes by itself some time after it says something.
    fn own_places(&self, frame: &Frame) -> Vec<Rect> {
        if !self.is_captured(frame) {
            return vec![];
        }
        let then = self.sent.iter().flat_map(|s| &s.own).chain(&self.own_seen).copied();
        then.chain(self.own_windows()).map(|w| frame.cells_under(&w)).collect()
    }

    /// Whether the captures of this screen have the windows of the app. Where they do not, what changes under them is of the page.
    pub(super) fn is_captured(&self, frame: &Frame) -> bool {
        self.app_in_captures || (self.drawn)(frame.geometry.display).is_some()
    }

    /// The windows of the app that this image can have, as they are now and as they were by the last thing that was sent, and its marks.
    pub(super) fn own_in(&self, frame: &Frame) -> Vec<Rect> {
        if self.is_captured(frame) { [self.own_then(), self.own_windows(), self.marks_on(frame)].concat() } else { vec![] }
    }

    /// Whether two images are different, out of what moves on its own and of what the app paints that they have, its windows and its marks,
    /// as they are and as they have been: `own` has the ones that are known, and gets the ones of now if those do not account for what has
    /// changed.
    pub(super) fn is_different(&self, before: &Frame, now: &Frame, own: &mut Vec<Rect>) -> bool {
        let moving = self.moving_since(before);
        if moving.changed_still(before, now) < MATERIAL_CELLS {
            return false;
        }
        if !self.is_captured(now) {
            return true;
        }
        let differs_out_of = |own: &[Rect]| {
            let earlier = self.sent.iter().flat_map(|s| &s.own);
            let places: Vec<Rect> = earlier.chain(own).map(|w| now.cells_under(w)).collect();
            Self::cells_but(&moving, before, now, &places).count() >= MATERIAL_CELLS
        };
        if !differs_out_of(own) {
            return false;
        }
        let new: Vec<Rect> = self.own_windows().into_iter().chain(self.marks_on(now)).filter(|w| !own.contains(w)).collect();
        own.extend(new);
        differs_out_of(own)
    }

    /// Where the app draws now on the screen of this image, if its captures have that.
    pub(super) fn marks_on(&self, frame: &Frame) -> Vec<Rect> {
        (self.drawn)(frame.geometry.display).unwrap_or_default()
    }

    /// What the app draws covers this in this image, as it is now and as it has been since the last thing that was sent.
    fn drawn_places(&self, frame: &Frame) -> Vec<Rect> {
        let mut drawn = self.marks_on(frame);
        if let Some(sent) = &self.sent {
            let mut so_far = sent.drawn.borrow_mut();
            drawn.retain(|mark| !so_far.contains(mark));
            so_far.append(&mut drawn);
            drawn = so_far.clone();
        }
        drawn.iter().map(|mark| frame.cells_under(mark)).collect()
    }

    /// How many cells are different between two images, out of these places and of what moves on its own.
    fn cells_changed(&self, before: &Frame, now: &Frame, places: &[Rect]) -> usize {
        Self::cells_but(&self.moving_since(before), before, now, places).count()
    }

    fn cells_but<'a>(moving: &'a Moving, before: &'a Frame, now: &'a Frame, places: &'a [Rect]) -> impl Iterator<Item = usize> + 'a {
        moving.cells_changed(before, now).filter(|c| !is_in(places, *c))
    }
}
