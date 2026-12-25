//! Controllers that come while programs already run.
//!
//! A seat gets a new device in steps. Incus makes an empty file that nobody may open, and a moment
//! later it mounts the device over it. Some 30 ms after that the kernel lets the seat open it. Then
//! Polyseat writes down for the seat what udev would know about it and sends an event of udev's kind,
//! and whoever listens to udev looks. But nobody does so in a sandbox, and that is where Steam and
//! all of its games are. They watch the directory, and nothing of this is an event there but the
//! empty file. Wine wakes up at once: it tries that, is refused, and never tries again. Steam does
//! the same while a controller is in use, because it looks for others all the time then. So a
//! controller that was off for a while is back for everybody but the game.
//!
//! One more event for the name is all it takes, as long as it does not come too early as well. Both
//! of them even wait for it: elsewhere a new device belongs to root until udev has seen it, and they
//! try again when that changes. The file is out of reach under the device, but not in a copy of the
//! mount below, which comes without those on top of it.

use std::ffi::CString;
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr;
use std::thread;

use crate::below;
use crate::seat::Seat;

/// Where programs look for controllers, and what those are called there.
const PLACES: [(&str, &str); 2] = [("/dev/input", "event"), ("/dev", "hidraw")];
/// A seat has some thirty. More of them than that are not from Polyseat.
const MOST: usize = 256;

/// One that a seat has.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Node {
    /// Its path in the seat.
    pub path: String,
    /// The numbers by which the kernel knows the device, the same as on the host.
    pub major: u32,
    pub minor: u32,
    /// The number of its file. A device that was taken from the seat and given back has another one,
    /// and programs have to look at it again.
    pub file: u64,
    /// When the file was made, in seconds and nanoseconds.
    pub since: (i64, i64),
}

impl Seat {
    /// The devices of this seat. A file whose device is not there yet is not one of them.
    pub fn nodes(&self) -> io::Result<Vec<Node>> {
        let root = self.root()?;
        let mut all = Vec::new();
        for (dir, kind) in PLACES {
            let place = match below::locate(root.as_fd(), dir) {
                Ok(place) => place,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let names = fs::read_dir(below::link(place.as_fd()))?
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| numbered(n, kind));
            for name in names.take(MOST) {
                // Whatever has gone in between is not there.
                if let Ok(Some(stat)) = device(place.as_fd(), &name) {
                    all.push(Node {
                        path: format!("{dir}/{name}"),
                        major: libc::major(stat.st_rdev),
                        minor: libc::minor(stat.st_rdev),
                        file: stat.st_ino,
                        since: (stat.st_ctime, stat.st_ctime_nsec),
                    });
                }
            }
        }
        all.sort_unstable();
        Ok(all)
    }

    /// Whether Polyseat is done with giving a device from [`Seat::nodes`] to the seat.
    ///
    /// Until then the seat may see it and not open it. What Polyseat writes down for the seat comes
    /// last, so it is younger than the file. No for one that something else has given to the seat,
    /// because nobody writes anything then.
    pub fn handed_over(&self, node: &Node) -> bool {
        let entry = || {
            let root = self.root()?;
            let dir = below::locate(root.as_fd(), "/run/udev/data")?;
            about(dir.as_fd(), &format!("c{}:{}", node.major, node.minor))
        };
        entry().is_ok_and(|stat| (stat.st_mtime, stat.st_mtime_nsec) >= node.since)
    }

    /// Has programs in a sandbox look at a device once more, by its path from [`Seat::nodes`].
    ///
    /// Only when it is new to them. The Wine of Proton 10 and before takes a controller it knows for
    /// one that was unplugged and plugged in again, and so does the game. And only when they can open
    /// it, or it is of no use to them.
    pub fn announce(&self, path: &str) -> io::Result<()> {
        let split = |(dir, kind): &(&'static str, &str)| {
            let name = path.strip_prefix(dir)?.strip_prefix('/')?;
            numbered(name, kind).then_some((*dir, name))
        };
        let Some((dir, name)) = PLACES.iter().find_map(split) else {
            let text = format!("no program looks for a controller at {path:?}");
            return Err(Error::new(ErrorKind::InvalidInput, text));
        };
        let mounts = self.namespace("mnt")?;
        let work = || {
            enter(mounts.as_fd())?;
            match touch(bare(dir)?.as_fd(), name) {
                // It has gone again.
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                done => done,
            }
        };
        thread::scope(|scope| {
            thread::Builder::new()
                .name("announce".into())
                .stack_size(256 * 1024)
                .spawn_scoped(scope, work)?
                .join()
                .unwrap_or_else(|_| Err(Error::other("a thread has ended too early")))
        })
    }
}

/// "event257" for "event".
fn numbered(name: &str, kind: &str) -> bool {
    name.strip_prefix(kind)
        .is_some_and(|n| (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The device of this name. None: it is something else.
fn device(dir: BorrowedFd<'_>, name: &str) -> io::Result<Option<libc::stat>> {
    let stat = about(dir, name)?;
    Ok((stat.st_mode & libc::S_IFMT == libc::S_IFCHR).then_some(stat))
}

/// What the kernel knows about a file. A link is one of its own.
fn about(dir: BorrowedFd<'_>, name: &str) -> io::Result<libc::stat> {
    let name = CString::new(name)?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the name ends in a zero byte, and fstatat fills the whole structure when it returns 0.
    unsafe {
        let flags = libc::AT_SYMLINK_NOFOLLOW;
        match libc::fstatat(dir.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), flags) {
            0 => Ok(stat.assume_init()),
            _ => Err(Error::last_os_error()),
        }
    }
}

/// Moves this thread to where the seat's files are. It stays there, so it must have nothing else to
/// do. No program of the seat is started there: it would have all the rights of this one.
fn enter(mounts: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: the descriptor is that of a namespace, and only this thread changes into it, once it
    // shares its root and its directory with no other.
    let done = unsafe {
        libc::unshare(libc::CLONE_FS) == 0
            && libc::setns(mounts.as_raw_fd(), libc::CLONE_NEWNS) == 0
    };
    if done {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

/// The directory as it is without anything mounted in it. Nobody else sees this copy, and it goes
/// with the descriptor.
fn bare(dir: &str) -> io::Result<OwnedFd> {
    let dir = CString::new(dir)?;
    let flags =
        libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC | libc::AT_SYMLINK_NOFOLLOW as libc::c_uint;
    // SAFETY: the path ends in a zero byte, and the kernel makes the descriptor for us.
    unsafe {
        match libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, dir.as_ptr(), flags) {
            -1 => Err(Error::last_os_error()),
            fd => Ok(OwnedFd::from_raw_fd(fd as i32)),
        }
    }
}

/// Gives a file the time of now, both of its times. With only one of them it would be another event.
fn touch(dir: BorrowedFd<'_>, name: &str) -> io::Result<()> {
    let name = CString::new(name)?;
    let flags = libc::AT_SYMLINK_NOFOLLOW;
    // SAFETY: the name ends in a zero byte, and no times at all stand for now.
    match unsafe { libc::utimensat(dir.as_raw_fd(), name.as_ptr(), ptr::null(), flags) } {
        0 => Ok(()),
        _ => Err(Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;

    #[test]
    fn what_a_device_is_called() {
        for name in ["event0", "event257", "event123456789"] {
            assert!(numbered(name, "event"), "{name}");
        }
        for name in [
            "event",
            "event-1",
            "event1234567890",
            "event1/../event2",
            "eventful",
            "js0",
            "mouse0",
            "",
        ] {
            assert!(!numbered(name, "event"), "{name}");
        }
        assert!(numbered("hidraw3", "hidraw") && !numbered("event3", "hidraw"));
    }

    #[test]
    fn a_file_is_no_device() {
        let dir = std::env::temp_dir().join(format!("seatio-plug-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("event7"), "").unwrap();
        std::os::unix::fs::symlink("/dev/null", dir.join("event8")).unwrap();
        let place = File::open(&dir).unwrap();
        assert!(device(place.as_fd(), "event7").unwrap().is_none());
        // Nor is a link to one, or it could be any device of the host.
        assert!(device(place.as_fd(), "event8").unwrap().is_none());
        assert!(device(place.as_fd(), "event9").is_err());
        let dev = File::open("/dev").unwrap();
        let null = device(dev.as_fd(), "null").unwrap().unwrap().st_rdev;
        assert_eq!((libc::major(null), libc::minor(null)), (1, 3));
        fs::remove_dir_all(&dir).unwrap();
    }
}
