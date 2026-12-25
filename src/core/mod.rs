//! The Open Voice Cursor harness ported to Rust, with nothing OS-specific.

pub mod allow;
pub mod brain;
pub mod capture;
pub mod captures;
pub mod clock;
pub mod commands;
pub mod conversation;
pub mod desktop;
pub mod event;
pub mod executor;
pub mod files;
pub mod gate;
pub mod geometry;
#[cfg(any(windows, target_os = "macos", test))]
pub mod glance;
pub mod glue;
pub mod guide;
pub mod ink;
pub mod ledger;
pub mod lessons;
pub mod log;
pub mod marks;
pub mod memory;
pub mod model;
pub mod motion;
pub mod named;
pub mod os;
pub mod pen;
pub mod prompt;
pub mod reflect;
pub mod rejection;
pub mod safety;
pub mod screen;
pub mod screens;
pub mod stage;
#[cfg(any(target_os = "macos", test))]
pub mod stream;
pub mod style;
pub mod talk;
#[cfg(test)]
pub mod testkit;
