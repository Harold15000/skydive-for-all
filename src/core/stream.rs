//! What a system that sends the images of the screen by itself says with each one, and with none: the time of an image is not the
//! one when somebody gets to read it.

/// An image that the system says that it showed longer ago than this has the time wrong.
const OLDEST_MS: f64 = 5_000.0;

/// When an image was on the screen, if the system says that it was `age` ms ago. What cannot be is not believed: then, it is of now.
pub fn composed_at(age: Option<f64>, now: f64) -> f64 {
    now - age.filter(|age| (0.0..OLDEST_MS).contains(age)).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
