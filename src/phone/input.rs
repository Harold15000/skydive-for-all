//! The commands of the model as gestures of a finger.

use std::sync::Arc;

use super::desktop::PhoneDesktop;
use super::hands::Hands;
use crate::core::gate::{InputAction, InputSink};
use crate::core::log::Log;
use crate::core::rejection::Rejection;

pub struct PhoneInput {}

impl PhoneInput {
    pub fn new(hands: Arc<Hands>, desktop: Arc<PhoneDesktop>, log: Log) -> PhoneInput {
        let _ = (hands, desktop, log);
        todo!()
    }
}

impl InputSink for PhoneInput {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        let _ = action;
        todo!()
    }

    fn forget(&self) {
        todo!()
    }
}
