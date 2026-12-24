//! The monitors of an order, as the model knows them: the number and the place of each one, the last image it saw of it,
//! which one its commands act on, and where the window in front was. With a single monitor there is none of this.

use std::sync::Arc;

use super::clock::now_ms;
use super::geometry::{Geometry, Rect};
use super::safety::WindowStamp;
use super::screen::{Frame, FrameSource, Screen, model_size, settled};
use super::screens::{Monitor, OpenAt, OpenOn, holding, places};

/// A monitor that the model can see. Its number is its place in `Stage::views`, from 1.
pub struct View {
    pub monitor: Monitor,
    pub frames: Arc<dyn FrameSource>,
    /// Where it is among all of them: «left», «bottom right».
    pub place: String,
    /// The last image of it that the model still has in mind, and when it was sent: its points are from this one.
    shown: Option<(Arc<Frame>, f64)>,
    /// The one that the next request shows, when it shows all of them.
    next: Option<Arc<Frame>>,
}

impl View {
    /// How its images are converted to the desktop and back.
    pub fn geometry(&self) -> Geometry {
        let known = self.next.as_ref().or(self.shown.as_ref().map(|(frame, _)| frame)).map(|f| f.geometry);
        let (width, height) = model_size(self.monitor.width, self.monitor.height);
        known.unwrap_or(Geometry { display: self.monitor.rect, width, height })
    }
}

/// Any monitor, also those the user keeps out.
struct Spot {
    id: String,
    rect: Rect,
    place: String,
    /// Its place in `views`.
    view: Option<usize>,
}

pub struct Stage {
    views: Vec<View>,
    spots: Vec<Spot>,
    /// The one the commands act on, in `views`.
    current: usize,
    /// The model wrote it (`screen <n>`): what it does next is for that one, also the keys.
    is_chosen: bool,
    /// And it has done nothing since: if it opens an app now, that is where the user wants it.
    is_just_chosen: bool,
    /// Where the user is when it starts, in `spots`.
    user: Option<usize>,
    /// The window in front the last time it was looked at, and the monitor it was on.
    front: Option<(u64, String)>,
    /// What the next request has to say about it.
    notice: String,
    /// It also has to say that the monitors are not the ones from before.
    has_changed: bool,
    /// The model already got an image of each one for what the user asked.
    is_introduced: bool,
    /// When the last request went out.
    asked_at: f64,
}

/// What a `screen <n>` leads to.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    /// The commands after it act on this image, which was sent to the model then.
    Seen(Arc<Frame>, f64),
    /// It does not have one: it has to see it before acting there.
    Unseen,
    /// No screen has that number.
    Missing,
}

/// What the last reply did, to know where its result shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acted {
    No,
    /// With the pointer: on the screen it was working on.
    Pointer,
    /// With the keyboard, or opening an app: on the window in front.
    Keys,
    /// Its keys were held back: the window in front, which they are for, is on another screen.
    HeldBack,
    /// It ended choosing a screen, to see it.
    Chose,
}

/// «1», «1 and 2», «1, 2 and 3».
fn list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

impl Stage {
    /// Of the monitors of `FrameSource::screens`, with the user on `user_on`. None if it may not see any of them.
    pub fn new(screens: Vec<Screen>, user_on: Option<&str>) -> Option<Stage> {
        let rects: Vec<Rect> = screens.iter().map(|s| s.monitor.rect).collect();
        let (mut views, mut spots) = (Vec::new(), Vec::new());
        for (screen, place) in screens.into_iter().zip(places(&rects)) {
            let (id, rect) = (screen.monitor.id.clone(), screen.monitor.rect);
            spots.push(Spot { id, rect, place: place.clone(), view: screen.frames.is_some().then_some(views.len()) });
            if let Some(frames) = screen.frames {
                views.push(View { monitor: screen.monitor, frames, place, shown: None, next: None });
            }
        }
        if views.is_empty() {
            return None;
        }
        let mut stage = Stage {
            views,
            spots,
            current: 0,
            is_chosen: false,
            is_just_chosen: false,
            user: None,
            front: None,
            notice: String::new(),
            has_changed: false,
            is_introduced: false,
            asked_at: 0.0,
        };
        stage.introduce(user_on);
        stage.current = stage.user.and_then(|u| stage.spots[u].view).unwrap_or(0);
        Some(stage)
    }

    /// The user asks for something: the next request shows all of them, with the user on `user_on`.
    pub fn introduce(&mut self, user_on: Option<&str>) {
        self.is_introduced = false;
        self.is_just_chosen = false;
        self.user = self.spots.iter().position(|s| Some(s.id.as_str()) == user_on);
    }

    /// The next request shows all of them again, for the same work.
    pub fn show_all(&mut self) {
        self.is_introduced = false;
    }

    /// The next request carries an image of each one. With only one to see, it is like any other.
    pub fn shows_all(&self) -> bool {
        !self.is_introduced && self.views.len() > 1
    }

    /// Takes an image of each of the others for the next request, that shows them at `since` or later, and starts compressing it.
    /// Those that do not have it within `timeout` ms are left out: the model can ask for them.
    pub fn look_around(&mut self, since: f64, timeout: f64, stop: &dyn Fn() -> bool) {
        let (current, until) = (self.current, now_ms() + timeout);
        let mut others: Vec<&mut View> = self.views.iter_mut().enumerate().filter(|(i, _)| *i != current).map(|(_, v)| v).collect();
        for view in &others {
            view.frames.wake();
        }
        for view in &mut others {
            let taken = settled(&*view.frames, since, None, until - since, stop);
            view.next = taken.filter(|_| view.frames.checked_at() >= since);
            if let Some(frame) = view.next.clone() {
                // Whoever needs it before this ends waits for it. If the thread does not start, they make it.
                let _ = std::thread::Builder::new().name("image".into()).spawn(move || frame.jpeg());
            }
        }
    }

    /// The monitors that the next request shows, with `here` as the image of the current one.
    pub fn outgoing(&self, here: &Frame) -> Vec<Rect> {
        let shows_all = self.shows_all();
        let views = self.views.iter().enumerate().filter(|(i, v)| *i == self.current || (shows_all && v.next.is_some()));
        views.map(|(i, v)| if i == self.current { here.geometry.display } else { v.monitor.rect }).collect()
    }

    /// Takes again the images of the others for the next request.
    pub fn look_again(&mut self) {
        for view in self.views.iter_mut().filter(|v| v.next.is_some()) {
            view.next = view.frames.latest();
        }
    }

    /// What the request that goes out `now` shows besides `here`, the image of the current one: all of them with their names, if
    /// it is their turn. From then on the model has these.
    pub fn pictures(&mut self, here: &Arc<Frame>, now: f64) -> Vec<(String, Arc<Frame>)> {
        let shows_all = self.shows_all();
        self.is_introduced = true;
        self.asked_at = now;
        self.views[self.current].next = Some(here.clone());
        let mut all = Vec::new();
        for (i, view) in self.views.iter_mut().enumerate() {
            let next = view.next.take().filter(|_| shows_all || i == self.current);
            if let Some(frame) = next {
                all.push((format!("Screen {} ({})", i + 1, view.place), frame.clone()));
                view.shown = Some((frame, now));
            }
        }
        if shows_all { all } else { Vec::new() }
    }

    /// The same work with the monitors there are now. It goes on where it was, if that one is still there.
    pub fn moved_to(self, screens: Vec<Screen>, user_on: Option<&str>) -> Option<Stage> {
        let mut next = Stage::new(screens, user_on)?;
        let id = &self.views[self.current].monitor.id;
        if let Some(same) = next.views.iter().position(|v| v.monitor.id == *id) {
            next.current = same;
        }
        next.front = self.front;
        next.changed();
        Some(next)
    }

    /// The monitors are not the ones that the model knew.
    pub fn changed(&mut self) {
        self.has_changed = true;
    }

    /// These are the monitors it knows: the same ones, in the same place, with the same permissions and, the ones it sees, with the
    /// same capture.
    pub fn is_still(&self, screens: &[Screen]) -> bool {
        self.spots.len() == screens.len()
            && self.spots.iter().zip(screens).all(|(spot, screen)| match (spot.view, &screen.frames) {
                (Some(view), Some(_)) => self.views[view].monitor.is_as(&screen.monitor),
                (None, None) => spot.id == screen.monitor.id && spot.rect == screen.monitor.rect,
                _ => false,
            })
    }

    pub fn current(&self) -> &View {
        &self.views[self.current]
    }

    /// The number of the current one.
    pub fn number(&self) -> usize {
        self.current + 1
    }

    /// The numbers there are: «1, 2 and 3».
    pub fn numbers(&self) -> String {
        list(&(1..=self.views.len()).map(|n| n.to_string()).collect::<Vec<_>>())
    }

    /// The number of each one and how its points are converted.
    pub fn geometries(&self) -> Vec<(usize, Geometry)> {
        self.views.iter().enumerate().map(|(i, v)| (i + 1, v.geometry())).collect()
    }

    /// The same, with the last image of each one that the model has once it gets the next request, and whether it is that one that
    /// brings it. `here`: the one of the current one.
    pub fn last_images(&self, here: &Arc<Frame>) -> Vec<(usize, Geometry, Option<(Arc<Frame>, bool)>)> {
        let shows_all = self.shows_all();
        let next = |i: usize| if i == self.current { Some(here.clone()) } else { self.views[i].next.clone().filter(|_| shows_all) };
        let last = |i: usize| next(i).map(|image| (image, true)).or_else(|| self.views[i].shown.clone().map(|(image, _)| (image, false)));
        self.geometries().into_iter().enumerate().map(|(i, (number, g))| (number, g, last(i))).collect()
    }

    /// The images that the model has in mind, at most one of each, and when each one was sent.
    pub fn images(&self) -> Vec<(Arc<Frame>, f64)> {
        self.views.iter().filter_map(|v| v.shown.clone()).collect()
    }

    pub fn is_chosen(&self) -> bool {
        self.is_chosen
    }

    /// What the model is told before the images: how many there are, where, and how to go from one to another.
    pub fn intro(&self) -> String {
        let total = self.spots.len();
        let usable: Vec<&Spot> = self.spots.iter().filter(|s| s.view.is_some()).collect();
        let out: Vec<String> = self.spots.iter().filter(|s| s.view.is_none()).map(|s| s.place.clone()).collect();
        let numbers: Vec<String> = (1..=usable.len()).map(|n| n.to_string()).collect();
        let named = || list(&usable.iter().zip(&numbers).map(|(s, n)| format!("{n} {}", s.place)).collect::<Vec<_>>());
        let none_is = |words: &[&str]| !self.spots.iter().any(|s| words.iter().any(|w| s.place.contains(w)));
        let mut text = if usable.len() == 1 {
            format!("The user has {total} screens, and you may use only the {} one.", usable[0].place)
        } else if !out.is_empty() {
            format!("The user has {total} screens, and you may use {}: {}.", usable.len(), named())
        } else if none_is(&["top", "bottom", "center"]) {
            format!("The user has {total} screens. From left to right: {}.", list(&numbers))
        } else if none_is(&["left", "right", "center"]) {
            format!("The user has {total} screens. From top to bottom: {}.", list(&numbers))
        } else {
            format!("The user has {total} screens: {}.", named())
        };
        match out.len() {
            0 => {}
            1 => text += &format!(" The {} one is off limits: you cannot see it.", out[0]),
            _ => text += &format!(" The {} ones are off limits: you cannot see them.", list(&out)),
        }
        match self.user.map(|u| &self.spots[u]) {
            Some(Spot { view: Some(v), .. }) if usable.len() > 1 => text += &format!(" The pointer is on screen {}.", v + 1),
            Some(Spot { view: None, place, .. }) => text += &format!(" The pointer is on the {place} one."),
            _ => {}
        }
        if usable.len() > 1 {
            text += &format!(
                " Commands act on screen {}. To act on another one, write first the line: screen <n>. Coordinates are pixels of \
the image of that screen. If the user names a screen to open an app or a web page on, write screen <n> right before open_app: \
the app or the browser opens there, even if it is already open on another screen.",
                self.number()
            );
        }
        text
    }

    /// The number of the screen that these words name: «2», «2 right» or «right». 0, which is none of them, if they do not tell.
    pub fn find(&self, words: &str) -> usize {
        let names = |n: usize, v: &View| [n.to_string(), v.place.clone(), format!("{n} {}", v.place)];
        let mut found = (1..).zip(&self.views).filter(|(n, v)| names(*n, v).iter().any(|name| name == words)).map(|(n, _)| n);
        match (found.next(), found.next()) {
            (Some(number), None) => number,
            _ => 0,
        }
    }

    /// `screen <n>`.
    pub fn choose(&mut self, number: usize) -> Choice {
        self.is_just_chosen = false;
        let Some(view) = number.checked_sub(1).and_then(|i| self.views.get(i)) else { return Choice::Missing };
        self.current = number - 1;
        self.is_chosen = true;
        self.is_just_chosen = true;
        view.shown.clone().map_or(Choice::Unseen, |(frame, at)| Choice::Seen(frame, at))
    }

    /// It did something after choosing the screen: the choice was for that.
    pub fn has_acted(&mut self) {
        self.is_just_chosen = false;
    }

    /// It opened an app: what it does next is for that one, wherever it is, until it chooses again.
    pub fn has_opened(&mut self) {
        self.is_just_chosen = false;
        self.is_chosen = false;
    }

    /// Where an app that is opened now has to be: on the screen written right before it or, without one, where the user has apps
    /// open. None: where it usually does.
    pub fn open_at(&self, open_on: &OpenOn) -> Option<OpenAt> {
        if self.is_just_chosen {
            return Some(OpenAt { display: self.current().monitor.rect, is_asked: true });
        }
        let spot = match open_on {
            OpenOn::Usual => None,
            OpenOn::Pointer => self.user.map(|at| &self.spots[at]),
            OpenOn::Screen(id) => self.spots.iter().find(|s| s.id.eq_ignore_ascii_case(id)),
        }?;
        // On one that is off limits it could not go on with it.
        spot.view.map(|_| OpenAt { display: spot.rect, is_asked: false })
    }

    /// The model no longer has the images from before.
    pub fn forget_images(&mut self) {
        for view in &mut self.views {
            view.shown = None;
        }
    }

    /// The last request had to go without the ones before it: the model only has the images that it carried.
    pub fn forget_older(&mut self) {
        for view in &mut self.views {
            view.shown = view.shown.take().filter(|(_, at)| *at >= self.asked_at);
        }
    }

    fn spot_of(&self, window: &WindowStamp) -> Option<&Spot> {
        let rects: Vec<Rect> = self.spots.iter().map(|s| s.rect).collect();
        holding(&rects, &window.bounds).map(|at| &self.spots[at])
    }

    /// Where the window in front is, after its name: whenever the request shows all of them and, from there, only if it is not
    /// on the one it works on.
    pub fn front_note(&self, window: Option<&WindowStamp>) -> String {
        match window.and_then(|w| self.spot_of(w)).map(|s| s.view) {
            Some(Some(view)) if self.shows_all() || view != self.current => format!(", on screen {}", view + 1),
            Some(None) => ", on a screen that is off limits".into(),
            _ => String::new(),
        }
    }

    /// The window in front when the work starts: from there, what counts is that it changes.
    pub fn note_front(&mut self, window: Option<&WindowStamp>) {
        self.front = window.and_then(|w| Some((w.id, self.spot_of(w)?.id.clone())));
    }

    /// Goes where the window in front is now, if that changed since the last time (what the app did opened it there, or it
    /// came up late) or if what was `acted` shows there. True if the current screen is another one.
    pub fn follow(&mut self, window: Option<&WindowStamp>, app: Option<&str>, acted: Acted) -> bool {
        let Some((id, spot)) = window.and_then(|w| Some((w.id, self.spot_of(w)?))) else { return false };
        let (view, place) = (spot.view, spot.place.clone());
        let now = Some((id, spot.id.clone()));
        let is_new = self.front != now;
        self.front = now;
        let name = app.unwrap_or("The window in front");
        let Some(view) = view else {
            if is_new {
                self.notice = format!("{name} is on the {place} screen, which is off limits. ");
            }
            return false;
        };
        if view == self.current || !(is_new || matches!(acted, Acted::Keys | Acted::HeldBack)) {
            return false;
        }
        let number = view + 1;
        if acted == Acted::Chose {
            self.notice = format!("{name} is in front now, on screen {number} ({place}). ");
            return false;
        }
        self.current = view;
        self.is_chosen = false;
        self.is_just_chosen = false;
        self.notice = format!("{name} is on screen {number} ({place}). ");
        true
    }

    pub fn take_notice(&mut self) -> String {
        let changed = if std::mem::take(&mut self.has_changed) { "The screens changed. " } else { "" };
        format!("{changed}{}", std::mem::take(&mut self.notice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::geometry::Rect;
    use crate::core::safety::WindowStamp;
    use crate::core::screen::FrameSource;
    use crate::core::testkit::{OneScreen, Several};

    fn stage(several: &Several) -> Stage {
        Stage::new(several.screens(), several.user_on().as_deref()).expect("a screen it may see")
    }

    fn row(ids: &[&str]) -> Arc<Several> {
        let all = ids.iter().enumerate().map(|(i, id)| OneScreen::new(id, Rect::new(400.0 * i as f64, 0.0, 400.0, 200.0), 1.0));
        Several::with(all.collect(), ids[0])
    }

    fn window(id: u64, x: f64, y: f64) -> WindowStamp {
        WindowStamp { id, pid: 5, bounds: Rect::new(x, y, 100.0, 80.0), is_own: false, layer: 0 }
    }

    /// The model already has this image, since `at`.
    fn show(stage: &mut Stage, number: usize, image: &Arc<Frame>, at: f64) {
        stage.views[number - 1].shown = Some((image.clone(), at));
    }

    #[test]
    fn it_tells_the_model_where_each_screen_is() {
        assert_eq!(
            stage(&Several::three()).intro(),
            "The user has 3 screens. From left to right: 1, 2 and 3. The pointer is on screen 2. Commands act on screen 2. \
To act on another one, write first the line: screen <n>. Coordinates are pixels of the image of that screen. If the user names \
a screen to open an app or a web page on, write screen <n> right before open_app: the app or the browser opens there, even if \
it is already open on another screen."
        );
        let two = Several::with(
            vec![
                OneScreen::new("up", Rect::new(0.0, -200.0, 400.0, 200.0), 1.0),
                OneScreen::new("down", Rect::new(0.0, 0.0, 400.0, 200.0), 1.0),
            ],
            "down",
        );
        assert!(stage(&two).intro().starts_with("The user has 2 screens. From top to bottom: 1 and 2. The pointer is on screen 2."));
        let mixed = Several::with(
            vec![
                OneScreen::new("up", Rect::new(200.0, -200.0, 400.0, 200.0), 1.0),
                OneScreen::new("a", Rect::new(0.0, 0.0, 400.0, 200.0), 1.0),
                OneScreen::new("b", Rect::new(400.0, 0.0, 400.0, 200.0), 1.0),
            ],
            "up",
        );
        assert!(stage(&mixed).intro().starts_with("The user has 3 screens: 1 top, 2 bottom left and 3 bottom right. The pointer"));
    }

    #[test]
    fn a_screen_that_is_off_limits_has_no_number() {
        let several = Several::three();
        several.hide("left");
        let some = stage(&several);
        assert_eq!(
            some.intro(),
            "The user has 3 screens, and you may use 2: 1 middle and 2 right. The left one is off limits: you cannot see it. The \
pointer is on screen 1. Commands act on screen 1. To act on another one, write first the line: screen <n>. Coordinates are \
pixels of the image of that screen. If the user names a screen to open an app or a web page on, write screen <n> right before \
open_app: the app or the browser opens there, even if it is already open on another screen."
        );
        assert_eq!(some.numbers(), "1 and 2");
        assert_eq!(some.current().monitor.id, "main");
        // With the pointer on one of those, it starts on the first it may use.
        *several.here.lock().unwrap() = "left".into();
        let other = stage(&several);
        assert_eq!(other.number(), 1);
        assert!(other.intro().contains(" The pointer is on the left one. Commands act on screen 1."), "{}", other.intro());
        // With only one left, there is nothing to choose.
        several.hide("right");
        assert_eq!(
            stage(&several).intro(),
            "The user has 3 screens, and you may use only the middle one. The left and right ones are off limits: you cannot see \
them. The pointer is on the left one."
        );
        several.hide("main");
        assert!(Stage::new(several.screens(), None).is_none());
    }

    #[test]
    fn a_line_changes_the_screen_and_the_image_its_points_are_from() {
        let several = Several::three();
        let mut stage = stage(&several);
        assert_eq!((stage.number(), stage.is_chosen()), (2, false));
        // It has not seen any of them yet.
        assert_eq!(stage.choose(3), Choice::Unseen);
        assert_eq!(stage.number(), 3);
        let image = several.one("left").frame();
        show(&mut stage, 1, &image, 70.0);
        assert_eq!(stage.choose(1), Choice::Seen(image, 70.0));
        assert_eq!((stage.number(), stage.is_chosen()), (1, true));
        for n in [0, 4] {
            assert_eq!(stage.choose(n), Choice::Missing);
        }
        assert_eq!(stage.number(), 1);
    }

    #[test]
    fn a_screen_is_named_by_its_number_its_place_or_both() {
        let stage = stage(&Several::three());
        assert_eq!(["2", "middle", "2 middle", "3", "right"].map(|words| stage.find(words)), [2, 2, 2, 3, 3]);
        assert_eq!(["3 left", "0", "4", "12", "", "top", "3 is loading"].map(|words| stage.find(words)), [0; 7]);
        // Two that show the same are in the same place: that does not tell which one.
        let twins = Several::with(["a", "b"].map(|id| OneScreen::new(id, Rect::new(0.0, 0.0, 400.0, 200.0), 1.0)).into(), "a");
        let twins = Stage::new(twins.screens(), Some("a")).unwrap();
        assert_eq!(twins.views[0].place, twins.views[1].place);
        assert_eq!([twins.find(&twins.views[0].place), twins.find("2")], [0, 2]);
    }

    #[test]
    fn an_app_opens_on_the_screen_that_was_written_right_before_it() {
        let several = Several::three();
        let mut stage = stage(&several);
        let usual = OpenOn::Usual;
        assert_eq!(stage.open_at(&usual), None);
        let right = Some(OpenAt { display: several.one("right").monitor.rect, is_asked: true });
        stage.choose(3);
        assert_eq!(stage.open_at(&usual), right);
        // It says more than the setting does.
        assert_eq!(stage.open_at(&OpenOn::Screen("left".into())), right);
        // It chose that screen for a click, and now it opens something: that is not where the user wants it.
        stage.has_acted();
        assert!(stage.is_chosen());
        assert_eq!(stage.open_at(&usual), None);
        // There is no such screen, and the user asks for something else.
        stage.choose(7);
        assert_eq!(stage.open_at(&usual), None);
        stage.choose(3);
        stage.introduce(Some("main"));
        assert_eq!(stage.open_at(&usual), None);
        // The work went to another one before it opened anything.
        stage.choose(3);
        assert!(stage.follow(Some(&window(2, -390.0, 10.0)), Some("mail"), Acted::No));
        assert_eq!(stage.open_at(&usual), None);
    }

    #[test]
    fn by_default_apps_open_where_the_setting_says() {
        let several = Several::three();
        let on = |id: &str| Some(OpenAt { display: several.one(id).monitor.rect, is_asked: false });
        let named = |id: &str| OpenOn::Screen(id.into());
        assert_eq!(stage(&several).open_at(&named("LEFT")), on("left"));
        assert_eq!(stage(&several).open_at(&OpenOn::Pointer), on("main"));
        // One that is not plugged in now, or that it may not see: as always.
        assert_eq!(stage(&several).open_at(&named("projector")), None);
        several.hide("left");
        assert_eq!(stage(&several).open_at(&named("left")), None);
        *several.here.lock().unwrap() = "left".into();
        assert_eq!(stage(&several).open_at(&OpenOn::Pointer), None);
    }

    #[test]
    fn without_its_images_it_has_to_look_again() {
        let several = Several::three();
        let mut stage = stage(&several);
        for (n, id) in [(1, "left"), (2, "main"), (3, "right")] {
            show(&mut stage, n, &several.one(id).frame(), 0.0);
        }
        stage.choose(3);
        stage.forget_images();
        assert_eq!(stage.choose(1), Choice::Unseen);
        assert!(stage.images().is_empty());
        let right = several.one("right").frame();
        show(&mut stage, 3, &right, 5.0);
        assert_eq!(stage.images(), [(right, 5.0)]);
    }

    #[test]
    fn when_a_request_had_to_start_over_only_its_own_images_are_left() {
        let several = Several::three();
        let mut stage = stage(&several);
        let here = several.one("main").frame();
        stage.look_around(now_ms(), 300.0, &|| false);
        stage.pictures(&here, 1_000.0);
        // That one carried all of them.
        stage.forget_older();
        assert_eq!(stage.images().len(), 3);
        stage.pictures(&here, 2_000.0);
        // It has those of the others since the first one.
        assert_eq!(stage.choose(1), Choice::Seen(several.one("left").frame(), 1_000.0));
        stage.forget_older();
        assert_eq!(stage.images(), [(here, 2_000.0)]);
        assert_eq!(stage.choose(3), Choice::Unseen);
    }

    #[test]
    fn it_goes_where_the_window_in_front_went() {
        let mut stage = stage(&Several::three());
        stage.note_front(Some(&window(1, 10.0, 10.0)));
        // The same window in the same place: whatever was done, it stays.
        assert!(!stage.follow(Some(&window(1, 10.0, 10.0)), Some("notes"), Acted::Pointer));
        assert_eq!(stage.take_notice(), "");
        // Another one, on another monitor.
        assert!(stage.follow(Some(&window(2, 420.0, 10.0)), Some("whatsapp"), Acted::Pointer));
        assert_eq!((stage.number(), stage.take_notice().as_str()), (3, "whatsapp is on screen 3 (right). "));
        assert_eq!(stage.take_notice(), "");
        // The same window, that jumped to where the user had it.
        assert!(stage.follow(Some(&window(2, -390.0, 10.0)), None, Acted::No));
        assert_eq!((stage.number(), stage.take_notice().as_str()), (1, "The window in front is on screen 1 (left). "));
        // Minimized or closed: nobody knows, so it does not move.
        assert!(!stage.follow(None, None, Acted::Pointer));
        assert!(!stage.follow(Some(&window(3, -30_000.0, -30_000.0)), None, Acted::Pointer));
        assert_eq!(stage.number(), 1);
    }

    #[test]
    fn a_click_elsewhere_that_does_not_move_the_keyboard_stays_there_and_a_key_does_not() {
        let mut stage = stage(&Several::three());
        let notes = window(1, 10.0, 10.0);
        stage.note_front(Some(&notes));
        stage.choose(3);
        // The wheel over a window of another screen: the front one is still the same.
        assert!(!stage.follow(Some(&notes), Some("notes"), Acted::Pointer));
        assert_eq!(stage.number(), 3);
        assert!(stage.is_chosen());
        // What was typed went to the window in front: that is where it shows.
        assert!(stage.follow(Some(&notes), Some("notes"), Acted::Keys));
        assert_eq!((stage.number(), stage.take_notice().as_str()), (2, "notes is on screen 2 (middle). "));
        assert!(!stage.is_chosen());
    }

    #[test]
    fn if_it_asked_to_see_a_screen_it_sees_that_one() {
        let mut stage = stage(&Several::three());
        stage.note_front(Some(&window(1, 10.0, 10.0)));
        stage.choose(3);
        assert!(!stage.follow(Some(&window(2, -390.0, 10.0)), Some("mail"), Acted::Chose));
        assert_eq!((stage.number(), stage.take_notice().as_str()), (3, "mail is in front now, on screen 1 (left). "));
    }

    #[test]
    fn it_does_not_follow_a_window_to_a_screen_that_is_off_limits() {
        let several = Several::three();
        several.hide("right");
        let mut stage = stage(&several);
        stage.note_front(Some(&window(1, 10.0, 10.0)));
        assert!(!stage.follow(Some(&window(2, 420.0, 10.0)), Some("bank"), Acted::Keys));
        assert_eq!((stage.number(), stage.take_notice().as_str()), (2, "bank is on the right screen, which is off limits. "));
        // It is said once.
        assert!(!stage.follow(Some(&window(2, 420.0, 10.0)), Some("bank"), Acted::Keys));
        assert_eq!(stage.take_notice(), "");
    }

    #[test]
    fn it_says_where_the_window_in_front_is() {
        let several = Several::three();
        several.hide("right");
        let mut stage = stage(&several);
        assert_eq!(stage.front_note(Some(&window(1, 10.0, 10.0))), ", on screen 2");
        assert_eq!(stage.front_note(Some(&window(1, 420.0, 10.0))), ", on a screen that is off limits");
        assert_eq!(stage.front_note(Some(&window(1, 9_000.0, 10.0))), "");
        assert_eq!(stage.front_note(None), "");
        // Once it knows where everything is, only if it is not the one it works on.
        stage.pictures(&several.one("main").frame(), 0.0);
        assert_eq!(stage.front_note(Some(&window(1, 10.0, 10.0))), "");
        assert_eq!(stage.front_note(Some(&window(1, -390.0, 10.0))), ", on screen 1");
    }

    #[test]
    fn it_takes_an_image_of_each_of_the_others_until_they_are_shown() {
        let several = Several::three();
        let mut stage = stage(&several);
        assert!(stage.shows_all());
        let here = several.one("main").frame();
        stage.look_around(now_ms(), 300.0, &|| false);
        let names: Vec<(String, u64)> = stage.pictures(&here, 5.0).into_iter().map(|(name, f)| (name, f.id)).collect();
        assert_eq!(
            names,
            [
                ("Screen 1 (left)".to_string(), several.one("left").frame().id),
                ("Screen 2 (middle)".to_string(), here.id),
                ("Screen 3 (right)".to_string(), several.one("right").frame().id),
            ]
        );
        // They were shown: the model has them, and from there only the current one goes.
        assert!(!stage.shows_all());
        assert_eq!(stage.choose(3), Choice::Seen(several.one("right").frame(), 5.0));
        let there = several.one("right").frame();
        assert!(stage.pictures(&there, 6.0).is_empty());
        // A new order looks at all of them again, and says where the user is now.
        stage.introduce(Some("left"));
        assert!(stage.shows_all());
        assert!(stage.intro().contains(" The pointer is on screen 1. Commands act on screen 3. "), "{}", stage.intro());
    }

    #[test]
    fn the_images_of_the_others_are_compressed_while_the_request_is_prepared() {
        let several = Several::three();
        let mut stage = stage(&several);
        stage.look_around(now_ms(), 300.0, &|| false);
        let is_ready = |id: &str| several.one(id).frame().jpeg.get().is_some();
        let until = now_ms() + 2_000.0;
        while !(is_ready("left") && is_ready("right")) {
            assert!(now_ms() < until, "nobody has started with them");
            sleep_ms(5.0);
        }
        assert!(!is_ready("main"), "the current one is made with the request");
    }

    #[test]
    fn a_screen_without_an_image_yet_is_left_out() {
        let several = Several::three();
        *several.one("left").image.lock().unwrap() = None;
        let mut stage = stage(&several);
        let start = now_ms();
        stage.look_around(start, 60.0, &|| false);
        assert!(now_ms() - start < 1_000.0);
        let here = several.one("main").frame();
        let names: Vec<String> = stage.pictures(&here, 0.0).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Screen 2 (middle)", "Screen 3 (right)"]);
        // It has to look at it before acting there.
        assert_eq!(stage.choose(1), Choice::Unseen);
    }

    #[test]
    fn the_images_of_the_others_are_from_now() {
        let several = Several::three();
        let mut stage = stage(&several);
        let old = several.one("left").frame();
        several.one("left").sleep();
        several.one("left").paint(0.0, 1.0, 0);
        // This one does not start again: an image from before is worse than none.
        several.one("right").sleep();
        several.one("right").is_stuck.store(true, std::sync::atomic::Ordering::SeqCst);
        stage.look_around(now_ms() - 250.0, 300.0, &|| false);
        let here = several.one("main").frame();
        assert_eq!(stage.outgoing(&here), [Rect::new(-400.0, -40.0, 400.0, 240.0), Rect::new(0.0, 0.0, 400.0, 200.0)]);
        let has = |stage: &Stage| stage.last_images(&here).into_iter().map(|(n, _, last)| (n, last.map(|(f, is_new)| (f.id, is_new)))).collect::<Vec<_>>();
        let of = |id: &str, is_new: bool| Some((several.one(id).frame().id, is_new));
        assert_eq!(has(&stage), [(1, of("left", true)), (2, of("main", true)), (3, None)]);
        let sent = stage.pictures(&here, 0.0);
        assert_eq!(has(&stage), [(1, of("left", false)), (2, of("main", true)), (3, None)], "from now on, only the one it works on");
        assert_eq!(sent.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["Screen 1 (left)", "Screen 2 (middle)"]);
        assert_ne!(sent[0].1.id, old.id);
        assert_eq!(stage.outgoing(&here), [here.geometry.display]);
    }

    #[test]
    fn it_knows_how_the_points_of_each_screen_are_converted() {
        let several = Several::three();
        let mut stage = stage(&several);
        let sizes = |stage: &Stage| stage.geometries().iter().map(|(n, g)| (*n, g.width, g.height)).collect::<Vec<_>>();
        // Before it has any image, it is as they will be: a big monitor is made smaller for the model.
        assert_eq!(sizes(&stage), [(1, 800, 480), (2, 400, 200), (3, 300, 450)]);
        let image = several.one("right").frame();
        show(&mut stage, 3, &image, 0.0);
        assert_eq!(stage.geometries()[2], (3, image.geometry));
    }

    #[test]
    fn the_only_screen_it_may_see_goes_alone() {
        let several = Several::three();
        several.hide("left");
        several.hide("right");
        let mut stage = stage(&several);
        assert!(!stage.shows_all());
        let here = several.one("main").frame();
        assert!(stage.pictures(&here, 9.0).is_empty());
        assert_eq!(stage.choose(1), Choice::Seen(here, 9.0));
    }

    #[test]
    fn it_notices_when_the_monitors_change() {
        let several = Several::three();
        let stage = stage(&several);
        assert!(stage.is_still(&several.screens()));
        several.hide("left");
        assert!(!stage.is_still(&several.screens()));
        several.hidden.lock().unwrap().clear();
        several.unplug("left");
        assert!(!stage.is_still(&several.screens()));
        several.unplug("right");
        assert!(!stage.is_still(&several.screens()));
        // The same ones, but one was moved to the other side.
        let moved = row(&["main", "left"]);
        let before = Stage::new(row(&["left", "main"]).screens(), None).unwrap();
        assert!(!before.is_still(&moved.screens()));
        // In the same place, but with another resolution: its capture is another one.
        let at = |density| {
            let one = |id, x, density| OneScreen::new(id, Rect::new(x, 0.0, 400.0, 200.0), density);
            Several::with(vec![one("a", 0.0, density), one("b", 400.0, 1.0)], "a").screens()
        };
        assert!(!Stage::new(at(1.0), None).unwrap().is_still(&at(2.0)));
    }

    #[test]
    fn after_a_change_it_goes_on_where_it_was() {
        let several = Several::three();
        let mut before = stage(&several);
        before.choose(3);
        several.unplug("left");
        let mut after = before.moved_to(several.screens(), Some("main")).unwrap();
        assert_eq!((after.number(), after.current().monitor.id.as_str()), (2, "right"));
        // The model has to see them all again, with their new numbers.
        assert!(after.images().is_empty() && after.shows_all());
        assert!(after.follow(Some(&window(9, 10.0, 10.0)), Some("mail"), Acted::No));
        assert_eq!(after.take_notice(), "The screens changed. mail is on screen 1 (left). ");
        assert_eq!(after.take_notice(), "");
        // The one it was on is gone: where the user is.
        let mut there = row(&["a", "b", "c"]);
        let mut before = Stage::new(there.screens(), Some("a")).unwrap();
        before.choose(3);
        there = row(&["a", "b"]);
        assert_eq!(before.moved_to(there.screens(), Some("b")).unwrap().number(), 2);
    }
}
