//! All that is written in a field, selected. For that there is `cmd+a`, but a field of a web page loses most of the keys that are pressed with
//! `cmd`, and with a keyboard of only digits it does nothing: there, it is three taps in a row. Where neither of them does it, the hand says so
//! and nothing else is done.

use super::desktop::is_same;
use super::link::{Element, Link, Order, Trouble};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::geometry::Point;

/// When the finger goes down and up in each of them.
const TAPS: [[f64; 2]; 3] = [[0.0, 40.0], [90.0, 130.0], [180.0, 220.0]];
/// How far from the edges of the field, where what is written in it begins. After its last letter, they only select the last word.
const EDGE: f64 = 12.0;
/// How long the field has to have been in the same place. When the keyboard comes, iOS says at once where the field is going to be, and the page
/// takes some 400 to go up there.
const STILL_MS: f64 = 500.0;
const PATIENCE_MS: f64 = 1_500.0;
/// How long the keyboard of a field that has just been touched can take to come out.
const COMES_MS: f64 = 400.0;
const LOOK_EVERY_MS: f64 = 50.0;
/// Each key of a keyboard of only digits is a third of the screen wide, or more. That of letters also has some, much narrower.
const WIDE_KEY: f64 = 100.0;

/// The taps that do it in this field, which has the keyboard. None: the key does it, or they would not.
pub fn taps(field: &Element, link: &Link) -> Result<Option<Order>, Trouble> {
    if !needs_them(field, link)? {
        return Ok(None);
    }
    let Some(field) = once_still(field, link)? else { return Ok(None) };
    let (place, middle) = (field.frame, field.frame.middle());
    // A field of one line has it halfway down.
    let begins = Point::new((place.x + EDGE).min(middle.x), if field.takes_lines { (place.y + EDGE).min(middle.y) } else { middle.y });
    // What is out of the screen, or under something, is not touched.
    let is_there = link.at(begins).is_ok_and(|there| there.iter().any(|e| is_same(e, &field)));
    let fingers = TAPS.map(|[down, up]| vec![(begins, down), (begins, up)]).to_vec();
    Ok(is_there.then_some(Order::Touch { fingers, on: Some(field) }))
}

/// Whether the key would do nothing there, and the taps would do it all: they only select the paragraph that they touch.
fn needs_them(field: &Element, link: &Link) -> Result<bool, Trouble> {
    let state = link.state()?;
    let Some(now) = state.focus.as_ref().filter(|now| is_same(field, now) && !now.is_secure) else { return Ok(false) };
    // Another process than the app draws it.
    let is_of_a_page = now.process() != state.app.pid.to_string();
    let is_a_paragraph = || !now.takes_lines || link.value(&now.id).is_ok_and(|text| !text.contains('\n'));
    Ok((is_of_a_page || only_has_digits(link, state.look.size)) && is_a_paragraph())
}

/// The keyboard on the screen, by the key in the middle of it.
fn only_has_digits(link: &Link, (wide, high): (f64, f64)) -> bool {
    let from = now_ms();
    loop {
        // Until there has been a picture with it, that is where it always comes.
        let middle = link.keyboard().map_or(Point::new(wide * 0.5, high * 0.825), |keys| keys.middle());
        if let Some(key) = link.at(middle).unwrap_or_default().iter().find(|e| e.role == "Key") {
            return key.frame.w > WIDE_KEY && key.label.chars().all(char::is_numeric);
        }
        if now_ms() >= from + COMES_MS {
            return false;
        }
        sleep_ms(LOOK_EVERY_MS);
    }
}

/// The field, when it has been in the same place for a while. None: something else has the keyboard, or it does not stop.
fn once_still(field: &Element, link: &Link) -> Result<Option<Element>, Trouble> {
    let from = now_ms();
    let (mut place, mut since) = (field.frame, from);
    while now_ms() < from + PATIENCE_MS {
        let Some(now) = link.state()?.focus.clone().filter(|now| is_same(field, now)) else { return Ok(None) };
        if now.frame != place {
            (place, since) = (now.frame, now_ms());
        } else if now_ms() >= since + STILL_MS {
            return Ok(Some(now));
        }
        sleep_ms(LOOK_EVERY_MS);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::super::bench::{Bench, TITLE, bench_with, center};
    use super::super::fake::{Item, SAFARI};
    use super::*;
    use crate::core::rejection::Rejection;

    fn field() -> Item {
        Item::field("Name", TITLE).with("Ada")
    }

    /// As in a page, which another process draws.
    fn in_a_page(item: Item) -> Item {
        Item { id: "5000.1.1".into(), ..item }
    }

    /// Safari, with the keyboard in the field.
    fn browser(items: Vec<Item>) -> Bench {
        bench_with(|phone| {
            phone.open(SAFARI);
            phone.show(items);
            phone.keyboard_to("Name");
        })
    }

    #[test]
    fn what_is_written_next_goes_in_the_place_of_what_there_was() {
        for (what, field, only_digits, does) in [
            ("in an app", field(), false, "key cmd+a"),
            ("in an app, with a keyboard of only digits", field(), true, "triple Name"),
            ("in a page", in_a_page(field()), false, "triple Name"),
            ("in a page, a text of one paragraph", in_a_page(field().with_lines()), false, "triple Name"),
        ] {
            let mut bench = browser(vec![field]);
            bench.fake.phone().only_digits = only_digits;
            bench.does("key cmd+a");
            bench.does("type 7");
            assert_eq!(bench.done(), [does, "type 7"], "{what}");
            assert_eq!(bench.fake.phone().item("Name").value, "7", "{what}");
        }
    }

    #[test]
    fn if_it_cannot_be_nothing_is_written_behind_what_there_was() {
        // Three taps would only take one of the two.
        let mut bench = browser(vec![in_a_page(field().with_lines().with("Ada\nLovelace"))]);
        bench.does("key cmd+a");
        assert!(bench.done().is_empty());
        assert_eq!(bench.run("type 7").reason(), Some(Rejection::Unavailable));
        assert!(bench.done().is_empty());
        assert_eq!(bench.fake.phone().item("Name").value, "Ada\nLovelace");
    }

    #[test]
    fn the_finger_waits_for_the_page_to_go_up_with_the_keyboard() {
        let low = [16.0, 420.0, 370.0, 44.0];
        let mut bench = browser(vec![in_a_page(Item::field("Name", low))]);
        bench.fake.phone().later(150.0, |phone| phone.item_mut("Name").frame = TITLE);
        let from = now_ms();
        bench.does("key cmd+a");
        let places: Vec<_> = bench.fingers().iter().map(|finger| (finger[0][0], finger[0][1])).collect();
        assert_eq!(places, [(TITLE[0] + EDGE, center(TITLE).y); 3]);
        // It is told where it is before it is seen there.
        assert!(now_ms() >= from + 150.0 + 400.0);
    }

    #[test]
    fn a_keyboard_that_is_still_coming_is_waited_for() {
        let mut bench = browser(vec![field()]);
        {
            let mut phone = bench.fake.phone();
            (phone.only_digits, phone.keyboard) = (true, None);
            phone.later(200.0, |phone| phone.keyboard = Some([0.0, 568.0, 402.0, 306.0]));
        }
        bench.does("key cmd+a");
        assert_eq!(bench.done(), ["triple Name"]);
    }

    #[test]
    fn what_is_over_the_field_is_not_touched() {
        let mut bench = browser(vec![in_a_page(field()), Item::button("Delete all", TITLE)]);
        bench.does("key cmd+a");
        assert!(bench.done().is_empty());
        assert_eq!(bench.fake.phone().item("Name").value, "Ada");
    }
}
