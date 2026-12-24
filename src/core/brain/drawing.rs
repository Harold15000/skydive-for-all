//! What the model draws, beyond its shape: the picture of a magnified area, the marks that move along a path, and what the user
//! asks to change of how everything is drawn. The rest of the brain only says that such a line has come.

use std::sync::Arc;

use serde_json::json;

use super::{Inner, Said, State, Words, area_to_desktop, guide, now_ms};
use crate::core::commands::{Command, CueOn, Step};
use crate::core::geometry::{Geometry, Point, Rect};
use crate::core::ink;
use crate::core::ledger::{ActionState, Ledger};
use crate::core::log::Log;
use crate::core::marks::{Action, Cover, Extra, Picture, Seen, Shape, Trigger};
use crate::core::screen::Frame;
use crate::core::stage::Stage;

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

/// How much of the desktop a point is on each monitor: where the system counts physical pixels, several.
pub(super) type Points = Vec<(Rect, f64)>;

/// How many things have been done for the user.
fn sent(ledger: &Ledger) -> usize {
    ledger.actions.iter().filter(|a| matches!(a.state, ActionState::Sent | ActionState::Partial | ActionState::Verified)).count()
}

impl Inner {
    pub(super) fn points(&self) -> Points {
        let each = self.frames.listed().into_iter().map(|l| l.monitor);
        each.map(|m| (m.rect, (m.scale * m.rect.w / f64::from(m.width.max(1))).max(1.0))).collect()
    }

    /// Where the pointer is while the user says `ticket`: whether they go round something with it.
    pub(super) fn follow_ink(&self, ticket: u64, p: Point, points: &Points) {
        let point = points.iter().find(|(r, _)| r.contains(p)).map_or(1.0, |(_, point)| *point);
        let turns = self.ink.lock().unwrap_or_else(|e| e.into_inner()).add(ticket, now_ms(), p, point);
        self.marks.ink(&turns, ticket, now_ms());
    }

    /// They have stopped talking: a turn that was still being made is as good as it gets.
    pub(super) fn end_ink(&self, ticket: u64) {
        let turns = self.ink.lock().unwrap_or_else(|e| e.into_inner()).end(ticket);
        self.marks.ink(&turns, ticket, now_ms());
    }

    /// The sentence is over, and the model has all its words: what they went round after it was given them is news too. It gets
    /// the sentence again, with that, unless it has already done something with it.
    pub(super) fn add_late_ink(&self, s: &mut State, ticket: u64, speech_end: Option<f64>) {
        self.end_ink(ticket);
        let is_untold = self.ink.lock().unwrap_or_else(|e| e.into_inner()).is_untold(ticket, sent(&s.ledger));
        if let Some(text) = s.ledger.instructions.last().filter(|_| is_untold && s.pending.is_empty() && s.utterance == ticket) {
            let text = text.clone();
            s.pending.push(Words { utterance: ticket, text, said: Said::Retold, at: now_ms(), sent: None, speech_end });
        }
    }

    /// What goes with the words of `ticket` about the pointer, with what they went round.
    pub(super) fn with_ink(&self, pointer: Option<String>, s: &State, ticket: u64, stage: Option<&Stage>, g: &Geometry) -> Option<String> {
        let pointer = pointer?;
        let turns = self.ink.lock().unwrap_or_else(|e| e.into_inner()).tell(ticket, sent(&s.ledger));
        let screens = match stage {
            Some(stage) => stage.geometries().into_iter().map(|(number, g)| (Some(number), g)).collect(),
            None => vec![(None, *g)],
        };
        Some(match ink::told(&turns, &screens) {
            Some(ink) => format!("{pointer}\n{ink}"),
            None => pointer,
        })
    }

    /// `glide` and `pen`. What goes wrong, or what the model has to know of it, comes back. `order`: the words of the user that
    /// this answers, whatever it takes to answer them.
    pub(super) fn draw_more(&self, step: &Step, frame: &Frame, order: u64, log: &Log) -> Option<String> {
        match &step.command {
            Command::Glide { id, path, ms, repeats } => {
                let Some(path) = path_on_screen(path, &frame.geometry) else {
                    return Some("glide: not done, it is outside the image".into());
                };
                let found = self.marks.glide(id, &path, *ms, *repeats, now_ms());
                log.write("mark_changed", json!({"name": "glide", "found": found, "points": path.len(), "ms": ms, "repeats": repeats}));
                (!found).then(|| "glide: there is no mark with that id".into())
            }
            Command::Pen(change) => {
                let result = self.marks.ask_pen(change, order, now_ms());
                log.write("pen_changed", json!({"asked": change.name(), "confirmed": result.is_ok()}));
                Some(match result {
                    Ok(pen) => {
                        // With nothing on the screen, a stroke shows how it looks now.
                        self.marks.sample(&frame.geometry.display, now_ms());
                        format!("pen: done and kept; now {}", pen.describe())
                    }
                    Err(why) => format!("pen: not done, {why}"),
                })
            }
            _ => None,
        }
    }
}
