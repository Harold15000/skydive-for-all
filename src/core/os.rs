//! The system the app runs on, for the few prompt words that change.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    /// With the OVC words, which originated on the Mac.
    Mac,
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
            Os::Windows => "Windows PC",
            Os::Linux => "Linux computer",
            Os::Mac => "Mac",
        }
    }

    /// «Every command really happens on the user's …».
    pub fn owner_machine(self) -> &'static str {
        match self {
            Os::Windows => "PC",
            Os::Linux => "computer",
            Os::Mac => "Mac",
        }
    }

    /// «A result that says sent means … took the input».
    pub fn system(self) -> &'static str {
        match self {
            Os::Windows => "Windows",
            Os::Linux => "Linux",
            Os::Mac => "macOS",
        }
    }
}
