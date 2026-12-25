//! Finding a seat, and the ways into it.

use std::fs::File;
use std::io::{self, Error, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::opened::About;
use crate::stream::Ear;
use crate::{below, opened, process};

/// The player's user, the same in every seat.
const PLAYER: u32 = 1000;

/// How long sway may take for one answer. It draws the game in between, so it is never this slow.
pub(crate) const PATIENCE: Duration = Duration::from_secs(3);

/// Where the host keeps the seats.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The directory with `proc` in it.
    pub root: PathBuf,
    /// The cgroup of the Incus that runs the seats. Nothing outside it is ever looked at.
    pub cgroup: PathBuf,
}

impl Default for Paths {
    fn default() -> Paths {
        Paths {
            root: "/".into(),
            cgroup: "/sys/fs/cgroup/polyseat-unraid-canary".into(),
        }
    }
}

/// One run of a seat's sway.
///
/// A cheap thing to keep and to copy: it holds no connection and nothing of the seat's files, so
/// it never stands in the way of a seat that is being stopped.
#[derive(Clone, Debug)]
pub struct Seat {
    pub name: String,
    /// sway, numbered as on the host.
    pub pid: i32,
    /// The player, numbered as in the seat.
    pub uid: u32,
    /// sway, numbered as in the seat.
    inner: i32,
    start: u64,
    /// `/proc/PID`, which stays that of this very process.
    home: Arc<OwnedFd>,
    pub(crate) proc: PathBuf,
    /// The seat's cgroup, as a directory and as the kernel names it.
    pub(crate) payload: PathBuf,
    group: String,
    pub(crate) ear: Arc<Ear>,
}

impl Seat {
    /// The seat of this name, or None while its sway is not (yet) there to be asked.
    ///
    /// The cgroup says which processes are the seat's. The user cannot: it is the same number for
    /// every seat.
    pub fn find(paths: &Paths, name: &str) -> io::Result<Option<Seat>> {
        if !is_name(name) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{name:?} is no name of a seat"),
            ));
        }
        let proc = paths.root.join("proc");
        let group = format!("lxc.payload.{name}");
        for payload in [
            paths.cgroup.join("daemon").join(&group),
            paths.cgroup.join(&group),
        ] {
            // sway starts programs, and each is called sway for a moment. The oldest is the one.
            let found = process::members(&payload)?
                .into_iter()
                .filter_map(|pid| Seat::at(&proc, &payload, name, pid))
                .min_by_key(|seat| seat.start);
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    fn at(proc: &Path, payload: &Path, name: &str, pid: i32) -> Option<Seat> {
        let home = process::home(proc, pid).ok()?;
        let stat = process::stat(home.as_fd()).ok()?;
        if stat.name != b"sway" || stat.ended() {
            return None;
        }
        let (uid, inner) = process::inside(home.as_fd()).ok()?;
        if uid != PLAYER {
            return None;
        }
        let group = process::group(home.as_fd()).ok()?;
        let seat = Seat {
            name: name.to_string(),
            pid,
            uid,
            inner,
            start: stat.start,
            home: Arc::new(home),
            proc: proc.to_path_buf(),
            payload: payload.to_path_buf(),
            group: process::group_up_to(&group, &format!("lxc.payload.{name}"))?,
            ear: Arc::default(),
        };
        // Without its own socket it is a child of sway, or a sway that has not come far enough.
        let root = seat.root().ok()?;
        below::locate(root.as_fd(), &seat.ipc_path()).ok()?;
        Some(seat)
    }

    /// Whether this sway still runs. A seat that was started again has a new one: find it again.
    pub fn alive(&self) -> bool {
        process::stat(self.home.as_fd()).is_ok_and(|stat| stat.start == self.start && !stat.ended())
    }

    /// Opens a file of the seat for reading.
    ///
    /// The path means what it means inside the seat, whatever links are on the way. Only regular
    /// files are opened. How much to read of them is for the caller to limit.
    pub fn open(&self, path: &str) -> io::Result<File> {
        let root = self.root()?;
        below::file(root.as_fd(), path).map_err(|e| {
            Error::new(
                e.kind(),
                format!("cannot open {path} in seat {}: {e}", self.name),
            )
        })
    }

    /// Made anew for every use: holding it would keep the seat's file system busy.
    pub(crate) fn root(&self) -> io::Result<OwnedFd> {
        process::root(self.home.as_fd()).map_err(|e| self.gone_or(e))
    }

    /// Another file system error, or simply the end of this session, which reads better.
    fn gone_or(&self, e: Error) -> Error {
        if self.alive() { e } else { self.gone() }
    }

    pub(crate) fn gone(&self) -> Error {
        Error::new(
            ErrorKind::NotFound,
            format!("the session of seat {} has ended", self.name),
        )
    }

    /// Whether a process belongs to this seat.
    pub(crate) fn owns(&self, home: std::os::fd::BorrowedFd<'_>) -> bool {
        process::group(home).is_ok_and(|group| process::is_below(&group, &self.group))
    }

    /// The player, numbered as on the host.
    pub(crate) fn player(&self) -> io::Result<u32> {
        process::user(self.home.as_fd()).map_err(|e| self.gone_or(e))
    }

    pub(crate) fn runtime_dir(&self) -> String {
        format!("/run/user/{}", self.uid)
    }

    pub(crate) fn ipc_path(&self) -> String {
        format!(
            "{}/sway-ipc.{}.{}.sock",
            self.runtime_dir(),
            self.uid,
            self.inner
        )
    }

    /// One of the variables sway was started with.
    pub(crate) fn variable(&self, name: &str) -> Option<String> {
        String::from_utf8(process::variable(self.home.as_fd(), name)?).ok()
    }

    /// The program of this seat that has a file open. Looks at the newest ones first.
    pub(crate) fn writer(&self, file: &File) -> Option<OwnedFd> {
        let it = About::file(file)?;
        let mut pids = process::members(&self.payload).ok()?;
        pids.sort_unstable();
        pids.into_iter().rev().find_map(|pid| {
            let home = process::home(&self.proc, pid).ok()?;
            let times = opened::count(home.as_fd(), |f| f.same(&it)).ok()?;
            (times > 0).then_some(home)
        })
    }

    /// One of the tables of the seat's own network.
    pub(crate) fn network(&self, table: &str) -> io::Result<Vec<u8>> {
        process::read(self.home.as_fd(), &format!("net/{table}")).map_err(|e| self.gone_or(e))
    }

    /// One of the seat's namespaces, for a thread to move into.
    pub(crate) fn namespace(&self, kind: &str) -> io::Result<OwnedFd> {
        process::namespace(self.home.as_fd(), kind).map_err(|e| self.gone_or(e))
    }

    /// Connects to a socket of the seat that sway itself listens on.
    ///
    /// Sockets outlive the program that made them, and anybody in the seat can put another one in
    /// their place. The kernel knows who listens.
    pub(crate) fn connect(&self, path: &str, deadline: Instant) -> io::Result<UnixStream> {
        let root = self.root()?;
        let place = below::locate(root.as_fd(), path)?;
        if below::kind(place.as_fd())? != libc::S_IFSOCK {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{path} is not a socket"),
            ));
        }
        let stream = connect(&below::link(place.as_fd()), deadline)?;
        if peer(&stream)? != self.pid {
            let text = format!("{path} belongs to another program than sway");
            return Err(Error::new(ErrorKind::ConnectionRefused, text));
        }
        Ok(stream)
    }
}

/// What polyseatd accepts as a name. It ends up in paths, so there is no way around this.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Connects without ever waiting longer than allowed: a full queue would block forever.
fn connect(path: &str, deadline: Instant) -> io::Result<UnixStream> {
    let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: the descriptor is new and ours; the address is a zeroed one with a short path in it,
    // which leaves a zero byte at the end.
    unsafe {
        let stream = match libc::socket(libc::AF_UNIX, flags, 0) {
            -1 => return Err(Error::last_os_error()),
            fd => UnixStream::from(OwnedFd::from_raw_fd(fd)),
        };
        let mut address: libc::sockaddr_un = MaybeUninit::zeroed().assume_init();
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        if path.len() >= address.sun_path.len() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the path of a socket is too long",
            ));
        }
        for (to, from) in address.sun_path.iter_mut().zip(path.bytes()) {
            *to = from as libc::c_char;
        }
        loop {
            let size = size_of_val(&address) as libc::socklen_t;
            if libc::connect(stream.as_raw_fd(), (&raw const address).cast(), size) == 0 {
                return Ok(stream);
            }
            let e = Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::EAGAIN | libc::EINTR)) {
                return Err(e);
            }
            if Instant::now() >= deadline {
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    "sway does not take new connections",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The process that listens at the other end.
fn peer(stream: &UnixStream) -> io::Result<i32> {
    let mut who = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of_val(&who) as libc::socklen_t;
    // SAFETY: the structure is as large as said.
    let done = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut who).cast(),
            &raw mut size,
        )
    };
    if done == 0 {
        Ok(who.pid)
    } else {
        Err(Error::last_os_error())
    }
}

pub(crate) fn late() -> Error {
    Error::new(ErrorKind::TimedOut, "sway does not answer")
}

/// Waits until a socket can be read or written. An error once the time is up.
pub(crate) fn wait(fd: &impl AsRawFd, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(late());
        }
        // Rounded up, or the last millisecond would be spent in a circle.
        let left = i32::try_from(left.as_millis() + 1).unwrap_or(i32::MAX);
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: one structure, as said.
        match unsafe { libc::poll(&raw mut poll, 1, left) } {
            -1 => {
                let e = Error::last_os_error();
                if e.kind() != ErrorKind::Interrupted {
                    return Err(e);
                }
            }
            0 => {}
            // Also when the other side hung up: reading or writing says what happened.
            _ => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for name in ["seat1", "vince", "a", "0", "living-room-2"] {
            assert!(is_name(name), "{name}");
        }
        let long = "a".repeat(65);
        for name in [
            "",
            "-a",
            "..",
            ".",
            "a/b",
            "../seat1",
            "Seat1",
            "seat 1",
            "seat1\n",
            "sitz\u{e4}",
            long.as_str(),
        ] {
            assert!(!is_name(name), "{name:?}");
            let error = Seat::find(&Paths::default(), name).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn a_seat_that_does_not_run() {
        let paths = Paths {
            root: "/".into(),
            cgroup: "/nowhere/polyseat".into(),
        };
        assert!(Seat::find(&paths, "seat1").unwrap().is_none());
    }
}
