//! Whose a controller is that a program has made.
//!
//! For every controller at the other end of a stream Sunshine makes one on the host, through
//! `/dev/uhid`. The kernel does not say who made which. But each goes when the file is closed that
//! it was made through, so its maker still has that open.

use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::AsFd;

use crate::seat::Seat;
use crate::{opened, process};

/// How often each of these seats has the device of this number open, and how often anybody else on
/// the host has. A program that was handed the open file counts as well.
///
/// Looks at every open file of every process, so this is nothing to do all the time.
pub fn holders(seats: &[&Seat], device: (u32, u32)) -> io::Result<(Vec<usize>, usize)> {
    let (mut held, mut others) = (vec![0; seats.len()], 0);
    let Some(proc) = seats.first().map(|seat| &seat.proc) else {
        return Ok((held, others));
    };
    for entry in fs::read_dir(proc)? {
        let Some(pid) = entry?.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let mut look = || -> io::Result<()> {
            let home = process::home(proc, pid)?;
            let times = opened::count(home.as_fd(), |f| f.device() == Some(device))?;
            if times > 0 {
                match seats.iter().position(|seat| seat.owns(home.as_fd())) {
                    Some(n) => held[n] += times,
                    None => others += times,
                }
            }
            Ok(())
        };
        match look() {
            Ok(()) => {}
            // It has ended.
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok((held, others))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_asked_without_a_seat() {
        assert_eq!(holders(&[], (1, 3)).unwrap(), (vec![], 0));
    }
}
