//! The engine as a library, for the app of the iPhone (`phone/ios/App`): the same modules as the program (`main.rs`), with the door of `ios` in
//! the place of the command line. For any other system it is empty.
#![cfg(target_os = "ios")]
#![allow(dead_code)]

#[macro_use]
mod brand;
mod app;
mod companion;
mod config;
mod core;
mod ctl;
mod cursor;
mod entry;
mod http;
mod ios;
mod keys;
mod live;
mod locale;
mod openai;
mod phone;
mod run;

/// The settings without their page: the app shows them itself.
use ios::panel;

/// For the command line of `phone`, which nobody has here.
const BACKGROUND: &str = "--background";
