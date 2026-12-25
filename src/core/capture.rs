//! The capture of a monitor on a thread of its own, the same on every system: closed until somebody asks for the screen, and
//! closed again by itself a while after the last time. Each system only says how it opens and where the images come from.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use super::clock::{now_ms, sleep_ms};
use super::motion::Motion;
use super::screen::{Bgra, Eye, Frame, FrameSource};
use super::screens::Monitor;

/// What went wrong last in the captures, until one works again.
pub type Trouble = Arc<Mutex<Option<String>>>;

/// What the thread that captures shares with the ones that look.
pub struct Shared {
    /// As it was when its capture was asked for: if it moves or changes its size, it needs another one.
    pub monitor: Monitor,
    /// What moves only in the capture (a video): the guards do not count it as a change.
    pub motion: Arc<Motion>,
    latest: Mutex<Option<Arc<Frame>>>,
    checked_at: AtomicU64,
    wanted_until: AtomicU64,
    /// The app is on hold: nobody looks.
    is_held: AtomicBool,
    /// How long it stays open after the last time somebody looked.
    idle_ms: f64,
    resting: Mutex<()>,
    signal: Condvar,
    is_over: AtomicBool,
    error: Trouble,
    eye: Mutex<Option<Weak<dyn Eye>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// Waits until somebody asks for the screen. False if nobody has this capture any more.
    pub fn rest(&self) -> bool {
        let mut resting = lock(&self.resting);
        while !self.is_wanted() {
            if self.is_over.load(Ordering::SeqCst) {
                return false;
            }
            resting = self.signal.wait_timeout(resting, Duration::from_secs(1)).map_or_else(|e| e.into_inner().0, |(g, _)| g);
        }
        true
    }

    /// Somebody has looked at the screen a short while ago.
    pub fn is_wanted(&self) -> bool {
        !self.is_over.load(Ordering::SeqCst)
            && !self.is_held.load(Ordering::SeqCst)
            && now_ms() <= f64::from_bits(self.wanted_until.load(Ordering::SeqCst))
    }

    /// A new image, of when it was composed. The screen is known to be like this until `checked`.
    pub fn show(&self, image: impl Into<Arc<Bgra>>, composed: f64, checked: f64) {
        self.show_as(image, composed, checked, |_| {});
    }

    /// The same, with something in it that is compared with other images in another way: `mend` puts right its signature.
    pub fn show_as(&self, image: impl Into<Arc<Bgra>>, composed: f64, checked: f64, mend: impl FnOnce(&mut [u8])) {
        let image = image.into();
        let eye = self.eye();
        if let Some(eye) = &eye {
            eye.see(&image, self.monitor.rect, composed);
        }
        let mut frame = Frame::from_capture(image, self.monitor.rect, composed);
        mend(&mut frame.signature);
        let frame = Arc::new(frame);
        self.motion.observe(&frame);
        if let Some(eye) = eye {
            self.motion.leave_out(&frame, &eye.own(self.monitor.rect, composed));
        }
        *lock(&self.latest) = Some(frame);
        self.checked(checked);
    }

    fn eye(&self) -> Option<Arc<dyn Eye>> {
        lock(&self.eye).as_ref().and_then(Weak::upgrade)
    }

    /// Waits until the next image is of use to somebody, if the last one was asked for at `asked`: while only what the app draws
    /// moves, nobody needs to see each step of it. Whoever looks at the screen ends the wait.
    pub fn pause(&self, asked: f64) {
        const STEP_MS: f64 = 4.0;
        let until = asked + self.eye().map_or(0.0, |eye| eye.pause(self.monitor.rect, now_ms()));
        while now_ms() < until && self.is_wanted() && !self.wants_news() {
            sleep_ms((until - now_ms()).clamp(0.0, STEP_MS));
        }
    }

    /// While only what the app draws moves, nobody needs to see it: nobody has looked, and what follows the screen is at rest.
    pub fn is_only_glanced(&self) -> bool {
        !self.wants_news() && self.eye().is_some_and(|eye| eye.pause(self.monitor.rect, now_ms()) > 0.0)
    }

    /// Nothing has changed until then.
    pub fn checked(&self, at: f64) {
        if at > f64::from_bits(self.checked_at.load(Ordering::SeqCst)) {
            self.checked_at.store(at.to_bits(), Ordering::SeqCst);
        }
    }

    /// Somebody has looked at the screen, and it is only known how it was before.
    pub fn wants_news(&self) -> bool {
        let looked = f64::from_bits(self.wanted_until.load(Ordering::SeqCst)) - self.idle_ms;
        looked > f64::from_bits(self.checked_at.load(Ordering::SeqCst))
    }

    pub fn has_image(&self) -> bool {
        lock(&self.latest).is_some()
    }

    /// The last image is no longer the screen.
    pub fn forget(&self) {
        *lock(&self.latest) = None;
        self.checked_at.store(0f64.to_bits(), Ordering::SeqCst);
    }

    /// None: it works.
    pub fn set_error(&self, error: Option<String>) {
        *lock(&self.error) = error;
    }

    fn poke(&self) {
        drop(lock(&self.resting));
        self.signal.notify_all();
    }
}

/// The capture of a monitor. When nobody has it any more, its thread ends.
pub struct Capture {
    shared: Arc<Shared>,
}

impl Capture {
    /// `run` is the thread: it goes on while `rest` says so.
    pub fn start(monitor: Monitor, error: Trouble, idle_ms: f64, run: impl FnOnce(&Arc<Shared>) + Send + 'static) -> Capture {
        let shared = Arc::new(Shared {
            monitor,
            motion: Arc::default(),
            latest: Mutex::new(None),
            checked_at: AtomicU64::new(0f64.to_bits()),
            wanted_until: AtomicU64::new(0f64.to_bits()),
            is_held: AtomicBool::new(false),
            idle_ms,
            resting: Mutex::new(()),
            signal: Condvar::new(),
            is_over: AtomicBool::new(false),
            error,
            eye: Mutex::default(),
        });
        let inner = shared.clone();
        if let Err(e) = std::thread::Builder::new().name("capture".into()).spawn(move || run(&inner)) {
            shared.set_error(Some(format!("capture: {e}")));
        }
        Capture { shared }
    }

    /// Someone is looking at the screen: the capture stays open a bit longer, and opens if it was closed.
    fn keep(&self, wake: bool) {
        let now = now_ms();
        let until = self.shared.wanted_until.swap((now + self.shared.idle_ms).to_bits(), Ordering::SeqCst);
        if wake || f64::from_bits(until) < now {
            self.shared.poke();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::SeqCst);
        self.shared.poke();
    }
}

impl FrameSource for Capture {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.keep(false);
        lock(&self.shared.latest).clone()
    }

    fn checked_at(&self) -> f64 {
        self.keep(false);
        f64::from_bits(self.shared.checked_at.load(Ordering::SeqCst))
    }

    fn wake(&self) {
        self.keep(true);
    }

    fn hold(&self, on: bool) {
        self.shared.is_held.store(on, Ordering::SeqCst);
        // Afterwards it opens when somebody looks, and not because of who looked before.
        self.shared.wanted_until.store(0f64.to_bits(), Ordering::SeqCst);
    }

    fn follow(&self, eye: &Arc<dyn Eye>) {
        *lock(&self.shared.eye) = Some(Arc::downgrade(eye));
    }

    fn motion(&self) -> Option<Arc<Motion>> {
        Some(self.shared.motion.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;
    use crate::core::geometry::Rect;

    fn monitor() -> Monitor {
        Monitor { id: "left".into(), name: "Left".into(), rect: Rect::new(-40.0, 0.0, 40.0, 20.0), width: 40, height: 20, scale: 1.0 }
    }

    fn image(level: u8) -> Bgra {
        Bgra::filled(40, 20, level, level, level)
    }

    /// A capture that closes 400 ms after the last time, and what its thread tells: «open», «closed», «over».
    fn capture() -> (Capture, Receiver<&'static str>) {
        let (tell, told) = channel();
        let capture = Capture::start(monitor(), Trouble::default(), 400.0, move |shared| {
            while shared.rest() {
                let _ = tell.send("open");
                while shared.is_wanted() {
                    shared.show(image(90), now_ms(), now_ms());
                    sleep_ms(5.0);
                }
                let _ = tell.send("closed");
            }
            let _ = tell.send("over");
        });
        (capture, told)
    }

    /// A capture whose thread does these things one by one, each time it is told to go on.
    fn steps(trouble: Trouble, steps: Vec<Box<dyn Fn(&Shared) + Send>>) -> (Capture, Sender<()>, Receiver<&'static str>) {
        let ((go, going), (tell, told)) = (channel(), channel());
        let capture = Capture::start(monitor(), trouble, 1000.0, move |shared| {
            for step in steps {
                if going.recv().is_err() {
                    return;
                }
                step(shared);
                let _ = tell.send("done");
            }
        });
        (capture, go, told)
    }

    fn next(told: &Receiver<&'static str>) -> Option<&'static str> {
        told.recv_timeout(Duration::from_millis(1500)).ok()
    }

    #[test]
    fn it_opens_when_somebody_asks_and_closes_by_itself() {
        let (capture, told) = capture();
        // Nobody has asked yet.
        sleep_ms(60.0);
        assert!(told.try_recv().is_err());
        let asked = now_ms();
        capture.wake();
        assert_eq!(next(&told), Some("open"));
        assert!(now_ms() - asked < 60.0, "it opens at once");
        // Whoever looks keeps it open.
        while now_ms() - asked < 900.0 {
            assert!(capture.latest().is_some() || now_ms() - asked < 60.0);
            sleep_ms(10.0);
        }
        assert!(told.try_recv().is_err());
        let left = now_ms();
        assert_eq!(next(&told), Some("closed"));
        assert!(now_ms() - left < 900.0);
        // And it opens again, also for someone who only looks.
        capture.checked_at();
        assert_eq!(next(&told), Some("open"));
    }

    #[test]
    fn on_hold_it_closes_at_once_and_nobody_opens_it() {
        let (told_long, capture) = {
            let (tell, told) = channel();
            let capture = Capture::start(monitor(), Trouble::default(), 60_000.0, move |shared| {
                while shared.rest() {
                    let _ = tell.send("open");
                    while shared.is_wanted() {
                        sleep_ms(5.0);
                    }
                    let _ = tell.send("closed");
                }
            });
            (told, capture)
        };
        capture.wake();
        assert_eq!(next(&told_long), Some("open"));
        let asked = now_ms();
        capture.hold(true);
        assert_eq!(next(&told_long), Some("closed"));
        assert!(now_ms() - asked < 100.0);
        // Whoever was half way still asks.
        capture.latest();
        capture.wake();
        sleep_ms(60.0);
        assert!(told_long.try_recv().is_err());
        // Going on does not open it either: the next one that looks does.
        capture.hold(false);
        sleep_ms(60.0);
        assert!(told_long.try_recv().is_err());
        capture.latest();
        assert_eq!(next(&told_long), Some("open"));
    }

    #[test]
    fn its_images_are_of_its_monitor_and_time_does_not_go_back() {
        let (capture, go, told) = steps(
            Trouble::default(),
            vec![
                Box::new(|shared| {
                    shared.show(image(90), 500.0, 480.0);
                    shared.checked(520.0);
                    shared.checked(510.0);
                }),
                Box::new(Shared::forget),
            ],
        );
        assert!(capture.latest().is_none());
        go.send(()).unwrap();
        assert_eq!(next(&told), Some("done"));
        let frame = capture.latest().unwrap();
        assert_eq!((frame.geometry.display, frame.captured_at), (monitor().rect, 500.0));
        assert_eq!(capture.checked_at(), 520.0);
        assert!(capture.motion().is_some());
        go.send(()).unwrap();
        assert_eq!(next(&told), Some("done"));
        assert!(capture.latest().is_none());
        assert_eq!(capture.checked_at(), 0.0);
    }

    #[test]
    fn it_knows_if_somebody_has_looked_after_the_last_news() {
        let expects = |wanted: bool| -> Box<dyn Fn(&Shared) + Send> { Box::new(move |shared| assert_eq!(shared.wants_news(), wanted)) };
        let news: Box<dyn Fn(&Shared) + Send> = Box::new(|shared| shared.checked(now_ms()));
        let (capture, go, told) = steps(Trouble::default(), vec![news, expects(false), expects(true)]);
        for _ in 0..2 {
            go.send(()).unwrap();
            assert_eq!(next(&told), Some("done"), "nobody has looked");
        }
        capture.latest();
        go.send(()).unwrap();
        assert_eq!(next(&told), Some("done"), "somebody has");
    }

    #[test]
    fn its_thread_ends_when_nobody_has_it() {
        let (resting, told) = capture();
        drop(resting);
        assert_eq!(next(&told), Some("over"));
        let (open, told) = capture();
        open.wake();
        assert_eq!(next(&told), Some("open"));
        drop(open);
        assert_eq!(next(&told), Some("closed"));
        assert_eq!(next(&told), Some("over"));
    }

    /// Someone who has drawn something that moves on the screen.
    struct Drawing;

    impl Eye for Drawing {
        fn see(&self, _: &Arc<Bgra>, _: Rect, _: f64) {}

        fn pause(&self, _: Rect, _: f64) -> f64 {
            60.0
        }
    }

    #[test]
    fn what_only_the_app_moves_is_looked_at_less_unless_somebody_wants_the_screen() {
        let (tell, told) = channel();
        let capture = Capture::start(monitor(), Trouble::default(), 5_000.0, move |shared| {
            while shared.rest() {
                while shared.is_wanted() {
                    let asked = now_ms();
                    shared.show(image(90), asked, asked);
                    let _ = tell.send(asked);
                    sleep_ms(2.0);
                    shared.pause(asked);
                }
            }
        });
        let waits = |told: &Receiver<f64>| {
            let times: Vec<f64> = (0..4).filter_map(|_| told.recv_timeout(Duration::from_millis(1500)).ok()).collect();
            assert_eq!(times.len(), 4);
            (times[3] - times[0]) / 3.0
        };
        capture.wake();
        assert!(waits(&told) < 30.0, "nothing of the app moves");
        let eye: Arc<dyn Eye> = Arc::new(Drawing);
        capture.follow(&eye);
        let _ = waits(&told);
        assert!(waits(&told) >= 59.0);
        // Somebody waits for the screen after a click: the next image comes at once.
        told.recv_timeout(Duration::from_millis(1500)).unwrap();
        let looked = now_ms();
        capture.latest();
        let next = told.recv_timeout(Duration::from_millis(1500)).unwrap();
        assert!(next - looked < 30.0, "{:.0} ms", next - looked);
        drop(eye);
        let _ = waits(&told);
        assert!(waits(&told) < 30.0, "it is no longer there");
    }

    #[test]
    fn what_only_the_app_moves_is_glanced_at_until_somebody_looks() {
        let capture = Capture::start(monitor(), Trouble::default(), 5_000.0, |_| {});
        let shared = &capture.shared;
        shared.show(image(90), now_ms(), now_ms());
        assert!(!shared.is_only_glanced(), "nothing of the app moves");
        let eye: Arc<dyn Eye> = Arc::new(Drawing);
        capture.follow(&eye);
        assert!(shared.is_only_glanced());
        sleep_ms(2.0);
        capture.latest();
        assert!(!shared.is_only_glanced(), "somebody looks, and has to see it as it is");
        sleep_ms(2.0);
        shared.show(image(90), now_ms(), now_ms());
        assert!(shared.is_only_glanced());
        drop(eye);
        assert!(!shared.is_only_glanced(), "it is no longer there");
    }

    #[test]
    fn what_goes_wrong_is_told_until_it_works() {
        let trouble = Trouble::default();
        let failing: Box<dyn Fn(&Shared) + Send> = Box::new(|shared| shared.set_error(Some("no permission".into())));
        let (_capture, go, told) = steps(trouble.clone(), vec![failing, Box::new(|shared| shared.set_error(None))]);
        go.send(()).unwrap();
        assert_eq!(next(&told), Some("done"));
        assert_eq!(trouble.lock().unwrap().as_deref(), Some("no permission"));
        go.send(()).unwrap();
        assert_eq!(next(&told), Some("done"));
        assert_eq!(*trouble.lock().unwrap(), None);
    }
}
