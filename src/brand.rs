//! The name of the app, in one place: changing it means changing these two macros.
//!
//! They are macros and not only constants to join them to other fixed texts with `concat!`, also the ones the model reads.

/// The visible name: capsule, launcher, Start menu and messages.
macro_rules! app_name {
    () => {
        "Skydive for All"
    };
}

/// The technical name: the executable, the data folder, the settings and the shortcuts. It has to match the `[[bin]]` of
/// Cargo.toml.
macro_rules! tech_name {
    () => {
        "skydive-for-all"
    };
}

pub const NAME: &str = app_name!();
pub const TECH: &str = tech_name!();
/// The settings, in the data folder.
pub const CONFIG_FILE: &str = concat!(tech_name!(), ".conf");

/// A text with `{app}` (the visible name) and `{bin}` (the executable) in place.
pub fn fill(text: &str) -> String {
    text.replace("{app}", NAME).replace("{bin}", TECH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_name_everywhere() {
        assert_eq!(NAME, "Skydive for All");
        // The executable is called what Cargo.toml says.
        assert_eq!(TECH, env!("CARGO_PKG_NAME"));
        assert_eq!(CONFIG_FILE, "skydive-for-all.conf");
        assert_eq!(fill("{bin} ctl status · {app}"), "skydive-for-all ctl status · Skydive for All");
        assert_eq!(concat!(app_name!(), " cannot"), "Skydive for All cannot");
    }
}
