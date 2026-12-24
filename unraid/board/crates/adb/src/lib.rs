//! A small ADB client over TCP that opens and leaves Moonlight on an Android TV.
//!
//! It speaks what Android calls network debugging: port 5555, and one key that the user of the
//! device confirms once. The protocol is described in `protocol.txt` of Android's adb. The usual
//! `adb` program is not used, because it is a daemon that stays, keeps every device it has ever seen
//! connected and shares them with whoever asks.

mod client;
mod key;
mod moonlight;
mod wire;

#[cfg(test)]
mod tests;

use std::fmt;
use std::io::{self, ErrorKind};

pub use client::Adb;
pub use key::Key;
pub use moonlight::{Device, Host, PACKAGES, Stream, describe, leave_moonlight, open_moonlight};

#[derive(Debug)]
pub enum Error {
    /// Nothing at this address speaks ADB, at least not now.
    Unreachable(String),
    /// The device wants its user to say yes to this server first, and nobody has.
    Unconfirmed,
    /// It was understood, and it was not done. The text says what the matter is.
    Refused(String),
    /// The same, and no Moonlight on the device seems to know the host, which is the likely reason.
    Stranger(String),
    /// The connection broke or fell silent on the way, or openssl did not work.
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Unreachable(why) | Error::Refused(why) => f.write_str(why),
            Error::Stranger(why) => {
                write!(f, "{why}. The host may not be paired with this device yet")
            }
            Error::Unconfirmed => f.write_str(
                "the device has to allow this server first: it asks on its screen, where \"always \
                 allow\" has to be ticked",
            ),
            Error::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

fn broken(why: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, why.into())
}
