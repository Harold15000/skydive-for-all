//! Where the name of a row is, by how it is painted. `click_when` tells what has just come up from what was there already by how it looks,
//! and the rows of a page and those of the next one begin with the same kind of drawing: «About», with its grey square, is taken for any
//! other short one. The phone says where the row is, and not where its name begins.

use crate::core::geometry::{Point, Rect};
use crate::core::screen::Frame;

/// A row is at least this many times as wide as it is high. A button and a switch are not.
const LIKE_A_ROW: f64 = 4.0;
/// A drawing is at least this high, in points, and about as wide. A letter is lower, and a word is wider.
const DRAWING: f64 = 18.0;
const SQUARE: f64 = 1.4;
/// Between the drawing and the name there is more than this, and between two words, less.
const GAP: f64 = 8.0;
/// What is left before the name, so that where it begins counts too.
const BEFORE: f64 = 4.0;
/// The edge of the row, in pixels, and how different from what is behind it something that can be seen is.
const EDGE: f64 = 3.0;
const VISIBLE: u32 = 24;

/// The row without the drawing that it begins with, if it does.
pub fn without_its_drawing(row: Rect, frame: &Frame) -> Option<Rect> {
    if row.w < LIKE_A_ROW * row.h || row.h <= 0.0 {
        return None;
    }
    let (from, to) = (frame.geometry.to_image(Point::new(row.x, row.y)), frame.geometry.to_image(Point::new(row.max_x(), row.max_y())));
    let scale = (to.x - from.x) / row.w;
    let (width, height) = (frame.image.width as usize, frame.image.height as usize);
    let inside = |from: f64, to: f64, most: usize| (from + EDGE).round().max(0.0) as usize..((to - EDGE).round().max(0.0) as usize).min(most);
    let (across, down) = (inside(from.x, to.x, width), inside(from.y, to.y, height));
    let brightness = |x: usize, y: usize| {
        let at = (y * width + x) * 4;
        frame.image.data[at..at + 3].iter().map(|part| u32::from(*part)).sum::<u32>() / 3
    };
    let mut levels = [0; 256];
    for y in down.clone() {
        across.clone().for_each(|x| levels[brightness(x, y) as usize] += 1);
    }
    let behind = (0..256).max_by_key(|&level| levels[level])? as u32;
    // From where to where there is something in each column, and in the ones that come together.
    let mut drawing: Option<[usize; 4]> = None;
    for x in across {
        let mut seen = down.clone().filter(|&y| brightness(x, y).abs_diff(behind) > VISIBLE);
        let Some(top) = seen.next() else { continue };
        let bottom = seen.next_back().unwrap_or(top);
        let Some([left, right, above, below]) = drawing else {
            drawing = Some([x, x, top, bottom]);
            continue;
        };
        if (x - right) as f64 <= GAP * scale {
            drawing = Some([left, x, above.min(top), below.max(bottom)]);
            continue;
        }
        let (wide, high) = ((right - left + 1) as f64 / scale, (below - above + 1) as f64 / scale);
        let begins = row.x + (x as f64 - from.x) / scale - BEFORE;
        let is_a_drawing = high >= DRAWING && wide <= SQUARE * high;
        return is_a_drawing.then(|| Rect::new(begins, row.y, row.max_x() - begins, row.h));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Geometry;
    use crate::core::screen::Bgra;

    const ROW: Rect = Rect { x: 16.0, y: 100.0, w: 370.0, h: 52.0 };

    /// A phone with these dark places on a white screen, in points, seen by a model.
    fn screen(dark: &[[f64; 4]]) -> Frame {
        let geometry = Geometry { display: Rect::new(0.0, 0.0, 402.0, 874.0), width: 589, height: 1280 };
        let mut image = Bgra::filled(589, 1280, 255, 255, 255);
        for &[x, y, w, h] in dark {
            let (from, to) = (geometry.to_image(Point::new(x, y)), geometry.to_image(Point::new(x + w, y + h)));
            for row in from.y.round() as usize..to.y.round() as usize {
                image.data[(row * 589 + from.x.round() as usize) * 4..(row * 589 + to.x.round() as usize) * 4].fill(90);
            }
        }
        Frame::from_image(image, geometry.display, 0.0)
    }

    /// Some letters, 9 points apart, from this place on.
    fn word(x: f64, letters: usize) -> Vec<[f64; 4]> {
        (0..letters).map(|n| [x + 9.0 * n as f64, 118.0, 6.0, 14.0]).collect()
    }

    fn with(first: [f64; 4], rest: Vec<[f64; 4]>) -> Vec<[f64; 4]> {
        [vec![first], rest].concat()
    }

    #[test]
    fn a_row_that_begins_with_a_drawing_is_told_by_its_name() {
        let square = [30.0, 111.0, 29.0, 29.0];
        let name = without_its_drawing(ROW, &screen(&with(square, word(72.0, 5)))).unwrap();
        assert!((name.x - 68.0).abs() < 1.0, "{name:?}");
        assert!((name.max_x() - ROW.max_x()).abs() < 1e-9 && (name.y, name.h) == (ROW.y, ROW.h));
        // The finger still goes to that row.
        assert!(ROW.contains(Point::new(name.x + name.w / 2.0, name.y + name.h / 2.0)));
    }

    #[test]
    fn one_without_a_drawing_is_told_by_all_of_it() {
        for dark in [
            vec![],
            // Only a word, or two.
            word(30.0, 5),
            [word(30.0, 5), word(90.0, 5)].concat(),
            // What it begins with is not a drawing: a dot, and a picture that takes half of the row.
            with([30.0, 122.0, 8.0, 8.0], word(72.0, 5)),
            with([30.0, 111.0, 150.0, 29.0], word(200.0, 5)),
            // A drawing and nothing else.
            vec![[30.0, 111.0, 29.0, 29.0]],
        ] {
            assert_eq!(without_its_drawing(ROW, &screen(&dark)), None, "{dark:?}");
        }
    }

    #[test]
    fn a_button_and_a_row_that_is_out_of_the_screen_are_left_as_they_are() {
        let square = screen(&with([30.0, 111.0, 29.0, 29.0], word(72.0, 5)));
        assert_eq!(without_its_drawing(Rect::new(16.0, 100.0, 100.0, 52.0), &square), None);
        for row in [Rect::new(16.0, 900.0, 370.0, 52.0), Rect::new(500.0, 100.0, 370.0, 52.0), Rect::default()] {
            assert_eq!(without_its_drawing(row, &square), None);
        }
    }
}
