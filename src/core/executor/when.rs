//! `click_when`: a click on something that the model has not seen yet, as soon as it comes up. The model says what it is by its
//! name, and accessibility says where. Nothing that only looks like it will do: it has to be one single control with exactly that
//! name, which was not there before, in the window that the model saw.

use super::*;
use crate::core::desktop::{Control, plain_name};
use crate::core::motion::changed_in;

/// The most that it waits for the screen to change.
const WAIT_MS: u32 = 2_000;
/// Accessibility can be a moment behind what is painted: if it does not find it, it is asked once more after this.
const ASK_AGAIN_MS: f64 = 120.0;
/// How many pixels of the image have to be different where it is. The letters of a short name are more than these.
const NEW_PIXELS: usize = 24;
/// What is there to be clicked, as Windows calls it. A text or an image with that name can be anything.
const CLICKABLE: [&str; 9] =
    ["Button", "MenuItem", "Hyperlink", "SplitButton", "CheckBox", "RadioButton", "TabItem", "ListItem", "TreeItem"];

const NOT_THERE: &str = "not_there";

/// Where it is, and the image and the windows that say so.
struct Found {
    at: Point,
    frame: Arc<Frame>,
    windows: Vec<WindowStamp>,
}

/// The window with the keyboard among these ones, if `front` is the app that had it.
fn window_of(front: Option<Pid>, windows: &[WindowStamp]) -> Option<&WindowStamp> {
    windows.iter().find(|w| Some(w.pid) == front && w.layer == 0 && !w.is_own && !w.bounds.is_empty())
}

impl Executor {
    /// Waits for what has this name to come up after `seen`, and clicks it.
    pub(super) fn click_when(&mut self, name: &str, seen: &Arc<Frame>, ctx: &StepContext) -> Result<Outcome, Refusal> {
        let then = ctx.around.in_front.as_ref().or_else(|| window_of(ctx.front, &ctx.windows)).map(|w| w.id);
        self.wait(WAIT_MS, seen, ctx.around.in_front.as_ref())?;
        let mut found = self.came_up(name, seen, then);
        if self.woke_early && found.as_ref().is_err_and(|refusal| refusal.code == NOT_THERE) {
            sleep_ms(ASK_AGAIN_MS);
            self.user()?;
            found = self.came_up(name, seen, then);
        }
        self.woke_early = false;
        let Found { at, frame, windows } = found?;
        // From here on it is a click like any other one, with all its checks, by a model that has seen this image.
        let Point { x, y } = frame.geometry.to_image(at);
        let click = Step { name: "click".into(), command: Command::Click { x, y, kind: ClickKind::Left }, id: None };
        let outcome = self.run(&click, &StepContext { frame, windows: Arc::new(windows), ..ctx.clone() })?;
        (self.found_at, self.unseen_click) = (Some(at), Some(ctx.turn));
        Ok(outcome)
    }

    /// What has this name and was not in `seen`, if there is no doubt. `then` is the window that was in front.
    fn came_up(&self, name: &str, seen: &Frame, then: Option<u64>) -> Result<Found, Refusal> {
        let doubt = |code: &str, message: &str| refuse(code, message, Rejection::NotThere);
        let Some(window) = self.desktop.front_window().filter(|w| then == Some(w.id)) else {
            let message = "another window came to the front; look at the new image";
            return Err(refuse("window_changed", message, Rejection::WindowChanged));
        };
        if let Some(app) = self.blocked_name(window.pid) {
            return Err(refuse("blocked_app", "this app is off limits", Rejection::BlockedApp).with_app(Some(app)));
        }
        let Some(frame) = self.latest(seen).filter(|f| f.geometry == seen.geometry) else {
            return Err(Rejection::StreamStalled.into());
        };
        let wanted = plain_name(name);
        let is_it = |c: &Control| {
            plain_name(&c.name) == wanted && c.is_enabled && CLICKABLE.contains(&c.element.role.as_str()) && !c.bounds.is_empty()
        };
        let mut named = if wanted.is_empty() { Vec::new() } else { self.desktop.named(name) };
        named.retain(is_it);
        // The entry of a list and the link in it are the same thing.
        let is_around = |i: usize| named[i + 1..].iter().any(|inner| named[i].bounds.holds(&inner.bounds));
        let inner: Vec<&Control> = (0..named.len()).filter(|i| !is_around(*i)).map(|i| &named[i]).collect();
        let control = match inner[..] {
            [one] => one,
            [] => return Err(doubt(NOT_THERE, "nothing with exactly that name came up; look at the new image")),
            _ => return Err(doubt("not_alone", "several things have that name; look at the new image")),
        };
        let Rect { x, y, w, h } = control.bounds;
        let at = Point::new(x + w / 2.0, y + h / 2.0);
        // It is in that window or in a menu that it opened, and nothing covers it.
        let windows = self.desktop.windows();
        let over = windows.iter().find(|w| !w.is_own && w.bounds.contains(at));
        let is_there = over.is_some_and(|w| w.id == window.id || (w.pid == window.pid && w.layer > 0));
        if !is_there || !frame.geometry.display.contains(at) || !self.desktop.target(at).lineage.contains(&control.element) {
            return Err(doubt("covered", "it is out of sight or something covers it; look at the new image"));
        }
        let (first, last) = (frame.geometry.to_image(Point::new(x, y)), frame.geometry.to_image(Point::new(x + w, y + h)));
        let place = Rect::new(first.x, first.y, last.x - first.x, last.y - first.y);
        if changed_in(seen, &frame, place, &self.moving_since(seen)) < NEW_PIXELS {
            return Err(doubt("not_new", "it was there already; look at the new image"));
        }
        Ok(Found { at, frame, windows })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::screen::Bgra;
    use crate::core::testkit::{DISPLAY, FakeDesktop, Frames, Recorder};

    /// The window of an app (pid 7), and a model that sees it empty.
    struct Page {
        exec: Executor,
        sent: Arc<Recorder>,
        desktop: Arc<FakeDesktop>,
        frames: Arc<Frames>,
        ctx: StepContext,
    }

    impl Page {
        fn new() -> Page {
            let (sent, desktop, frames) = (Arc::new(Recorder::default()), Arc::new(FakeDesktop::notepad(7)), Arc::new(Frames::grey()));
            let gate = Arc::new(Gate::new());
            let run = gate.advance(false, false);
            gate.accept(run);
            let (windows, frame) = (Arc::new(desktop.windows()), frames.frame());
            let ctx = StepContext { run, turn: 1, frame, windows, front: Some(7), focus: None, around: Around::default() };
            let exec = Executor::new(sent.clone(), gate, desktop.clone(), frames.clone(), Os::Windows);
            Page { exec, sent, desktop, frames, ctx }
        }

        /// The model writes this line.
        fn does(&mut self, line: &str) -> Outcome {
            self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
        }

        /// Where it has clicked.
        fn clicks(&self) -> Vec<Point> {
            let at = |action: &InputAction| if let InputAction::Click(at, 1) = action { Some(*at) } else { None };
            self.sent.0.lock().unwrap().iter().filter_map(at).collect()
        }
    }

    /// The screen shows something in these places, over what the model saw.
    fn paint(frames: &Frames, places: &[Rect]) {
        let mut image = Bgra::filled(400, 200, 200, 200, 200);
        for place in places {
            image.fill_rect(*place, 40, 40, 40);
        }
        sleep_ms(2.0);
        *frames.0.lock().unwrap() = Some(Arc::new(Frame::from_image(image, DISPLAY, now_ms())));
    }

    /// The place of each entry of a menu.
    fn entry(index: usize) -> Rect {
        Rect::new(20.0, 60.0 + 24.0 * index as f64, 120.0, 20.0)
    }

    /// A menu comes up with these entries.
    fn open(desktop: &FakeDesktop, frames: &Frames, names: &[&str]) {
        let places: Vec<Rect> = (0..names.len()).map(entry).collect();
        for (name, place) in names.iter().zip(&places) {
            desktop.puts("MenuItem", name, *place);
        }
        paint(frames, &places);
    }

    /// The button that opens the menu, and the first two entries of it.
    const BUTTON: Point = Point::new(40.0, 10.0);
    const FIRST: Point = Point::new(80.0, 70.0);
    const SECOND: Point = Point::new(80.0, 94.0);

    #[test]
    fn it_clicks_what_comes_up_with_that_name() {
        let mut page = Page::new();
        assert!(page.does("click 40 10").ran());
        let (desktop, frames) = (page.desktop.clone(), page.frames.clone());
        let menu = std::thread::spawn(move || {
            sleep_ms(80.0);
            open(&desktop, &frames, &["Save", "Save as…", "Print"]);
        });
        let outcome = page.does("click_when Save as");
        assert!(outcome.ran(), "{outcome:?}");
        assert_eq!(page.clicks(), [BUTTON, SECOND]);
        menu.join().unwrap();
    }

    #[test]
    fn a_name_is_the_same_whatever_surrounds_it() {
        for shown in ["Save as…", "Save As...", "save as", " Save as ", "Save as\tCtrl+Shift+S"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown]);
            assert!(page.does("click_when \"Save as\"").ran(), "{shown:?}");
            assert_eq!(page.clicks(), [FIRST], "{shown:?}");
        }
    }

    #[test]
    fn nothing_that_only_looks_like_it_is_clicked() {
        for shown in ["Save as template", "Save", "Save a copy as", "Don't save as", "Save-as"] {
            let mut page = Page::new();
            open(&page.desktop, &page.frames, &[shown, "Print"]);
            let outcome = page.does("click_when Save as");
            assert_eq!(outcome.code(), Some("not_there"), "{shown:?}");
            assert_eq!(outcome.for_model(), "not done: nothing with exactly that name came up; look at the new image");
            assert!(page.clicks().is_empty(), "{shown:?}");
        }
    }

    #[test]
    fn of_two_it_clicks_none() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Open", "Rename", "Open"]);
        assert_eq!(page.does("click_when Open").code(), Some("not_alone"));
        assert!(page.clicks().is_empty());
    }

    /// The entry of a list and the link that it is made of have the same name.
    #[test]
    fn a_control_inside_another_one_with_its_name_is_the_same() {
        for inner in [Rect::new(24.0, 62.0, 60.0, 16.0), entry(0)] {
            let mut page = Page::new();
            page.desktop.puts("ListItem", "Open", entry(0));
            page.desktop.puts("Hyperlink", "Open", inner);
            paint(&page.frames, &[entry(0)]);
            assert!(page.does("click_when Open").ran());
            assert_eq!(page.clicks(), [Point::new(inner.x + inner.w / 2.0, inner.y + inner.h / 2.0)]);
        }
    }

    /// A page with a Save button, and a dialog with another one that has not come up yet.
    #[test]
    fn what_the_model_saw_is_not_what_it_waits_for() {
        let mut page = Page::new();
        page.desktop.puts("Button", "Save", entry(0));
        paint(&page.frames, &[Rect::new(200.0, 60.0, 150.0, 80.0)]);
        assert_eq!(page.does("click_when Save").code(), Some("not_new"));
        assert!(page.clicks().is_empty());
    }

    #[test]
    fn it_has_to_work_and_to_be_in_sight() {
        let mut off = Page::new();
        open(&off.desktop, &off.frames, &["Next"]);
        off.desktop.controls.lock().unwrap()[0].is_enabled = false;
        assert_eq!(off.does("click_when Next").code(), Some("not_there"));

        let mut heading = Page::new();
        heading.desktop.puts("Text", "Next", entry(0));
        paint(&heading.frames, &[entry(0)]);
        assert_eq!(heading.does("click_when Next").code(), Some("not_there"));

        let mut covered = Page::new();
        open(&covered.desktop, &covered.frames, &["Next"]);
        covered.desktop.puts("Pane", "Cookies", Rect::new(60.0, 40.0, 200.0, 100.0));
        assert_eq!(covered.does("click_when Next").code(), Some("covered"));

        let mut away = Page::new();
        away.desktop.puts("Button", "Next", Rect::new(20.0, 400.0, 120.0, 20.0));
        paint(&away.frames, &[entry(0)]);
        assert_eq!(away.does("click_when Next").code(), Some("covered"));

        for page in [off, heading, covered, away] {
            assert!(page.clicks().is_empty());
        }
    }

    #[test]
    fn a_window_that_the_model_has_not_seen_is_left_alone() {
        // A dialog comes to the front.
        let mut dialog = Page::new();
        open(&dialog.desktop, &dialog.frames, &["Delete"]);
        dialog.desktop.bring(5, 7, "notepad", Rect::new(10.0, 40.0, 200.0, 120.0));
        assert_eq!(dialog.does("click_when Delete").code(), Some("window_changed"));

        // Another app shows a notice over the window, and the keyboard stays where it was.
        let mut notice = Page::new();
        open(&notice.desktop, &notice.frames, &["Delete"]);
        let above = WindowStamp { id: 5, pid: 8, bounds: Rect::new(10.0, 40.0, 200.0, 120.0), is_own: false, layer: 3 };
        notice.desktop.windows.lock().unwrap().insert(0, above);
        assert_eq!(notice.does("click_when Delete").code(), Some("covered"));

        for page in [dialog, notice] {
            assert!(page.clicks().is_empty());
        }
    }

    /// The menus of Windows are windows too. They belong to the one that opens them.
    #[test]
    fn a_menu_belongs_to_the_window_that_opens_it() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Open", "Rename"]);
        let menu = WindowStamp { id: 5, pid: 7, bounds: Rect::new(10.0, 50.0, 140.0, 60.0), is_own: false, layer: 3 };
        page.desktop.windows.lock().unwrap().insert(0, menu);
        assert!(page.does("click_when Rename").ran());
        assert_eq!(page.clicks(), [SECOND]);
    }

    #[test]
    fn nothing_is_typed_after_it_without_a_new_image() {
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        for line in ["type notes", "key return"] {
            let outcome = page.does(line);
            assert_eq!(outcome.code(), Some("unseen"), "{line}");
            assert_eq!(outcome.for_model(), "not done: you have not seen what click_when opened; look at the new image before you write");
        }
        // It clicks on something that it did see, and writes there.
        assert!(page.does("click 300 100").ran());
        assert!(page.does("type notes").ran());
        // With another image, it has seen it.
        let mut page = Page::new();
        open(&page.desktop, &page.frames, &["Rename"]);
        assert!(page.does("click_when Rename").ran());
        (page.ctx.turn, page.ctx.frame) = (2, page.frames.frame());
        assert!(page.does("type notes").ran());
    }

    #[test]
    fn the_apps_that_are_off_limits_stay_so() {
        let mut page = Page::new();
        page.desktop.bring(1, 9, "keepassxc", DISPLAY);
        (page.ctx.front, page.ctx.windows) = (Some(9), Arc::new(page.desktop.windows()));
        open(&page.desktop, &page.frames, &["Copy password"]);
        assert_eq!(page.does("click_when Copy password").code(), Some("blocked_app"));
        assert!(page.clicks().is_empty());
    }
}
