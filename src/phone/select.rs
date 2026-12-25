//! All that is written in a field, selected. For that there is `cmd+a`, but a field of a web page loses most of the keys that are pressed with
//! `cmd`: there, it is three taps in a row.

use super::desktop::is_same;
use super::link::{Element, Link, Order, State, Trouble};
use crate::core::clock::{now_ms, sleep_ms};

/// When the finger goes down and up in each of them.
const TAPS: [[f64; 2]; 3] = [[0.0, 40.0], [90.0, 130.0], [180.0, 220.0]];
/// How long the field has to have been in the same place: the page goes up with it when the keyboard comes, in about half of this.
const STILL_MS: f64 = 250.0;
const PATIENCE_MS: f64 = 1_500.0;
const LOOK_EVERY_MS: f64 = 50.0;

/// The taps that do it in this field, which has the keyboard. None: it hears the keys, or they would not do it.
pub fn taps(field: &Element, link: &Link) -> Result<Option<Order>, Trouble> {
    let from = now_ms();
    let (mut place, mut since) = (field.frame, from);
    while now_ms() < from + PATIENCE_MS {
        let state = link.state()?;
        let Some(now) = state.focus.as_ref().filter(|now| is_same(field, now) && is_of_a_page(now, &state)) else { return Ok(None) };
        if now.frame != place {
            (place, since) = (now.frame, now_ms());
        } else if now_ms() >= since + STILL_MS {
            let middle = place.middle();
            // What is out of the screen, or under something, is not touched.
            let is_there = link.at(middle).is_ok_and(|there| there.iter().any(|e| is_same(e, now)));
            let fingers = TAPS.map(|[down, up]| vec![(middle, down), (middle, up)]).to_vec();
            return Ok(is_there.then(|| Order::Touch { fingers, on: Some(now.clone()) }));
        }
        sleep_ms(LOOK_EVERY_MS);
    }
    Ok(None)
}

/// Another process than the app draws it. In one that takes several lines the taps only select one of its paragraphs.
fn is_of_a_page(field: &Element, state: &State) -> bool {
    field.process() != state.app.pid.to_string() && !field.takes_lines && !field.is_secure
}

#[cfg(test)]
mod tests {
    use super::super::bench::{Bench, TITLE, bench_with, center};
    use super::super::fake::{Item, SAFARI};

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
        for (what, field, does, left) in [
            ("in a page", in_a_page(field()), "triple Name", "Grace"),
            ("in an app", field(), "key cmd+a", "Grace"),
            ("in a page, and it can have several paragraphs", in_a_page(field().with_lines()), "key cmd+a", "AdaGrace"),
        ] {
            let mut bench = browser(vec![field]);
            bench.does("key cmd+a");
            bench.does("type Grace");
            assert_eq!(bench.done(), [does, "type Grace"], "{what}");
            assert_eq!(bench.fake.phone().item("Name").value, left, "{what}");
        }
    }

    #[test]
    fn the_finger_waits_for_the_page_to_go_up_with_the_keyboard() {
        let low = [16.0, 420.0, 370.0, 44.0];
        let mut bench = browser(vec![in_a_page(Item::field("Name", low))]);
        bench.fake.phone().later(150.0, |phone| phone.item_mut("Name").frame = TITLE);
        bench.does("key cmd+a");
        let places: Vec<_> = bench.fingers().iter().map(|finger| (finger[0][0], finger[0][1])).collect();
        assert_eq!(places, [(center(TITLE).x, center(TITLE).y); 3]);
    }

    #[test]
    fn what_is_over_the_field_is_not_touched() {
        let mut bench = browser(vec![in_a_page(field()), Item::button("Delete all", TITLE)]);
        bench.does("key cmd+a");
        assert_eq!(bench.done(), ["key cmd+a"]);
    }
}
