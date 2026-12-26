//! The capsule, as it is on the three systems: at rest, a circle with only the drop; when there is something to say, a pill that
//! says it, with the key that stops it. Here are its measures, its colours by day and by night, when it opens and closes, and how
//! it is painted. The letters are of each system, and so are its window and its menu.

use crate::app::Screen;
use crate::companion::{self, Companion, GateState, Picture};
use crate::core::geometry::Rect;
use crate::locale::ui;
use crate::run::hud::Tone;

/// «Done» stays for a while, then goes back to «Ready».
pub const DONE_MS: f64 = 5_000.0;
/// What it says at rest, before it closes.
const HINT_MS: f64 = 5_000.0;
/// And how long it takes to close when the pointer leaves it.
const LEAVE_MS: f64 = 600.0;

/// How wide it is, and how wide when what it says does not fit there in two lines. Only these two: it does not shake with each word.
const NARROW: f64 = 340.0;
pub const WIDE: f64 = 440.0;
const LOW: f64 = 56.0;
/// The circle at rest, and the one of the dot that takes the place of a hidden drop.
const CIRCLE: f64 = 50.0;
const DOT_CIRCLE: f64 = 32.0;
pub const DOT: f64 = 10.0;
const LEFT: f64 = 9.0;
const RIGHT: f64 = 14.0;
/// Over the letters and under them.
const AIR: f64 = 8.0;
const GAP: f64 = 10.0;
pub const TITLE_H: f64 = 19.0;
pub const DETAIL_H: f64 = 17.0;
const MAX_LINES: f64 = 6.0;
const KEY_H: f64 = 26.0;
/// At each side of the name of the key.
pub const KEY_PAD: f64 = 9.0;

/// The size of the letters.
pub const TITLE_EM: f64 = 14.5;
pub const DETAIL_EM: f64 = 13.0;
pub const KEY_EM: f64 = 12.0;
/// The key that stops a task, and it is written like that on all of them.
pub const KEY: &str = "Esc";

/// Around the pill, for its shadow: at each side, over it and under it.
pub const SHADE: (f64, f64, f64) = (7.0, 5.0, 9.0);

/// What the capsule displays.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub title: String,
    pub detail: Option<String>,
    /// There is nothing to say: after a while only the drop is left.
    pub rests: bool,
    /// What it says then with the pointer on it.
    pub hint: String,
    pub tone: Tone,
    pub hands_free: bool,
    pub active: bool,
    pub resumable: bool,
    pub gate: GateState,
    pub companion: Companion,
    /// The custom cursor, for its place in the menu. None where there is none.
    pub cursor: Option<bool>,
    /// `max_steps`, for the menu.
    pub max_turns: usize,
    /// The whole app is on hold.
    pub paused: bool,
    /// The monitor where it goes.
    pub display: Rect,
}

impl View {
    /// Before the app can say anything.
    pub fn starting(companion: Companion, cursor: Option<bool>, max_turns: usize, display: Rect) -> View {
        View {
            title: ui().text("Starting", "Arrancando").into(),
            detail: None,
            rests: false,
            hint: String::new(),
            tone: Tone::Neutral,
            hands_free: false,
            active: false,
            resumable: false,
            gate: GateState::Idle,
            companion,
            cursor,
            max_turns,
            paused: false,
            display,
        }
    }

    pub fn of(screen: Screen, display: Rect) -> View {
        View {
            title: screen.title,
            detail: screen.detail,
            rests: screen.rests,
            hint: screen.hint,
            tone: screen.tone,
            hands_free: screen.hands_free,
            active: screen.active,
            resumable: screen.resumable,
            gate: screen.gate,
            companion: screen.companion,
            cursor: screen.cursor,
            max_turns: screen.max_turns,
            paused: screen.paused,
            display,
        }
    }

    /// «Done» has been on screen long enough: back to «Ready», at rest, or to «Listening» if the microphone of hands-free is still open.
    pub fn back_to_ready(&mut self) {
        if self.tone == Tone::Success {
            let hears = self.gate == GateState::Voice;
            self.title = if hears { ui().text("Listening", "Escuchando") } else { ui().ready() }.into();
            self.detail = None;
            (self.rests, self.active) = (!hears, hears);
            self.tone = if hears { Tone::Accent } else { Tone::Neutral };
            self.gate = if hears { GateState::Voice } else { GateState::Idle };
        }
    }

    /// What it says under its title.
    pub fn says(&self, pointed: bool) -> Option<&str> {
        if self.rests && pointed { Some(self.hint.as_str()) } else { self.detail.as_deref() }.filter(|text| !text.is_empty())
    }
}

/// When it is open and when it is only the drop.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rest {
    rests: bool,
    /// The pointer is on it.
    pointed: bool,
    /// It has been: what it says for that stays until it closes.
    was_pointed: bool,
    until: f64,
}

impl Rest {
    pub fn of(view: &View, now: f64) -> Rest {
        Rest { rests: view.rests, pointed: false, was_pointed: false, until: now + HINT_MS }
    }

    /// It says something else.
    pub fn view(&mut self, before: &View, view: &View, now: f64) {
        self.rests = view.rests;
        if view.detail.is_none() {
            self.until = now;
        } else if !before.rests || before.detail != view.detail {
            self.until = now + HINT_MS;
            self.was_pointed = self.pointed;
        }
    }

    /// The pointer comes to it, or leaves. Returns whether that is new.
    pub fn point(&mut self, pointed: bool, now: f64) -> bool {
        if self.pointed == pointed {
            return false;
        }
        if !pointed {
            self.until = self.until.max(now + LEAVE_MS);
        }
        (self.pointed, self.was_pointed) = (pointed, true);
        true
    }

    pub fn is_open(&self, now: f64) -> bool {
        !self.rests || self.pointed || now < self.until
    }

    /// Whether it says how it is used, for whoever has the pointer on it.
    pub fn hints(&self, now: f64) -> bool {
        self.pointed || self.was_pointed && now < self.until
    }

    /// When it closes by itself, if it has to.
    pub fn closes_at(&self, now: f64) -> Option<f64> {
        (self.rests && !self.pointed && now < self.until).then_some(self.until)
    }
}

/// What it says and whether it is open, which change together. Whoever has something to tell leaves it here, and does not wait for the
/// one that paints it.
pub struct Said {
    pub view: View,
    rest: Rest,
    /// Its menu is open, and so is it.
    pub menu: bool,
}

impl Said {
    pub fn new(view: View, now: f64) -> Said {
        Said { rest: Rest::of(&view, now), view, menu: false }
    }

    /// It says something else. Returns whether it does.
    pub fn say(&mut self, change: impl FnOnce(&mut View), now: f64) -> bool {
        let before = self.view.clone();
        change(&mut self.view);
        let is_new = before != self.view;
        if is_new {
            self.rest.view(&before, &self.view, now);
        }
        is_new
    }

    /// The pointer comes to it, or leaves. Returns whether that is new.
    pub fn point(&mut self, pointed: bool, now: f64) -> bool {
        self.rest.point(pointed, now)
    }

    pub fn is_open(&self, now: f64) -> bool {
        self.menu || self.rest.is_open(now)
    }

    pub fn hints(&self, now: f64) -> bool {
        self.menu || self.rest.hints(now)
    }

    pub fn closes_at(&self, now: f64) -> Option<f64> {
        self.rest.closes_at(now).filter(|_| !self.menu)
    }
}

/// Where each thing goes, in points from its corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub w: f64,
    pub h: f64,
    /// The square of the drop, or the one of the dot that takes its place.
    pub sign: Rect,
    /// None at rest: there are no letters.
    pub title: Option<Rect>,
    pub detail: Option<Rect>,
    pub key: Option<Rect>,
}

impl Plan {
    /// Only the drop.
    pub fn closed(companion: Companion) -> Plan {
        let (w, side) = if companion.shown() { (CIRCLE, companion::SIZE) } else { (DOT_CIRCLE, DOT) };
        let at = (w - side) / 2.0;
        Plan { w, h: w, sign: Rect::new(at, at, side, side), title: None, detail: None, key: None }
    }

    /// With letters. `key` is the width of the name of the key, if a task can be stopped, `line` is how high each line of the detail is
    /// on this system, and `tall` says how high all of it is in a width: 0 if there is none.
    pub fn open(companion: Companion, key: Option<f64>, line: f64, mut tall: impl FnMut(f64) -> f64) -> Plan {
        let (lead, side) = if companion.shown() { (LEFT, companion::SIZE) } else { (LEFT + GAP, DOT) };
        let left = lead + side + GAP;
        let key_w = key.map_or(0.0, |w| w + 2.0 * KEY_PAD);
        let room = |w: f64| w - left - RIGHT - if key.is_some() { key_w + GAP } else { 0.0 };
        let mut w = NARROW;
        let mut detail = tall(room(w));
        if detail > 2.5 * line {
            w = WIDE;
            detail = tall(room(w));
        }
        let detail = detail.min(MAX_LINES * line);
        let h = (2.0 * AIR + TITLE_H + detail).max(LOW).ceil();
        let top = (h - TITLE_H - detail) / 2.0;
        // With a long answer the drop stays by its title.
        let middle = (h / 2.0).min(AIR + TITLE_H / 2.0 + companion::SIZE / 2.0);
        Plan {
            w,
            h,
            sign: Rect::new(lead, middle - side / 2.0, side, side),
            title: Some(Rect::new(left, top, room(w), TITLE_H)),
            detail: (detail > 0.0).then(|| Rect::new(left, top + TITLE_H, room(w), detail)),
            key: key.map(|_| Rect::new(w - RIGHT - key_w, middle - KEY_H / 2.0, key_w, KEY_H)),
        }
    }

    /// How round its corners are.
    pub fn round(&self) -> f64 {
        self.w.min(self.h).min(LOW) / 2.0
    }
}

/// White by day and dark by night, as the rest of the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Day,
    Night,
}

/// What it is painted with: a colour, and how opaque.
pub type Ink = ([u8; 3], f32);

impl Look {
    fn pick<T>(self, day: T, night: T) -> T {
        if self == Look::Day { day } else { night }
    }

    /// Nearly solid: nothing can blur what is behind on every system, and large letters would be read through the menu.
    pub fn paper(self) -> Ink {
        self.pick(([255, 255, 255], 0.985), ([27, 30, 37], 0.975))
    }

    pub fn ink(self) -> Ink {
        self.pick(([11, 13, 18], 1.0), ([245, 247, 250], 1.0))
    }

    /// The same ink, less seen: what is not the main thing.
    pub fn soft(self) -> Ink {
        (self.ink().0, 0.62)
    }

    /// And less: what cannot be chosen now.
    pub fn faint(self) -> Ink {
        (self.ink().0, 0.35)
    }

    /// Its edge, and the lines that part a menu.
    pub fn edge(self) -> Ink {
        self.pick(([11, 26, 58], 0.12), ([255, 255, 255], 0.17))
    }

    /// The key, and what the pointer is on.
    pub fn key(self) -> Ink {
        self.pick(([11, 13, 18], 0.055), ([255, 255, 255], 0.1))
    }

    fn shadow(self) -> Ink {
        self.pick(([11, 26, 58], 0.2), ([0, 0, 0], 0.45))
    }
}

/// The dot that takes the place of a hidden drop: its colour is the only sign of the state that is left.
pub fn dot(tone: Tone) -> Ink {
    let color = match tone {
        Tone::Neutral => [142, 142, 147],
        Tone::Accent => companion::BLUE,
        Tone::Warning => [255, 159, 10],
        Tone::Success => [48, 209, 88],
        Tone::Danger => [255, 69, 58],
    };
    (color, 1.0)
}

// --- Drawing ------------------------------------------------------------------------------------------------------

/// A pixel rectangle on the canvas: x, y, width, and height.
pub type PixelRect = (usize, usize, usize, usize);

/// Red, green, blue and how opaque, the colours times that.
#[derive(Clone)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    pub fn blend(&mut self, x: i32, y: i32, (color, alpha): Ink) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h || alpha <= 0.0 {
            return;
        }
        let color = color.map(|c| f32::from(c) / 255.0);
        companion::over(&mut self.px[y as usize * self.w + x as usize], color, alpha.min(1.0));
    }

    /// Paints by how far each pixel is from the edge of a rounded rectangle: negative inside.
    fn around(&mut self, r: Rect, round: f64, ink: Ink, reach: f64, seen: impl Fn(f32) -> f32) {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for y in (r.y - reach).floor() as i32..(r.y + r.h + reach).ceil() as i32 {
            for x in (r.x - reach).floor() as i32..(r.x + r.w + reach).ceil() as i32 {
                let dx = (f64::from(x) + 0.5 - cx).abs() - r.w / 2.0 + round;
                let dy = (f64::from(y) + 0.5 - cy).abs() - r.h / 2.0 + round;
                let far = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - round;
                self.blend(x, y, (ink.0, ink.1 * seen(far as f32)));
            }
        }
    }

    /// A rounded rectangle, in pixels.
    pub fn rounded(&mut self, r: Rect, round: f64, ink: Ink) {
        self.around(r, round, ink, 0.0, |far| (0.5 - far).clamp(0.0, 1.0));
    }

    /// The paper of the pill, with its shadow under it and its edge.
    pub fn paper(&mut self, r: Rect, round: f64, look: Look, s: f64) {
        let blur = (3.2 * s) as f32;
        let under = Rect::new(r.x, r.y + 2.0 * s, r.w, r.h);
        self.around(under, round, look.shadow(), 9.0 * s, |far| companion::soft(-far / blur));
        // What is seen through the paper is not its shadow.
        self.cut(r, round);
        self.rounded(r, round, look.paper());
        self.edge(r, round, look, s);
    }

    /// A line along the inside of its edge.
    pub fn edge(&mut self, r: Rect, round: f64, look: Look, s: f64) {
        let width = s.max(1.0) as f32;
        self.around(r, round, look.edge(), 0.0, |far| companion::line(far + width / 2.0, width));
    }

    /// Takes away what there is in a rounded rectangle.
    fn cut(&mut self, r: Rect, round: f64) {
        let mut hole = Canvas::new(self.w, self.h);
        hole.rounded(r, round, ([0; 3], 1.0));
        for (p, gone) in self.px.iter_mut().zip(&hole.px) {
            *p = p.map(|v| v * (1.0 - gone[3]));
        }
    }

    /// The drop goes on top.
    pub fn put(&mut self, picture: &Picture) {
        let (x0, y0, w, h) = self.clip(picture);
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let from = (y as i32 - picture.top) as usize * picture.size + (x as i32 - picture.left) as usize;
                let (new, px) = (picture.px[from], &mut self.px[y * self.w + x]);
                for (v, n) in px.iter_mut().zip(new) {
                    *v = n + *v * (1.0 - new[3]);
                }
            }
        }
    }

    /// The square of a picture within the canvas.
    pub fn clip(&self, m: &Picture) -> PixelRect {
        let x0 = m.left.clamp(0, self.w as i32) as usize;
        let y0 = m.top.clamp(0, self.h as i32) as usize;
        let x1 = (m.left + m.size as i32).clamp(0, self.w as i32) as usize;
        let y1 = (m.top + m.size as i32).clamp(0, self.h as i32) as usize;
        (x0, y0, x1 - x0, y1 - y0)
    }

    /// Copies the contents of `base` back into `rect`, which is the same size.
    pub fn restore(&mut self, base: &Canvas, (x0, y0, w, h): PixelRect) {
        for y in y0..y0 + h {
            let row = y * self.w;
            self.px[row + x0..row + x0 + w].copy_from_slice(&base.px[row + x0..row + x0 + w]);
        }
    }

    /// As the systems want it, blue, green, red and how opaque, within a rectangle: the rest of `out` is untouched.
    pub fn write(&self, out: &mut [u8], (x0, y0, w, h): PixelRect) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = y * self.w + x;
                let p = self.px[i];
                out[i * 4..i * 4 + 4].copy_from_slice(&[p[2], p[1], p[0], p[3]].map(companion::byte));
            }
        }
    }

    fn whole(&self) -> PixelRect {
        (0, 0, self.w, self.h)
    }
}

/// What covers both.
fn joined(a: PixelRect, b: PixelRect) -> PixelRect {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
}

/// The capsule without its drop, and the last frame: each one only has to paint the drop.
pub struct Backdrop {
    canvas: Canvas,
    bytes: Vec<u8>,
    frame: Canvas,
    /// Where the drop of the last frame is.
    painted: Option<PixelRect>,
}

impl Backdrop {
    pub fn new(canvas: Canvas) -> Backdrop {
        let mut bytes = vec![0; canvas.w * canvas.h * 4];
        canvas.write(&mut bytes, canvas.whole());
        Backdrop { frame: canvas.clone(), canvas, bytes, painted: None }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.canvas.w, self.canvas.h)
    }

    /// The next frame, whole, into `out`: with its drop on top, if it is shown. Returns the only part that is not as in the last one.
    pub fn paint(&mut self, drop: Option<&Picture>, out: &mut [u8]) -> Option<PixelRect> {
        out.copy_from_slice(&self.bytes);
        let drop = drop?;
        let rect = self.frame.clip(drop);
        // The one of before could be bigger, with its waves: what is left of it goes away too.
        let all = self.painted.map_or(rect, |before| joined(before, rect));
        self.frame.restore(&self.canvas, all);
        self.frame.put(drop);
        self.frame.write(out, all);
        self.painted = Some(rect);
        Some(all)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn view(detail: Option<&str>) -> View {
        View {
            title: "Pensando".into(),
            detail: detail.map(str::to_string),
            rests: false,
            hint: "Mantén Ctrl derecho y habla".into(),
            tone: Tone::Accent,
            hands_free: true,
            active: true,
            resumable: false,
            gate: GateState::Thinking,
            companion: Companion::Moving,
            cursor: None,
            max_turns: 0,
            paused: false,
            display: Rect::new(0.0, 0.0, 1600.0, 900.0),
        }
    }

    fn ready() -> View {
        View { title: "Listo".into(), rests: true, active: false, gate: GateState::Idle, ..view(Some("Mantén Ctrl y habla")) }
    }

    /// Letters that are all the same width, to know how many lines there are.
    fn lines(text: usize) -> impl FnMut(f64) -> f64 {
        move |w| (text as f64 * 6.5 / w).ceil() * DETAIL_H
    }

    #[test]
    fn at_rest_only_the_drop_is_left_and_the_pointer_opens_it() {
        let ready = ready();
        let mut rest = Rest::of(&ready, 0.0);
        assert!(rest.is_open(HINT_MS - 1.0) && !rest.is_open(HINT_MS));
        assert_eq!((rest.closes_at(0.0), rest.closes_at(HINT_MS)), (Some(HINT_MS), None));
        // With the pointer on it, it is open as long as it is there, and it says how it is used.
        rest.point(true, 20_000.0);
        assert!(rest.is_open(90_000.0) && rest.closes_at(90_000.0).is_none());
        assert_eq!((ready.says(true), ready.says(false)), (Some("Mantén Ctrl derecho y habla"), Some("Mantén Ctrl y habla")));
        rest.point(false, 90_000.0);
        assert!(rest.is_open(90_100.0) && !rest.is_open(91_000.0));
        // A task opens it until it ends.
        let working = view(Some("«abre el informe»"));
        rest.view(&ready, &working, 100_000.0);
        assert!(rest.is_open(900_000.0) && rest.closes_at(100_000.0).is_none());
        assert_eq!(working.says(true), working.detail.as_deref());
        // The same view again does not open it.
        rest.view(&working, &ready, 200_000.0);
        rest.view(&ready, &View { hands_free: false, ..ready.clone() }, 202_000.0);
        assert!(!rest.is_open(200_000.0 + HINT_MS));
    }

    /// It said nothing for the last moment that it was open, and its title jumped to the middle.
    #[test]
    fn what_it_says_to_the_pointer_stays_until_it_closes() {
        let quiet = View { detail: None, ..ready() };
        let mut said = Said::new(quiet, -HINT_MS);
        let says = |said: &Said, now: f64| (said.is_open(now), said.view.says(said.hints(now)).map(str::to_string));
        let hint = Some("Mantén Ctrl derecho y habla".to_string());
        assert_eq!(says(&said, 1_000.0), (false, None));
        assert!(said.point(true, 1_000.0) && !said.point(true, 1_100.0));
        assert_eq!(says(&said, 1_100.0), (true, hint.clone()));
        assert!(said.point(false, 2_000.0));
        assert_eq!(says(&said, 2_000.0 + LEAVE_MS - 1.0), (true, hint));
        assert_eq!(says(&said, 2_000.0 + LEAVE_MS), (false, None));
        // What comes meanwhile is said, and not that.
        said.point(true, 3_000.0);
        said.point(false, 3_100.0);
        assert!(said.say(|v| v.detail = Some("La clave no vale".into()), 3_200.0));
        assert_eq!(says(&said, 3_300.0), (true, Some("La clave no vale".to_string())));
    }

    #[test]
    fn it_stays_open_with_its_menu() {
        let mut said = Said::new(ready(), 0.0);
        said.menu = true;
        assert!(said.is_open(900_000.0) && said.hints(900_000.0) && said.closes_at(1.0).is_none());
        said.menu = false;
        assert!(!said.is_open(900_000.0));
        // Nothing new is nothing to paint.
        assert!(!said.say(|_| {}, 900_000.0) && !said.say(View::back_to_ready, 900_000.0));
    }

    #[test]
    fn after_a_while_done_goes_back_to_the_drop() {
        let mut v = View { hands_free: false, active: false, ..view(Some("125 + 375 = 500")) };
        (v.tone, v.gate) = (Tone::Success, GateState::Happy);
        let done = v.clone();
        v.back_to_ready();
        assert_eq!((v.title.as_str(), v.detail.as_deref(), v.gate, v.rests), (ui().ready(), None, GateState::Idle, true));
        let mut rest = Rest::of(&done, 0.0);
        rest.view(&done, &v, 5_000.0);
        assert!(!rest.is_open(5_000.0), "it has nothing else to say");
        // A failure stays until something else happens.
        (v.title, v.tone, v.gate) = ("Failed".into(), Tone::Danger, GateState::Worried);
        v.back_to_ready();
        assert_eq!((v.title.as_str(), v.gate), ("Failed", GateState::Worried));
    }

    #[test]
    fn it_is_as_big_as_what_it_says_and_no_more() {
        let shown = Companion::Moving;
        let closed = Plan::closed(shown);
        assert_eq!((closed.w, closed.h, closed.round()), (50.0, 50.0, 25.0));
        assert_eq!((closed.title, closed.detail, closed.key), (None, None, None));
        // One line, two, and what does not fit in two: only two widths.
        let [none, one, two, more, long] = [0, 30, 60, 100, 2_000].map(|n| Plan::open(shown, None, DETAIL_H, lines(n)));
        assert_eq!([none.h, one.h, two.h], [56.0, 56.0, 69.0]);
        assert_eq!([none.w, one.w, two.w, more.w, long.w], [NARROW, NARROW, NARROW, WIDE, WIDE]);
        assert_eq!(long.h, 2.0 * AIR + TITLE_H + 6.0 * DETAIL_H);
        assert!(none.detail.is_none() && one.detail.is_some());
        // The drop is in the middle, and by the title when there is a lot to read.
        assert_eq!(one.sign.y, (56.0 - companion::SIZE) / 2.0);
        assert_eq!(long.sign.y, AIR + TITLE_H / 2.0);
        // Everything inside, and nothing over another thing.
        let with_key = [shown, Companion::Hidden].map(|shown| Plan::open(shown, Some(20.0), DETAIL_H, lines(60)));
        for plan in [none, one, two, more, long].into_iter().chain(with_key) {
            let title = plan.title.unwrap();
            assert!(plan.sign.x >= 0.0 && plan.sign.y >= 0.0 && plan.sign.max_x() < title.x, "{plan:?}");
            assert!(title.y >= AIR && plan.detail.is_none_or(|d| d.y >= title.max_y() && d.max_y() <= plan.h - AIR + 0.5), "{plan:?}");
            let end = plan.key.map_or(plan.w, |k| k.x);
            assert!(title.max_x() < end && plan.key.is_none_or(|k| k.max_x() < plan.w && k.y > 0.0 && k.max_y() < plan.h), "{plan:?}");
        }
        // Without the drop there is a dot, and the letters are closer.
        let hidden = Plan::open(Companion::Hidden, None, DETAIL_H, lines(30));
        assert!(hidden.title.unwrap().x < one.title.unwrap().x);
        assert_eq!(Plan::closed(Companion::Hidden).w, DOT_CIRCLE);
        // Where the letters are taller, six lines are still six, and two are still the narrow one.
        let tall = |text: usize| Plan::open(shown, None, 19.0, move |w| lines(text)(w) / DETAIL_H * 19.0);
        assert_eq!((tall(2_000).detail.unwrap().h, tall(60).w), (6.0 * 19.0, NARROW));
    }

    #[test]
    fn it_is_white_by_day_and_dark_by_night_with_a_soft_shadow_around() {
        let (side, top, bottom) = SHADE;
        for look in [Look::Day, Look::Night] {
            let s = 2.0;
            let plan = Plan::open(Companion::Moving, None, DETAIL_H, lines(30));
            let (w, h) = (((plan.w + 2.0 * side) * s) as usize, ((plan.h + top + bottom) * s) as usize);
            let mut c = Canvas::new(w, h);
            c.paper(Rect::new(side * s, top * s, plan.w * s, plan.h * s), plan.round() * s, look, s);
            let at = |x: usize, y: usize| c.px[y * w + x];
            let middle = at(w / 2, h / 2);
            // What is behind is not read through it, and the colour is not dirty with its shadow.
            assert!((middle[3] - look.paper().1).abs() < 1e-3 && middle[3] > 0.97, "{middle:?}");
            assert!((middle[0] / middle[3] - f32::from(look.paper().0[0]) / 255.0).abs() < 1e-3, "{middle:?}");
            // The shadow is under it, and it is gone before the edge of the window: nothing is cut.
            let under = at(w / 2, ((top + plan.h + 2.0) * s) as usize);
            assert!(under[3] > 0.05 && under[3] < 0.4, "{under:?}");
            let edge = (0..w).flat_map(|x| [at(x, 0), at(x, h - 1)]).chain((0..h).flat_map(|y| [at(0, y), at(w - 1, y)]));
            assert!(edge.map(|p| p[3]).fold(0.0, f32::max) < 0.02);
            // The letters are seen on their paper.
            let far = |a: [u8; 3], b: [u8; 3]| a[0].abs_diff(b[0]);
            assert!(far(look.ink().0, look.paper().0) > 200);
        }
    }

    #[test]
    fn a_frame_of_the_drop_only_touches_its_square() {
        let mut c = Canvas::new(120, 60);
        c.rounded(Rect::new(0.0, 0.0, 120.0, 60.0), 30.0, Look::Day.paper());
        let base = c.clone();
        let drop = companion::draw(&companion::Pose::idle(), 8.0, 8.0, companion::SIZE);
        let rect = c.clip(&drop);
        assert_eq!((rect.2, rect.3), (drop.size, drop.size), "it fits");
        c.put(&drop);
        let blue = c.px[30 * 120 + 28];
        assert!(blue[2] > 0.8 && blue[0] < 0.5, "{blue:?}");
        let mut bytes = vec![7u8; 120 * 60 * 4];
        c.write(&mut bytes, rect);
        assert_eq!((bytes[0], bytes[(30 * 120 + 110) * 4]), (7, 7));
        assert_ne!(bytes[(30 * 120 + 28) * 4], 7);
        c.restore(&base, rect);
        assert!(c.px == base.px);
    }

    #[test]
    fn each_frame_is_whole_and_tells_what_is_new_in_it() {
        let mut c = Canvas::new(120, 60);
        c.rounded(Rect::new(0.0, 0.0, 120.0, 60.0), 30.0, Look::Day.paper());
        let whole = |drop: &Picture| {
            let (mut painted, mut out) = (c.clone(), vec![0u8; 120 * 60 * 4]);
            painted.put(drop);
            painted.write(&mut out, painted.whole());
            out
        };
        let mut backdrop = Backdrop::new(c.clone());
        let mut out = vec![7u8; 120 * 60 * 4];
        assert_eq!((backdrop.size(), backdrop.paint(None, &mut out)), ((120, 60), None));
        // One, and then a smaller one in another place: nothing of the first is left, and it is part of what is new.
        let first = companion::draw(&companion::Pose::idle(), 8.0, 8.0, companion::SIZE);
        let second = companion::draw(&companion::Pose::idle(), 60.0, 20.0, 20.0);
        let rect = backdrop.paint(Some(&first), &mut out);
        assert!(rect == Some(c.clip(&first)) && out == whole(&first));
        let rect = backdrop.paint(Some(&second), &mut out);
        assert!(rect == Some(joined(c.clip(&first), c.clip(&second))) && out == whole(&second));
    }
}
