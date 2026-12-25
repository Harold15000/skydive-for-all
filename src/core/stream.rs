//! What a system that sends the images of the screen by itself says with each one, and with none: the time of an image is not the
//! one when somebody gets to read it, and it may send nothing for a while, not even that nothing has changed. Then nobody knows how
//! the screen is, and whoever waits to know it asks for an image apart. Here is when, and which of the two is to be believed.

/// An image that the system says that it showed longer ago than this has the time wrong.
const OLDEST_MS: f64 = 5_000.0;
/// With nothing for this long, the system is not going to say how the screen is: it says it each 33 ms, also when nothing changes.
const SILENT_MS: f64 = 150.0;
/// From an image that comes apart to asking for the next one.
const APART_MS: f64 = 100.0;
/// The same if the system does not give it.
const FAILED_MS: f64 = 1_000.0;
/// One that has not come in this time is not waited for.
const ANSWER_MS: f64 = 2_000.0;

/// When an image was on the screen, if the system says that it was `age` ms ago. What cannot be is not believed: then, it is of now.
pub fn composed_at(age: Option<f64>, now: f64) -> f64 {
    now - age.filter(|age| (0.0..OLDEST_MS).contains(age)).unwrap_or(0.0)
}

/// The images that the system sends by itself, and those asked for apart while it sends none.
#[derive(Default)]
pub struct Stream {
    /// When the system said something of use for the last time.
    heard: f64,
    /// Of when the last image there is is.
    last: f64,
    /// Since when the last one that came apart is, at least.
    apart: f64,
    /// The last image there is is like the last one that the system sent.
    is_alike: bool,
    /// When the one that has not come yet was asked for.
    asked: Option<f64>,
    /// Until then no other one is asked for.
    next: f64,
}

impl Stream {
    /// The system sends an image of then. False: one that came apart is later.
    pub fn sends(&mut self, composed: f64) -> bool {
        self.is_alike = composed >= self.apart;
        if self.is_alike {
            self.last = composed;
        }
        self.is_alike
    }

    /// What the system has just sent is not the last image there is: it was of before, or it cannot be read. Whether they are alike.
    pub fn compared(&mut self, is_alike: bool) {
        self.is_alike = is_alike;
    }

    /// The system says that nothing has changed since the image it sent. Whether that says how the screen is.
    pub fn vouches(&self) -> bool {
        self.is_alike
    }

    /// What the system said was of use, and has been seen to.
    pub fn heard(&mut self, now: f64) {
        self.heard = now;
    }

    /// Somebody waits to know how the screen is: whether to ask for an image apart, now.
    pub fn asks(&mut self, now: f64) -> bool {
        let is_coming = self.asked.is_some_and(|asked| now - asked < ANSWER_MS);
        let asks = !is_coming && now >= self.next && now - self.heard > SILENT_MS;
        if asks {
            self.asked = Some(now);
        }
        asks
    }

    /// The image asked for apart then has come, or is not going to.
    pub fn answered(&mut self, asked: f64, is_there: bool, now: f64) {
        if self.asked == Some(asked) {
            (self.asked, self.next) = (None, now + if is_there { APART_MS } else { FAILED_MS });
        }
    }

    /// Whether the image asked for apart then is later than the last one there is.
    pub fn is_news(&self, asked: f64) -> bool {
        asked >= self.last
    }

    /// The screen was, at that time or later, as an image that came apart: like the last one there was, or another one.
    pub fn is_known_apart(&mut self, asked: f64, is_other: bool) {
        (self.last, self.apart) = (asked, asked);
        self.is_alike &= !is_other;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The system sent an image at 1,000, and it was read ten milliseconds later.
    fn stream() -> Stream {
        let mut stream = Stream::default();
        assert!(!stream.vouches(), "it has sent nothing");
        assert!(stream.sends(1_000.0));
        stream.heard(1_010.0);
        stream
    }

    #[test]
    fn an_image_is_of_when_it_was_shown_and_not_of_when_it_is_read() {
        assert_eq!(composed_at(Some(12.0), 1_000.0), 988.0);
        // It has waited behind one that took half a second.
        assert_eq!(composed_at(Some(510.0), 1_000.0), 490.0);
        assert_eq!(composed_at(Some(0.0), 1_000.0), 1_000.0);
    }

    #[test]
    fn a_time_that_cannot_be_is_not_believed() {
        for age in [None, Some(-3.0), Some(OLDEST_MS), Some(4.0e9), Some(f64::NAN)] {
            assert_eq!(composed_at(age, 9_000.0), 9_000.0, "{age:?}");
        }
    }

    #[test]
    fn an_image_is_asked_for_apart_once_the_system_says_nothing() {
        let mut stream = stream();
        assert!(!stream.asks(1_050.0) && !stream.asks(1_155.0));
        // It says that nothing has changed: it is there.
        stream.heard(1_160.0);
        assert!(!stream.asks(1_300.0));
        assert!(stream.asks(1_315.0));
    }

    #[test]
    fn they_are_asked_for_one_at_a_time_and_with_a_pause() {
        let mut stream = stream();
        assert!(stream.asks(1_200.0));
        assert!(!stream.asks(1_250.0), "the first one has not come");
        stream.answered(1_200.0, true, 1_290.0);
        assert!(!stream.asks(1_350.0));
        assert!(stream.asks(1_395.0));
        // The system does not give it: it is not asked again and again.
        stream.answered(1_395.0, false, 1_400.0);
        assert!(!stream.asks(2_300.0));
        assert!(stream.asks(2_405.0));
    }

    #[test]
    fn one_that_never_comes_does_not_stop_the_next_ones() {
        let mut stream = stream();
        assert!(stream.asks(1_200.0));
        assert!(!stream.asks(3_100.0));
        assert!(stream.asks(3_250.0));
        // The first one comes after all: the second is still on its way.
        stream.answered(1_200.0, true, 3_300.0);
        assert!(!stream.asks(3_500.0));
        stream.answered(3_250.0, true, 3_600.0);
        assert!(stream.asks(3_750.0));
    }

    #[test]
    fn an_image_apart_does_not_hide_a_later_one() {
        let mut stream = stream();
        assert!(stream.is_news(1_200.0));
        assert!(stream.sends(1_250.0));
        assert!(!stream.is_news(1_200.0), "nobody knows which of the two is later");
        assert!(stream.is_news(1_300.0) && stream.vouches());
        // Nor one that also came apart.
        stream.is_known_apart(2_000.0, true);
        assert!(!stream.is_news(1_700.0) && stream.is_news(2_200.0));
        stream.is_known_apart(2_500.0, false);
        assert!(!stream.is_news(2_200.0));
    }

    #[test]
    fn an_image_of_the_system_that_comes_late_does_not_hide_the_one_apart() {
        let mut stream = stream();
        stream.is_known_apart(1_500.0, true);
        assert!(!stream.sends(1_400.0), "it is of before");
        assert!(!stream.vouches());
        assert!(stream.sends(1_510.0) && stream.vouches());
        // Also if the one apart was like the one there was: something came up for a moment, and it is told of late.
        stream.is_known_apart(2_000.0, false);
        assert!(stream.vouches());
        assert!(!stream.sends(1_900.0));
        assert!(!stream.vouches(), "the last one that it has sent is another one");
    }

    #[test]
    fn that_nothing_has_changed_is_not_said_of_an_image_apart() {
        let mut stream = stream();
        assert!(stream.vouches());
        stream.is_known_apart(1_500.0, true);
        assert!(!stream.vouches(), "the system speaks of the one that it sent");
        stream.is_known_apart(1_800.0, false);
        assert!(!stream.vouches(), "it still does");
        assert!(stream.sends(1_900.0) && stream.vouches());
    }

    #[test]
    fn it_is_said_again_once_the_system_sends_the_same() {
        let mut stream = stream();
        stream.is_known_apart(1_500.0, true);
        // The change that the one apart showed comes at last. It is of before, and it is that one.
        assert!(!stream.sends(1_400.0));
        stream.compared(true);
        assert!(stream.vouches());
        // One that cannot be read is not known to be like it.
        assert!(stream.sends(1_700.0));
        stream.compared(false);
        assert!(!stream.vouches());
    }

    #[test]
    fn with_none_apart_everything_that_the_system_sends_counts() {
        // One without a time is of when it was read, and the next one, with it, may seem to be of before.
        let mut stream = stream();
        assert!(stream.sends(990.0) && stream.vouches());
        assert!(stream.sends(985.0) && stream.vouches());
    }
}
