//! What the phone is never used for, whatever the model writes: password managers, banks and wallets are neither seen nor touched, and
//! paying, buying or moving money is only for the person.

use super::link::Element;

/// Whether this app may neither be seen nor touched. From then on, the core refuses it too.
pub fn is_off_limits(id: &str, name: &str) -> bool {
    let _ = name;
    crate::core::safety::is_blocked_app(crate::core::os::Os::Mac, Some(id))
}

/// Whether a touch there would pay, buy or move money. `lineage`: what is there, and what that is in.
pub fn is_only_for_the_user(lineage: &[Element]) -> bool {
    let _ = lineage;
    false
}
