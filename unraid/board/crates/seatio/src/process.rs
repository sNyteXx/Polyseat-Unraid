//! What /proc and the cgroups say about processes.
//!
//! Names and command lines are chosen by the processes themselves, so every reader here takes any
//! bytes.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Error, ErrorKind, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::Path;

/// More than any file of /proc read here has, except the command line of somebody who tries.
const LIMIT: u64 = 256 * 1024;

/// A seat has a hundred cgroups or so. Its root can make more, up to here.
const GROUPS: usize = 4096;
const DEPTH: usize = 32;

/// The line of /proc/PID/stat, as far as it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub pid: i32,
    pub name: Vec<u8>,
    pub state: u8,
    pub parent: i32,
    /// Clock ticks after the start of the host. Together with the number this names one process for
    /// good.
    pub start: u64,
}

impl Stat {
    /// Whether nothing but the entry in the table is left.
    pub fn ended(&self) -> bool {
        matches!(self.state, b'Z' | b'X' | b'x')
    }
}

fn number<T: std::str::FromStr>(word: &[u8]) -> Option<T> {
    std::str::from_utf8(word).ok()?.trim().parse().ok()
}

fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
}

pub(crate) fn parse_stat(line: &[u8]) -> Option<Stat> {
    // The name may hold brackets, spaces and line breaks, but nothing after it does.
    let open = line.iter().position(|b| *b == b'(')?;
    let close = line.iter().rposition(|b| *b == b')')?;
    let name = line.get(open + 1..close)?.to_vec();
    let mut rest = words(&line[close + 1..]);
    let state = *rest.next()?.first()?;
    let parent = number(rest.next()?)?;
    // Field 22 of the line; the parent was field 4.
    let start = number(rest.nth(17)?)?;
    Some(Stat {
        pid: number(&line[..open])?,
        name,
        state,
        parent,
        start,
    })
}

/// A directory of /proc/PID. Everything read through it is about this process, even if its number
/// is given away again.
pub(crate) fn home(proc: &Path, pid: i32) -> io::Result<OwnedFd> {
    let path = CString::new(
        proc.join(pid.to_string())
            .into_os_string()
            .into_encoded_bytes(),
    )?;
    open_at(None, &path, libc::O_PATH | libc::O_DIRECTORY)
}

pub(crate) fn open_at(
    dir: Option<BorrowedFd<'_>>,
    name: &CStr,
    flags: libc::c_int,
) -> io::Result<OwnedFd> {
    let dir = dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd());
    // SAFETY: the name ends in a zero byte, and the kernel makes the descriptor for us.
    unsafe {
        match libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC) {
            -1 => Err(Error::last_os_error()),
            fd => Ok(OwnedFd::from_raw_fd(fd)),
        }
    }
}

/// One of the files of a process, up to [`LIMIT`].
pub(crate) fn read(home: BorrowedFd<'_>, name: &str) -> io::Result<Vec<u8>> {
    let fd = open_at(Some(home), &CString::new(name)?, libc::O_RDONLY)?;
    let mut bytes = Vec::new();
    File::from(fd).take(LIMIT).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// One of the variables a process was started with.
pub(crate) fn variable(home: BorrowedFd<'_>, name: &str) -> Option<Vec<u8>> {
    let all = read(home, "environ").ok()?;
    let value = all
        .split(|b| *b == 0)
        .find_map(|pair| pair.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
    Some(value.to_vec())
}

pub(crate) fn namespace(home: BorrowedFd<'_>, kind: &str) -> io::Result<OwnedFd> {
    let name = CString::new(format!("ns/{kind}"))?;
    open_at(Some(home), &name, libc::O_RDONLY)
}

/// The root directory a process sees.
pub(crate) fn root(home: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    open_at(
        Some(home),
        &CString::new("root")?,
        libc::O_PATH | libc::O_DIRECTORY,
    )
}

pub(crate) fn stat(home: BorrowedFd<'_>) -> io::Result<Stat> {
    parse_stat(&read(home, "stat")?)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "a line of /proc makes no sense"))
}

/// The user a process runs as and its number, both the way the innermost container sees them.
pub(crate) fn inside(home: BorrowedFd<'_>) -> io::Result<(u32, i32)> {
    let status = read(home, "status")?;
    let map = read(home, "uid_map")?;
    parse_inside(&status, &map)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "a process without a user"))
}

/// The user a process runs as, the way this process sees them.
pub(crate) fn user(home: BorrowedFd<'_>) -> io::Result<u32> {
    parse_user(&read(home, "status")?)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "a process without a user"))
}

fn field<'a>(status: &'a [u8], name: &[u8]) -> Option<impl Iterator<Item = &'a [u8]>> {
    status
        .split(|b| *b == b'\n')
        .find_map(|line| line.strip_prefix(name))
        .map(words)
}

fn parse_user(status: &[u8]) -> Option<u32> {
    number(field(status, b"Uid:")?.next()?)
}

fn parse_inside(status: &[u8], map: &[u8]) -> Option<(u32, i32)> {
    let user = parse_user(status)?;
    let pid: i32 = number(field(status, b"NSpid:")?.last()?)?;
    let user = map.split(|b| *b == b'\n').find_map(|line| {
        let mut line = words(line);
        let (inner, outer, count): (u32, u32, u32) = (
            number(line.next()?)?,
            number(line.next()?)?,
            number(line.next()?)?,
        );
        let offset = user.checked_sub(outer).filter(|offset| *offset < count)?;
        inner.checked_add(offset)
    })?;
    Some((user, pid))
}

/// The cgroup of a process, as the kernel names it.
pub(crate) fn group(home: BorrowedFd<'_>) -> io::Result<String> {
    parse_group(&read(home, "cgroup")?)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "a process without a cgroup"))
}

fn parse_group(text: &[u8]) -> Option<String> {
    let line = text
        .split(|b| *b == b'\n')
        .find_map(|line| line.strip_prefix(b"0::"))?;
    String::from_utf8(line.to_vec()).ok()
}

/// The part of a cgroup's path up to and including the directory `name`.
pub(crate) fn group_up_to(group: &str, name: &str) -> Option<String> {
    let mut end = 0;
    for part in group.split('/') {
        end += part.len();
        if part == name {
            return Some(group[..end].to_string());
        }
        end += 1;
    }
    None
}

/// Whether a cgroup is `above` or lies below it.
pub(crate) fn is_below(group: &str, above: &str) -> bool {
    group
        .strip_prefix(above)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Every process of a cgroup and of those below it. None at all if there is no such cgroup.
pub(crate) fn members(group: &Path) -> io::Result<Vec<i32>> {
    let mut pids = Vec::new();
    walk(group, &mut |dir| {
        pids.extend(listed(dir)?);
        Ok(())
    })?;
    Ok(pids)
}

/// The processes of one cgroup, without those of the ones below it.
pub(crate) fn listed(group: &Path) -> io::Result<Vec<i32>> {
    let bytes = match std::fs::read(group.join("cgroup.procs")) {
        Ok(bytes) => bytes,
        // Gone since we saw it, or one that holds threads instead of processes.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOENT | libc::ENODEV | libc::EOPNOTSUPP)
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(e) => {
            return Err(Error::new(
                e.kind(),
                format!("cannot read the processes of {}: {e}", group.display()),
            ));
        }
    };
    // A process this one cannot see is listed as 0.
    Ok(bytes
        .split(|b| *b == b'\n')
        .filter_map(number::<i32>)
        .filter(|pid| *pid > 0)
        .collect())
}

/// Calls `each` for a cgroup and all below it, parents first.
pub(crate) fn walk(group: &Path, each: &mut dyn FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    let mut open = vec![(group.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = open.pop() {
        seen += 1;
        if seen > GROUPS {
            return Err(Error::other(format!(
                "{} has more than {GROUPS} cgroups below it",
                group.display()
            )));
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(Error::new(
                    e.kind(),
                    format!("cannot read the cgroup {}: {e}", dir.display()),
                ));
            }
        };
        each(&dir)?;
        if depth < DEPTH {
            let below = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
            open.extend(below.map(|e| (e.path(), depth + 1)));
        }
    }
    Ok(())
}

/// Sends a signal to exactly the process `check` agrees to. The number may be given to another
/// process at any moment, so the process is held first and looked at then. False if it is gone or
/// not wanted any more.
pub(crate) fn signal(
    proc: &Path,
    pid: i32,
    signal: libc::c_int,
    check: impl FnOnce(BorrowedFd<'_>) -> bool,
) -> io::Result<bool> {
    // SAFETY: plain system calls; the descriptor made here belongs to us.
    let held = unsafe {
        match libc::syscall(libc::SYS_pidfd_open, pid, 0) {
            -1 => {
                let e = Error::last_os_error();
                return if e.raw_os_error() == Some(libc::ESRCH) {
                    Ok(false)
                } else {
                    Err(e)
                };
            }
            fd => OwnedFd::from_raw_fd(fd as i32),
        }
    };
    let Ok(home) = home(proc, pid) else {
        return Ok(false);
    };
    if !check(home.as_fd()) {
        return Ok(false);
    }
    // SAFETY: no pointers but a null one, which means "as kill() would".
    let sent = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            held.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if sent == 0 {
        return Ok(true);
    }
    let e = Error::last_os_error();
    if e.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(e)
    }
}

/// When a process started, in seconds after 1970.
pub(crate) fn since(proc: &Path, start: u64) -> io::Result<u64> {
    let text = std::fs::read(proc.join("stat"))?;
    let boot = text
        .split(|b| *b == b'\n')
        .find_map(|line| number::<u64>(line.strip_prefix(b"btime ")?));
    let boot = boot.ok_or_else(|| {
        Error::new(
            ErrorKind::InvalidData,
            "/proc/stat does not say when the host started",
        )
    })?;
    // SAFETY: a question without arguments that matter.
    let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .unwrap_or(100)
        .max(1);
    Ok(boot + start / ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_stat() {
        let line = b"4242 (reaper) S 17 4242 17 0 -1 4194560 500 0 0 0 1 2 0 0 20 0 1 0 987654 3000000 200 18446744073709551615\n";
        let stat = parse_stat(line).unwrap();
        assert_eq!(
            stat,
            Stat {
                pid: 4242,
                name: b"reaper".to_vec(),
                state: b'S',
                parent: 17,
                start: 987654
            }
        );
        assert!(!stat.ended());
    }

    #[test]
    fn a_process_can_call_itself_anything() {
        // The name tries to look like the end of the name and three fields of its own.
        let line = b"7 (a) R 1 (\n) Z 1) S 6 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 55 0 0\n";
        let stat = parse_stat(line).unwrap();
        assert_eq!(
            (stat.name.as_slice(), stat.state, stat.parent, stat.start),
            (&b"a) R 1 (\n) Z 1"[..], b'S', 6, 55)
        );
        for broken in [
            &b""[..],
            b"7",
            b"7 (a",
            b"7 (a)",
            b"7 (a) S",
            b"7 a) S (6",
            b"7 (a) S 1 2 3",
            b"x (a) S 6 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 55",
            b")(",
        ] {
            assert_eq!(parse_stat(broken), None, "{broken:?}");
        }
    }

    #[test]
    fn users_and_numbers_as_the_seat_sees_them() {
        let status = b"Name:\tUid: 5\nUmask:\t0022\nUid:\t1001000\t0\t0\t0\nGid:\t5\t5\t5\t5\nNSpid:\t3920\t411\t7\n";
        assert_eq!(
            parse_inside(status, b"         0    1000000      65536\n"),
            Some((1000, 7))
        );
        // The second line counts too, and a user outside every range is nobody's.
        assert_eq!(
            parse_inside(status, b"0 1 1\n1 1000000 65536\n"),
            Some((1001, 7))
        );
        assert_eq!(parse_inside(status, b"0 2000000 65536\n"), None);
        assert_eq!(parse_inside(status, b"4294967295 1000000 65536\n"), None);
        assert_eq!(parse_inside(b"NSpid:\t5\n", b"0 0 4294967295\n"), None);
        assert_eq!(
            parse_inside(b"Uid:\t5\nNSpid:\n", b"0 0 4294967295\n"),
            None
        );
        assert_eq!(
            parse_inside(b"Uid:\t5\nNSpid:\t8\n", b"0 0 4294967295\n"),
            Some((5, 8))
        );
    }

    #[test]
    fn groups() {
        assert_eq!(
            parse_group(b"1:name=systemd:/x\n0::/a/b\n").unwrap(),
            "/a/b"
        );
        assert_eq!(parse_group(b"1:name=systemd:/x\n"), None);
        let group = "/polyseat/daemon/lxc.payload.seat1/user.slice/lxc.payload.seat1/x";
        assert_eq!(
            group_up_to(group, "lxc.payload.seat1").unwrap(),
            "/polyseat/daemon/lxc.payload.seat1"
        );
        assert_eq!(group_up_to(group, "lxc.payload.seat"), None);
        assert!(is_below(group, "/polyseat/daemon/lxc.payload.seat1"));
        assert!(is_below(
            "/polyseat/daemon/lxc.payload.seat1",
            "/polyseat/daemon/lxc.payload.seat1"
        ));
        assert!(!is_below(
            "/polyseat/daemon/lxc.payload.seat12/x",
            "/polyseat/daemon/lxc.payload.seat1"
        ));
        assert!(!is_below(
            "/user.slice",
            "/polyseat/daemon/lxc.payload.seat1"
        ));
    }

    /// A process called sleep. It has another name for a moment after it was started.
    fn sleeper() -> std::process::Child {
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let name = format!("/proc/{}/comm", child.id());
        while std::fs::read_to_string(&name).unwrap() != "sleep\n" {
            std::thread::yield_now();
        }
        child
    }

    #[test]
    fn a_signal_reaches_only_what_was_checked() {
        let mut child = sleeper();
        let pid = child.id() as i32;
        let proc = Path::new("/proc");
        assert!(!signal(proc, pid, libc::SIGKILL, |_| false).unwrap());
        assert!(child.try_wait().unwrap().is_none());
        assert!(
            signal(proc, pid, libc::SIGKILL, |home| stat(home)
                .is_ok_and(|s| s.name == b"sleep"))
            .unwrap()
        );
        child.wait().unwrap();
        // The number is free again: nobody is asked, and nothing is sent.
        assert!(
            !signal(proc, pid, libc::SIGKILL, |_| panic!(
                "there is nobody to check"
            ))
            .unwrap()
        );
    }

    #[test]
    fn a_held_process_is_not_its_successor() {
        let mut child = sleeper();
        let held = home(Path::new("/proc"), child.id() as i32).unwrap();
        assert_eq!(stat(held.as_fd()).unwrap().name, b"sleep");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(stat(held.as_fd()).is_err());
    }
}
