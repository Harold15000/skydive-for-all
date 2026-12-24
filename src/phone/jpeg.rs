//! The pictures of the phone: baseline JPEG, as iOS writes it.

use crate::core::screen::Bgra;

/// The picture. An odd or broken one is an error, never a panic.
pub fn decode(bytes: &[u8]) -> Result<Bgra, String> {
    let _ = bytes;
    todo!()
}

/// The same picture as it is seen with the phone turned like this (`UIInterfaceOrientation`): the phone always gives it upright.
pub fn turned(image: Bgra, turn: u8) -> Bgra {
    let _ = turn;
    image
}
