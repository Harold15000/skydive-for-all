//! Whether the screen has answered to the last thing that was sent, before the model looks at it. It is not a check: it is what
//! a person sees when they click and something happens.

use std::cell::{Cell, RefCell};

use super::*;
use crate::core::screen::{SIGNATURE_CELLS, SIGNATURE_COLUMNS, SIGNATURE_ROWS};

/// How much of the screen has to change, in cells. A word that shows up is enough.
const ANSWER_CELLS: usize = 2;

/// The last thing that was sent. The places are in cells of the image.
pub(super) struct Sent {
    /// The image from right before it.
    before: Arc<Frame>,
    at: f64,
    /// What changes whatever comes of it: the button that is clicked, which the pointer alone lights up, and the line that is
    /// written in. Those of the commands right before it too, since that image may not show them yet.
    echoes: Vec<Rect>,
    /// What the pointer is on. It stops being lit as soon as the pointer goes somewhere else.
    under: Option<Rect>,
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

/// The cell that this point of the image is in.
fn cell_of(frame: &Frame, p: Point) -> Point {
    let column = p.x * SIGNATURE_COLUMNS as f64 / f64::from(frame.width().max(1));
    let row = p.y * SIGNATURE_ROWS as f64 / f64::from(frame.height().max(1));
    Point::new(column.floor(), row.floor())
}

fn is_in(places: &[Rect], cell: usize) -> bool {
    let place = Point::new((cell % SIGNATURE_COLUMNS) as f64, (cell / SIGNATURE_COLUMNS) as f64);
    places.iter().any(|r| r.contains(place))
}

impl Executor {
    /// `step` has just been sent, by what the model saw in `seen`. `before` is the newest image from before it, and `own`, where that
    /// one can have the windows of the app.
    pub(super) fn note_sent(&mut self, step: &Step, seen: &Arc<Frame>, before: Option<Arc<Frame>>, mut own: Vec<Rect>) {
        let at = self.posted.map_or_else(now_ms, |(at, _)| at);
        let earlier = self.sent.take();
        let Some(before) = before else { return };
        let earlier = earlier.filter(|s| before.geometry == s.before.geometry);
        let mut under = earlier.as_ref().and_then(|s| s.under);
        // After another command of the same reply, there were no marks any more.
        let is_after_another = earlier.as_ref().is_some_and(|s| s.at > seen.captured_at && before.captured_at > s.at);
        let can_have_marks = !is_after_another && (self.drawn)(before.geometry.display).is_some();
        let seen = (can_have_marks && seen.geometry == before.geometry).then(|| seen.clone());
        let may_not_show = |s: &Sent| before.captured_at < s.at + ECHO_MS;
        let mut echoes = match earlier.filter(may_not_show) {
            Some(earlier) => {
                own.extend(earlier.own);
                earlier.echoes
            }
            None => under.into_iter().collect(),
        };
        match &step.command {
            // Without a click, nobody knows where it is written.
            Command::Type(text) => {
                if let Some(field) = echoes.last().copied() {
                    let more = text.lines().count().saturating_sub(1) as f64;
                    echoes.push(Rect::new(0.0, field.y, SIGNATURE_COLUMNS as f64, field.h + more));
                }
            }
            command if command.is_pointer() => {
                if let Some(point) = step.coordinates().last() {
                    let cell = cell_of(&before, *point);
                    under = Some(Rect::new(cell.x - 3.0, cell.y - 1.0, 7.0, 3.0));
                    echoes.extend(under);
                }
            }
            _ => {}
        }
        let is_text = matches!(step.command, Command::Type(_));
        self.sent = Some(Sent { before, at, echoes, under, is_text, own, drawn: RefCell::default(), seen, looked: Cell::default() });
    }

    /// If the screen shows something new since the last thing that was sent, however little, that is not there whatever came
    /// of it. What moves on its own answers nothing, nor do the windows of the app and what it draws, which show in the captures of
    /// some systems.
    pub fn has_answered(&self) -> bool {
        let Some(sent) = &self.sent else { return false };
        let is_new = |f: &Arc<Frame>| f.captured_at > sent.at && f.geometry == sent.before.geometry;
        let Some(now) = self.latest(&sent.before).filter(is_new) else { return false };
        let (looked, was_answer) = sent.looked.get();
        if looked == now.id {
            return was_answer;
        }
        let moving = self.moving_since(&sent.before);
        // Where there was a mark, the screen goes back to how the model saw it.
        let new_to_model = sent.seen.as_ref().map(|seen| moving.cells_changed(seen, &now).collect::<Vec<_>>());
        let is_answer = |hidden: &[Rect]| {
            let changed = Self::cells_but(&moving, &sent.before, &now, hidden);
            changed.filter(|c| new_to_model.as_ref().is_none_or(|new| new.binary_search(c).is_ok())).count() >= ANSWER_CELLS
        };
        let mut hidden = if sent.is_text { vec![] } else { sent.echoes.clone() };
        // The app is only asked where it is when something has changed: this is called over and over.
        let is_answer = is_answer(&hidden) && {
            hidden.extend(self.own_places(&now));
            hidden.extend(self.drawn_places(&now));
            is_answer(&hidden)
        };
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
    /// of the screen, as the dark of a spotlight does, nobody can tell.
    pub fn is_as_seen(&self, seen: &Frame) -> bool {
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

    pub(super) fn own_windows(&self) -> Vec<Rect> {
        self.desktop.windows().iter().filter(|w| w.is_own).map(|w| w.bounds).collect()
    }

    /// What the windows of the app cover in this image, as they are now and as they were by the last thing that was sent.
    fn own_places(&self, frame: &Frame) -> Vec<Rect> {
        let then = self.sent.iter().flat_map(|s| &s.own).copied();
        then.chain(self.own_windows()).map(|w| Self::cells_under(frame, &w)).collect()
    }

    /// What the app draws covers this in this image, as it is now and as it has been since the last thing that was sent.
    fn drawn_places(&self, frame: &Frame) -> Vec<Rect> {
        let mut drawn = (self.drawn)(frame.geometry.display).unwrap_or_default();
        if let Some(sent) = &self.sent {
            let mut so_far = sent.drawn.borrow_mut();
            drawn.retain(|mark| !so_far.contains(mark));
            so_far.append(&mut drawn);
            drawn = so_far.clone();
        }
        drawn.iter().map(|mark| Self::cells_under(frame, mark)).collect()
    }

    /// The cells that a window covers, and the ones around it, for its shadow.
    fn cells_under(frame: &Frame, window: &Rect) -> Rect {
        let first = cell_of(frame, frame.geometry.to_image(Point::new(window.x, window.y)));
        let last = cell_of(frame, frame.geometry.to_image(Point::new(window.max_x(), window.max_y())));
        Rect::new(first.x - 1.0, first.y - 1.0, last.x - first.x + 3.0, last.y - first.y + 3.0)
    }

    /// How many cells are different between two images, out of these places and of what moves on its own.
    fn cells_changed(&self, before: &Frame, now: &Frame, places: &[Rect]) -> usize {
        Self::cells_but(&self.moving_since(before), before, now, places).count()
    }

    fn cells_but<'a>(moving: &'a Moving, before: &'a Frame, now: &'a Frame, places: &'a [Rect]) -> impl Iterator<Item = usize> + 'a {
        moving.cells_changed(before, now).filter(|c| !is_in(places, *c))
    }
}
