//! A mark on a gap of a page, and what happens later: something else goes, or comes out over the place, or the page goes on.

use super::*;

/// Up to this step, and how far the mark has to be then. None: it is not seen.
type Until = (i32, Option<(i32, i32)>);

/// That many pixels in each step from that one on.
fn since(first: i32, step: i32, each: i32) -> i32 {
    each * (step - first).max(0)
}

/// How far up the page is: it goes in the first steps, it stays for some of them, and it goes on.
fn goes_up(step: i32, first: i32, stays: i32) -> i32 {
    20 * step.min(first) + since(first + stays, step, 15)
}

/// A page in the upper part of the screen, with a gap.
fn upper(up: i32) -> Bgra {
    let view = Rect::new(80.0, 40.0, 1100.0, 320.0);
    let mut image = text(&[(view, (80, 40 - up), 3)]);
    if let Some(gap) = Rect::new(80.0, 160.0 - f64::from(up), 1100.0, 120.0).intersection(&view) {
        fill(&mut image, gap, [250; 3]);
    }
    image
}

/// And a terminal below it, in the same columns.
fn with_terminal(mut image: Bgra, up: i32) -> Bgra {
    fill(&mut image, Rect::new(0.0, 368.0, 1280.0, 10.0), [90, 90, 95]);
    paint(&mut image, Rect::new(80.0, 390.0, 1100.0, 320.0), (80, 390 - up), 6);
    image
}

fn terminal(step: i32) -> Bgra {
    with_terminal(upper(goes_up(step, 2, 3)), since(2, step.min(5), 25))
}

/// The page goes out of view, the terminal goes, and the page comes back.
fn out_of_view(step: i32) -> Bgra {
    let page = if step <= 9 { 40 * step.min(6) } else { (240 - 40 * (step - 9)).max(20) };
    with_terminal(upper(page), since(6, step.min(9), 25))
}

/// The place goes behind a terminal that does not stop, and comes back.
fn behind_a_terminal(step: i32) -> Bgra {
    let down = if step <= 9 { 40 * step.min(7) } else { (280 - 40 * (step - 9)).max(20) };
    with_terminal(upper(-down), 25 * step)
}

/// A part of the page goes to the left.
fn strip_of_page(step: i32) -> Bgra {
    let (up, left) = (goes_up(step, 2, 4), since(2, step.min(6), 14));
    let strip = (Rect::new(80.0, f64::from(260 - up), 1100.0, 90.0), (80 - left, 260 - up), 5);
    let above = (Rect::new(80.0, 0.0, 1100.0, f64::from(220 - up)), (80, 40 - up), 3);
    text(&[above, strip, (Rect::new(80.0, f64::from(560 - up), 1100.0, f64::from(160 + up)), (80, 560 - up), 4)])
}

/// What is below some place of the page goes further down, after those steps with the page going up.
fn opens(step: i32, first: i32) -> Bgra {
    let up = goes_up(step, first, 3);
    let below = 420 + since(first, step.min(first + 3), 30) - up;
    let rest = (Rect::new(80.0, f64::from(below), 1100.0, f64::from(720 - below)), (80, below), 4);
    text(&[(Rect::new(80.0, 0.0, 1100.0, f64::from(200 - up)), (80, 40 - up), 3), rest])
}

/// They look at something wider than its window: up, and then to a side. Its text is at the left.
fn wider(step: i32) -> Bgra {
    let (left, up) = (since(2, step.min(6), 12), goes_up(step, 2, 4));
    let mut image = page(1280, 720, 0, 9);
    fill(&mut image, VIEW.inset(-8.0), [90, 90, 95]);
    fill(&mut image, VIEW, [250; 3]);
    let words = Rect::new(VIEW.x - f64::from(left), VIEW.y, 620.0, VIEW.h).intersection(&VIEW).unwrap_or(VIEW);
    paint(&mut image, words, (VIEW.x as i32 - left, VIEW.y as i32 - up), 3);
    image
}

/// Up and to a side at once, as with two fingers.
fn slanted(step: i32) -> Bgra {
    let (mut image, left, up) = (gap(0), since(2, step, 7), 11 * step);
    paint(&mut image, VIEW, (VIEW.x as i32 - left, VIEW.y as i32 - up), 3);
    let gap = Rect::new(VIEW.x, VIEW.y + 200.0 - f64::from(up), VIEW.w, 220.0).intersection(&VIEW);
    gap.iter().for_each(|gap| fill(&mut image, *gap, [250; 3]));
    image
}

/// The margin of a page that goes back, just below the lines of a header, with the text far beside it.
fn under_a_header(step: i32) -> Bgra {
    let below = (Rect::new(80.0, 110.0, 520.0, 610.0), (80, 20 * step - 300), 4);
    text(&[(Rect::new(80.0, 10.0, 1180.0, 90.0), (80, 10), 3), below])
}

/// Beside some names that are always there, the margin of a page with a few long lines, that go out of view before it.
fn beside_names(step: i32) -> Bgra {
    let up = 40 * step.min(7);
    let short = (Rect::new(80.0, f64::from(380 - up), 320.0, f64::from(340 + up)), (80, 380 - up), 4);
    let mut parts = vec![(Rect::new(1040.0, 20.0, 220.0, 680.0), (1020, 20), 6), short];
    let long = Rect::new(80.0, f64::from(190 - up), 920.0, 100.0).intersection(&DISPLAY);
    parts.extend(long.map(|part| (part, (80, 190 - up), 3)));
    text(&parts)
}

/// Another page comes, whose names at one side are the same ones, and it goes.
fn another_page(step: i32) -> Bgra {
    let (what, up) = (if step == 0 { 3 } else { 30 }, since(1, step, 15));
    let part = |y: i32, h: f64, what: u32| (Rect::new(560.0, f64::from(y), 700.0, h), (560, y - up), what);
    text(&[(Rect::new(20.0, 20.0, 500.0, 680.0), (0, 20), 9), part(20, 200.0, what), part(480, 240.0, what + 1)])
}

/// Beside the text there is a small card, with a few words, and it all goes.
fn small_card(step: i32) -> Bgra {
    let (mut image, up) = (blank(1280, 720), 20 * step);
    fill(&mut image, DISPLAY, [70, 60, 60]);
    paint(&mut image, Rect::new(60.0, 0.0, 640.0, 720.0), (40, -up), 3);
    fill(&mut image, Rect::new(900.0, f64::from(300 - up), 280.0, 150.0), [250; 3]);
    paint(&mut image, Rect::new(910.0, f64::from(310 - up), 200.0, 40.0), (880, 310 - up), 5);
    image
}

/// A window over the page, that long and with some words in it.
fn dialog(image: &mut Bgra, (x, y): (i32, i32), long: f64) {
    let area = Rect::new(f64::from(x), f64::from(y), 240.0, long);
    fill(image, area, [60, 60, 200]);
    paint(image, Rect::new(area.x + 4.0, area.y + 24.0, area.w - 8.0, area.h - 28.0), (x - 30, y + 24), 41);
}

/// It is dragged over the place, to the right.
fn dragged(step: i32) -> Bgra {
    let mut image = gap(since(14, step, 15));
    dialog(&mut image, (100 + 54 * step.min(14), 310), 140.0);
    image
}

/// And downwards, after those steps with the page going up.
fn dropped(step: i32, first: i32) -> Bgra {
    let mut image = gap(goes_up(step, first, 20));
    dialog(&mut image, (430, 80 + 24 * (step - first).clamp(0, 20)), 100.0);
    image
}

/// It comes out over the place, the page goes below it, and it closes.
fn below_a_dialog(step: i32) -> Bgra {
    let mut image = gap(20 * step.min(2) + 15 * (step - 3).clamp(0, 3) + since(7, step, 15));
    if (3..7).contains(&step) {
        dialog(&mut image, (480, 250), 140.0);
    }
    image
}

/// As white as the page, with a thin border, that long, and with some lines written at the top.
fn window(image: &mut Bgra, at: (f64, f64), long: f64, lines: i32) {
    let area = Rect::new(at.0, at.1, 240.0, long);
    fill(image, area.inset(-1.0), [190; 3]);
    fill(image, area, [250; 3]);
    for i in 0..lines {
        let y = at.1 as i32 + 12 + 28 * i;
        let words = Rect::new(at.0 + 10.0, f64::from(y), 200.0, 20.0).intersection(&area);
        words.iter().for_each(|words| paint(image, *words, (at.0 as i32 - 20, y), 60 + i as u32));
    }
}

/// The same with lines all along.
fn menu(image: &mut Bgra, at: (f64, f64), long: f64) {
    window(image, at, long, (long / 28.0) as i32);
}

/// It opens downwards, and closes at once.
fn that_opens(step: i32) -> Bgra {
    let mut image = gap(since(5, step, 15));
    if (1..5).contains(&step) {
        menu(&mut image, (480.0, 250.0), 45.0 * f64::from(step));
    }
    image
}

/// It hangs from a bar at the top of a page that has nothing in its first lines.
fn that_hangs(step: i32) -> Bgra {
    let mut image = gap(200 + since(2, step, 15));
    fill(&mut image, Rect::new(0.0, 20.0, 1280.0, 40.0), [60, 60, 70]);
    if step == 1 {
        menu(&mut image, (420.0, 60.0), 200.0);
    }
    image
}

/// What is drawn over an image is seen only in part, from 0 to 1.
fn in_part(mut image: Bgra, much: &[f64], step: i32, over: impl Fn(&mut Bgra)) -> Bgra {
    let much = much.get(step as usize).copied().unwrap_or(0.0);
    let mut all = image.clone();
    over(&mut all);
    image.data.iter_mut().zip(&all.data).for_each(|(a, b)| *a = (f64::from(*a) * (1.0 - much) + f64::from(*b) * much).round() as u8);
    image
}

/// It comes out little by little and goes away so, and then the page goes: with words where the place is, or only above it.
fn faded(step: i32, has_words: bool) -> Bgra {
    in_part(gap(since(7, step, 15)), &[0.0, 0.3, 0.7, 1.0, 0.7, 0.3, 0.05], step, |image| {
        if has_words {
            return dialog(image, (480, 270), 140.0);
        }
        fill(image, Rect::new(420.0, 264.0, 300.0, 200.0), [60, 60, 200]);
        fill(image, Rect::new(424.0, 288.0, 292.0, 172.0), [250; 3]);
        paint(image, Rect::new(424.0, 288.0, 292.0, 40.0), (394, 288), 41);
    })
}

/// It comes out so over some lines too, after those steps with the page going up, and it closes at once.
fn over_some_lines(step: i32, first: i32) -> Bgra {
    in_part(gap(goes_up(step, first, 3)), &[0.0, 0.5, 1.0], (step - first).max(0), |image| {
        let area = Rect::new(400.0, 120.0, 360.0, 340.0);
        fill(image, area, [60, 60, 200]);
        paint(image, area.inset(10.0), (370, 130), 41);
    })
}

/// The page goes below a menu, that goes away little by little: its border is the first thing that is not seen any more.
fn faded_below(step: i32) -> Bgra {
    let up = 15 * (step - 1).clamp(0, 2) + since(6, step, 15);
    in_part(gap(up), &[0.0, 1.0, 1.0, 1.0, 0.5, 0.15], step, |image| menu(image, (480.0, 250.0), 180.0))
}

/// The place was in it, and it closes.
fn that_closes(step: i32) -> Bgra {
    if step == 0 { faded(3, false) } else { gap(since(1, step, 15)) }
}

/// They click in the box where they have to write, a ring comes out in it, and the page goes on.
fn ring(step: i32) -> Bgra {
    let up = since(1, step, 15);
    let (mut image, area) = (gap(up), Rect::new(420.0, 290.0 - f64::from(up), 360.0, 160.0));
    fill(&mut image, area.inset(-2.0), [120; 3]);
    if step > 0 {
        fill(&mut image, area, [240, 120, 60]);
    }
    fill(&mut image, area.inset(if step > 0 { 3.0 } else { 0.0 }), [250; 3]);
    image
}

/// A white note that is always there: the place goes below the part of it with nothing written, and comes out above it.
fn under_a_note(step: i32) -> Bgra {
    let (mut image, area) = (gap(20 * step), Rect::new(420.0, 180.0, 320.0, 130.0));
    fill(&mut image, area.inset(-1.0), [150; 3]);
    fill(&mut image, area, [250; 3]);
    paint(&mut image, Rect::new(430.0, 190.0, 300.0, 20.0), (400, 190), 41);
    image
}

/// The nearest lines to the place, that are the last ones of the page, go below a note that is always there.
fn below_a_note(step: i32) -> Bgra {
    let up = 30 * step;
    let mut image = text(&[(Rect::new(80.0, 40.0, 1100.0, f64::from(120 - up)), (80, 40 - up), 3)]);
    let area = Rect::new(420.0, 60.0, 320.0, 70.0);
    fill(&mut image, area.inset(-1.0), [150; 3]);
    fill(&mut image, area, [250; 3]);
    paint(&mut image, Rect::new(430.0, 65.0, 300.0, 20.0), (400, 65), 41);
    with_terminal(image, 25 * step)
}

/// A narrow page between two others, that are still. Once it has gone, a photo of each one of them changes for another one, both at once.
fn between_two(step: i32) -> Bgra {
    let (up, what) = (goes_up(step, 3, 5), since(3, step.min(8), 1));
    let mut image = text(&[
        (Rect::new(20.0, 20.0, 400.0, 680.0), (0, 20), 9),
        (Rect::new(460.0, 20.0, 360.0, f64::from(240 - up)), (440, 20 - up), 3),
        (Rect::new(460.0, f64::from(440 - up), 360.0, f64::from(260 + up)), (440, 440 - up), 4),
        (Rect::new(860.0, 20.0, 400.0, 680.0), (840, 20), 10),
    ]);
    for (x, y) in [(20.0, 20.0), (860.0, 260.0)] {
        let photo = Rect::new(x, y, 400.0, 440.0);
        fill(&mut image, photo, [120, 160, 90]);
        paint(&mut image, photo, (x as i32 - 90 * what, y as i32), 70 + what as u32);
    }
    image
}

/// The lines above the place go out of view with their page, below a header as white as it is, while a photo beside them changes for
/// another one.
fn beside_a_photo(step: i32) -> Bgra {
    let (up, view) = (45 * step, Rect::new(80.0, 50.0, 600.0, 650.0));
    let mut parts = vec![(Rect::new(80.0, 10.0, 1100.0, 20.0), (80, 10), 9)];
    for (y, long, what) in [(50, 85.0, 3), (400, 700.0, 4)] {
        let part = Rect::new(view.x, f64::from(y - up), view.w, long).intersection(&view);
        parts.extend(part.map(|part| (part, (80, y - up), what)));
    }
    let (mut image, photo) = (text(&parts), Rect::new(760.0, 60.0, 420.0, 340.0));
    fill(&mut image, photo, [120, 160, 90]);
    paint(&mut image, photo, (760 - 90 * step, 60), 70 + step as u32);
    image
}

/// Another file is opened above the terminal, that goes on meanwhile.
fn another_file(step: i32) -> Bgra {
    let page = if step < 3 { upper(20 * step) } else { text(&[(Rect::new(80.0, 40.0, 1100.0, 320.0), (80, 40), 30)]) };
    with_terminal(page, since(2, step, 25))
}

/// A window comes out between a wide photo and the bar below the page, over the borders of both, that are the same all along.
fn over_two_borders(step: i32) -> Bgra {
    let up = since(2, step, 15);
    let mut image = text(&[(Rect::new(80.0, 40.0, 1100.0, f64::from(60 - up)), (80, 40 - up), 3)]);
    fill(&mut image, Rect::new(80.0, f64::from(110 - up), 1100.0, 140.0), [160, 50, 150]);
    image = with_terminal(image, 0);
    if step == 1 {
        window(&mut image, (600.0, 230.0), 156.0, 1);
    }
    image
}

/// One comes out over the place, and is dragged until it is beside it.
fn dragged_aside(step: i32) -> Bgra {
    let (mut image, far) = (gap(since(30, step, 15)), f64::from((step - 1).clamp(0, 28)));
    if step > 0 {
        window(&mut image, (480.0 - 12.0 * far, 250.0 + 6.0 * far), 200.0, 1);
    }
    image
}

fn is_as_expected(name: &str, at: (f64, f64), page: fn(i32) -> Bgra, all: &[Until], lag: Option<usize>) -> Result<(), String> {
    let desk = lag.map_or_else(|| Some(Desk::bare(page(0))), |lag| Desk::painted(page(0), lag));
    let Some(mut desk) = desk else { return Ok(()) };
    let id = desk.draw("a", Shape::Box(Rect::new(at.0, at.1, 90.0, 50.0)), "");
    desk.run(2_500.0);
    let mut step = 0;
    for (until, expected) in all {
        while step < *until {
            step += 1;
            desk.show(page(step));
            desk.run(50.0);
        }
        desk.run(600.0);
        let is_at = desk.at(id);
        if is_at != *expected {
            return Err(format!("{name}, painted {lag:?}, step {step}: {is_at:?} and not {expected:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_mark_that_goes_with_its_page_does_not_go_with_anything_else() {
    type Case = (&'static str, (f64, f64), fn(i32) -> Bgra, &'static [Until]);
    let cases: [Case; 20] = [
        ("a note above it, and a terminal", (500.0, 195.0), below_a_note, &[(1, Some((0, -30))), (2, Some((0, -60)))]),
        ("behind a terminal that does not stop", (500.0, 195.0), behind_a_terminal, &[(9, None), (16, Some((0, 20)))]),
        ("a terminal below it, and another file", (500.0, 195.0), another_file, &[(2, Some((0, -40))), (3, None), (8, None)]),
        ("two photos beside it", (590.0, 340.0), between_two, &[(4, Some((0, -60))), (8, Some((0, -60))), (10, Some((0, -90)))]),
        ("a photo beside what goes out of view", (300.0, 190.0), beside_a_photo, &[(1, Some((0, -45))), (3, Some((0, -135)))]),
        ("a small card", (1000.0, 380.0), small_card, &[(1, Some((0, -20))), (4, Some((0, -80)))]),
        ("the page at a slant", (500.0, 340.0), slanted, &[(2, Some((0, -22))), (3, Some((-7, -33))), (9, Some((-49, -99)))]),
        ("something that opens before it goes", (500.0, 230.0), |step| opens(step, 0), &[(3, Some((0, 0))), (5, Some((0, -30)))]),
        ("something that opens as near as the rest", (500.0, 290.0), |step| opens(step, 0), &[(3, Some((0, 0))), (5, Some((0, -30)))]),
        ("a terminal below it", (500.0, 195.0), terminal, &[(5, Some((0, -40))), (7, Some((0, -70)))]),
        ("a terminal, with the page out of view", (500.0, 195.0), out_of_view, &[(9, None), (15, Some((0, -20)))]),
        ("a part of the page to a side", (500.0, 360.0), strip_of_page, &[(6, Some((0, -40))), (8, Some((0, -70)))]),
        ("what opens below it", (500.0, 230.0), |step| opens(step, 2), &[(5, Some((0, -40))), (7, Some((0, -70)))]),
        ("what opens above it", (500.0, 360.0), |step| opens(step, 2), &[(5, Some((0, 50))), (7, Some((0, 20)))]),
        ("the page to a side", (905.0, 335.0), wider, &[(6, Some((-48, -40))), (8, Some((-48, -70)))]),
        ("a margin below a header", (1000.0, 115.0), under_a_header, &[(4, Some((0, 80)))]),
        ("a margin beside some names", (900.0, 300.0), beside_names, &[(7, Some((0, -280)))]),
        ("another page", (700.0, 330.0), another_page, &[(1, None), (4, None)]),
        ("another page, and the one beside it goes far", (250.0, 360.0), another_beside, &[(1, None), (3, None)]),
        ("a dialog that is dragged", (500.0, 340.0), dragged, &[(7, None), (14, Some((0, 0))), (16, Some((0, -30)))]),
    ];
    let all = cases.iter().flat_map(|case| [None, Some(1)].map(|lag| (case, lag)));
    each(all, |((name, at, page, until), lag)| is_as_expected(name, *at, *page, until, lag));
}

#[test]
fn what_covers_a_place_hides_its_mark_only_while_it_is_there() {
    type Case = (&'static str, (f64, f64), fn(i32) -> Bgra, &'static [Until]);
    let cases: [Case; 15] = [
        ("a window over two borders", (660.0, 290.0), over_two_borders, &[(1, None), (2, Some((0, 0))), (4, Some((0, -30)))]),
        ("a window that is dragged aside", (500.0, 340.0), dragged_aside, &[(12, None), (29, Some((0, 0))), (32, Some((0, -30)))]),
        ("a dialog over some lines too", (500.0, 340.0), |step| over_some_lines(step, 0), &[(2, None), (3, Some((0, 0))), (5, Some((0, -30)))]),
        ("the same, once the page has gone", (500.0, 340.0), |step| over_some_lines(step, 2), &[(4, None), (5, Some((0, -40))), (7, Some((0, -70)))]),
        ("a menu that fades, once the page has gone below it", (500.0, 340.0), faded_below, &[(3, None), (6, Some((0, -30))), (8, Some((0, -60)))]),
        ("a dialog that is dragged down", (500.0, 340.0), |step| dropped(step, 0), &[(11, None), (20, Some((0, 0))), (22, Some((0, -30)))]),
        ("the same later, once the page has gone", (500.0, 340.0), |step| dropped(step, 2), &[(11, None), (22, Some((0, -40))), (24, Some((0, -70)))]),
        ("a dialog, and the page goes below it", (530.0, 330.0), below_a_dialog, &[(3, None), (6, None), (7, Some((0, -85))), (9, Some((0, -115)))]),
        ("a menu that opens downwards", (500.0, 340.0), that_opens, &[(4, None), (5, Some((0, 0))), (7, Some((0, -30)))]),
        ("a menu that hangs from a bar", (500.0, 100.0), that_hangs, &[(1, None), (2, Some((0, 0))), (4, Some((0, -30)))]),
        ("words that fade", (500.0, 340.0), |step| faded(step, true), &[(3, None), (7, Some((0, 0))), (9, Some((0, -30)))]),
        ("a dialog that fades", (500.0, 360.0), |step| faded(step, false), &[(3, None), (7, Some((0, 0))), (9, Some((0, -30)))]),
        ("the dialog where it is", (500.0, 360.0), that_closes, &[(1, None), (3, None)]),
        ("only a ring in its box", (500.0, 340.0), ring, &[(1, Some((0, 0))), (3, Some((0, -30)))]),
        ("a note that is always there", (530.0, 340.0), under_a_note, &[(1, Some((0, -20))), (5, None), (12, Some((0, -240)))]),
    ];
    let all = cases.iter().flat_map(|case| [None, Some(1)].map(|lag| (case, lag)));
    each(all, |((name, at, page, until), lag)| is_as_expected(name, *at, *page, until, lag));
}

/// Two panes, each one with its page. There is a gap in the left one.
fn panes(left: (i32, u32), right: i32) -> Bgra {
    let mut image = blank(1280, 720);
    paint(&mut image, Rect::new(20.0, 20.0, 600.0, 680.0), (0, 20 - left.0), left.1);
    fill(&mut image, Rect::new(20.0, f64::from(300 - left.0.min(280)), 600.0, 160.0), [250; 3]);
    fill(&mut image, Rect::new(630.0, 0.0, 10.0, 720.0), [90, 90, 95]);
    paint(&mut image, Rect::new(650.0, 20.0, 610.0, 680.0), (630, 20 - right), 5);
    image
}

fn another_beside(step: i32) -> Bgra {
    panes(if step == 0 { (0, 3) } else { (400, 77) }, 150 * step)
}

/// There is another page in the pane of the first one, and nobody knows where its own is. The page of the second one goes, and says nothing.
#[test]
fn a_mark_does_not_go_with_the_one_of_another_pane() {
    each([None, Some(1)], |lag| {
        let desk = lag.map_or_else(|| Some(Desk::bare(panes((0, 3), 0))), |lag| Desk::painted(panes((0, 3), 0), lag));
        let Some(mut desk) = desk else { return Ok(()) };
        let on_gap = desk.draw("gap", Shape::Box(Rect::new(250.0, 360.0, 90.0, 50.0)), "");
        let on_words = desk.draw("words", Shape::Box(Rect::new(800.0, 300.0, 90.0, 50.0)), "");
        desk.run(2_500.0);
        [15, 30].into_iter().for_each(|up| desk.show(panes((up, 3), 0)));
        desk.run(800.0);
        is(format!("painted {lag:?}, its page goes"), desk.at(on_gap), (0, -30))?;
        desk.show(panes((400, 77), 0));
        desk.run(1_500.0);
        [15, 30, 45].into_iter().for_each(|up| desk.show(panes((400, 77), up)));
        desk.run(1_500.0);
        is(format!("painted {lag:?}, the other page goes"), desk.at(on_words), (0, -45))?;
        desk.at(on_gap).map_or(Ok(()), |at| Err(format!("painted {lag:?}: with the other page, at {at:?}")))
    });
}

/// The same two panes, with a box in the gap that has nothing written.
fn with_a_box(one: i32, other: i32) -> Bgra {
    let (mut image, area) = (panes((one, 3), other), Rect::new(200.0, f64::from(320 - one), 200.0, 120.0));
    fill(&mut image, area, [150; 3]);
    fill(&mut image, area.inset(1.0), [250; 3]);
    image
}

/// Both pages go at once, each one as far as it likes: one is read while the other one is a log or a chat, that does not stop.
#[test]
fn each_mark_goes_with_its_own_page_when_two_of_them_go_at_once() {
    // Where the marks are: on a gap of the first one, and on the words of the other one.
    type Panes = (&'static str, fn(i32, i32) -> Bgra, [(f64, f64); 2]);
    let all: [Panes; 3] = [
        ("an empty box in one of them", with_a_box, [(250.0, 355.0), (800.0, 300.0)]),
        ("one beside the other", |one, other| panes((one, 3), other), [(250.0, 360.0), (800.0, 300.0)]),
        ("one above the other", |one, other| with_terminal(upper(one), other), [(500.0, 195.0), (800.0, 520.0)]),
    ];
    let ways: [(&str, fn(i32) -> (i32, i32)); 5] = [
        ("the other one goes further", |k| (15 * k, 20 * k)),
        ("the other one goes less far", |k| (24 * k, 15 * k)),
        ("the other one goes the other way", |k| (15 * k, -20 * k)),
        ("both by whole lines", |k| (24 * k, -24 * k)),
        ("the other one was already going", |k| (30 * (k - 3).max(0), 20 * k)),
    ];
    let cases = all.iter().flat_map(|panes| ways.iter().flat_map(move |way| [None, Some(1)].map(|lag| (panes, way, lag))));
    each(cases, |((panes, show, places), (way, far), lag)| {
        let desk = lag.map_or_else(|| Some(Desk::bare(show(0, 0))), |lag| Desk::painted(show(0, 0), lag));
        let Some(mut desk) = desk else { return Ok(()) };
        let [on_gap, on_words] = [0, 1].map(|i| {
            let (x, y) = places[i];
            desk.draw(["gap", "words"][i], Shape::Box(Rect::new(x, y, 90.0, 50.0)), "")
        });
        desk.run(2_500.0);
        for (when, steps) in [("there", [1, 2, 3, 4, 5, 6]), ("back", [5, 4, 3, 2, 1, 0])] {
            steps.into_iter().map(far).for_each(|(one, other)| desk.show(show(one, other)));
            desk.run(800.0);
            let ((one, other), name) = (far(steps[5]), format!("{panes}, {way}, painted {lag:?}, {when}"));
            is(format!("{name}, on its gap"), desk.at(on_gap), (0, -one))?;
            is(format!("{name}, on the words of the other one"), desk.at(on_words), (0, -other))?;
        }
        Ok(())
    });
}
