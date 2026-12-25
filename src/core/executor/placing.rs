//! With several monitors: the window of an app that has just been opened gets the keyboard wherever it comes up and, if the app
//! was asked to open on one of them, it ends up there, also if it comes up late or somewhere else.

use super::*;

/// How long the new windows of the app go on being looked after: a browser that starts from nothing takes some seconds, and it
/// can ask first which profile to use.
const PLACING_MS: f64 = 15_000.0;
/// While the one in front is a window that the app already had, how long a new one can still take to open.
const NEW_WINDOW_MS: f64 = 1_000.0;
/// The same, if opening the app is what brought that window to the front: it is what an app with a single window does.
const RAISED_MS: f64 = 300.0;
/// The same, if nothing of the app has come to the front.
const NOTHING_MS: f64 = 1_400.0;
/// How long a window can take to be on the other monitor: the one of an app that is still starting does not listen at once.
const MOVE_MS: f64 = 1_500.0;
/// How long to wait before asking again a window that could not be moved.
const ASK_AGAIN_MS: f64 = 50.0;

/// What became of the window of an app that had to be on a monitor. For the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    /// It was already there.
    There,
    Moved,
    /// It is a window it already had, and nobody asked to move it.
    Left,
    /// The system did not move it.
    Stuck,
}

impl Placed {
    pub fn code(self) -> &'static str {
        match self {
            Placed::There => "there",
            Placed::Moved => "moved",
            Placed::Left => "left",
            Placed::Stuck => "stuck",
        }
    }
}

pub(super) struct Placing {
    /// As the model called it.
    name: String,
    app: AppLaunch,
    /// The turn it was asked for in.
    run: u64,
    /// None: wherever it opens.
    at: Option<OpenAt>,
    /// The windows there were before, and the ones that have already been taken care of.
    known: HashSet<u64>,
    /// The ones that were already on the monitor where it is launched and are of other apps, as far as is known.
    others: HashSet<u64>,
    /// The one that was in front.
    front: Option<u64>,
    started: f64,
    /// Until when it is worth waiting for something of the app to come to the front by itself.
    nothing_until: f64,
    /// Since when the one in front is one that the app already had.
    known_since: Option<f64>,
    /// One of its windows has already been taken care of.
    is_settled: bool,
}

impl Placing {
    /// `place` is the monitor where it is launched, if it is not left to the system.
    pub(super) fn new(
        name: &str,
        app: AppLaunch,
        run: u64,
        at: Option<OpenAt>,
        place: Option<Rect>,
        desktop: &dyn Desktop,
    ) -> Placing {
        let windows = desktop.windows();
        let mut known: HashSet<u64> = windows.iter().map(|w| w.id).collect();
        // If nobody asked to move the ones it has, it has to be known which ones those are.
        if at.is_some_and(|at| !at.is_asked) {
            known.extend(desktop.out_of_view(&app));
        }
        let own: Vec<Pid> = windows.iter().filter(|w| [app.window, app.only].contains(&Some(w.id))).map(|w| w.pid).collect();
        let middle = |r: &Rect| Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0);
        let is_there = |w: &WindowStamp| place.is_some_and(|place| place.contains(middle(&w.bounds)));
        let others = windows.iter().filter(|w| is_there(w) && !own.contains(&w.pid)).map(|w| w.id).collect();
        let started = now_ms();
        Placing {
            name: name.to_string(),
            app,
            run,
            at,
            known,
            others,
            front: desktop.front_window().map(|w| w.id),
            started,
            nothing_until: started + NOTHING_MS,
            known_since: None,
            is_settled: false,
        }
    }

    fn is_over(&self) -> bool {
        now_ms() - self.started > PLACING_MS
    }

    /// The app has to be on a given monitor.
    pub(super) fn has_place(&self) -> bool {
        self.at.is_some()
    }

    /// Where this app has to be, if it is the one that was asked for and it has not come up yet.
    pub(super) fn still_opening(&self, name: &str) -> Option<OpenAt> {
        self.at.filter(|_| !self.is_settled && !self.is_over() && self.name.eq_ignore_ascii_case(name))
    }

    /// The window in front is of the app. If somebody wants it on a monitor, the one that was already in front only counts if it is
    /// known to be its own: by the title, a page about WordPress can be Word. The same goes for the ones that were already on the
    /// monitor where it is launched, because going there can bring such a page to the front.
    pub(super) fn is_in_front(&self, desktop: &dyn Desktop) -> bool {
        let front = desktop.front_window().map(|w| w.id);
        let is_known = |window: Option<u64>| window == self.app.window || window == self.app.only;
        let may_be_another = self.at.is_some_and(|at| at.is_asked) && self.front.is_some() && !is_known(self.front);
        let is_another = (may_be_another && front == self.front) || front.is_some_and(|id| self.others.contains(&id));
        desktop.is_in_front(&self.app) && !is_another
    }

    /// This window is what opening the app had to bring.
    fn is_the_one(&self, window: u64) -> bool {
        !self.known.contains(&window) || (!self.is_settled && self.app.window == Some(window))
    }

    /// With this window of the app in front: it has to be where it opens, or wherever it is. None if another one can still come.
    fn may_move(&mut self, window: u64, is_asked: bool) -> Option<bool> {
        if self.is_the_one(window) {
            return Some(true);
        }
        if self.is_settled {
            return None;
        }
        let now = now_ms();
        let patience = if self.front == Some(window) { NEW_WINDOW_MS } else { RAISED_MS };
        (now - *self.known_since.get_or_insert(now) >= patience).then_some(is_asked)
    }

    /// Somebody wants the app on this monitor and it does not open another window: the one it has is the only one.
    fn only_window(&self) -> Option<(u64, Rect)> {
        let at = self.at.filter(|at| at.is_asked && !self.is_settled && now_ms() >= self.nothing_until)?;
        Some((self.app.only?, at.display))
    }
}

impl Executor {
    /// Looks after the window of the app that is opening, once it has come up: it gets the keyboard and, if it has to be on a
    /// given monitor, it is taken there. None while it has not come up, or if it does not have to be anywhere.
    pub fn place_opened(&mut self) -> Option<Placed> {
        let placing = self.placing.as_mut()?;
        if placing.is_over() {
            self.placing = None;
            return None;
        }
        if !placing.is_settled {
            self.desktop.bring_new(&placing.app, &placing.known);
        } else if !placing.has_place() {
            return None;
        }
        if !placing.is_in_front(&*self.desktop) {
            let (window, display) = placing.only_window()?;
            let has_moved = self.take_to(window, display);
            let placing = self.placing.as_mut()?;
            // It can get there without the keyboard, and what comes next is for it: it is asked again.
            if has_moved && !placing.is_in_front(&*self.desktop) {
                placing.app.window = Some(window);
                placing.nothing_until = now_ms() + ASK_AGAIN_MS;
                return None;
            }
            placing.is_settled = true;
            return Some(if has_moved { Placed::Moved } else { Placed::Stuck });
        }
        let window = self.desktop.front_window()?;
        let Some(OpenAt { display, is_asked }) = placing.at else {
            placing.is_settled = placing.is_the_one(window.id);
            return None;
        };
        let may_move = placing.may_move(window.id, is_asked)?;
        placing.known.insert(window.id);
        placing.is_settled = true;
        Some(if self.is_on(&window, display) {
            Placed::There
        } else if !may_move {
            Placed::Left
        } else if self.take_to(window.id, display) {
            Placed::Moved
        } else {
            Placed::Stuck
        })
    }

    /// Opening the app has left another window in front, or the same one on another monitor.
    pub(super) fn has_another_window(&self) -> bool {
        self.placing.as_ref().is_some_and(|placing| {
            self.placed == Some(Placed::Moved) || self.desktop.front_window().map(|w| w.id) != placing.front
        })
    }

    fn is_on(&self, window: &WindowStamp, display: Rect) -> bool {
        let rects: Vec<Rect> = self.frames.screens().iter().map(|s| s.monitor.rect).collect();
        holding(&rects, &window.bounds).is_some_and(|at| rects[at] == display)
    }

    /// The user stopped the order, or took over, since the app was asked for. New words do neither. Once they know that it is done,
    /// what they do stops nothing, but the computer is theirs again.
    fn is_called_off(&self) -> bool {
        self.placing.as_ref().is_some_and(|placing| self.gate.was_stopped_since(placing.run)) || (self.is_handed_over)()
    }

    /// False if the system does not move it, or if the user calls it off while it is asked to. New words do not leave it halfway:
    /// the order goes on with them, and the next image is of where it is.
    fn take_to(&self, window: u64, display: Rect) -> bool {
        let until = now_ms() + MOVE_MS;
        let mut has_listened = false;
        loop {
            has_listened = has_listened || self.desktop.move_window(window, display).is_ok();
            if self.desktop.windows().iter().any(|w| w.id == window && self.is_on(w, display)) {
                return true;
            }
            if now_ms() >= until {
                return false;
            }
            sleep_ms(if has_listened { 10.0 } else { ASK_AGAIN_MS });
            // Right before asking again: they can take the mouse while it waits.
            if self.is_called_off() {
                return false;
            }
        }
    }
}
