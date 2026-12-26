//! The system the app runs on, for the few prompt words that change.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    /// With the OVC words, which originated on the Mac.
    Mac,
}

/// This process drives an iPhone, whatever computer it runs on. The phone goes as a Mac everywhere else: it has its Cmd, its app
/// identifiers and its list of apps that are off limits.
static PHONE: AtomicBool = AtomicBool::new(false);

/// From now on, and for good. Before the instructions and the recipes are read.
pub fn drive_a_phone() {
    PHONE.store(true, Ordering::SeqCst);
}

pub const IPHONE: &str = "iPhone";

pub fn is_phone() -> bool {
    PHONE.load(Ordering::SeqCst)
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }

    /// «You operate a … for the user».
    pub fn machine(self) -> &'static str {
        match self {
            Os::Mac if is_phone() => "iPhone",
            Os::Windows => "Windows PC",
            Os::Linux => "Linux computer",
            Os::Mac => "Mac",
        }
    }

    /// «Every command really happens on the user's …».
    pub fn owner_machine(self) -> &'static str {
        match self {
            Os::Mac if is_phone() => IPHONE,
            Os::Windows => "PC",
            Os::Linux => "computer",
            Os::Mac => "Mac",
        }
    }

    /// «A result that says sent means … took the input».
    pub fn system(self) -> &'static str {
        match self {
            Os::Mac if is_phone() => "iOS",
            Os::Windows => "Windows",
            Os::Linux => "Linux",
            Os::Mac => "macOS",
        }
    }
}
