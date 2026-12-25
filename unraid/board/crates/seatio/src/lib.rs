//! One running seat, seen and driven from the host: its windows, its picture, its pointer and
//! keyboard, its game.
//!
//! The service that uses this is root on the host, and the seat belongs to whoever plays in it. So
//! nothing here trusts what a seat says: paths are resolved inside the seat and nowhere else, a
//! socket counts only if sway itself listens on it, every answer has a limit in time and size, and
//! a process gets a signal only after it was checked again.
//!
//! Start with [`Seat::find`]. A [`Seat`] is one run of the seat's sway; when that ends,
//! [`Seat::alive`] says so and everything made from it fails. [`Remote`] and [`Camera`] keep a
//! connection to sway, so they are made when somebody looks and dropped when nobody does any more.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod below;
mod camera;
#[cfg(test)]
mod fake;
mod frames;
mod game;
mod keymap;
mod keysym;
mod maker;
mod opened;
mod plug;
mod process;
mod remote;
mod scale;
mod seat;
mod stream;
mod sway;
mod vdf;
mod wire;

pub use camera::{Camera, Shot};
pub use frames::{Drawn, Recorder, Timing};
pub use game::{Ended, Game, Kind};
pub use maker::holders;
pub use plug::Node;
pub use remote::{Button, Remote, key_code};
pub use seat::{Paths, Seat};
pub use sway::{Output, Window};

#[cfg(test)]
mod tests {
    /// Every one of them may be made in one thread of the service and used in another.
    #[test]
    fn everything_can_be_handed_to_a_thread() {
        fn sendable<T: Send + 'static>() {}
        sendable::<crate::Seat>();
        sendable::<crate::Remote>();
        sendable::<crate::Camera>();
        sendable::<crate::Recorder>();
    }
}
