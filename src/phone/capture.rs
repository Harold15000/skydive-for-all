//! The screen of the phone, as if it was the only monitor of a computer.

use std::sync::Arc;

use super::hands::Hands;
use super::link::Link;
use crate::core::captures::Captures;

/// The only monitor.
pub const MONITOR: &str = "phone";

/// The capture of the phone. `error` tells what goes wrong with it, in words for the user.
pub fn frames(link: Arc<Link>, hands: Arc<Hands>) -> Arc<Captures> {
    let _ = (link, hands);
    todo!()
}
