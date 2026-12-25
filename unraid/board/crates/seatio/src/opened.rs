//! What a process has open.

use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io;
use std::mem::{MaybeUninit, offset_of};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStringExt;

use crate::{below, process};

/// What the kernel's statx tells, with names for as much of it as is of use here.
#[repr(C)]
pub(crate) struct About {
    _before: [u32; 7],
    mode: u16,
    _pad: u16,
    inode: u64,
    _between: [u32; 22],
    /// The numbers of the device it is.
    major: u32,
    minor: u32,
    /// And of the one it is on.
    on: (u32, u32),
    _after: [u32; 28],
}
const _: () = assert!(
    size_of::<About>() == 256
        && offset_of!(About, inode) == 32
        && offset_of!(About, major) == 128
        && offset_of!(About, on) == 136
);

impl About {
    /// None: it is gone, or nobody can tell without asking for it.
    pub fn of(dir: BorrowedFd<'_>, name: &CStr) -> Option<About> {
        let mut about = MaybeUninit::<About>::zeroed();
        // What is known has to do. Behind an open file may be a server that never answers again.
        let flags = libc::AT_STATX_DONT_SYNC | libc::AT_EMPTY_PATH;
        let mask = libc::STATX_TYPE | libc::STATX_INO;
        // SAFETY: the name ends in a zero byte, and the structure is as large as the kernel's. Zeroes
        // are right for all of it, so it does not matter how much of it the kernel fills.
        unsafe {
            let (dir, name, to) = (dir.as_raw_fd(), name.as_ptr(), about.as_mut_ptr());
            if libc::syscall(libc::SYS_statx, dir, name, flags, mask, to) != 0 {
                return None;
            }
            Some(about.assume_init())
        }
    }

    pub fn file(file: &File) -> Option<About> {
        About::of(file.as_fd(), c"")
    }

    /// The numbers of a device. None: it is something else.
    pub fn device(&self) -> Option<(u32, u32)> {
        let kind = libc::mode_t::from(self.mode) & libc::S_IFMT;
        (kind == libc::S_IFCHR).then_some((self.major, self.minor))
    }

    pub fn same(&self, other: &About) -> bool {
        (self.inode, self.on) == (other.inode, other.on)
    }
}

/// How many of the files that a process has open are like that.
pub(crate) fn count(home: BorrowedFd<'_>, like: impl Fn(&About) -> bool) -> io::Result<usize> {
    let dir = process::open_at(Some(home), c"fd", libc::O_RDONLY | libc::O_DIRECTORY)?;
    let is = |entry: fs::DirEntry| {
        let name = CString::new(entry.file_name().into_vec()).ok()?;
        like(&About::of(dir.as_fd(), &name)?).then_some(())
    };
    let all = fs::read_dir(below::link(dir.as_fd()))?;
    Ok(all.filter_map(|entry| is(entry.ok()?)).count())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn how_often_a_process_has_something_open() {
        let me = process::home(Path::new("/proc"), std::process::id() as i32).unwrap();
        // Nobody has a use for this one.
        let times = || count(me.as_fd(), |f| f.device() == Some((1, 7))).unwrap();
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
        let device = |name| About::of(dev.as_fd(), name).and_then(|f| f.device());
        assert_eq!(device(c"null"), Some((1, 3)));
        assert_eq!(device(c"shm"), None);
        assert_eq!(device(c"nothing"), None);
    }

    #[test]
    fn the_same_file() {
        let place = std::env::temp_dir().join(format!("seatio-open-{}", std::process::id()));
        let all = [place.with_extension("a"), place.with_extension("b")];
        let [a, b] = all.each_ref().map(|p| File::create(p).unwrap());
        let of = |f: &File| About::file(f).unwrap();
        // By another way in, and not by what is in it.
        assert!(of(&a).same(&of(&File::open(&all[0]).unwrap())));
        assert!(!of(&a).same(&of(&b)));
        let me = process::home(Path::new("/proc"), std::process::id() as i32).unwrap();
        assert_eq!(count(me.as_fd(), |f| f.same(&of(&a))).unwrap(), 1);
        all.iter().for_each(|p| fs::remove_file(p).unwrap());
    }
}
