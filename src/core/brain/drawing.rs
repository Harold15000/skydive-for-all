//! What the model draws, beyond its shape: the picture of a magnified area, the marks that move along a path, and what the user
//! asks to change of how everything is drawn. The rest of the brain only says that such a line has come.

use std::sync::{Arc, MutexGuard};

use serde_json::json;

use super::{Inner, Said, State, Words, area_to_desktop, guide, now_ms};
use crate::core::commands::{Command, CueOn, Step};
use crate::core::geometry::{Geometry, Point, Rect};
use crate::core::glue::known;
use crate::core::ink::{self, Ink};
use crate::core::ledger::{ActionState, Ledger};
use crate::core::log::Log;
use crate::core::marks::{Action, Cover, Extra, Picture, Seen, Shape, Trail, Trigger};
use crate::core::motion::Moving;
use crate::core::pen::PenChange;
use crate::core::screen::{Frame, capture_at, capture_of};
use crate::core::screens::Monitor;
use crate::core::stage::Stage;

/// How finely it is looked at what the marks cover of a whole monitor: these many pixels in its longest side.
const COVER_PX: f64 = 640.0;
/// An image that has not been looked at for longer may not be the screen any more.
const FRESH_MS: f64 = 1_000.0;

/// What a mark has besides its shape, which comes in image pixels.
pub(super) fn extra(step: &Step, frame: &Frame) -> Extra {
    let picture = match &step.command {
        Command::Mark(Shape::Zoom { area, .. }) => area_to_desktop(area, &frame.geometry).and_then(|a| picture(&a, frame)),
        _ => None,
    };
    // The model sees the screen without the marks.
    Extra { style: step.style.to_desktop(&frame.geometry), picture, seen: seen(frame, None) }
}

/// The image where the place of a mark is chosen, for the mark to stay with what is there.
pub(super) fn seen(frame: &Frame, cover: Option<Cover>) -> Option<Seen> {
    Some(Seen { image: frame.original.clone()?, at: frame.captured_at, display: frame.geometry.display, cover })
}

/// A piece of the desktop as an image has it, with all the pixels that the screen had.
pub(super) fn picture(area: &Rect, frame: &Frame) -> Option<Picture> {
    let (image, ..) = guide::crop(frame, *area)?;
    let from = Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height));
    Some(Picture { image: Arc::new(image), from })
}

/// The points of a path, on the desktop: the ones that are outside the image stay at its edge.
pub(super) fn path_on_screen(path: &[Point], g: &Geometry) -> Option<Vec<Point>> {
    let (right, bottom) = ((g.width as f64 - 1.0).max(0.0), (g.height as f64 - 1.0).max(0.0));
    path.iter().map(|p| g.point(p.x.clamp(0.0, right), p.y.clamp(0.0, bottom))).collect()
}

/// `on_line`, `after_ms` and `on_click`, passed from the image to the screen. None if something falls outside it.
pub(super) fn cue_on_screen(on: &CueOn, inner: &Step, frame: &Frame, now: f64) -> Option<(Trigger, Action)> {
    let g = &frame.geometry;
    let trigger = match on {
        CueOn::Line(x) => Trigger::Line(g.point(*x, 0.0)?.x),
        CueOn::Click(area) => Trigger::Click(area_to_desktop(area, g)?),
        CueOn::After(ms) => Trigger::At(now + ms),
    };
    let action = match &inner.command {
        Command::Mark(shape) => Action::Add(inner.id.clone(), shape.to_desktop(g)?, Box::new(extra(inner, frame))),
        Command::Erase(id) => Action::Erase(id.clone()),
        Command::Strike(id) => Action::Strike(id.clone()),
        Command::Glide { id, path, ms, repeats } => Action::Glide(id.clone(), path_on_screen(path, g)?, *ms, *repeats),
        _ => return None,
    };
    Some((trigger, action))
}

/// For the log: when a signal runs and what it draws, in numbers (no text).
pub(super) fn cue_numbers(trigger: &Trigger, action: &Action, now: f64) -> serde_json::Value {
    let when = match trigger {
        Trigger::Line(x) => json!({"line_x": x.round()}),
        Trigger::At(at) => json!({"after_ms": (at - now).round()}),
        Trigger::Click(area) => json!({"click": Shape::Box(*area).numbers()}),
    };
    let mark = match action {
        Action::Add(_, shape, _) => shape.numbers(),
        Action::Erase(_) => json!("erase"),
        Action::Strike(_) => json!("strike"),
        Action::Glide(..) => json!("glide"),
    };
    json!({"when": when, "mark": mark})
}

/// How much of the desktop a point is on each monitor: where the system counts physical pixels, several. And whether the app may see
/// it.
pub(super) type Points = Vec<(Rect, f64, bool)>;

/// What goes in the place of the words when there is only something new about the pointer.
pub(super) const NO_WORDS: &str = "…";

/// How many things have been begun for the user: also what is being done now.
fn begun(ledger: &Ledger) -> usize {
    ledger.actions.iter().filter(|a| !matches!(a.state, ActionState::Refused | ActionState::Cancelled)).count()
}

/// The monitors of a request, with the last image that the model has of each one. `here`: the one that it acts on.
fn shown(stage: Option<&Stage>, here: &Arc<Frame>) -> Vec<ink::Shown> {
    match stage {
        Some(stage) => stage.last_images(here).into_iter().map(|(number, g, image)| (Some(number), g, image)).collect(),
        None => vec![(None, here.geometry, Some((here.clone(), true)))],
    }
}

impl Inner {
    pub(super) fn points(&self) -> Points {
        let point = |m: &Monitor| (m.scale * m.rect.w / f64::from(m.width.max(1))).max(1.0);
        self.frames.listed().iter().map(|l| (l.monitor.rect, point(&l.monitor), l.is_seen)).collect()
    }

    fn ink(&self) -> MutexGuard<'_, Ink> {
        self.ink.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where the pointer is while the user says `ticket`: whether they go round something with it.
    pub(super) fn follow_ink(&self, ticket: u64, p: Point, points: &Points) {
        let (point, is_told) = points.iter().find(|(r, ..)| r.contains(p)).map_or((1.0, true), |(_, point, is_told)| (*point, *is_told));
        self.marks.pointer_is_at(p, point, now_ms());
        if !is_told {
            // Nobody can tell the model of it.
            return;
        }
        self.ink().add(ticket, now_ms(), p, point, &|| self.on_screen(p));
        self.paint_ink(ticket);
    }

    /// The monitor where `p` is, as it is now: for what is there to be known again if it moves.
    fn on_screen(&self, p: Point) -> Option<Seen> {
        let capture = capture_at(&self.frames, Rect::new(p.x, p.y, 1.0, 1.0))?;
        // The last image of a capture that had stopped is not the screen.
        let frame = capture.latest().filter(|_| capture.checked_at() >= now_ms() - FRESH_MS)?;
        let cover = self.marks.cover(frame.captured_at, frame.geometry.display);
        Some(known::seen(&frame, cover))
    }

    /// They have stopped talking: a turn that was still being made is as good as it gets.
    pub(super) fn end_ink(&self, ticket: u64) {
        self.ink().end(ticket);
        self.paint_ink(ticket);
    }

    /// What they went round is drawn back to them: that is what was understood. Where the marks appear in the captures it waits
    /// for the reply, because the first thing that is done for them would wait for a capture without it.
    fn paint_ink(&self, ticket: u64) {
        if !self.marks.in_captures() {
            self.paint_ink_now(ticket);
        }
    }

    fn paint_ink_now(&self, ticket: u64) {
        let new = self.ink().take_unpainted(ticket);
        if let Some((sentence, turns)) = new {
            self.marks.ink(&turns, sentence, now_ms());
        }
    }

    /// The reply to `ticket` gives this: something to see, and what waited to be painted goes with it, or something that
    /// changes the screen, and that takes the marks away.
    pub(super) fn answer_ink(&self, ticket: u64, command: &Command) {
        if command.sends_input() {
            self.ink().take_unpainted(ticket);
        } else if command.draws() || matches!(command, Command::Answer(..)) {
            self.paint_ink_now(ticket);
        }
    }

    /// The words that were being said as `from` go on as `to`, with what the pointer did meanwhile.
    pub fn said_as(&self, from: u64, to: u64) {
        {
            // Who looks at the pointer holds it while they write down where it is.
            let mut sampling = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
            if *sampling == Some(from) {
                *sampling = Some(to);
            }
            self.trail.rename(from, to);
            self.ink().rename(from, to);
        }
        self.end_ink(to);
    }

    /// The sentence is over, and the model has all its words: what they went round after it was given them is news too. True if
    /// it gets the sentence again, with that, and nothing of what it was going to answer counts. If something has been begun
    /// with those words, it is not asked for twice: the model only gets the news, in its next turn.
    pub(super) fn add_late_ink(&self, s: &mut State, ticket: u64, speech_end: Option<f64>) -> bool {
        self.end_ink(ticket);
        let is_untold = self.ink().is_untold(ticket);
        let is_used = self.ink().is_used(ticket, begun(&s.ledger));
        if !is_untold || !s.task_open || !s.pending.is_empty() || s.utterance != ticket {
            return false;
        }
        let Some(sentence) = s.ledger.instructions.last().cloned() else { return false };
        let (text, said) = if is_used { (NO_WORDS.into(), Said::More) } else { (sentence, Said::Retold) };
        s.pending.push(Words { utterance: ticket, text, said, at: now_ms(), sent: None, speech_end });
        !is_used
    }

    /// What goes with some words about the pointer, with what they went round. `here`: the image that goes with them.
    pub(super) fn with_ink(&self, pointer: Option<String>, s: &State, words: &Words, stage: Option<&Stage>, here: &Arc<Frame>) -> Option<String> {
        let mut ink = self.ink();
        ink.begin_task(s.task_count, s.interrupted.is_some());
        let pointer = pointer?;
        let (ticket, begun, more, screens) = (words.utterance, begun(&s.ledger), words.said == Said::More, shown(stage, here));
        let told = ink.told(ticket, begun, more, &screens);
        let pointer = match ink.pointer(ticket, &self.trail.of(ticket), begun, more, &screens) {
            ink::Pointer::Itself => Some(pointer),
            ink::Pointer::Nothing => None,
            ink::Pointer::After(time) => {
                let screens: Vec<_> = screens.iter().map(|(number, g, _)| (*number, *g)).collect();
                Trail::describe_after(&self.trail.since(ticket, time), &screens)
            }
            ink::Pointer::Still(instead) => Some(instead),
            ink::Pointer::ButMoved(note) => Some(format!("{pointer} {note}")),
        };
        let told: Vec<String> = told.into_iter().chain(pointer).collect();
        (!told.is_empty()).then(|| told.join("\n"))
    }

    /// What goes with the image `here` about what they went round, if it is not where the model was told with their words.
    pub(super) fn ink_since(&self, s: &State, stage: Option<&Stage>, here: &Arc<Frame>) -> String {
        self.ink().since(begun(&s.ledger), &shown(stage, here))
    }

    /// Whether what has changed so much since `seen` is what the app itself has drawn: where the marks come out in the captures, a
    /// spotlight is most of the screen.
    pub(super) fn is_only_marks(&self, seen: &Frame) -> bool {
        let display = seen.geometry.display;
        let Some(capture) = capture_of(&self.frames, display) else { return false };
        let Some(latest) = capture.latest() else { return false };
        let Some(cover) = self.marks.cover_in(latest.captured_at, display, display, COVER_PX) else { return false };
        let ours = cover.cells(&display);
        let moving = capture.motion().map_or_else(Moving::none, |m| m.moving(seen, now_ms(), &[]));
        !moving.and(|cell| ours[cell]).changed_much(seen, &latest)
    }

    /// `glide` and `pen`. What the model has to know of it comes back, or why it was not done. `order`: the words of the user that
    /// this answers, whatever it takes to answer them. `backs`: how many times this reply has gone back to how things were drawn,
    /// this one included.
    pub(super) fn draw_more(&self, step: &Step, frame: &Frame, order: u64, backs: usize, log: &Log) -> Result<Option<String>, String> {
        match &step.command {
            Command::Glide { id, path, ms, repeats } => {
                let Some(path) = path_on_screen(path, &frame.geometry) else {
                    return Err("glide: not done, it is outside the image".into());
                };
                let found = self.marks.glide(id, &path, *ms, *repeats, now_ms());
                log.write("mark_changed", json!({"name": "glide", "found": found, "points": path.len(), "ms": ms, "repeats": repeats}));
                if found { Ok(None) } else { Err("glide: there is no mark with that id".into()) }
            }
            Command::Pen(change) => {
                let further = matches!(change, PenChange::Undo(_)).then_some(PenChange::Undo(backs));
                let result = self.marks.ask_pen(further.as_ref().unwrap_or(change), order, now_ms());
                log.write("pen_changed", json!({"asked": change.name(), "confirmed": result.is_ok()}));
                let pen = result.map_err(|why| format!("pen: not done, {why}"))?;
                // With nothing on the screen, a stroke shows how it looks now.
                self.marks.sample(&frame.geometry.display, now_ms());
                Ok(Some(format!("pen: done and kept; now {}", pen.describe())))
            }
            _ => Ok(None),
        }
    }
}
