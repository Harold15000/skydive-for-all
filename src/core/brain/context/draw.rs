//! Drawing on the screen without an order: another program of the user writes the same lines as the model, and nothing of
//! it goes through the model nor sends input.

use serde_json::{Value, json};

use super::{Board, now_ms};
use crate::core::commands::{Command, Step};
use crate::core::geometry::Geometry;
use crate::core::ledger::cut;
use crate::core::screen::FrameSource;

const MOST_LINES: usize = 60;

/// `POST /marks`: `lines`, with the commands that draw, and `image`, the size of the image that their points are from, if it
/// is not that of `/screen`.
pub fn draw(board: Option<&Board>, frames: &dyn FrameSource, body: &Value) -> (u16, Value) {
    let error = |status: u16, code: &str, text: &str| (status, json!({"ok": false, "error": code, "message": text}));
    let lines: Vec<&str> = body["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if lines.is_empty() || lines.len() > MOST_LINES {
        return error(400, "lines", &format!("lines is needed: from 1 to {MOST_LINES} commands that draw."));
    }
    let Some(board) = board.filter(|b| b.available()) else {
        return error(503, "marks", "This computer cannot draw on the screen.");
    };
    frames.wake();
    let Some(frame) = frames.latest() else { return error(503, "screen", "There is no image of the screen yet.") };
    let side = |i: usize| body["image"][i].as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0);
    let geometry = match (side(0), side(1)) {
        (Some(width), Some(height)) => Geometry { width, height, ..frame.geometry },
        _ => frame.geometry,
    };
    let mut drawn = 0;
    let mut not_drawn = vec![];
    for line in lines {
        match put(board, line, &geometry) {
            Ok(()) => drawn += 1,
            Err(why) => not_drawn.push(json!({"line": cut(line, 200), "why": why})),
        }
    }
    (200, json!({"ok": true, "drawn": drawn, "not_drawn": not_drawn}))
}

fn put(board: &Board, line: &str, geometry: &Geometry) -> Result<(), String> {
    let step = Step::parse(line).map_err(|e| e.message)?;
    let is_there = |found: bool| if found { Ok(()) } else { Err("there is no mark with that id".to_string()) };
    match &step.command {
        Command::Mark(shape) => {
            let shape = shape.to_desktop(geometry).ok_or("it is outside the image")?;
            board.add_named(step.id.as_deref(), shape, now_ms());
            Ok(())
        }
        Command::Erase(id) => is_there(board.erase(id, now_ms())),
        Command::Strike(id) => is_there(board.strike(id, now_ms())),
        Command::KeepMarks => {
            board.keep(now_ms());
            Ok(())
        }
        Command::ClearMarks => {
            board.clear(now_ms());
            Ok(())
        }
        _ => Err("only what draws: it sends nothing and waits for nothing".into()),
    }
}
