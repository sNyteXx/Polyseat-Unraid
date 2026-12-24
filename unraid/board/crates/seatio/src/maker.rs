//! Whose a controller is that a program has made.
//!
//! For every controller at the other end of a stream Sunshine makes one on the host, through
//! `/dev/uhid`. The kernel does not say who made which. But each goes when the file is closed that
//! it was made through, so its maker still has that open.

use std::ffi::{CStr, CString};
use std::fs;
use std::io::{self, ErrorKind};
use std::mem::{MaybeUninit, offset_of};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStringExt;

use crate::seat::Seat;
use crate::{below, process};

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
            let times = opened(home.as_fd(), device)?;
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

/// How often a process has this device open.
fn opened(home: BorrowedFd<'_>, device: (u32, u32)) -> io::Result<usize> {
    let dir = process::open_at(Some(home), c"fd", libc::O_RDONLY | libc::O_DIRECTORY)?;
    let is = |entry: fs::DirEntry| {
        let name = CString::new(entry.file_name().into_vec()).ok()?;
        (device_of(dir.as_fd(), &name)? == device).then_some(())
    };
    let all = fs::read_dir(below::link(dir.as_fd()))?;
    Ok(all.filter_map(|entry| is(entry.ok()?)).count())
}

/// What the kernel's statx tells, with names for as much of it as is of use here.
#[repr(C)]
struct About {
    _before: [u32; 7],
    mode: u16,
    _between: [u16; 49],
    major: u32,
    minor: u32,
    _after: [u32; 30],
}
const _: () = assert!(size_of::<About>() == 256 && offset_of!(About, major) == 128);

/// The numbers of the device behind this name. None: it is something else, or gone.
fn device_of(dir: BorrowedFd<'_>, name: &CStr) -> Option<(u32, u32)> {
    let mut about = MaybeUninit::<About>::zeroed();
    // What is known has to do. Behind an open file may be a server that never answers again.
    let flags = libc::AT_STATX_DONT_SYNC;
    // SAFETY: the name ends in a zero byte, and the structure is as large as the kernel's. Zeroes
    // are right for all of it, so it does not matter how much of it the kernel fills.
    let about = unsafe {
        let (dir, name, to) = (dir.as_raw_fd(), name.as_ptr(), about.as_mut_ptr());
        if libc::syscall(libc::SYS_statx, dir, name, flags, libc::STATX_TYPE, to) != 0 {
            return None;
        }
        about.assume_init()
    };
    let is = libc::mode_t::from(about.mode) & libc::S_IFMT == libc::S_IFCHR;
    is.then_some((about.major, about.minor))
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::path::Path;

    use super::*;

    #[test]
    fn how_often_a_process_has_a_device_open() {
        let me = process::home(Path::new("/proc"), std::process::id() as i32).unwrap();
        // Nobody has a use for this one.
        let full = (1, 7);
        let times = || opened(me.as_fd(), full).unwrap();
        assert_eq!(times(), 0);
        let one = File::open("/dev/full").unwrap();
        let other = one.try_clone().unwrap();
        assert_eq!(times(), 2);
        drop(one);
        assert_eq!(times(), 1);
        drop(other);
        assert_eq!(times(), 0);
    }

    #[test]
    fn what_a_name_stands_for() {
        let dev = File::open("/dev").unwrap();
        assert_eq!(device_of(dev.as_fd(), c"null"), Some((1, 3)));
        assert_eq!(device_of(dev.as_fd(), c"shm"), None);
        assert_eq!(device_of(dev.as_fd(), c"nothing"), None);
    }

    #[test]
    fn nobody_is_asked_without_a_seat() {
        assert_eq!(holders(&[], (1, 3)).unwrap(), (vec![], 0));
    }
}
