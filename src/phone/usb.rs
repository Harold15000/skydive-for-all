//! The port of an iPhone over its cable, through `usbmuxd`: the program of the system that already speaks to it on macOS, and that
//! most Linux systems have.

use std::io;
use std::os::unix::net::UnixStream;

/// A connection with this port of 127.0.0.1 in the iPhone with this identifier or, without one, in the only one that is plugged in.
pub fn connect(device: Option<&str>, port: u16) -> io::Result<UnixStream> {
    let _ = (device, port);
    todo!()
}
