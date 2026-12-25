//! Looks for a control by its name in the tree of accessibility of a Mac. Windows is asked for a name and looks by itself; here the
//! app has to go through the elements one by one. The calls to the system are in `mac::desktop`; what to look at, and what each
//! thing is called, is here, where it can be tested on any system.

use super::clock::now_ms;
use super::desktop::{Control, plain_name};
use super::geometry::{Point, Rect};
use super::safety::{ElementRef, MENU_LAYER, WindowStamp};

/// What is there to be clicked, as a Mac calls it: a tab is a radio button, and what a list has in it, a row. In the lists of a
/// page, a text: `named` gives no other one.
pub const CLICKABLE: [&str; 9] =
    ["AXButton", "AXMenuItem", "AXLink", "AXCheckBox", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXRow", "AXStaticText"];
/// How far up the menu can be from what is at a point of it.
const MENU_DEPTH: usize = 6;
/// Where a menu is looked for in its window, in parts of its size: the one that hangs from it can cover most of it.
const MENU_POINTS: [(f64, f64); 5] = [(0.5, 0.5), (0.1, 0.5), (0.9, 0.5), (0.1, 0.1), (0.1, 0.9)];

/// What accessibility says of an element, asked for all at once.
pub struct Node<E> {
    pub role: String,
    /// Its title and its description: what it is called can be in any of them.
    pub names: [String; 2],
    pub is_enabled: bool,
    /// None if it does not say it.
    pub place: Option<Rect>,
    pub children: Vec<E>,
}

/// Why an element could not be read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unread {
    /// It is not there any more.
    Gone,
    /// Its app does not answer.
    Silent,
}

/// The elements of the apps, as the system gives them.
pub trait Tree {
    type Element;
    fn read(&self, element: &Self::Element) -> Result<Node<Self::Element>, Unread>;
    /// What a text says. It is asked for apart, because a whole document is a text too.
    fn text(&self, element: &Self::Element) -> Result<String, Unread>;
    fn parent(&self, element: &Self::Element) -> Option<Self::Element>;
    /// What is on the screen at that point.
    fn at(&self, at: Point) -> Result<Option<Self::Element>, Unread>;
    fn window(&self, window: &WindowStamp) -> Option<Self::Element>;
    fn refer(&self, element: &Self::Element, role: &str) -> ElementRef;
}

/// What has this name in the window in front or, if its app has menus open, in them: a click anywhere else would only close them.
/// Each one comes after those that contain it. If not all of it could be looked at in that time, nothing: what is left can have
/// that name too.
pub fn named<T: Tree>(tree: &T, front: &WindowStamp, windows: &[WindowStamp], name: &str, within_ms: f64) -> Vec<Control> {
    let look = Look { tree, wanted: plain_name(name), until: now_ms() + within_ms };
    if look.wanted.is_empty() {
        return Vec::new();
    }
    loop {
        match look.at_all(front, windows) {
            // Something else can have taken its place. To look again, there has to be time left.
            Err(Unread::Gone) => {}
            found => return found.unwrap_or_default(),
        }
    }
}

/// Which of the windows of the app in front, from front to back, has the keyboard, which is the one in this place. The bubble in
/// which a browser says where a link goes is a window too, over the one of the page.
pub fn with_keyboard(its: &[WindowStamp], place: Option<Rect>) -> Option<WindowStamp> {
    let is_there = |w: &&WindowStamp| place.is_some_and(|place| is_same_place(&place, &w.bounds));
    its.iter().find(is_there).or(its.first()).cloned()
}

/// But for what is lost in rounding.
pub fn is_same_place(a: &Rect, b: &Rect) -> bool {
    [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|d| d.abs() <= 1.0)
}

struct Look<'a, T> {
    tree: &'a T,
    wanted: String,
    until: f64,
}

/// Something that can be clicked and has that name or, for now, none.
struct Seen {
    control: Control,
    /// The one without a name that it is in.
    part_of: Option<usize>,
}

/// An element that has not been looked at yet.
struct Next<E> {
    element: E,
    /// What can be seen of what it is in.
    sight: Rect,
    is_in_page: bool,
    is_in_list: bool,
    part_of: Option<usize>,
}

impl<T: Tree> Look<'_, T> {
    fn has_time(&self) -> Result<(), Unread> {
        if now_ms() < self.until { Ok(()) } else { Err(Unread::Silent) }
    }

    fn at_all(&self, front: &WindowStamp, windows: &[WindowStamp]) -> Result<Vec<Control>, Unread> {
        let mut places = self.open_menus(front, windows)?;
        if places.is_empty() {
            places.extend(self.tree.window(front).map(|window| (vec![window], front.bounds)));
        }
        let mut found = Vec::new();
        for (elements, sight) in places {
            found.extend(self.within(elements, sight)?);
        }
        Ok(found)
    }

    /// What there is in each open menu of that app, and its place. Accessibility also has all that is in the closed ones, and
    /// does not say which are open. The windows do, and what is at a point of one of them leads to its menu.
    fn open_menus(&self, front: &WindowStamp, windows: &[WindowStamp]) -> Result<Vec<(Vec<T::Element>, Rect)>, Unread> {
        let its: Vec<Rect> = windows.iter().filter(|w| w.pid == front.pid && w.layer == MENU_LAYER).map(|w| w.bounds).collect();
        let mut menus = Vec::new();
        for (index, place) in its.iter().enumerate() {
            let points = MENU_POINTS.map(|(x, y)| Point::new(place.x + place.w * x, place.y + place.h * y));
            for at in points.into_iter().filter(|at| !its[..index].iter().any(|over| over.contains(*at))) {
                if let Some(entries) = self.menu_at(at)? {
                    menus.push((entries, *place));
                    break;
                }
            }
        }
        Ok(menus)
    }

    fn menu_at(&self, at: Point) -> Result<Option<Vec<T::Element>>, Unread> {
        self.has_time()?;
        let mut element = self.tree.at(at)?;
        for _ in 0..MENU_DEPTH {
            let Some(this) = element else { break };
            self.has_time()?;
            let node = self.tree.read(&this)?;
            if node.role == "AXMenu" {
                return Ok(Some(node.children));
            }
            element = self.tree.parent(&this);
        }
        Ok(None)
    }

    /// What has that name in these elements, of which only this part can be seen.
    fn within(&self, elements: Vec<T::Element>, sight: Rect) -> Result<Vec<Control>, Unread> {
        let mut seen: Vec<Seen> = Vec::new();
        let first = elements.into_iter().rev();
        let mut left: Vec<Next<T::Element>> =
            first.map(|element| Next { element, sight, is_in_page: false, is_in_list: false, part_of: None }).collect();
        while let Some(Next { element, sight, is_in_page, is_in_list, part_of }) = left.pop() {
            self.has_time()?;
            let node = self.tree.read(&element)?;
            let place = node.place.filter(|place| !place.is_empty());
            let is_closed_menu = node.role == "AXMenu" && !is_in_page;
            if is_closed_menu || place.is_some_and(|place| place.intersection(&sight).is_none()) {
                continue;
            }
            let is_text = node.role == "AXStaticText";
            let mut names: Vec<String> = node.names.into_iter().collect();
            names.retain(|name| !plain_name(name).is_empty());
            if is_text && names.is_empty() && (is_in_list || part_of.is_some()) {
                names.push(self.tree.text(&element)?);
            }
            // What it is in and has no name is called by this. What is written further inside is this same thing.
            let mut inside = part_of;
            if let Some(name) = names.first() {
                add(&mut seen, part_of, name);
                inside = None;
            }
            let is_clickable = CLICKABLE.contains(&node.role.as_str()) && (is_in_list || !is_text);
            if let Some(bounds) = place.filter(|_| is_clickable) {
                let is_nameless = names.is_empty();
                let name = names.into_iter().find(|name| plain_name(name) == self.wanted);
                if is_nameless {
                    inside = Some(seen.len());
                }
                if is_nameless || name.is_some() {
                    let (name, element) = (name.unwrap_or_default(), self.tree.refer(&element, &node.role));
                    seen.push(Seen { control: Control { name, bounds, is_enabled: node.is_enabled, element }, part_of });
                }
            }
            let sight = place.filter(|_| node.role == "AXScrollArea").and_then(|place| place.intersection(&sight)).unwrap_or(sight);
            let (is_in_page, is_in_list) = (is_in_page || node.role == "AXWebArea", node.role == "AXList");
            let next = |element| Next { element, sight, is_in_page, is_in_list, part_of: inside };
            left.extend(node.children.into_iter().rev().map(next));
        }
        Ok(seen.into_iter().map(|s| s.control).filter(|c| plain_name(&c.name) == self.wanted).collect())
    }
}

/// Something is written in one of these, and in those that it is in.
fn add(seen: &mut [Seen], mut part_of: Option<usize>, says: &str) {
    while let Some(index) = part_of {
        let name = &mut seen[index].control.name;
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(says.trim());
        part_of = seen[index].part_of;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::core::clock::{now_ms, sleep_ms};
    use crate::core::safety::MENU_LAYER;

    /// An element of a made-up app, with what is in it.
    #[derive(Clone, Default)]
    struct Item {
        role: &'static str,
        title: &'static str,
        description: &'static str,
        text: &'static str,
        is_off: bool,
        place: Option<Rect>,
        inside: Vec<Item>,
    }

    fn item(role: &'static str, title: &'static str, place: Rect, inside: Vec<Item>) -> Item {
        Item { role, title, place: Some(place), inside, ..Item::default() }
    }

    fn text(text: &'static str, place: Rect) -> Item {
        Item { text, ..item("AXStaticText", "", place, vec![]) }
    }

    /// A menu, open or closed: the system always gives its entries.
    fn menu(at: Point, entries: Vec<Item>) -> Item {
        let place = |i: usize| Rect::new(at.x, at.y + 20.0 * i as f64, 100.0, 20.0);
        let all = Rect::new(at.x, at.y, 100.0, 20.0 * entries.len() as f64);
        let entries = entries.into_iter().enumerate().map(|(i, e)| Item { place: Some(place(i)), ..e });
        item("AXMenu", "", all, entries.collect())
    }

    fn entry(title: &'static str) -> Item {
        item("AXMenuItem", title, Rect::new(0.0, 0.0, 0.0, 0.0), vec![])
    }

    fn row(y: f64) -> Rect {
        Rect::new(10.0, y, 100.0, 20.0)
    }

    /// The window in front of an app (pid 7), of 400×300, and what is over it.
    struct Screen {
        items: Vec<Item>,
        parents: Vec<Option<usize>>,
        /// From front to back, with the element that each one shows.
        windows: Vec<(WindowStamp, usize)>,
        /// Those that have been read, and the texts, in order.
        read: RefCell<Vec<usize>>,
        texts: Cell<usize>,
        /// What the app takes to answer, and how many times it has been asked.
        takes_ms: f64,
        asked: Cell<usize>,
        /// How many more times something goes away while it is being looked at.
        changes: Cell<usize>,
        is_hung: bool,
    }

    impl Screen {
        fn new(inside: Vec<Item>) -> Screen {
            let mut screen = Screen {
                items: vec![],
                parents: vec![],
                windows: vec![],
                read: RefCell::default(),
                texts: Cell::new(0),
                takes_ms: 0.0,
                asked: Cell::new(0),
                changes: Cell::new(0),
                is_hung: false,
            };
            screen.shows(7, 0, item("AXWindow", "Notes", Rect::new(0.0, 0.0, 400.0, 300.0), inside), None);
            screen
        }

        fn add(&mut self, item: Item, parent: Option<usize>) -> usize {
            let index = self.items.len();
            let inside = item.inside.clone();
            self.items.push(item);
            self.parents.push(parent);
            for inner in inside {
                self.add(inner, Some(index));
            }
            index
        }

        /// A window comes to the front with this, which hangs from an element.
        fn shows(&mut self, pid: u32, layer: i32, item: Item, parent: Option<usize>) {
            let (id, bounds) = (self.windows.len() as u64 + 1, item.place.unwrap());
            let index = self.add(item, parent);
            self.windows.insert(0, (WindowStamp { id, pid, bounds, is_own: false, layer }, index));
        }

        /// The menu of the element with this title opens: it is a window of its own.
        fn opens(mut self, title: &str) -> Screen {
            let owner = self.items.iter().position(|i| i.title == title).unwrap();
            let index = (0..self.items.len()).find(|i| self.parents[*i] == Some(owner) && self.items[*i].role == "AXMenu").unwrap();
            let bounds = self.items[index].place.unwrap();
            let stamp = WindowStamp { id: self.windows.len() as u64 + 1, pid: 7, bounds, is_own: false, layer: MENU_LAYER };
            self.windows.insert(0, (stamp, index));
            self
        }

        fn children(&self, of: usize) -> Vec<usize> {
            (0..self.items.len()).filter(|i| self.parents[*i] == Some(of)).collect()
        }

        /// The last element that is at a point. The menu of an entry is in another window.
        fn deepest(&self, within: usize, at: Point) -> usize {
            let is_there = |i: &usize| self.items[*i].role != "AXMenu" && self.items[*i].place.is_some_and(|p| p.contains(at));
            self.children(within).into_iter().rev().find(is_there).map_or(within, |inner| self.deepest(inner, at))
        }

        fn found(&self, name: &str) -> Vec<Control> {
            self.found_in(name, 5_000.0)
        }

        fn found_in(&self, name: &str, within_ms: f64) -> Vec<Control> {
            let windows: Vec<WindowStamp> = self.windows.iter().map(|w| w.0.clone()).collect();
            named(self, windows.last().unwrap(), &windows, name, within_ms)
        }

        /// The kind of each thing with this name, and the height at which it is.
        fn finds(&self, name: &str) -> Vec<(String, f64)> {
            self.found(name).into_iter().map(|c| (c.element.role, c.bounds.y)).collect()
        }

        fn answers(&self) -> Result<(), Unread> {
            self.asked.set(self.asked.get() + 1);
            sleep_ms(self.takes_ms);
            if self.is_hung { Err(Unread::Silent) } else { Ok(()) }
        }
    }

    impl Tree for Screen {
        type Element = usize;

        fn read(&self, element: &usize) -> Result<Node<usize>, Unread> {
            self.answers()?;
            self.read.borrow_mut().push(*element);
            let item = &self.items[*element];
            if item.role == "AXButton" && self.changes.get() > 0 {
                self.changes.set(self.changes.get() - 1);
                return Err(Unread::Gone);
            }
            let names = [item.title.to_string(), item.description.to_string()];
            let children = self.children(*element);
            Ok(Node { role: item.role.to_string(), names, is_enabled: !item.is_off, place: item.place, children })
        }

        fn text(&self, element: &usize) -> Result<String, Unread> {
            self.texts.set(self.texts.get() + 1);
            self.answers().map(|()| self.items[*element].text.to_string())
        }

        fn parent(&self, element: &usize) -> Option<usize> {
            self.parents[*element]
        }

        fn at(&self, at: Point) -> Result<Option<usize>, Unread> {
            self.answers()?;
            Ok(self.windows.iter().find(|(w, _)| w.bounds.contains(at)).map(|(_, shown)| self.deepest(*shown, at)))
        }

        fn window(&self, window: &WindowStamp) -> Option<usize> {
            self.windows.iter().find(|(w, _)| w.id == window.id).map(|(_, shown)| *shown)
        }

        fn refer(&self, element: &usize, role: &str) -> ElementRef {
            ElementRef { pid: 7, role: role.to_string(), key: element.to_string() }
        }
    }

    fn button(title: &'static str, y: f64) -> Item {
        item("AXButton", title, row(y), vec![])
    }

    fn found(role: &str, y: f64) -> (String, f64) {
        (role.to_string(), y)
    }

    /// Each app and each browser writes the name in a different place.
    #[test]
    fn a_control_is_called_by_its_title_its_description_or_what_is_written_in_it() {
        let group = |inside| item("AXGroup", "", row(10.0), inside);
        for (what, control) in [
            ("its title", button("Save", 10.0)),
            ("with dots", button("SAVE…", 10.0)),
            ("its description", Item { description: "Save", ..button("", 10.0) }),
            ("a text in it", item("AXButton", "", row(10.0), vec![group(vec![text("Save", row(10.0))])])),
            ("an image in it", item("AXButton", "", row(10.0), vec![Item { description: "Save", role: "AXImage", ..button("", 10.0) }])),
        ] {
            let screen = Screen::new(vec![control, button("Print", 40.0)]);
            assert_eq!(screen.finds("save"), [found("AXButton", 10.0)], "{what}");
            let [saved] = &screen.found("Save")[..] else { panic!("{what}") };
            assert_eq!((saved.bounds, saved.is_enabled, saved.element.key.as_str()), (row(10.0), true, "1"), "{what}");
            assert_eq!(screen.finds("Sav"), [], "{what}");
        }
    }

    /// The entry of a list that says more than that is another one, and so is one with a button in it.
    #[test]
    fn all_that_is_written_in_it_is_its_name() {
        let cell = |inside| item("AXCell", "", row(10.0), inside);
        let list = |inside| Screen::new(vec![item("AXRow", "", row(10.0), vec![cell(inside)])]);
        let says = |what| text(what, row(10.0));
        assert_eq!(list(vec![says("Report")]).finds("Report"), [found("AXRow", 10.0)]);
        let two = list(vec![says("Report"), says("yesterday")]);
        assert_eq!((two.finds("Report"), two.finds("Report yesterday")), (vec![], vec![found("AXRow", 10.0)]));
        assert_eq!(list(vec![says("Report"), button("Share", 10.0)]).finds("Report"), []);
        // What the button is called is written in it too, and it is said once.
        let share = item("AXButton", "Share", row(10.0), vec![says("Share")]);
        assert_eq!(list(vec![says("Report"), share]).finds("Report Share"), [found("AXRow", 10.0)]);
        // The link and the entry that it is in are called the same: from the outside in.
        let link = item("AXLink", "", row(10.0), vec![says("Report")]);
        assert_eq!(list(vec![link]).finds("Report"), [found("AXRow", 10.0), found("AXLink", 10.0)]);
    }

    /// A text can be a whole book, and asking for it takes its time.
    #[test]
    fn only_what_has_no_other_name_is_asked_for_its_texts() {
        let screen = Screen::new(vec![
            text("A whole book", row(10.0)),
            item("AXButton", "Save", row(40.0), vec![text("Save", row(40.0))]),
            item("AXTextArea", "", row(70.0), vec![text("Save", row(70.0))]),
        ]);
        assert_eq!(screen.finds("Save"), [found("AXButton", 40.0)]);
        assert_eq!(screen.texts.get(), 0);
    }

    #[test]
    fn what_is_switched_off_says_so() {
        let screen = Screen::new(vec![Item { is_off: true, ..button("Save", 10.0) }]);
        assert_eq!(screen.found("Save").iter().map(|c| c.is_enabled).collect::<Vec<_>>(), [false]);
    }

    #[test]
    fn a_text_with_that_name_is_nothing_to_click() {
        // Some say it in their title.
        let titled = item("AXStaticText", "Save", row(70.0), vec![]);
        let image = Item { description: "Save", ..item("AXImage", "", row(40.0), vec![]) };
        assert_eq!(Screen::new(vec![text("Save", row(10.0)), image, titled]).finds("Save"), []);
    }

    /// That is what browsers call what can be chosen in a list of a page.
    #[test]
    fn a_text_is_to_be_clicked_if_it_is_what_a_list_offers() {
        let place = Rect::new(10.0, 10.0, 100.0, 40.0);
        let list = item("AXList", "", place, vec![text("January", row(10.0)), text("February", row(30.0))]);
        let screen = Screen::new(vec![text("February", row(100.0)), list]);
        assert_eq!(screen.finds("February"), [found("AXStaticText", 30.0)]);
    }

    /// The menus of a Mac are always in the tree with all that is in them, open or not.
    fn with_menus() -> Screen {
        let recent = Item { inside: vec![menu(Point::new(200.0, 60.0), vec![entry("Report"), entry("Clear")])], ..entry("Recent") };
        let file = menu(Point::new(100.0, 40.0), vec![entry("Save as…"), Item { is_off: true, ..entry("Print") }, recent]);
        let months = menu(Point::new(10.0, 200.0), vec![entry("January"), entry("February")]);
        Screen::new(vec![
            item("AXButton", "File", Rect::new(100.0, 0.0, 50.0, 20.0), vec![file]),
            item("AXPopUpButton", "Month", row(200.0), vec![months]),
            button("Save as…", 250.0),
        ])
    }

    #[test]
    fn a_closed_menu_does_not_count() {
        let screen = with_menus();
        for name in ["Print", "Recent", "Report", "January"] {
            assert_eq!(screen.finds(name), [], "{name}");
        }
        assert_eq!(screen.finds("Save as"), [found("AXButton", 250.0)]);
        assert_eq!(with_menus().opens("Month").finds("February"), [found("AXMenuItem", 220.0)]);
    }

    /// A click anywhere else would only close it. And nothing else has to be looked at, as big as the window is.
    #[test]
    fn with_a_menu_open_only_what_is_in_it_counts() {
        let screen = with_menus().opens("File");
        assert_eq!(screen.finds("Save as"), [found("AXMenuItem", 40.0)]);
        assert_eq!(screen.finds("Month"), []);
        assert!(screen.read.borrow().iter().all(|i| ["AXMenu", "AXMenuItem"].contains(&screen.items[*i].role)));
        assert_eq!(screen.found("Print").iter().map(|c| c.is_enabled).collect::<Vec<_>>(), [false]);
        // The one that hangs from one of its entries is still closed.
        assert_eq!(screen.finds("Report"), []);
        let screen = screen.opens("Recent");
        assert_eq!((screen.finds("Report"), screen.finds("Save as")), (vec![found("AXMenuItem", 60.0)], vec![found("AXMenuItem", 40.0)]));
    }

    /// The second menu covers the middle of the first one.
    #[test]
    fn a_menu_under_another_one_is_looked_at_by_what_is_left_of_it() {
        let second = menu(Point::new(130.0, 40.0), vec![entry("Report"), entry("Clear"), entry("More")]);
        let first = menu(Point::new(100.0, 40.0), vec![entry("Save"), entry("Print"), Item { inside: vec![second], ..entry("Recent") }]);
        let screen = Screen::new(vec![item("AXButton", "File", row(0.0), vec![first])]).opens("File").opens("Recent");
        assert_eq!((screen.finds("Save"), screen.finds("Report")), (vec![found("AXMenuItem", 40.0)], vec![found("AXMenuItem", 40.0)]));
    }

    /// The menu of the page is part of the page. What an app shows in the layer of the menus can be something else, such as the
    /// words that it suggests: then what is in the window goes on being there.
    #[test]
    fn a_menu_is_what_accessibility_calls_so_and_has_a_window() {
        let page = item("AXWebArea", "", row(0.0), vec![menu(Point::new(10.0, 0.0), vec![entry("Dark mode")])]);
        assert_eq!(Screen::new(vec![page]).finds("Dark mode"), [found("AXMenuItem", 0.0)]);
        let mut screen = Screen::new(vec![button("Save", 10.0)]);
        screen.shows(7, MENU_LAYER, item("AXWindow", "", row(100.0), vec![item("AXList", "", row(100.0), vec![])]), None);
        assert_eq!(screen.finds("Save"), [found("AXButton", 10.0)]);
        // The menu of another app is not of this one.
        let mut screen = Screen::new(vec![button("Save", 10.0)]);
        screen.shows(8, MENU_LAYER, menu(Point::new(200.0, 100.0), vec![entry("Save")]), None);
        assert_eq!(screen.finds("Save"), [found("AXButton", 10.0)]);
    }

    /// Most of a long page is out of the window, and so are the entries of a list that have to be scrolled to.
    #[test]
    fn what_is_out_of_sight_is_left_out_with_all_that_is_in_it() {
        let far = |y: f64| item("AXGroup", "", row(y), vec![button("Save", y), button("Print", y)]);
        let screen = Screen::new(vec![button("Save", 10.0), far(400.0), far(-900.0)]);
        assert_eq!(screen.finds("Save"), [found("AXButton", 10.0)]);
        assert_eq!(screen.read.borrow().len(), 4, "the window, the button and the two groups");
        let list = item("AXScrollArea", "", Rect::new(0.0, 0.0, 200.0, 50.0), vec![button("Save", 10.0), button("Save", 100.0)]);
        assert_eq!(Screen::new(vec![list, button("Print", 100.0)]).finds("Save"), [found("AXButton", 10.0)]);
    }

    /// What wraps something that is placed on its own has no size, or does not say it.
    #[test]
    fn what_takes_up_nothing_can_have_something_in_it() {
        let empty = item("AXGroup", "", Rect::new(500.0, 10.0, 0.0, 0.0), vec![button("Save", 10.0)]);
        let unknown = Item { place: None, ..empty.clone() };
        for around in [empty, unknown] {
            assert_eq!(Screen::new(vec![around]).finds("Save"), [found("AXButton", 10.0)]);
        }
        let nowhere = [Item { place: None, ..button("Save", 10.0) }, item("AXButton", "Save", Rect::new(10.0, 10.0, 0.0, 0.0), vec![])];
        assert_eq!(Screen::new(nowhere.to_vec()).finds("Save"), []);
    }

    /// To say that there is only one, all of it has to have been looked at.
    #[test]
    fn half_a_look_gives_nothing() {
        let many: Vec<Item> = (0..14).map(|i| button(if i == 0 { "Save" } else { "Print" }, 20.0 * f64::from(i))).collect();
        let mut screen = Screen::new(many);
        assert_eq!(screen.found_in("Save", 2_000.0).len(), 1);
        screen.takes_ms = 10.0;
        let start = now_ms();
        assert_eq!(screen.found_in("Save", 60.0), []);
        assert!(now_ms() - start < 120.0, "it stops when its time is over");
        // One that does not answer is not asked again.
        for screen in [Screen::new(vec![button("Save as", 10.0)]), with_menus().opens("File")] {
            let hung = Screen { is_hung: true, ..screen };
            assert_eq!((hung.found("Save as"), hung.asked.get()), (vec![], 1));
        }
    }

    /// A page changes while it is looked at: what took the place of what is gone may have that name too.
    #[test]
    fn if_something_goes_away_it_looks_again_from_the_start() {
        let screen = Screen::new(vec![button("Save", 10.0), button("Print", 40.0)]);
        screen.changes.set(3);
        assert_eq!(screen.finds("Save"), [found("AXButton", 10.0)]);
        assert_eq!(screen.changes.get(), 0);
        screen.changes.set(usize::MAX);
        let start = now_ms();
        assert_eq!(screen.found_in("Save", 40.0), []);
        assert!((40.0..120.0).contains(&(now_ms() - start)));
    }

    #[test]
    fn nothing_is_called_nothing() {
        let screen = Screen::new(vec![button("", 10.0), button("…", 40.0)]);
        for name in ["", "…", " "] {
            assert_eq!(screen.finds(name), [], "{name:?}");
        }
    }

    /// From front to back: the bubble of a link, the page and another window of the browser.
    #[test]
    fn the_window_in_front_is_the_one_with_the_keyboard() {
        let at = |id, bounds| WindowStamp { id, pid: 7, bounds, is_own: false, layer: 0 };
        let page = Rect::new(0.0, 25.0, 400.0, 275.0);
        let its = [at(3, Rect::new(0.0, 280.0, 120.0, 20.0)), at(1, page), at(2, Rect::new(50.0, 50.0, 300.0, 200.0))];
        assert_eq!(with_keyboard(&its, Some(page)).map(|w| w.id), Some(1));
        // Not even the place of a window is exact.
        assert_eq!(with_keyboard(&its, Some(Rect::new(0.4, 24.6, 400.0, 275.5))).map(|w| w.id), Some(1));
        // If nobody knows, or it is out of sight, the first one.
        for place in [None, Some(Rect::new(900.0, 0.0, 10.0, 10.0))] {
            assert_eq!(with_keyboard(&its, place).map(|w| w.id), Some(3));
        }
        assert_eq!(with_keyboard(&[], Some(page)), None);
    }
}
