//! What is asked of the phone, one thing after another. Each gesture takes it a quarter of a second or more, and whoever asks for it
//! has the gate closed and cannot wait: here it stays written, and a thread does it.

use std::sync::Arc;

use super::link::{Link, Order, Trouble};
use crate::core::log::Log;

/// The last thing that was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Asked {
    pub at: f64,
    /// When the phone said that it was done. None: not yet.
    pub done: Option<f64>,
    /// It opens an app or goes to the home screen, which takes longer to be still.
    pub opens: bool,
}

pub struct Hands {}

impl Hands {
    pub fn start(link: Arc<Link>, log: Log) -> Arc<Hands> {
        let _ = (link, log);
        todo!()
    }

    /// Adds it after the rest. It does not wait.
    pub fn put(&self, order: Order) {
        let _ = order;
        todo!()
    }

    /// Nothing that has not begun begins any more. It does not wait: what is being done ends by itself.
    pub fn forget(&self) {
        todo!()
    }

    /// Waits until everything has been done. `but_text`: text that is still being written does not count, since it leaves the
    /// keyboard where it is. False if it takes longer than `most` ms.
    pub fn rest(&self, but_text: bool, most: f64) -> bool {
        let _ = (but_text, most);
        todo!()
    }

    pub fn last(&self) -> Option<Asked> {
        todo!()
    }

    /// Why the last one that failed was not done, once.
    pub fn take_trouble(&self) -> Option<Trouble> {
        todo!()
    }
}
