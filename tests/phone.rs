//! The whole app driving a phone. For now, only the phone: it is made up (`phone/fake.rs`), so that no Mac and no simulator are needed.
#![cfg(unix)]

#[path = "phone/fake.rs"]
mod fake;
#[path = "phone/picture.rs"]
mod picture;
#[path = "phone/contract.rs"]
mod the_made_up_phone;
