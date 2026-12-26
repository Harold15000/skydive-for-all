//! What is on the phone, for the core: its app in front is a window as big as the screen.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use super::hands::Hands;
use super::link::{App, Element, Front, Link, Order, State, Trouble, mark};
use super::{apps, guard, is_here, links, row};
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::desktop::{AppInfo, AppLaunch, Control, Desktop, plain_name};
use crate::core::geometry::{Point, Rect};
use crate::core::rejection::Rejection;
use crate::core::safety::{ElementRef, Pid, Target, WindowStamp};
use crate::core::screen::FrameSource;

/// The most that a question waits for what was asked of the phone before it. To move an icon takes a finger more than a second.
const PATIENCE_MS: f64 = 4_000.0;
/// How many of the last places, and of the last apps, are remembered. A swipe has two places.
const REMEMBERED: usize = 8;
/// A field that opens another one gives it the keyboard this long after the finger is up, at most.
const KEYBOARD_MS: f64 = 700.0;
const LOOK_EVERY_MS: f64 = 25.0;
/// An app that comes to the front this long after the last order, or less, is there because of it.
const OURS_MS: f64 = 2_000.0;
/// Once an app that opens is in front, a picture of it with something in it is waited for this long.
const SEEN_MS: f64 = 2_600.0;
/// What is drawn again is in the same place, more or less, as the hand understands it.
const SAME_PLACE: f64 = 2.0;
/// A text longer than this is not read again to see that what was written is there.
const MOST_READ: usize = 10_000;
/// How many apps the core tells the model of.
const MOST_APPS: usize = 40;
/// What has the keyboard when nothing has it. A phone knows that, and it is not the same as not being able to tell: so a button that
/// opens a field is seen to have done it.
const NOTHING: &str = "nothing";

pub struct PhoneDesktop {
    link: Arc<Link>,
    hands: Arc<Hands>,
    frames: Arc<dyn FrameSource>,
    seen: Mutex<Seen>,
}

/// What the phone said the last times that it was asked.
#[derive(Default)]
struct Seen {
    /// What there was at each point, from the inside out, or why that is not known.
    places: VecDeque<(Point, Result<Vec<Element>, Rejection>)>,
    /// What has the keyboard, and how the core calls it.
    focus: Option<(String, Element)>,
    /// The apps that have been in front.
    apps: VecDeque<Front>,
    /// The process of the one that is there now, and since when.
    front: Option<(Pid, f64)>,
    /// When the last app that has come because it was asked for was, and when it was seen in front.
    brought: Option<(f64, f64)>,
    /// There was no picture of how the screen was when the core was about to compare it with what the model saw.
    is_uncompared: bool,
}

impl PhoneDesktop {
    pub fn new(link: Arc<Link>, hands: Arc<Hands>, frames: Arc<dyn FrameSource>) -> PhoneDesktop {
        PhoneDesktop { link, hands, frames, seen: Mutex::default() }
    }

    /// What was at this point the last time it was looked at, if anything, and what that was in: the phone checks that it is still there
    /// before it touches it. Where the phone could not say what there is, nothing is touched: it could be the button that pays.
    pub fn seen_at(&self, p: Point) -> Result<Vec<Element>, Rejection> {
        self.seen().places.iter().rev().find(|(at, _)| *at == p).map_or(Err(Rejection::UnknownTarget), |(_, lineage)| lineage.clone())
    }

    /// What had the keyboard the last time it was looked at: the phone checks it before it writes.
    pub fn seen_focus(&self) -> Option<Element> {
        self.seen().focus.as_ref().map(|(_, field)| field.clone())
    }

    /// Whether the phone was locked the last time it was heard of. It does not ask.
    pub fn is_locked(&self) -> bool {
        self.link.is_locked()
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How the phone is once it has done what it was asked for. Not the text that it is still writing, which leaves everything where it
    /// is: this is asked between two pieces of it.
    fn state(&self) -> Option<Arc<State>> {
        self.hands.rest(true, PATIENCE_MS);
        let mut state = self.link.state().ok()?;
        // One that is off limits is still seen behind a notice of the system: the model gets it all in grey, and nothing is touched there.
        if let Some(under) = state.under.clone().filter(|app| guard::is_off_limits(&app.id, &app.name)) {
            Arc::make_mut(&mut state).app = under;
        }
        self.meet(&state.app);
        Some(state)
    }

    /// The core asks for the name of an app by its process, and compares it with those that are off limits: the ones that only this
    /// module knows are told to it now.
    fn meet(&self, app: &Front) {
        let asked = self.hands.last().filter(|last| last.brings(&app.id));
        let mut seen = self.seen();
        let brings = asked.filter(|asked| seen.brought.is_none_or(|(at, _)| at != asked.at));
        if seen.front.is_none_or(|(pid, _)| pid != app.pid) {
            // One that was closed can take seconds, and it is there because of the order all the same.
            seen.front = Some((app.pid, brings.as_ref().and_then(|asked| asked.done).unwrap_or_else(now_ms)));
        }
        if let Some(asked) = brings {
            seen.brought = Some((asked.at, now_ms()));
        }
        if seen.apps.contains(app) {
            return;
        }
        guard::is_off_limits(&app.id, &app.name);
        seen.apps.retain(|known| known.pid != app.pid);
        keep(&mut seen.apps, app.clone());
    }

    /// What has the keyboard, and what the next text is for.
    fn keyboard(&self) -> Option<(Arc<State>, ElementRef)> {
        let state = self.state()?;
        let mut seen = self.seen();
        seen.focus = state.focus.clone().map(|field| (known_as(&field, seen.focus.as_ref()), field));
        // A wheel with the digits out takes them as a field does.
        let role = |field: &Element| if is_a_wheel(field) { "Edit".into() } else { field.role.clone() };
        let called = |(key, field): &(String, Element)| ElementRef { pid: state.app.pid, role: role(field), key: key.clone() };
        let now = seen.focus.as_ref().map_or_else(|| nothing(state.app.pid), called);
        drop(seen);
        Some((state, now))
    }

    /// The last thing that was touched was a field, and a moment ago: the keyboard can still be on its way there.
    fn is_coming_to(&self, field: Option<&Element>) -> bool {
        let is_recent = self.hands.last().is_some_and(|last| last.done.is_none_or(|done| now_ms() < done + KEYBOARD_MS));
        let seen = self.seen();
        let Some((_, Ok(touched))) = seen.places.back() else { return false };
        let is_there = |field: &Element| touched.iter().any(|e| is_same(e, field) || takes_the_place_of(field, e));
        let opens_it = |e: &Element| takes_text(e) || is_a_wheel(e);
        is_recent && touched.iter().any(opens_it) && !field.is_some_and(is_there)
    }

    /// Whoever waits for something since then has waited long enough, or nobody wants it any more. What was touched last can keep the phone
    /// busy for seconds.
    fn is_late(&self, from: f64) -> bool {
        now_ms() >= from + self.hands.patience() || self.hands.has_forgotten_since(from)
    }

    /// Whether what is touched there opens an app that is off limits: its icon, or what a search finds.
    fn opens_off_limits(&self, lineage: &[Element], app: &Front) -> bool {
        let on = mark(lineage).filter(|_| guard::has_icons(&app.id));
        on.is_some_and(|on| guard::is_the_icon_of_one(&on.label, &self.link.apps().unwrap_or_default()))
    }
}

/// The name that the core gave to this field, if it is still that one: what the phone draws again can get another identifier in the
/// middle of a text.
fn known_as(field: &Element, before: Option<&(String, Element)>) -> String {
    match before {
        Some((key, known)) if is_same(known, field) => key.clone(),
        // It is for something else now.
        Some((_, known)) if known.id == field.id => named(field),
        _ => field.id.clone(),
    }
}

/// Its identifier is not enough where it can go to something else.
fn named(element: &Element) -> String {
    format!("{} {}", element.id, element.label)
}

/// As the hand understands it: it is called the same, and has its identifier or, being of the same process, is in its place. A list that
/// moves gives the identifier of the row that goes to the one that comes, and a field without a name of its own can lose it while it is
/// written in.
pub fn is_same(one: &Element, other: &Element) -> bool {
    let (a, b) = (one.frame, other.frame);
    let is_near = [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|d| d.abs() <= SAME_PLACE);
    let is_in_its_place = is_near && one.process() == other.process();
    let has_its_id = one.id == other.id;
    let has_lost_its_name = has_its_id && takes_text(one) && (one.label.is_empty() || other.label.is_empty());
    one.role == other.role && (one.label == other.label || has_lost_its_name) && (has_its_id || is_in_its_place)
}

/// Why nothing is known of what is there.
fn unseen(trouble: &Trouble) -> Rejection {
    match trouble {
        Trouble::Refused { status: 423, .. } => Rejection::SessionLocked,
        _ => Rejection::UnknownTarget,
    }
}

/// Adds it, and forgets the oldest one if there are many.
fn keep<T>(all: &mut VecDeque<T>, one: T) {
    if all.len() == REMEMBERED {
        all.pop_front();
    }
    all.push_back(one);
}

/// A row that goes gives its identifier to the one that comes. A field keeps it, and can lose its name while it is written in: `known_as` tells
/// when it is another one.
fn reference(element: &Element, pid: Pid) -> ElementRef {
    let key = if takes_text(element) { element.id.clone() } else { named(element) };
    ElementRef { pid, role: element.role.clone(), key }
}

fn nothing(pid: Pid) -> ElementRef {
    ElementRef { pid, role: NOTHING.into(), key: NOTHING.into() }
}

/// What each of them is called for whoever looks for this name. A row is called as all that is written in it, one thing after another, and
/// a person calls it as the first one: that is its name too, unless something is called just as they say.
fn called(all: &[Element], name: &str) -> Vec<String> {
    let is_it = |label: &str| plain_name(label) == plain_name(name);
    let is_there = all.iter().any(|e| is_it(&e.label));
    let begins = |label: &str| label.match_indices(", ").any(|(end, _)| is_it(&label[..end]));
    all.iter().map(|e| if !is_there && begins(&e.label) { name.to_string() } else { e.label.clone() }).collect()
}

pub fn takes_text(element: &Element) -> bool {
    matches!(element.role.as_str(), "Edit" | "ComboBox")
}

/// The wheels of an hour open the keys with the digits when the row that is lit is touched.
fn is_a_wheel(element: &Element) -> bool {
    element.role == "Slider"
}

/// A touch there would write in a password: it is one, or it is what writes in the one that has the keyboard. Many apps draw their own
/// keys for a passcode.
fn is_secret(lineage: &[Element], focus: Option<&Element>) -> bool {
    let is_digit = |e: &Element| e.label.chars().count() == 1 && e.label.chars().all(|c| c.is_ascii_digit());
    let writes = |e: &Element| matches!(e.role.as_str(), "Key" | "Keyboard") || (e.role == "Button" && is_digit(e));
    lineage.iter().any(|e| e.is_secure) || (focus.is_some_and(|e| e.is_secure) && lineage.iter().any(writes))
}

/// What a touch would reach. Whatever only the person may press is told as a password is: the core refuses both, and says that the user
/// must do it.
fn target(lineage: &[Element], focus: Option<&Element>, app: &Front) -> Target {
    let pid = app.pid;
    let Some(first) = lineage.first() else { return Target { pid: Some(pid), ..Target::default() } };
    let is_refused = is_secret(lineage, focus) || guard::is_only_for_the_user(lineage, &app.id);
    // The picture of a button has no name, and the button does.
    let label = lineage.iter().map(|e| &e.label).find(|label| !label.is_empty()).cloned().unwrap_or_default();
    let all = lineage.iter().map(|e| reference(e, pid)).collect();
    Target::with(reference(first, pid), all, is_refused, label)
}

/// For a person it is the field that was touched, even if the phone puts another one in its place: a search that opens goes up with its
/// name, and the address of a page grows where it was. The digits of an hour go to all its wheels, whichever was touched.
fn takes_the_place_of(field: &Element, touched: &Element) -> bool {
    if is_a_wheel(touched) && is_a_wheel(field) {
        return true;
    }
    if !takes_text(touched) || !takes_text(field) {
        return false;
    }
    let (now, before) = (apps::words(&field.label), apps::words(&touched.label));
    if !now.is_empty() && !before.is_empty() {
        return now.starts_with(&before) || before.starts_with(&now);
    }
    field.frame.intersection(&touched.frame).is_some_and(|both| !both.is_empty())
}

/// The names of the apps, for the model. It is told of some of them, and that there are more.
fn told(apps: Vec<App>) -> Vec<String> {
    let mut names: Vec<String> =
        apps.into_iter().filter(|app| !app.name.is_empty() && !guard::is_off_limits(&app.id, &app.name)).map(|app| app.name).collect();
    names.sort_by_cached_key(|name| apps::words(name));
    names.dedup();
    if names.len() > MOST_APPS {
        let more = names.split_off(MOST_APPS - 1).len();
        names.push(format!("and {more} more, that open_app finds too"));
    }
    names
}

impl Desktop for PhoneDesktop {
    /// Nobody hears a finger on the phone. The app that runs in it tells them once it has been checked, and until then it is at work.
    fn feels_user(&self) -> bool {
        is_here()
    }

    /// A finger on the phone is heard by nobody, but what it does is seen. If another app comes to the front long after the last order,
    /// it is the person who went there, and the phone is theirs. This is asked with the brain waiting, so it goes by what was last seen.
    fn hears_user(&self) -> bool {
        let Some(last) = self.hands.last() else { return false };
        let since = self.seen().front.map(|(_, since)| since);
        last.done.is_none_or(|done| since.is_some_and(|since| since < done + OURS_MS))
    }

    fn target(&self, at: Point) -> Target {
        self.hands.rest(false, PATIENCE_MS);
        let state = self.state();
        let lineage = self.link.at(at).map_err(|trouble| unseen(&trouble));
        // Without the app, nobody can say that it is not one of those that are only for the person.
        let lineage = lineage.and_then(|all| if state.is_some() { Ok(all) } else { Err(Rejection::UnknownTarget) });
        // Nor, if it has not been compared, that it is what the model saw.
        let lineage = lineage.and_then(|all| if self.seen().is_uncompared { Err(Rejection::StreamStalled) } else { Ok(all) });
        let target = state.map_or_else(Target::default, |state| {
            let there = lineage.as_deref().unwrap_or_default();
            let mut target = target(there, state.focus.as_ref(), &state.app);
            if self.opens_off_limits(there, &state.app) {
                target.is_password = Some(true);
            }
            // It would open the app that this is, and that stops the task.
            if is_here() && guard::is_the_island(there, &state.app, state.look) {
                target.pid = Some(self.own_pid());
            }
            target
        });
        keep(&mut self.seen().places, (at, lineage));
        target
    }

    /// There is none. The core asks for it before it compares the screen with what the model saw, if it is going to touch something: it is
    /// the moment to wait until what was done last is on the screen, and for a picture of now. The keyboard that came up for a text covers
    /// what there was at the bottom, and what a search proposes covers the rest. What comes by itself can cover anything.
    fn capsule_window(&self) -> Option<u64> {
        const STEP_MS: f64 = 5.0;
        let from = now_ms();
        self.hands.want_picture(from);
        let is_seen = || self.frames.latest().is_some() && self.hands.pictured_at() >= from;
        let is_uncompared = loop {
            let is_still = !self.hands.is_settling();
            if is_still && is_seen() {
                break false;
            }
            if is_still && self.is_late(from) {
                break true;
            }
            sleep_ms(STEP_MS);
        };
        self.seen().is_uncompared = is_uncompared;
        None
    }

    fn named(&self, name: &str) -> Vec<Control> {
        self.hands.rest(false, PATIENCE_MS);
        let Some(state) = self.state() else { return Vec::new() };
        let all = self.link.controls(name).unwrap_or_default();
        let names = called(&all, name);
        let frame = self.frames.latest();
        let control = |(e, name): (Element, String)| Control {
            element: reference(&e, state.app.pid),
            name,
            bounds: frame.as_ref().and_then(|frame| row::without_its_drawing(e.frame, frame)).unwrap_or(e.frame),
            is_enabled: e.is_enabled,
        };
        all.into_iter().zip(names).map(control).collect()
    }

    fn focus(&self) -> Target {
        let from = now_ms();
        let Some((mut state, mut now)) = self.keyboard() else { return Target::default() };
        // The core waits for it too, but less than the phone takes to say that the finger is up. And without an image it writes nothing.
        while !self.is_late(from) && (self.is_coming_to(state.focus.as_ref()) || self.frames.latest().is_none()) {
            sleep_ms(LOOK_EVERY_MS);
            let Some(later) = self.keyboard() else { return Target::default() };
            (state, now) = later;
        }
        let Some(field) = &state.focus else { return Target::with(now, vec![], false, String::new()) };
        let mut lineage = vec![now.clone()];
        if let Some((_, Ok(touched))) = self.seen().places.back() {
            let is_it = |e: &&Element| is_same(e, field) || takes_the_place_of(field, e);
            lineage.extend(touched.iter().filter(is_it).map(|e| reference(e, state.app.pid)));
        }
        Target::with(now, lineage, field.is_secure, field.label.clone())
    }

    fn focused_element(&self) -> Option<ElementRef> {
        self.keyboard().map(|(_, now)| now)
    }

    fn display(&self) -> Rect {
        self.link.look().map(|look| Rect::new(0.0, 0.0, look.size.0, look.size.1)).unwrap_or_default()
    }

    fn front_app(&self) -> Option<AppInfo> {
        self.state().map(|state| AppInfo { pid: state.app.pid, name: Some(state.app.id.to_lowercase()) })
    }

    fn app_name(&self, pid: Pid) -> Option<String> {
        let known = || self.seen().apps.iter().find(|app| app.pid == pid).map(|app| app.id.to_lowercase());
        known().or_else(|| {
            self.state()?;
            known()
        })
    }

    /// A notice of the system is of another process than the app under it, so it is another window: what was for the app does not get to it.
    fn windows(&self) -> Vec<WindowStamp> {
        let window = |state: Arc<State>| WindowStamp {
            id: u64::from(state.app.pid),
            pid: state.app.pid,
            bounds: Rect::new(0.0, 0.0, state.look.size.0, state.look.size.1),
            is_own: false,
            layer: 0,
        };
        self.state().map(window).into_iter().collect()
    }

    /// The core asks for it when it is about to say that all is done, and from then on nobody can stop what there is still to write. So it
    /// waits for it. It is not asked for between two pieces of a text.
    fn front_window(&self) -> Option<WindowStamp> {
        self.hands.rest(false, PATIENCE_MS);
        self.windows().into_iter().next()
    }

    fn secure_input(&self) -> bool {
        self.state().is_some_and(|state| state.focus.as_ref().is_some_and(|field| field.is_secure))
    }

    fn owns_keyboard(&self) -> bool {
        false
    }

    fn text_of(&self, field: &ElementRef) -> Option<String> {
        if field.role == NOTHING {
            return None;
        }
        self.hands.rest(false, PATIENCE_MS);
        let (_, now) = self.keyboard()?;
        let id = self.seen_focus().filter(|_| now == *field)?.id;
        self.link.value(&id).ok().filter(|text| text.len() <= MOST_READ)
    }

    /// Those that are installed: on a phone nobody knows which ones are open.
    fn apps(&self) -> Vec<String> {
        told(self.link.apps().unwrap_or_default())
    }

    /// This is how an app begins to open. Unlike with the rest of what it does, the core has waited for nothing, and what was asked for
    /// before can still be on its way.
    fn find_app(&self, name: &str) -> Option<AppLaunch> {
        self.hands.forget_seen_trouble();
        self.hands.rest(false, PATIENCE_MS);
        let app = apps::find(name, &self.link.apps().unwrap_or_default())?;
        // From here on the core knows it too, and refuses it.
        guard::is_off_limits(&app.id, &app.name);
        // On a computer the core only knows the lines of the person, and not that they are other names of what is under this icon.
        let name = guard::put_as(&app.id, &app.name).unwrap_or(app.name);
        Some(AppLaunch { name, process: Some(app.id.to_lowercase()), launch: app.id, window: None, only: None })
    }

    fn takes_links(&self) -> bool {
        true
    }

    /// `launch` is then the identifier and the link, which has no spaces in it.
    fn with_link(&self, app: AppLaunch, link: &str, said: &[String], tested: &[String]) -> Result<AppLaunch, &'static str> {
        let link = links::of(&app.launch, link, said, tested)?;
        Ok(AppLaunch { launch: format!("{} {link}", app.launch), ..app })
    }

    fn lost_link(&self) -> Option<bool> {
        self.hands.take_refusal()
    }

    fn is_on_a_link(&self) -> bool {
        self.hands.is_on_a_link()
    }

    /// Not over something that was not done: the app would take away the screen where that can be seen, and the model would go on as if it
    /// were.
    fn launch(&self, app: &AppLaunch) -> Result<(), String> {
        if self.hands.take_trouble().is_some() {
            return Err("what was asked for before it was not done".into());
        }
        self.hands.put(match app.launch.split_once(' ') {
            None => Order::Open(app.launch.clone()),
            Some((id, link)) => Order::Follow { id: id.into(), link: link.into() },
        });
        Ok(())
    }

    /// And there is a picture of it: whoever said then that all is done would be believed, with nothing that is seen to have changed.
    fn is_in_front(&self, app: &AppLaunch) -> bool {
        let Ok(state) = self.link.state() else { return false };
        self.meet(&state.app);
        let is_awaited = || self.hands.is_opening() && self.seen().brought.is_none_or(|(_, came)| now_ms() < came + SEEN_MS);
        if !state.app.id.eq_ignore_ascii_case(app.launch.split(' ').next().unwrap_or_default()) {
            return false;
        }
        // Whoever asks does it again and again, and only so many times.
        let is_seen = !is_awaited();
        if !is_seen {
            sleep_ms(LOOK_EVERY_MS);
        }
        is_seen
    }

    /// The numbers of the processes of the phone are of another computer: one of them can be the one that this process has here.
    fn own_pid(&self) -> Pid {
        Pid::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: Pid = 501;

    fn shop() -> Front {
        Front { id: "com.example.shop".into(), name: "Shop".into(), pid: APP }
    }

    fn element(id: &str, role: &str, label: &str) -> Element {
        Element {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            frame: Rect::new(16.0, 100.0, 370.0, 52.0),
            is_enabled: true,
            is_selected: false,
            is_secure: false,
            takes_lines: false,
            is_search: false,
        }
    }

    fn password() -> Element {
        Element { is_secure: true, ..element("9", "Edit", "Password") }
    }

    #[test]
    fn a_touch_reaches_what_is_there_and_what_that_is_in() {
        let lineage = [element("1", "Image", ""), element("2", "Button", "Add"), element("3", "Group", "Toolbar")];
        let target = target(&lineage, None, &shop());
        assert_eq!((target.label.as_str(), target.is_password, target.pid), ("Add", Some(false), Some(APP)));
        assert_eq!(target.element, Some(reference(&lineage[0], APP)));
        assert_eq!(target.lineage.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["1 ", "2 Add", "3 Toolbar"]);
    }

    #[test]
    fn where_there_is_nothing_is_not_known_and_nothing_is_refused() {
        let target = target(&[], Some(&password()), &shop());
        assert_eq!((target.is_known(), target.is_password, target.pid), (false, None, Some(APP)));
    }

    #[test]
    fn a_password_and_the_keys_that_write_in_it_are_only_for_the_person() {
        let is_refused = |lineage: &[Element], focus: Option<&Element>| target(lineage, focus, &shop()).is_password == Some(true);
        let (field, name) = (password(), element("1", "Edit", "Name"));
        assert!(is_refused(std::slice::from_ref(&field), None));
        // The keys of the system, and those that an app draws.
        for (role, label) in [("Key", "a"), ("Keyboard", ""), ("Button", "7")] {
            let key = [element("2", role, label)];
            assert!(is_refused(&key, Some(&field)), "{role} {label}");
            assert!(!is_refused(&key, Some(&name)) && !is_refused(&key, None), "{role} {label}: the keyboard is not in a password");
        }
        // The person can want to leave.
        assert!(!is_refused(&[element("3", "Button", "Cancel")], Some(&field)));
    }

    #[test]
    fn paying_is_refused_as_a_password_is() {
        assert_eq!(target(&[element("1", "Button", "Pay €9.99")], None, &shop()).is_password, Some(true));
        assert_eq!(target(&[element("1", "Button", "Add to cart")], None, &shop()).is_password, Some(false));
    }

    #[test]
    fn a_row_is_called_as_the_first_thing_that_is_written_in_it() {
        let names = |labels: &[&str], name: &str| {
            called(&labels.iter().map(|label| element("1", "ListItem", label)).collect::<Vec<_>>(), name)
        };
        assert_eq!(names(&["Groceries, 7 items", "All groceries"], "groceries"), ["groceries", "All groceries"]);
        assert_eq!(names(&["Paris, France, 2 hr"], "Paris, France"), ["Paris, France"], "whatever that first thing has inside");
        assert_eq!(names(&["Milk, today", "Milk, tomorrow"], "Milk"), ["Milk", "Milk"], "with two of them, nobody knows which one it is");
        // One that is called so is the one that is wanted, and the other ones only begin in the same way.
        assert_eq!(names(&["Done, 3 items", "Done"], "Done"), ["Done, 3 items", "Done"]);
        assert_eq!(names(&["Notes from today"], "Notes"), ["Notes from today"]);
    }

    #[test]
    fn a_field_that_opens_in_the_place_of_the_one_that_was_touched_is_the_same_for_a_person() {
        let place = |frame: Rect, one: Element| Element { frame, ..one };
        let bottom = Rect::new(20.0, 800.0, 360.0, 44.0);
        let above = Rect::new(20.0, 500.0, 360.0, 44.0);
        let (search, opened) = (place(bottom, element("1", "Edit", "Search")), place(above, element("2", "Edit", "Search")));
        assert!(takes_the_place_of(&opened, &search), "it went up with its name");
        let (bare, grown) = (place(bottom, element("1", "Edit", "")), place(Rect::new(0.0, 780.0, 402.0, 60.0), element("2", "Edit", "Address")));
        assert!(takes_the_place_of(&grown, &bare), "it grew where it was");
        // Another one of the same form, and what is no field.
        assert!(!takes_the_place_of(&element("2", "Edit", "Email"), &element("1", "Edit", "Name")));
        assert!(!takes_the_place_of(&place(above, element("2", "Edit", "")), &bare));
        assert!(!takes_the_place_of(&opened, &element("1", "Button", "Search")));
    }

    #[test]
    fn a_field_that_is_drawn_again_in_the_middle_of_a_text_keeps_its_name() {
        let (field, again) = (element("7.1", "Edit", "Search"), element("7.2", "Edit", "Search"));
        let before = Some(("7.1".to_string(), field));
        assert_eq!(known_as(&again, before.as_ref()), "7.1");
        // It moves with the page that the keyboard pushes up, and is the same for as long as it lives.
        let moved = Element { frame: Rect::new(16.0, 40.0, 370.0, 52.0), ..element("7.1", "Edit", "Search") };
        assert_eq!(known_as(&moved, before.as_ref()), "7.1");
        // The page of another site has its own, in the same place of the same app.
        for other in [element("7.2", "Edit", "Notes"), Element { id: "7.2".into(), ..moved }, element("8.1", "Edit", "Search")] {
            assert_eq!(known_as(&other, before.as_ref()), other.id, "another one");
        }
        assert_eq!(known_as(&again, None), "7.2");
        // The same one, for something else.
        assert_eq!(known_as(&element("7.1", "Edit", "Notes"), before.as_ref()), "7.1 Notes");
    }

    #[test]
    fn a_row_that_comes_with_the_identifier_of_another_is_another() {
        let is_it = |one: (&str, &str), other: (&str, &str)| is_same(&element("1", one.0, one.1), &element("1", other.0, other.1));
        assert!(is_it(("Edit", "Milk"), ("Edit", "Milk")));
        assert!(!is_it(("Edit", "Milk"), ("Edit", "Bread")) && !is_it(("Button", ""), ("Button", "Bread")));
        // Its name was only what it shows while it is empty.
        assert!(is_it(("Edit", "New reminder"), ("Edit", "")) && is_it(("Edit", ""), ("Edit", "New reminder")));
    }

    #[test]
    fn the_model_is_told_of_the_apps_that_it_may_use_and_that_there_are_more() {
        let app = |id: &str, name: &str| App { id: id.into(), name: name.into() };
        let some = [app("com.apple.Maps", "Maps"), app("com.apple.reminders", "Reminders"), app("com.example.bank", "Example Bank"), app("a.b", "")];
        assert_eq!(told(some.to_vec()), ["Maps", "Reminders"]);
        let many = told((0..50).map(|n| app(&format!("com.example.app{n:02}"), &format!("App {n:02}"))).collect());
        assert_eq!((many.len(), many[0].as_str()), (MOST_APPS, "App 00"));
        assert_eq!(many[MOST_APPS - 1], "and 11 more, that open_app finds too");
    }
}

/// With a phone that does what it is asked for, and the core in between.
#[cfg(test)]
mod with_a_phone {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::bench::{DONE, LONG, TITLE, bench, bench_with, center};
    use super::super::fake::{self, HOME, Item, NOTES, REMINDERS, SETTINGS};
    use super::*;
    use crate::core::gate::{InputAction, InputSink};

    const LOW: [f64; 4] = [16.0, 700.0, 370.0, 44.0];

    /// Which of its buttons are only for the person depends on the app, and here it does not say which one is in front.
    #[test]
    fn a_button_of_nobody_knows_which_app_is_not_touched() {
        let bench = bench_with(|phone| {
            phone.install("com.example.shop", "Shop");
            phone.open("com.example.shop");
            phone.show(vec![Item::button("Pay", DONE)]);
        });
        let (desktop, sink) = (&bench.phone.desktop, &bench.phone.sink);
        assert_eq!(desktop.target(center(DONE)).is_password, Some(true));
        bench.fake.phone().unanswered = vec!["/v1/state"];
        // What it said before is good for a moment.
        sleep_ms(50.0);
        assert!(!desktop.target(center(DONE)).is_known());
        assert_eq!(desktop.seen_at(center(DONE)), Err(Rejection::UnknownTarget));
        for action in [InputAction::Click(center(DONE), 1), InputAction::RightClick(center(DONE)), InputAction::DragDown(center(DONE))] {
            assert_eq!(sink.perform(&action), Err(Rejection::UnknownTarget), "{action:?}");
        }
        assert!(bench.done().is_empty());
        // What keeps it from saying where the finger would go is told as it is.
        bench.fake.phone().is_locked = true;
        desktop.target(center(DONE));
        assert_eq!(desktop.seen_at(center(DONE)), Err(Rejection::SessionLocked));
    }

    /// The phone says that the finger is up before the keyboard is there.
    #[test]
    fn what_is_written_waits_for_the_keyboard_of_the_field_that_has_just_been_touched() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            let late = 300.0 - phone.lands_ms;
            phone.when_touched("Title", move |phone| phone.later(late, |phone| phone.keyboard_to("Title")));
        });
        bench.does("click 200 142");
        bench.does("type Milk");
        assert_eq!(bench.done(), ["tap Title", "type Milk"]);
        assert_eq!(bench.fake.phone().item("Title").value, "Milk");
        // One that never comes is not waited for long.
        bench.fake.phone().hide_keyboard();
        bench.fake.phone().when_touched("Title", |_| {});
        bench.looks();
        bench.does("click 200 142");
        let from = now_ms();
        assert_eq!(bench.run("type Bread").reason(), Some(Rejection::FocusChanged));
        assert!(now_ms() - from < 3_000.0, "{}", now_ms() - from);
        assert_eq!(bench.done().len(), 3);
    }

    /// The phone can be busy with the keyboard, and give no picture for a while.
    #[test]
    fn what_is_written_waits_for_an_image_too() {
        let mut bench = bench_with(|phone| {
            phone.when_touched("Title", |phone| {
                phone.keyboard_to("Title");
                phone.pictures_ms = 1_500.0;
            });
        });
        bench.does("click 200 142");
        bench.does("type Milk");
        assert_eq!(bench.done(), ["tap Title", "type Milk"]);
    }

    /// It could be the button that pays.
    #[test]
    fn a_place_that_the_phone_says_nothing_about_is_not_touched() {
        let mut bench = bench();
        bench.fake.phone().unanswered = vec!["/v1/at"];
        for line in ["click 340 82", "click 340 82 right", "drag 340 82 100 82", "scroll 200 500 down 5"] {
            assert_eq!(bench.run(line).reason(), Some(Rejection::UnknownTarget), "{line}");
        }
        assert!(bench.fake.orders().is_empty());
        // That there is nothing is another thing.
        bench.fake.phone().unanswered.clear();
        bench.does("click 100 82");
        assert_eq!(bench.fake.orders().len(), 1);
    }

    /// Nobody hears the finger of the person: the phone is theirs if something comes that was not asked for.
    #[test]
    fn an_app_that_comes_long_after_the_last_order_was_opened_by_the_person() {
        let mut bench = bench_with(|phone| phone.when_touched("Done", |phone| phone.later(300.0, |phone| phone.open(REMINDERS))));
        bench.does("click 340 82");
        bench.looks();
        let desktop = bench.phone.desktop.clone();
        let is_in_front = |id: &str| desktop.front_app().unwrap().name == Some(id.to_lowercase());
        assert!(is_in_front(REMINDERS) && desktop.hears_user());
        sleep_ms(OURS_MS);
        assert!(is_in_front(REMINDERS) && desktop.hears_user(), "the same one is still there");
        bench.fake.phone().open(SETTINGS);
        sleep_ms(30.0);
        assert!(is_in_front(SETTINGS) && !desktop.hears_user());
        // Once the model has seen it and goes on, it is where it has to be.
        bench.looks();
        bench.does("click 200 90");
        assert!(desktop.hears_user());
    }

    /// One that was closed takes seconds to come, and it is still the one that was asked for.
    #[test]
    fn an_app_that_takes_long_to_open_is_not_one_that_the_person_went_to() {
        let mut bench = bench_with(|phone| phone.opens_ms = OURS_MS + 300.0);
        bench.run("open_app Reminders");
        bench.looks();
        let desktop = bench.phone.desktop.clone();
        let is_in_front = |id: &str| desktop.front_app().unwrap().name == Some(id.to_lowercase());
        assert!(is_in_front(REMINDERS) && desktop.hears_user());
        // But only once: if it comes back, somebody has gone back to it.
        for id in [SETTINGS, REMINDERS] {
            bench.fake.phone().open(id);
            sleep_ms(30.0);
            assert!(is_in_front(id) && !desktop.hears_user(), "{id}");
        }
    }

    /// Whoever says that all is done as soon as it is in front would be believed: with no image, nothing has changed as far as anybody knows.
    #[test]
    fn an_app_is_not_open_until_there_is_an_image_of_it() {
        for (comes, fills) in [(10.0, 0.0), (10.0, 700.0), (600.0, 0.0)] {
            let mut bench = bench_with(|phone| {
                (phone.answers_ms, phone.opens_ms) = (20.0, comes);
                if fills > 0.0 {
                    phone.open(REMINDERS);
                    phone.show(Vec::new());
                    phone.open(NOTES);
                    phone.before_the_next_order(move |phone| phone.later(comes + fills, |phone| phone.show(vec![Item::button("Later", TITLE)])));
                }
            });
            bench.does("open_app Reminders");
            let image = bench.phone.frames.latest();
            assert!(image.is_some_and(|image| image.captured_at > bench.ctx.frame.captured_at), "{comes} {fills}");
        }
    }

    #[test]
    fn a_notice_of_the_system_is_another_window() {
        let mut bench = bench();
        let window = || bench.phone.desktop.front_window().unwrap();
        let before = window();
        bench.fake.phone().notice("Notes would like to use your location", &["Allow", "Don't Allow"]);
        // What the phone has just said is good for some milliseconds.
        sleep_ms(30.0);
        let notice = window();
        assert!(notice.id != before.id && notice.pid != before.pid);
        assert_eq!((notice.layer, notice.is_own, notice.bounds), (0, false, before.bounds));
        // «Done» is seen behind it, as it was, and what was for the app does not get to it.
        assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::WindowChanged));
        assert_eq!(bench.run("click 200 502").reason(), Some(Rejection::WindowChanged));
        bench.fake.phone().dismiss();
        sleep_ms(30.0);
        bench.does("click 340 82");
        assert_eq!(bench.done(), ["tap Done"]);
    }

    /// The core has compared the screen with the image of the model before the phone writes.
    #[test]
    fn what_a_text_brings_under_the_finger_is_not_touched() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.keyboard_to("Title");
            phone.when_written("Title", |phone| _ = phone.put(Item::button("Madrid, Spain", [0.0, 200.0, 402.0, 60.0])));
        });
        bench.does("type Madrid");
        assert_eq!(bench.run("click 200 230").reason(), Some(Rejection::StaleTarget));
        assert_eq!(bench.done(), ["type Madrid"]);
        // Once the model has seen it, it can be touched. And what is the same as before is touched at once.
        bench.looks();
        bench.does("type , Spain");
        bench.does("click 340 82");
        assert_eq!(bench.done(), ["type Madrid", "type , Spain", "tap Done"]);
    }

    /// It is another of the wheels that has the keyboard then.
    #[test]
    fn the_wheels_of_an_hour_take_its_digits() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            let wheel = |name: &str, x: f64| Item::new("Slider", name, [x, 240.0, 50.0, 290.0]);
            phone.show(vec![wheel("Hours", 150.0), wheel("Minutes", 230.0)]);
            phone.when_touched("Hours", |phone| phone.later(200.0, |phone| phone.keyboard_to("Minutes")));
        });
        bench.does("click 175 385");
        bench.does("type 0930");
        assert_eq!(bench.done(), ["tap Hours", "type 0930"]);
    }

    /// Others are only rows until the digits come out, and then the page goes up with them.
    #[test]
    fn the_wheels_that_do_not_say_what_they_are_take_digits_too() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.show(vec![Item::new("Group", "02 o'clock", [144.0, 533.0, 59.0, 32.0])]);
            phone.when_touched("02 o'clock", |phone| {
                let wheel = Item::new("Slider", "Minutes", [219.0, 449.0, 29.0, 29.0]);
                phone.show(vec![Item::new("Group", "02 o'clock", [144.0, 448.0, 59.0, 32.0]), wheel]);
                phone.keyboard_to("Minutes");
            });
        });
        bench.does("click 195 549");
        bench.does("type 2000");
        assert_eq!(bench.done(), ["tap 02 o'clock", "type 2000"]);
    }

    /// Each row of the settings begins with a grey square.
    #[test]
    fn a_row_that_comes_up_is_told_from_the_others_by_its_name() {
        let row = |name: &str, y: f64| {
            // With this name, its colour is seen on that of all of them.
            let square = Item::new("Image", "symbol", [30.0, y + 11.0, 29.0, 29.0]);
            // What is written in it is not at its left edge.
            let written = Item::text(name, [64.0, y, 200.0, 52.0]).within(name);
            vec![Item::button(name, [16.0, y, 370.0, 52.0]).with(" "), square, written]
        };
        let page = move |names: [&str; 3]| names.iter().zip(0..).flat_map(|(name, n)| row(name, 200.0 + 60.0 * f64::from(n))).collect::<Vec<_>>();
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.show(page(["Battery", "General", "Camera"]));
            phone.when_touched("General", move |phone| phone.show(page(["Software Update", "Keyboard", "About"])));
        });
        bench.does("click 200 286");
        bench.does("click_when About");
        assert_eq!(bench.done(), ["tap General", "tap About"]);
    }

    /// With a cable that is slow, or a computer that is busy, the last picture can be of long ago.
    #[test]
    fn nothing_is_touched_until_what_was_done_last_has_been_seen() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.keyboard_to("Title");
        });
        bench.fake.phone().pictures_ms = 1_500.0;
        bench.does("type Milk");
        bench.does("click 340 82");
        assert_eq!(bench.done(), ["type Milk", "tap Done"]);
        let orders = bench.fake.orders();
        let waited = orders[1].came - orders[0].ended.unwrap();
        assert!(waited.as_millis() > 1_400, "{waited:?}");
    }

    #[test]
    fn nothing_is_touched_if_what_was_done_last_is_never_seen() {
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.keyboard_to("Title");
        });
        bench.fake.phone().pictures_ms = 60_000.0;
        bench.does("type Milk");
        assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::StreamStalled));
        assert_eq!(bench.done(), ["type Milk"]);
        bench.fake.phone().pictures_ms = 50.0;
        bench.looks();
        bench.does("click 340 82");
        assert_eq!(bench.done(), ["type Milk", "tap Done"]);
    }

    /// An app can change by itself at any moment, and the phone be busy just then.
    #[test]
    fn what_changed_while_there_were_no_pictures_is_not_touched() {
        let gives_none = |phone: &mut fake::Phone| {
            phone.failing = vec!["/v1/screen"];
            phone.later(1_700.0, |phone| phone.failing.clear());
        };
        let is_slow = |phone: &mut fake::Phone| phone.pictures_ms = 1_500.0;
        for (what, busy) in [("none", &gives_none as &dyn Fn(&mut fake::Phone)), ("slow", &is_slow)] {
            let mut bench = bench();
            busy(&mut bench.fake.phone());
            sleep_ms(300.0);
            bench.fake.phone().replace("Done", Item::button("Delete all", DONE));
            assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::StaleTarget), "{what}");
            assert!(bench.done().is_empty(), "{what}");
        }
    }

    /// Nobody has compared it with what the model saw.
    #[test]
    fn a_picture_that_comes_after_the_core_has_looked_is_of_no_use() {
        let mut bench = bench();
        {
            let mut phone = bench.fake.phone();
            phone.failing = vec!["/v1/screen"];
            phone.answers_ms = 400.0;
            phone.replace("Done", Item::button("Delete all", DONE));
        }
        let (fake, has_given_up) = (bench.fake.clone(), Arc::new(AtomicBool::new(false)));
        let no_more = has_given_up.clone();
        let comes = std::thread::spawn(move || {
            // While the phone says what there is under the finger, or once the core has given up: without a picture it may not ask that.
            while fake.asked("/v1/at") == 0 && !no_more.load(Ordering::SeqCst) {
                sleep_ms(2.0);
            }
            let mut phone = fake.phone();
            phone.answers_ms = 0.0;
            phone.failing.clear();
        });
        assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::StreamStalled));
        has_given_up.store(true, Ordering::SeqCst);
        comes.join().unwrap();
        let from = now_ms();
        while bench.phone.frames.latest().is_none() {
            assert!(now_ms() - from < LONG);
            sleep_ms(5.0);
        }
        assert!(bench.done().is_empty());
    }

    /// iOS gives what comes the identifier of what has gone.
    #[test]
    fn what_is_for_something_else_now_is_neither_touched_nor_written_in() {
        const ROW: [f64; 4] = [0.0, 200.0, 402.0, 60.0];
        let mut bench = bench_with(|phone| {
            phone.show(vec![Item::new("ListItem", "Milk", ROW), Item::text("0 bought", [16.0, 700.0, 200.0, 40.0])]);
            phone.when_touched("Milk", |phone| phone.item_mut("0 bought").label = "1 bought".into());
        });
        bench.does("click 200 230");
        bench.looks();
        bench.fake.phone().item_mut("Milk").label = "Bread".into();
        assert_eq!(bench.run("click 200 230").reason(), Some(Rejection::StaleTarget));
        assert_eq!(bench.done(), ["tap Milk"]);

        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        bench.fake.phone().item_mut("Title").label = "Comment for everybody".into();
        sleep_ms(50.0);
        assert_eq!(bench.run("type Milk").reason(), Some(Rejection::FocusChanged));
        // The name that it only shows while it is empty is another thing.
        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        bench.fake.phone().item_mut("Title").label.clear();
        sleep_ms(50.0);
        bench.does("type Milk");
        assert_eq!(bench.done().len(), 1);
    }

    #[test]
    fn the_icon_of_an_app_that_is_off_limits_is_not_touched() {
        const THERE: [f64; 4] = [200.0, 400.0, 66.0, 84.0];
        let mut bench = bench_with(|phone| {
            phone.install("com.example.village", "Pueblo");
            phone.install("com.example.santander", "Mine");
            phone.open(HOME);
        });
        // By its name, with what it has to say, and by what the list of apps tells of it.
        for (label, can_be) in [
            ("Banco del Pueblo", false),
            ("Banco del Pueblo, 3 new items", false),
            ("Mine", false),
            // That of Apple in another language, and one that the list does not have yet.
            ("Cartera", false),
            ("Contraseñas", false),
            ("imagin", false),
            ("Pueblo", true),
        ] {
            bench.changes(|phone| phone.show(vec![Item::button(label, THERE)]));
            assert_eq!(bench.run("click 233 442").reason(), (!can_be).then_some(Rejection::SecureField), "{label}");
        }
        assert_eq!(bench.done(), ["tap Pueblo"]);
        // Anywhere else it is only a word.
        bench.changes(|phone| {
            phone.open(NOTES);
            phone.show(vec![Item::button("Banco del Pueblo", THERE)]);
        });
        bench.does("click 233 442");
    }

    /// There Return opens the first thing that is found, and it is not touched by its icon either. What the phone proposes besides is only there,
    /// and so are the icons of the home screen, that can be what is told of when the search is over it.
    #[test]
    fn return_in_the_search_of_the_phone_does_not_open_what_is_off_limits() {
        const SEARCH: &str = "com.apple.Spotlight";
        const FIRST: [f64; 4] = [30.0, 200.0, 66.0, 84.0];
        const SECOND: [f64; 4] = [130.0, 200.0, 66.0, 84.0];
        const BOTTOM: [f64; 4] = [16.0, 440.0, 370.0, 44.0];
        // Over the home screen, iOS may not say that it is one to search in.
        let field = |app: &str| if app == HOME { Item::field("Search", BOTTOM) } else { Item::search("Search", BOTTOM) };
        for (app, written, found, can_be) in [
            (SEARCH, "chase", ["Chase", "Notes"], false),
            (HOME, "Cart", ["Notes", "Cartera"], false),
            // As the list of apps calls it, though it is not seen.
            (HOME, "min", ["Notes", "Clock"], false),
            // By another name, as it is at the top.
            (SEARCH, "money", ["Mine", "Notes"], false),
            (HOME, "money", ["Mine", "Notes"], true),
            (SEARCH, "not", ["Notes", "Wallet"], true),
            (HOME, "notes", ["Wallet", "Notes"], true),
        ] {
            // With the text, with the key, and touching the one on the screen.
            for how in ["type {}\\n", "key return", "click 335 843"] {
                let mut bench = bench_with(|phone| {
                    phone.install("com.example.santander", "Mine");
                    phone.install(SEARCH, "");
                    phone.open(app);
                    let title = Item::text("Top hit", [16.0, 160.0, 200.0, 20.0]);
                    let icons = [Item::button(found[0], FIRST), Item::button(found[1], SECOND)];
                    phone.show([title].into_iter().chain(icons).chain([field(app)]).collect());
                    phone.keyboard_to("Search");
                });
                if !how.starts_with("type") {
                    bench.does(&format!("type {written}"));
                }
                bench.run(&how.replace("{}", written));
                let has_returned = bench.done().iter().any(|done| ["key return", "tap return"].contains(&done.as_str()) || done.contains('\n'));
                assert_eq!(has_returned, can_be, "{app} {written} {how} {:?}", bench.fake.done());
            }
        }
    }

    /// However it is touched, and also if it comes up later.
    #[test]
    fn a_button_that_costs_something_is_not_touched_though_nobody_knows_what_it_does() {
        const TOTAL: [f64; 4] = [16.0, 200.0, 370.0, 44.0];
        let pay = || vec![Item::text("Total 25,00 €", TOTAL), Item::button("Abonar 25 €", DONE)];
        let mut bench = bench_with(|phone| {
            phone.install("com.example.shop", "Shop");
            phone.open("com.example.shop");
            phone.show(pay());
        });
        for line in ["click 340 82", "click 340 82 double", "click 340 82 right", "hold 340 82"] {
            assert_eq!((bench.run(line).reason(), bench.done()), (Some(Rejection::SecureField), vec![]), "{line}");
        }
        bench.changes(|phone| {
            phone.show(vec![Item::button("Continue", TOTAL)]);
            phone.when_touched("Continue", move |phone| phone.show(pay()));
        });
        bench.does("click 200 222");
        assert_eq!(bench.run("click_when Abonar 25 €").reason(), Some(Rejection::SecureField));
        assert_eq!(bench.done(), ["tap Continue"]);
    }

    /// Whoever has it on a computer writes there the name that they know, and it can be another one under the icon.
    #[test]
    #[cfg(unix)]
    fn one_that_the_person_puts_off_limits_is_not_opened_by_another_of_its_names() {
        // That list is of the whole process.
        crate::ios::tests::alone("phone::desktop::with_a_phone::one_that_the_person_puts_off_limits_is_not_opened_by_another_of_its_names", || {
            crate::core::safety::block_also(&["WhatsApp Business".into(), "Twitter".into()]);
            crate::config::set_current(std::sync::Arc::new(crate::config::Config::parse("blocked_apps = WhatsApp Business, Twitter")));
            let mut bench = bench_with(|phone| {
                phone.install("net.whatsapp.WhatsAppSMB", "WA Business");
                phone.install("com.atebits.Tweetie2", "X");
            });
            for line in ["open_app WhatsApp", "open_app WA Business", "open_app X", "open_app Twitter"] {
                assert_eq!((bench.run(line).reason(), bench.done()), (Some(Rejection::BlockedApp), vec![]), "{line}");
            }
        });
    }

    /// It covers what the model saw at the bottom, and a key would write one more letter.
    #[test]
    fn a_keyboard_that_comes_up_under_the_finger_is_not_touched() {
        for writes in [false, true] {
            let mut bench = bench_with(|phone| {
                phone.slow_as_a_real_one();
                phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE), Item::button("Add", LOW)]);
                phone.when_touched("Title", |phone| phone.later(200.0, |phone| phone.keyboard_to("Title")));
            });
            bench.does("click 200 142");
            if writes {
                bench.does("type Milk");
            }
            assert_eq!(bench.run("click 200 722").reason(), Some(Rejection::StaleTarget), "{writes}");
            let done = bench.done();
            assert_eq!(done, ["tap Title", "type Milk"][..done.len()]);
            assert_eq!(bench.fake.phone().item("Title").value, if writes { "Milk" } else { "" });
        }
    }
}
