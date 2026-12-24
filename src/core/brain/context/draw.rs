//! Drawing on the screen without an order: another program of the user writes the same lines as the model, and nothing of
//! it goes through the model nor sends input. It has its own marks and does not change those of an order. An order only
//! takes them away with all the others, before its input or with `clear_marks`, and the model only knows that they are
//! there: neither it nor the user wrote what they say.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use super::super::drawing;
use super::{Board, now_ms};
use crate::core::commands::{Command, Step};
use crate::core::geometry::{Geometry, Point, Rect};
use crate::core::ledger::cut;
use crate::core::marks::{Extra, MOST_SIZE, Mark, OUTSIDE, Seen, Shape};
use crate::core::screen::{Frame, FrameSource, settled};

const MOST_LINES: usize = 60;
/// How long it waits for an image that it can do without.
const MOST_WAIT_MS: f64 = 300.0;

/// `POST /marks`: `lines`, with the commands that draw. Their points are those of `/screen` as it is now or, if it was a
/// crop or another screen, of the image that `image` (its size) and `region` (the part of the desktop that it shows)
/// describe.
pub fn draw(board: Option<&Board>, frames: &dyn FrameSource, body: &Value) -> (u16, Value) {
    let error = |status: u16, code: &str, text: &str| (status, json!({"ok": false, "error": code, "message": text}));
    let lines: Vec<&str> = body["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if lines.is_empty() || lines.len() > MOST_LINES {
        return error(400, "lines", &format!("lines is needed: from 1 to {MOST_LINES} commands that draw."));
    }
    let Some(board) = board.filter(|b| b.available()) else {
        return error(503, "marks", "This computer cannot draw on the screen.");
    };
    let geometry = match described(body) {
        None => return error(400, "image", "image is [width, height] and region, which needs it, [x, y, width, height]."),
        // It says all: of that screen there may be no image now, because the user is on another one. If there is, it has to be
        // of now, not of before the last change: what is drawn goes with what it is on.
        Some((Some((width, height)), Some(display))) => {
            frames.wake();
            settled(frames, now_ms(), None, MOST_WAIT_MS, &|| false);
            Geometry { display, width, height }
        }
        Some((size, _)) => {
            frames.wake();
            // As `/screen`: a capture that was at rest has no image, or that of the monitor where the user was.
            let Some(now) = settled(frames, now_ms(), None, 3000.0, &|| false).map(|frame| frame.geometry) else {
                return error(503, "screen", "There is no image of the screen yet.");
            };
            size.map_or(now, |(width, height)| Geometry { width, height, ..now })
        }
    };
    let screens = frames.listed();
    let is_shown = |at: Point| screens.is_empty() || screens.iter().any(|s| s.is_seen && s.monitor.rect.contains(at));
    let steps: Vec<Result<Step, String>> = lines.iter().map(|line| Step::parse(line).map_err(|e| e.message)).collect();
    let sight = Sight::of(board, frames, &steps);
    let mut drawn = 0;
    let mut not_drawn = vec![];
    for (line, step) in lines.into_iter().zip(steps) {
        match step.and_then(|step| put(board, step, &geometry, &sight, &is_shown)) {
            Ok(()) => drawn += 1,
            Err(why) => not_drawn.push(json!({"line": cut(line, 200), "why": why})),
        }
    }
    (200, json!({"ok": true, "drawn": drawn, "not_drawn": not_drawn}))
}

/// The screen before any of the lines is drawn.
struct Sight {
    /// With what is already drawn, on some systems, and what that is.
    seen: Option<Seen>,
    /// Without it, if something is going to be magnified.
    clean: Option<Arc<Frame>>,
}

impl Sight {
    fn of(board: &Board, frames: &dyn FrameSource, steps: &[Result<Step, String>]) -> Sight {
        let image = frames.latest();
        let seen = image.as_ref().and_then(|f| drawing::seen(f, board.cover(now_ms(), f.geometry.display)));
        let magnifies = |step: &Step| matches!(step.command, Command::Mark(Shape::Zoom { .. }));
        let clean = steps.iter().flatten().any(magnifies).then(|| {
            let hidden = board.without_marks(now_ms(), |since| settled(frames, since, None, MOST_WAIT_MS, &|| false));
            hidden.flatten().or(image)
        });
        Sight { seen, clean: clean.flatten() }
    }
}

/// `GET /marks`: where each one that came this way is now, on the desktop, after going with what it is on.
pub fn drawn(board: Option<&Board>) -> (u16, Value) {
    let now = now_ms();
    let own = board.map(|b| b.visible(now)).unwrap_or_default().into_iter().filter(Mark::is_outside);
    let marks: Vec<Value> = own
        .map(|m| {
            let area = m.placed(now).subject();
            let name = m.name.as_deref().and_then(|n| n.strip_prefix(OUTSIDE)).filter(|n| !n.starts_with(' '));
            json!({"name": name, "kind": m.shape.kind(), "area": [area.x, area.y, area.w, area.h], "away": m.away})
        })
        .collect();
    (200, json!({"ok": true, "marks": marks}))
}

/// What is said of the image that the points are of: its size and what part of the desktop it shows. None if it is wrong:
/// drawing somewhere else is worse than not drawing.
fn described(body: &Value) -> Option<(Option<(u32, u32)>, Option<Rect>)> {
    let sizes = |key: &str| -> Option<Vec<f64>> {
        match &body[key] {
            Value::Null => Some(vec![]),
            list => list.as_array()?.iter().map(Value::as_f64).collect(),
        }
    };
    let (image, region) = (sizes("image")?, sizes("region")?);
    match (&image[..], &region[..]) {
        ([], []) => Some((None, None)),
        (&[w, h], []) if w >= 1.0 && h >= 1.0 => Some((Some((w as u32, h as u32)), None)),
        // Something as big as it says is drawn on it: what no desktop has would take all the memory.
        (&[w, h], &[x, y, rw, rh]) if w >= 1.0 && h >= 1.0 && rw > 0.0 && rh > 0.0 && rw.max(rh) <= MOST_SIZE => {
            Some((Some((w as u32, h as u32)), Some(Rect::new(x, y, rw, rh))))
        }
        _ => None,
    }
}

fn put(board: &Board, step: Step, geometry: &Geometry, sight: &Sight, is_shown: &dyn Fn(Point) -> bool) -> Result<(), String> {
    /// Those without a name have one that nobody can write, with a space.
    static NAMELESS: AtomicU64 = AtomicU64::new(0);
    let named = |id: &str| format!("{OUTSIDE}{id}");
    let is_there = |found: bool| if found { Ok(()) } else { Err("there is no mark with that id".to_string()) };
    match &step.command {
        Command::Mark(shape) => {
            let shape = shape.to_desktop(geometry).ok_or("it is outside the image")?;
            let home = shape.home();
            if !is_shown(home) {
                return Err("it is on no screen that the app may see".into());
            }
            // The image can be of another screen.
            let picture = match &shape {
                Shape::Zoom { area, .. } => {
                    let clean = sight.clean.as_ref().filter(|f| f.geometry.display.contains(home));
                    Some(clean.and_then(|f| drawing::picture(area, f)).ok_or("there is no image of that place")?)
                }
                _ => None,
            };
            let seen = sight.seen.clone().filter(|s| s.display.contains(home));
            let extra = Extra { style: step.style.to_desktop(geometry), picture, seen };
            let id = step.id.unwrap_or_else(|| format!(" {}", NAMELESS.fetch_add(1, Ordering::Relaxed)));
            board.draw(Some(&named(&id)), shape, extra, now_ms());
            Ok(())
        }
        Command::Glide { id, path, ms, repeats } => {
            let path = drawing::path_on_screen(path, geometry).ok_or("it is outside the image")?;
            is_there(board.glide(&named(id), &path, *ms, *repeats, now_ms()))
        }
        Command::Erase(id) => is_there(board.erase(&named(id), now_ms())),
        Command::Strike(id) => is_there(board.strike(&named(id), now_ms())),
        Command::KeepMarks => {
            board.keep_outside(now_ms());
            Ok(())
        }
        Command::ClearMarks => {
            for name in board.visible(now_ms()).iter().filter(|m| m.is_outside()).filter_map(|m| m.name.as_deref()) {
                board.erase(name, now_ms());
            }
            Ok(())
        }
        _ => Err("only what draws: it sends nothing and waits for nothing".into()),
    }
}

/// What the model is told of what others drew: that it is there, so that it can take it away if the user asks. Nothing if
/// there is none.
pub fn drawn_outside(board: &Board) -> String {
    let marks = match board.visible(now_ms()).iter().filter(|m| m.is_outside()).count() {
        0 => return String::new(),
        1 => "1 mark".into(),
        n => format!("{n} marks"),
    };
    let how = "which the image does not show; keep_marks and clear_marks count for them as well";
    format!(" Another program of the user drew {marks} too, {how}.")
}
