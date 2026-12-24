//! Opening what lies below a seat's root directory.
//!
//! The files there are the player's, and this process is root on the host. A link planted in the
//! seat must never lead to a file of the host, so the kernel resolves every path as if the seat's
//! root were the only one there is.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Error, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

/// How often a path is tried again when a directory was renamed under a "..".
const TRIES: usize = 16;

/// Where a path leads, without opening what is there: looking at a FIFO or a device must not touch
/// it.
pub(crate) fn locate(root: BorrowedFd<'_>, path: &str) -> io::Result<OwnedFd> {
    let path = CString::new(path)?;
    // SAFETY: open_how is three numbers, and zero is right for the ones not set here.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_IN_ROOT | libc::RESOLVE_NO_MAGICLINKS;
    let mut tries = 0;
    loop {
        // SAFETY: the path ends in a zero byte, and `how` is as large as said.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                path.as_ptr(),
                &raw const how,
                size_of_val(&how),
            )
        };
        if fd >= 0 {
            // SAFETY: the kernel has just made this descriptor for us.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) });
        }
        let e = Error::last_os_error();
        tries += 1;
        if tries == TRIES || !matches!(e.raw_os_error(), Some(libc::EAGAIN | libc::EINTR)) {
            return Err(e);
        }
    }
}

/// What kind of thing a descriptor stands for: one of the S_IF numbers.
pub(crate) fn kind(fd: BorrowedFd<'_>) -> io::Result<libc::mode_t> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat fills the whole structure when it returns 0.
    unsafe {
        if libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) != 0 {
            return Err(Error::last_os_error());
        }
        Ok(stat.assume_init().st_mode & libc::S_IFMT)
    }
}

/// The way back to something [`locate`] found. The link is one of our own process, so it leads
/// there and nowhere else.
pub(crate) fn link(fd: BorrowedFd<'_>) -> String {
    format!("/proc/self/fd/{}", fd.as_raw_fd())
}

/// A regular file, for reading.
pub(crate) fn file(root: BorrowedFd<'_>, path: &str) -> io::Result<File> {
    use std::os::fd::AsFd;
    let fd = locate(root, path)?;
    if kind(fd.as_fd())? != libc::S_IFREG {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    File::open(link(fd.as_fd()))
}

/// A regular file right in this directory that belongs to `user` and has no other name, for reading
/// and for giving its room back. A link is not followed: the player must not be able to lead this
/// process, which may do everything, to a file of the seat's root.
pub(crate) fn owned(dir: BorrowedFd<'_>, name: &str, user: u32) -> io::Result<File> {
    use std::os::unix::fs::MetadataExt;
    if name.contains('/') || name == ".." {
        return Err(ErrorKind::InvalidInput.into());
    }
    let name = CString::new(name)?;
    let flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: the name ends in a zero byte, and the kernel makes the descriptor for us.
    let fd = unsafe {
        match libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) {
            -1 => return Err(Error::last_os_error()),
            fd => OwnedFd::from_raw_fd(fd),
        }
    };
    let about = File::from(fd.try_clone()?).metadata()?;
    if !about.is_file() || about.uid() != user || about.nlink() != 1 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "not a file of the player",
        ));
    }
    File::options()
        .read(true)
        .write(true)
        .open(link(std::os::fd::AsFd::as_fd(&fd)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    /// A directory with a seat's root in it and something beside that root which must stay out of
    /// reach.
    struct Bed(PathBuf);

    impl Bed {
        fn new(name: &str) -> Bed {
            let dir =
                std::env::temp_dir().join(format!("seatio-below-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("root/home/player")).unwrap();
            fs::create_dir_all(dir.join("root/etc")).unwrap();
            fs::write(dir.join("root/etc/name"), "of the seat").unwrap();
            fs::write(dir.join("secret"), "of the host").unwrap();
            Bed(dir)
        }

        fn root(&self) -> OwnedFd {
            File::open(self.0.join("root")).unwrap().into()
        }

        fn read(&self, path: &str) -> io::Result<String> {
            let mut text = String::new();
            file(self.root().as_fd(), path)?.read_to_string(&mut text)?;
            Ok(text)
        }
    }

    impl Drop for Bed {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_link_out_of_the_seat_stays_in_the_seat() {
        let bed = Bed::new("links");
        let home = bed.0.join("root/home/player");
        // The same words lead to the host's file for every program that opens the path as it
        // stands.
        symlink(bed.0.join("secret"), home.join("absolute")).unwrap();
        symlink("../../../secret", home.join("relative")).unwrap();
        symlink("../../..", home.join("up")).unwrap();
        assert_eq!(
            fs::read_to_string(home.join("absolute")).unwrap(),
            "of the host"
        );
        assert_eq!(
            fs::read_to_string(home.join("relative")).unwrap(),
            "of the host"
        );
        for path in [
            "/home/player/absolute",
            "/home/player/relative",
            "/home/player/up/secret",
            "/../secret",
            "../secret",
        ] {
            assert_eq!(
                bed.read(path).unwrap_err().kind(),
                ErrorKind::NotFound,
                "{path}"
            );
        }
        // Links that stay inside work, also absolute ones: they mean the seat's own root.
        symlink("/etc/name", home.join("name")).unwrap();
        symlink("../../../../../etc", home.join("etc")).unwrap();
        for path in [
            "/etc/name",
            "etc/name",
            "/home/player/name",
            "/home/player/etc/name",
            "/../../etc/name",
        ] {
            assert_eq!(bed.read(path).unwrap(), "of the seat", "{path}");
        }
    }

    #[test]
    fn a_magic_link_is_refused() {
        let bed = Bed::new("magic");
        // Where a real seat has its /proc, a planted link can point at another process's files.
        symlink(
            format!("/proc/{}/root", std::process::id()),
            bed.0.join("root/out"),
        )
        .unwrap();
        assert!(bed.read("/out/etc/hostname").is_err());
        // The same through a real /proc below the root.
        let host = File::open("/").unwrap();
        let through = format!(
            "/proc/{}/root{}/secret",
            std::process::id(),
            bed.0.display()
        );
        assert_eq!(fs::read_to_string(&through).unwrap(), "of the host");
        assert_eq!(
            file(host.as_fd(), &through).unwrap_err().raw_os_error(),
            Some(libc::ELOOP)
        );
    }

    #[test]
    fn only_regular_files_are_opened() {
        let bed = Bed::new("kinds");
        let fifo = CString::new(bed.0.join("root/fifo").to_str().unwrap()).unwrap();
        // SAFETY: a plain call with a path that ends in a zero byte.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        // Opening a FIFO for reading would wait for a writer that never comes.
        assert_eq!(
            bed.read("/fifo").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            bed.read("/etc").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            bed.read("/missing").unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            bed.read("/etc/na\0me").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}
