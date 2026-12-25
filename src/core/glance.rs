//! Whether an image of the screen that has just come brings anything, before all of it is read. The systems that leave the windows of
//! the app out of the images still send another one each time that something moves in them: all the same, and to read the whole of a
//! big monitor sixty times a second takes more than half a processor.
//!
//! The first look is at a small copy, made where the image is, or at some of its rows. What is too small to be seen there is found in
//! a whole one, at most `SURE_MS` later. And the small copies are only believed while they are what the whole images say.

use std::sync::Arc;

use super::screen::Bgra;

/// The long side of a small copy is this, or up to twice as much. A pixel of the image for the model that changes as little as the
/// guards count (`CHANNEL_THRESHOLD`) is seen in it.
const SMALL_EDGE: u32 = 480;
/// If only the small copies have said for this long that nothing changes, a whole one is read.
const SURE_MS: f64 = 1_000.0;
/// Where there is no small copy but the image can be compared where it is, one row of this many is.
const ROWS_APART: usize = 8;
/// How many places of a whole image are compared with its small copy, across and down.
const PLACES: (usize, usize) = (24, 14);
/// What rounding can make of the colour of a plain place.
const ROUNDING: u8 = 3;

/// How many times an image has to be made half as big to have its small copy. Zero: it is small already.
pub fn halvings(width: u32, height: u32) -> u32 {
    (width.max(height) / SMALL_EDGE).max(1).ilog2()
}

/// An image that has come, where the system left it. Bytes are blue, green, red and one more, with no gaps between rows.
pub trait Arrived {
    /// Across and down.
    fn size(&self) -> (u32, u32);
    /// Puts in `last` its small copy, `halvings` times half as big, or some of its rows, and says if there was another one there.
    /// None: here it cannot be made, or that is not enough.
    fn small(&mut self, last: &mut Vec<u8>) -> Option<bool>;
    /// Whether it is `other`, byte by byte, where that can be known without reading it apart. False: nobody knows.
    fn is(&mut self, _other: &Bgra) -> bool {
        false
    }
    /// All of it. `memory` is that of an image that nobody needs any more.
    fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String>;
}

/// What is known of the images of a capture since it opened.
#[derive(Default)]
pub struct Glance {
    small: Vec<u8>,
    last: Option<Arc<Bgra>>,
    /// The one before: once nobody has it, its memory is for the next one.
    spare: Option<Arc<Bgra>>,
    /// Since when it is only the small copies that say that nothing changes.
    unsure_since: Option<f64>,
    /// The small copies are not what they should be.
    is_blind: bool,
}

impl Glance {
    /// An image has come. It, if there is something new in it.
    pub fn look(&mut self, image: &mut impl Arrived, now: f64) -> Result<Option<Arc<Bgra>>, String> {
        if self.last.as_ref().is_none_or(|last| (last.width, last.height) != image.size()) {
            // Somebody is waiting for this one: its small copy would tell nothing, and it takes a while.
            self.small.clear();
            return self.read(image);
        }
        let is_new = if self.is_blind { None } else { image.small(&mut self.small) };
        if is_new != Some(false) {
            if is_new.is_none() {
                // The one that is there is of another image: the next one cannot be compared with it.
                self.small.clear();
            }
            return self.read(image);
        }
        self.unsure_since.get_or_insert(now);
        self.settle(image, now)
    }

    /// No other image has come since `image`. It, if it is time to be sure and there was something new in it.
    pub fn settle(&mut self, image: &mut impl Arrived, now: f64) -> Result<Option<Arc<Bgra>>, String> {
        if self.unsure_since.is_some_and(|since| now - since >= SURE_MS) { self.read(image) } else { Ok(None) }
    }

    /// Nothing says yet that the last image does not bring anything small.
    pub fn is_unsure(&self) -> bool {
        self.unsure_since.is_some()
    }

    /// No other one is going to come after `image` for now, and there is no need to wait to be sure.
    pub fn finish(&mut self, image: &mut impl Arrived) -> Result<Option<Arc<Bgra>>, String> {
        if self.is_unsure() { self.read(image) } else { Ok(None) }
    }

    /// Whether an image is like the last one there is, which goes on being the last one.
    pub fn is_last(&self, image: &mut impl Arrived) -> bool {
        self.last.as_ref().is_some_and(|last| image.is(last))
    }

    fn read(&mut self, image: &mut impl Arrived) -> Result<Option<Arc<Bgra>>, String> {
        if self.last.as_ref().is_some_and(|last| image.is(last)) {
            self.unsure_since = None;
            return Ok(None);
        }
        let memory = self.spare.take().and_then(|s| Arc::try_unwrap(s).ok()).map(|s| s.data).unwrap_or_default();
        // If it cannot be read, its small copy is not the one of the last image.
        let whole = Arc::new(image.whole(memory).inspect_err(|_| self.small.clear())?);
        self.unsure_since = None;
        self.is_blind |= !agree(&whole, &self.small);
        if self.last.as_ref() == Some(&whole) {
            self.spare = Some(whole);
            return Ok(None);
        }
        self.spare = self.last.replace(whole.clone());
        Ok(Some(whole))
    }
}

/// The small copy may be of this image: where it is plain, it has its colour. However it is made smaller, that does not change.
fn agree(whole: &Bgra, small: &[u8]) -> bool {
    let (w, h) = (whole.width as usize, whole.height as usize);
    let by = halvings(whole.width, whole.height);
    let (across, down, side) = (w >> by, h >> by, 1usize << by);
    if small.len() != across * down * 4 || across < 3 || down < 3 {
        // It is not of an image of this size, or there is none: it says nothing.
        return true;
    }
    let pixel = |x: usize, y: usize| &whole.data[(y * w + x) * 4..][..3];
    let is_right = |column: usize, row: usize| {
        // With what is around it: if a side cannot be halved, the places are not exactly these.
        let (left, top) = ((column - 1) * side, (row - 1) * side);
        let colour = pixel(left, top);
        let is_plain = (0..3 * side).all(|y| (0..3 * side).all(|x| pixel(left + x, top + y) == colour));
        let there = &small[(row * across + column) * 4..][..3];
        !is_plain || colour.iter().zip(there).all(|(a, b)| a.abs_diff(*b) <= ROUNDING)
    };
    (0..PLACES.0 * PLACES.1).all(|i| {
        let (x, y) = (i % PLACES.0, i / PLACES.0);
        is_right(1 + x * (across - 2) / PLACES.0, 1 + y * (down - 2) / PLACES.1)
    })
}

/// Whether some rows, with `pitch` bytes from one to the next, are the ones of `last`, of `row` bytes each and with no gaps.
pub fn are_same_rows(last: &[u8], row: usize, pitch: usize, bytes: &[u8]) -> bool {
    row > 0 && last.chunks_exact(row).enumerate().all(|(y, there)| bytes.get(y * pitch..y * pitch + row) == Some(there))
}

/// Puts some rows in `last`, and says if there were other ones there.
pub fn renew_rows(last: &mut Vec<u8>, row: usize, pitch: usize, bytes: &[u8], rows: usize) -> bool {
    let is_new = last.len() != row * rows || !are_same_rows(last, row, pitch, bytes);
    if is_new {
        *last = copy_rows(std::mem::take(last), row, pitch, bytes, rows);
    }
    is_new
}

/// The same with one row of each `ROWS_APART` of an image that the processor has at hand: whatever is as tall as a letter is in them.
pub fn renew_some_rows(last: &mut Vec<u8>, row: usize, pitch: usize, bytes: &[u8], rows: usize) -> bool {
    renew_rows(last, row, pitch * ROWS_APART, bytes, rows.div_ceil(ROWS_APART))
}

/// The same rows with no gaps, over the memory of something else.
pub fn copy_rows(mut memory: Vec<u8>, row: usize, pitch: usize, bytes: &[u8], rows: usize) -> Vec<u8> {
    // Without filling it first with anything, which for a new one takes as long as the copy.
    memory.clear();
    memory.reserve_exact(row * rows);
    (0..rows).for_each(|y| memory.extend_from_slice(&bytes[y * pitch..y * pitch + row]));
    memory
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::core::geometry::Rect;
    use crate::core::screen::{CHANNEL_THRESHOLD, LONG_EDGE};

    /// What a graphics card does with an image: each time, each pixel is the average of four.
    pub fn halved(image: &Bgra, times: u32) -> Bgra {
        (0..times).fold(image.clone(), |big, _| {
            let (w, h, row) = ((big.width / 2) as usize, (big.height / 2) as usize, big.width as usize * 4);
            let mut data = Vec::with_capacity(w * h * 4);
            for rows in big.data.chunks_exact(2 * row).take(h) {
                let (above, below) = rows.split_at(row);
                for x in (0..w * 8).step_by(8) {
                    let mean = |c: usize| (above[x + c] as u32 + above[x + c + 4] as u32 + below[x + c] as u32 + below[x + c + 4] as u32 + 2) / 4;
                    data.extend_from_slice(&[mean(0) as u8, mean(1) as u8, mean(2) as u8, mean(3) as u8]);
                }
            }
            Bgra::new(w as u32, h as u32, data)
        })
    }

    /// An image in a card, which counts how many times it is read.
    struct Card {
        image: Bgra,
        small: Option<Vec<u8>>,
        reads: usize,
    }

    impl Arrived for Card {
        fn size(&self) -> (u32, u32) {
            (self.image.width, self.image.height)
        }

        fn small(&mut self, last: &mut Vec<u8>) -> Option<bool> {
            let small = self.small.clone()?;
            Some(std::mem::replace(last, small) != *last)
        }

        fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String> {
            self.reads += 1;
            let row = self.image.width as usize * 4;
            Ok(Bgra::new(self.image.width, self.image.height, copy_rows(memory, row, row, &self.image.data, self.image.height as usize)))
        }
    }

    /// A page: lines of text over white, and a panel that is not.
    fn page() -> Bgra {
        let mut image = Bgra::filled(1920, 1080, 255, 255, 255);
        image.fill_rect(Rect::new(0.0, 0.0, 300.0, 1080.0), 60, 44, 30);
        for i in 0..200 {
            let (column, row) = (f64::from(i % 40), f64::from(i / 40));
            letter(&mut image, 340.0 + 38.0 * column, 60.0 + 64.0 * row, i % 3);
        }
        image
    }

    /// Something like a letter 15 pixels tall: a stem and, on it, one thing or another.
    fn letter(image: &mut Bgra, x: f64, y: f64, which: i32) {
        image.fill_rect(Rect::new(x, y, 2.0, 15.0), 40, 40, 40);
        let more = [Rect::new(x, y, 8.0, 2.0), Rect::new(x, y + 7.0, 7.0, 2.0), Rect::new(x, y + 13.0, 9.0, 2.0)];
        image.fill_rect(more[which as usize], 40, 40, 40);
    }

    fn card(image: Bgra) -> Card {
        let small = halved(&image, halvings(image.width, image.height)).data;
        Card { image, small: Some(small), reads: 0 }
    }

    /// What has seen the page, and its small copy.
    fn knows_the_page() -> Glance {
        let mut glance = Glance::default();
        for is_first in [true, false] {
            let mut page = card(page());
            assert_eq!(glance.look(&mut page, 0.0).unwrap().is_some(), is_first);
            assert_eq!(page.reads, 1);
        }
        glance
    }

    /// That image comes after the page: if it is seen as something new, and how many times it was read.
    fn after_the_page(change: impl Fn(&mut Bgra)) -> (bool, usize) {
        let mut glance = knows_the_page();
        let mut image = page();
        change(&mut image);
        let mut next = card(image);
        let seen = glance.look(&mut next, 16.0).unwrap();
        assert!(seen.as_ref().is_none_or(|s| **s == next.image));
        (seen.is_some(), next.reads)
    }

    #[test]
    fn an_image_like_the_last_one_is_not_read() {
        assert_eq!(after_the_page(|_| {}), (false, 0));
    }

    #[test]
    fn the_first_one_is_not_made_to_wait_for_its_small_copy() {
        struct First(Card);
        impl Arrived for First {
            fn size(&self) -> (u32, u32) {
                self.0.size()
            }
            fn small(&mut self, _: &mut Vec<u8>) -> Option<bool> {
                panic!("nothing is known to compare it with");
            }
            fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String> {
                self.0.whole(memory)
            }
        }
        let mut glance = Glance::default();
        assert!(glance.look(&mut First(card(page())), 0.0).unwrap().is_some());
    }

    #[test]
    fn a_small_change_is_seen_at_once() {
        // A text cursor, one letter instead of another, a dot of a point and a half, and the mark of a box.
        let changes: [(&str, fn(&mut Bgra)); 4] = [
            ("a text cursor", |i| i.fill_rect(Rect::new(1203.0, 500.0, 2.0, 24.0), 0, 0, 0)),
            ("a letter", |i| {
                i.fill_rect(Rect::new(340.0 + 38.0, 60.0, 12.0, 16.0), 255, 255, 255);
                letter(i, 340.0 + 38.0, 60.0, 2);
            }),
            ("a dot", |i| i.fill_rect(Rect::new(1501.0, 1031.0, 2.0, 2.0), 40, 40, 40)),
            ("a grey line", |i| i.fill_rect(Rect::new(1400.0, 1041.0, 60.0, 1.0), 225, 225, 225)),
        ];
        for (name, change) in changes {
            assert_eq!(after_the_page(change), (true, 1), "{name}");
        }
    }

    /// Whatever the size of the monitor, one pixel of the image for the model that changes as little as the guards count.
    #[test]
    fn what_the_guards_count_is_seen() {
        for (w, h) in [(1366, 768), (1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160), (5120, 2880), (1080, 1920)] {
            let by = halvings(w, h);
            assert!((480..1080).contains(&(w.max(h) >> by)), "{w}x{h}");
            let dot = (f64::from(w.max(h)) / f64::from(LONG_EDGE)).ceil();
            let grey = 128 + CHANNEL_THRESHOLD as u8 + 1;
            // A corner of it.
            let before = Bgra::filled(64, 64, 128, 128, 128);
            // In a corner of what a pixel of the small copy is of, and across four of them.
            for from in [0.0, f64::from(1u32 << by) - (dot / 2.0).floor()] {
                let mut after = before.clone();
                after.fill_rect(Rect::new(from, from, dot, dot), grey, grey, grey);
                assert_ne!(halved(&after, by), halved(&before, by), "{w}x{h}, from {from}");
            }
        }
    }

    #[test]
    fn what_is_too_small_is_found_later_even_if_nothing_else_comes() {
        let mut glance = knows_the_page();
        // One pixel, one level.
        let mut image = page();
        image.fill_rect(Rect::new(1501.0, 1031.0, 1.0, 1.0), 254, 255, 255);
        let mut next = card(image);
        assert!(glance.look(&mut next, 100.0).unwrap().is_none());
        assert!(glance.settle(&mut next, 100.0 + SURE_MS - 1.0).unwrap().is_none());
        assert_eq!(next.reads, 0);
        let found = glance.settle(&mut next, 100.0 + SURE_MS).unwrap();
        assert_eq!((found.as_deref(), next.reads), (Some(&next.image), 1));
        // And that is that: it is known.
        assert!(glance.settle(&mut next, 100_000.0).unwrap().is_none());
        assert_eq!(next.reads, 1);
    }

    #[test]
    fn while_something_of_the_app_moves_one_a_second_is_read() {
        let (mut glance, mut same) = (knows_the_page(), card(page()));
        // Ten seconds, sixty images each.
        for i in 1..=600 {
            assert!(glance.look(&mut same, f64::from(i) * 1000.0 / 60.0).unwrap().is_none());
        }
        assert!((8..=10).contains(&same.reads), "{}", same.reads);
    }

    /// `GenerateMips` does nothing, and does not say it, if the card cannot do it with these colours.
    #[test]
    fn a_small_copy_that_is_not_of_its_image_is_not_believed() {
        for small in [Some(vec![0; 480 * 270 * 4]), None] {
            let mut glance = Glance::default();
            assert!(glance.look(&mut Card { small: small.clone(), ..card(page()) }, 0.0).unwrap().is_some());
            let mut image = page();
            image.fill_rect(Rect::new(900.0, 500.0, 300.0, 200.0), 0, 0, 200);
            let mut next = Card { small, ..card(image) };
            assert!(glance.look(&mut next, 16.0).unwrap().is_some(), "it is read as it always was");
            // The same one again: it is read, and it is not anything new.
            assert!(glance.look(&mut next, 33.0).unwrap().is_none());
            assert_eq!(next.reads, 2);
        }
    }

    /// As on a Mac: an image in the memory of the computer, of which some rows may be enough for now.
    struct Near {
        image: Bgra,
        is_glanced: bool,
        /// How many times all of it has been compared, and copied.
        compared: usize,
        copied: usize,
    }

    impl Near {
        fn row(&self) -> usize {
            self.image.width as usize * 4
        }
    }

    impl Arrived for Near {
        fn size(&self) -> (u32, u32) {
            (self.image.width, self.image.height)
        }

        fn small(&mut self, last: &mut Vec<u8>) -> Option<bool> {
            self.is_glanced.then(|| renew_some_rows(last, self.row(), self.row(), &self.image.data, self.image.height as usize))
        }

        fn is(&mut self, other: &Bgra) -> bool {
            self.compared += 1;
            self.image == *other
        }

        fn whole(&mut self, memory: Vec<u8>) -> Result<Bgra, String> {
            self.copied += 1;
            Ok(Bgra::new(self.image.width, self.image.height, copy_rows(memory, self.row(), self.row(), &self.image.data, self.image.height as usize)))
        }
    }

    fn near(image: Bgra, is_glanced: bool) -> Near {
        Near { image, is_glanced, compared: 0, copied: 0 }
    }

    /// The page with one pixel that is one level darker, in a row that is not one of the some.
    fn almost_the_page() -> Bgra {
        let mut image = page();
        image.fill_rect(Rect::new(1501.0, 1031.0, 1.0, 1.0), 254, 255, 255);
        image
    }

    #[test]
    fn one_in_the_memory_of_the_computer_is_compared_there() {
        let (mut glance, mut same) = (Glance::default(), near(page(), false));
        assert!(glance.look(&mut same, 0.0).unwrap().is_some());
        for i in 1..=100 {
            assert!(glance.look(&mut same, f64::from(i) * 33.0).unwrap().is_none());
            assert!(!glance.is_unsure());
        }
        assert_eq!((same.compared, same.copied), (100, 1));
        let mut next = near(almost_the_page(), false);
        assert_eq!(glance.look(&mut next, 3_400.0).unwrap().as_deref(), Some(&next.image));
    }

    #[test]
    fn one_that_comes_late_is_compared_and_not_kept() {
        let mut glance = Glance::default();
        assert!(!glance.is_last(&mut near(page(), false)), "there is none");
        assert!(glance.look(&mut near(page(), false), 0.0).unwrap().is_some());
        let mut late = near(almost_the_page(), false);
        assert!(!glance.is_last(&mut late));
        assert_eq!((late.compared, late.copied), (1, 0));
        assert!(glance.is_last(&mut near(page(), false)));
        assert!(glance.look(&mut near(page(), false), 33.0).unwrap().is_none(), "the last one is the one there was");
    }

    #[test]
    fn while_nobody_looks_some_rows_are_enough() {
        let (mut glance, mut same) = (Glance::default(), near(page(), true));
        assert!(glance.look(&mut same, 0.0).unwrap().is_some());
        // Ten seconds, thirty images each.
        for i in 1..=300 {
            assert!(glance.look(&mut same, f64::from(i) * 1000.0 / 30.0).unwrap().is_none());
        }
        assert!(same.compared <= 11 && same.copied == 1, "{} and {}", same.compared, same.copied);
        // What is as tall as a letter is seen at once.
        let mut image = page();
        image.fill_rect(Rect::new(1203.0, 500.0, 1.0, 8.0), 250, 250, 250);
        let mut next = near(image, true);
        assert_eq!(glance.look(&mut next, 10_033.0).unwrap().as_deref(), Some(&next.image));
    }

    #[test]
    fn what_the_rows_do_not_say_is_found_when_somebody_looks_or_nothing_else_comes() {
        let known = || {
            let (mut glance, mut same) = (Glance::default(), near(page(), true));
            // The first one, its rows, and the same again.
            let seen = [0.0, 33.0, 66.0].map(|at| glance.look(&mut same, at).unwrap().is_some());
            assert_eq!(seen, [true, false, false]);
            glance
        };
        let mut next = near(almost_the_page(), true);
        let mut glance = known();
        assert!(glance.look(&mut next, 100.0).unwrap().is_none());
        assert!(glance.is_unsure());
        assert_eq!(glance.finish(&mut next).unwrap().as_deref(), Some(&next.image));
        assert!(!glance.is_unsure());
        assert!(glance.finish(&mut next).unwrap().is_none(), "it is known");

        let mut glance = known();
        assert!(glance.look(&mut next, 100.0).unwrap().is_none());
        let mut looked = near(almost_the_page(), false);
        assert_eq!(glance.look(&mut looked, 133.0).unwrap().as_deref(), Some(&looked.image));
        assert!(!glance.is_unsure());
    }

    /// Between two images of which only some rows are compared, one that was compared whole: the rows are not of the last one.
    #[test]
    fn what_goes_back_to_how_it_was_is_something_new_too() {
        let mut glance = Glance::default();
        let mut another = page();
        another.fill_rect(Rect::new(900.0, 500.0, 300.0, 200.0), 0, 0, 200);
        for (at, image, is_glanced) in [(0.0, page(), true), (33.0, page(), true), (66.0, another, false), (100.0, page(), true)] {
            let seen = glance.look(&mut near(image, is_glanced), at).unwrap();
            assert_eq!(seen.is_some(), at != 33.0, "at {at}");
        }
    }

    #[test]
    fn a_monitor_of_another_size_is_another_image() {
        let mut glance = Glance::default();
        assert!(glance.look(&mut card(Bgra::filled(1920, 1080, 9, 9, 9)), 0.0).unwrap().is_some());
        for (w, h) in [(1080, 1920), (1280, 720), (640, 480), (3840, 2160)] {
            let seen = glance.look(&mut card(Bgra::filled(w, h, 9, 9, 9)), 16.0).unwrap();
            assert_eq!(seen.map(|s| (s.width, s.height)), Some((w, h)));
        }
    }

    #[test]
    fn what_goes_wrong_is_told_and_the_same_image_is_read_the_next_time() {
        struct Broken(Card);
        impl Arrived for Broken {
            fn size(&self) -> (u32, u32) {
                self.0.size()
            }
            fn small(&mut self, last: &mut Vec<u8>) -> Option<bool> {
                self.0.small(last)
            }
            fn whole(&mut self, _: Vec<u8>) -> Result<Bgra, String> {
                Err("the device was lost".into())
            }
        }
        let mut glance = knows_the_page();
        let another = || card(Bgra::filled(1920, 1080, 9, 9, 9));
        assert!(glance.look(&mut Broken(another()), 16.0).is_err());
        assert!(glance.look(&mut another(), 33.0).unwrap().is_some());
    }

    #[test]
    fn rows_with_gaps_are_compared_and_copied_without_them() {
        let bytes = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8, 0, 0, 9, 10, 11, 12];
        let copied = copy_rows(vec![7; 40], 4, 6, &bytes, 3);
        assert_eq!(copied, (1..=12).collect::<Vec<u8>>());
        assert!(are_same_rows(&copied, 4, 6, &bytes));
        for i in [0, 3, 6, 9, 12, 15] {
            let mut other = bytes;
            other[i] ^= 1;
            assert!(!are_same_rows(&copied, 4, 6, &other), "byte {i}");
        }
        // The gaps say nothing, and what is not there is not the same.
        let mut gap = bytes;
        gap[4] = 99;
        assert!(are_same_rows(&copied, 4, 6, &gap));
        assert!(!are_same_rows(&copied, 4, 6, &bytes[..14]));
    }
}
