//! Small things every part of the service needs.

use std::cell::Cell;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Threads here do small things. Only the pages one touches cost memory.
pub const STACK: usize = 256 * 1024;

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

thread_local! {
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
}

/// From now on a fault anywhere ends this service as a whole, and its supervisor starts a clean one: better than going on
/// with half of it. Only within [`contain`] it does not.
pub fn end_on_fault() {
    let say = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |what| {
        say(what);
        if !CONTAINED.get() {
            std::process::abort();
        }
    }));
}

/// Reads something a seat has made with a library that was not written here. A fault in there is an error like any other.
/// The bound sees to it that nothing the rest of the service uses can be left half done.
pub fn contain<T>(work: impl FnOnce() -> io::Result<T> + std::panic::UnwindSafe) -> io::Result<T> {
    CONTAINED.set(true);
    let done = std::panic::catch_unwind(work);
    CONTAINED.set(false);
    done.unwrap_or_else(|_| {
        Err(io::Error::other(
            "es hat das Programm verwirrt, das es liest",
        ))
    })
}

fn address_space(change: impl FnOnce(&mut libc::rlimit)) -> io::Result<()> {
    // SAFETY: plain system calls with a limit that lives across them.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_AS, &raw mut limit) != 0 {
            return Err(io::Error::last_os_error());
        }
        change(&mut limit);
        if libc::setrlimit(libc::RLIMIT_AS, &raw const limit) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The most memory this service gets. All it reads has a limit of its own, and this is for the day one of them turns out
/// to be none: then the service ends and starts again, and the server keeps its memory. What it starts gets all there
/// is, see [`run`]: the controller brings up whole seats.
pub fn limit_memory(bytes: u64) {
    if let Err(e) = address_space(|l| l.rlim_cur = bytes.min(l.rlim_max)) {
        crate::log!("no limit for this service's memory: {e}");
    }
}

/// A panic aborts the process, so a poisoned lock cannot be seen; this only saves the ceremony.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// False if the system has no thread for it.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    let made = std::thread::Builder::new()
        .name(name.into())
        .stack_size(STACK)
        .spawn(f);
    if let Err(e) = &made {
        crate::log!("cannot start the thread {name}: {e}");
    }
    made.is_ok()
}

/// A small text file. None if it is missing, unreadable or longer than `max`.
pub fn read(path: &Path, max: u64) -> Option<String> {
    let mut text = String::new();
    let n = File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_string(&mut text)
        .ok()?;
    (n as u64 <= max).then_some(text)
}

pub fn read_num(path: &Path) -> Option<u64> {
    read(path, 64)?.trim().parse().ok()
}

/// Replaces the file in one step: a reader sees the old or the new content, never half of it.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let new = path.with_file_name(format!(
        ".{}.{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = fs::remove_file(&new);
    let done = (|| {
        let mut f = File::options()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&new)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&new, path)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    // SAFETY: the buffer is N bytes long and lives across the call.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), N, 0) };
    if n == N as isize {
        Ok(b)
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            use std::fmt::Write;
            let _ = write!(s, "{x:02x}");
            s
        })
}

pub fn b64url(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

pub fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .ok()
}

/// For a shell: exactly these characters as one word. Control characters have no business in one.
pub fn quote(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A name from a seat, as something to show and to keep: one line, and no novel.
pub fn cut(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}

/// CRC-32 as zip, png and Sunshine use it.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    })
}

/// `2026-12-23T20:15:07Z`
pub fn stamp(t: i64) -> String {
    let (days, s) = (t.div_euclid(86400), t.rem_euclid(86400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// The same the way HTTP has it: `Wed, 23 Dec 2026 20:15:07 GMT`.
pub fn http_date(t: i64) -> String {
    let day = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"]
        [t.div_euclid(86400).rem_euclid(7) as usize];
    let s = stamp(t);
    let month = match &s[5..7] {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        _ => "Dec",
    };
    format!(
        "{day}, {} {month} {} {} GMT",
        &s[8..10],
        &s[..4],
        &s[11..19]
    )
}

/// Seconds since 1970 of `2026-12-23T20:15:07Z` or `2026-12-23T21:15:07.123+01:00`.
pub fn parse_time(s: &str) -> Option<i64> {
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let clock = num(11..13)? * 3600 + num(14..16)? * 60 + num(17..19)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let zone = s
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), rest @ ..] if rest.len() == 5 => {
            let part = |r: std::ops::Range<usize>| zone.get(r)?.parse::<i64>().ok();
            let secs = part(1..3)? * 3600 + part(4..6)? * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    // Howard Hinnant's days_from_civil.
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86400 + clock - offset)
}

/// Opens a regular file below `root`, read-only.
pub fn open_in(root: &File, path: &str) -> io::Result<File> {
    let f = below(root, path, 0)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(f)
}

/// What is in a directory below `root`, in order. No more than `most`.
pub fn names_in(root: &File, path: &str, most: usize) -> io::Result<Vec<String>> {
    let dir = below(root, path, libc::O_DIRECTORY)?;
    // Through the descriptor: its way is not looked up a second time.
    let mut all: Vec<String> = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .take(most)
        .collect();
    all.sort();
    Ok(all)
}

/// A symlink inside cannot lead outside: the seats are only half trusted.
fn below(root: &File, path: &str, flags: i32) -> io::Result<File> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
    const RESOLVE_IN_ROOT: u64 = 0x10;
    let c = CString::new(path)?;
    // O_NONBLOCK so that a fifo planted under the name cannot hold us.
    let all = flags | libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK;
    let how = OpenHow {
        flags: all as u64,
        mode: 0,
        resolve: RESOLVE_IN_ROOT | RESOLVE_NO_MAGICLINKS,
    };
    // SAFETY: the kernel reads one OpenHow and the path, both alive across the call.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            c.as_ptr(),
            &raw const how,
            size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor nobody else owns.
    Ok(unsafe { File::from_raw_fd(fd as RawFd) })
}

/// A directory to open things below.
pub fn open_root(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(path)
}

pub fn read_in(root: &File, path: &str, max: u64) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    if open_in(root, path)?.take(max + 1).read_to_end(&mut b)? as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is too large",
        ));
    }
    Ok(b)
}

pub struct Done {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl Done {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
    /// The last line that says something, for a person. A line marked as an error counts more than what came after it.
    pub fn reason(&self) -> String {
        // "2026-12-23T20:15:07Z [error] what happened" from the controller, "[2026-12-23 20:15:07] [error] ..." from others.
        const MARK: &str = "[error] ";
        let line = |s: &str| {
            let mut all = s.lines().map(str::trim).filter(|l| !l.is_empty()).rev();
            let last = all.clone().next()?;
            Some(all.find(|l| l.contains(MARK)).unwrap_or(last).to_owned())
        };
        let text = line(&self.err)
            .or_else(|| line(&self.out))
            .unwrap_or_else(|| "ohne Meldung".into());
        let text = text
            .split_once(MARK)
            .or_else(|| text.split_once("] "))
            .map_or(text.as_str(), |(_, t)| t);
        text.chars().take(300).collect()
    }
}

/// Runs a program with a clean environment and collects what it says, at most 256 KB of each.
///
/// What it writes goes into files in memory and not into pipes: if this service is replaced while a controller command
/// runs, that command must not die of a closed pipe half way through. After `limit` it is killed with everything it
/// started in its own process group, or left alone if `leave` is set.
pub fn run(program: &Path, args: &[&str], limit: Duration, leave: bool) -> io::Result<Done> {
    let (out, err) = (memfd()?, memfd()?);
    let mut command = Command::new(program);
    // SAFETY: only system calls that are allowed between fork and exec.
    unsafe { command.pre_exec(|| address_space(|l| l.rlim_cur = l.rlim_max)) };
    let mut child = command
        .args(args)
        .env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("HOME", "/root")
        .env("LC_ALL", "C.UTF-8")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .process_group(0)
        .spawn()?;
    if !exits(&child, limit) {
        if leave {
            // Somebody has to collect it when it does end.
            spawn("reap", move || drop(child.wait()));
        } else {
            // SAFETY: the child is not reaped yet, so its process group still belongs to it.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            child.wait()?;
        }
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{name} hat nicht rechtzeitig geantwortet"),
        ));
    }
    let code = child.wait()?.code();
    let text = |mut f: File| -> io::Result<String> {
        f.seek(io::SeekFrom::Start(0))?;
        let mut b = Vec::new();
        f.take(256 * 1024).read_to_end(&mut b)?;
        Ok(String::from_utf8_lossy(&b).into_owned())
    };
    Ok(Done {
        code,
        out: text(out)?,
        err: text(err)?,
    })
}

fn memfd() -> io::Result<File> {
    // SAFETY: a constant C string; the descriptor is fresh and only ours.
    let fd = unsafe { libc::memfd_create(c"board".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

/// Waits for the end of a child without collecting it.
fn exits(child: &Child, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    // SAFETY: plain system calls; the child is ours and not reaped, so its pid cannot have been reused.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as i32, 0) } as RawFd;
    if fd < 0 {
        return false;
    }
    let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if readable(fd.as_raw_fd(), left) {
            return true;
        }
        if left.is_zero() {
            return false;
        }
    }
}

/// Waits until there is something to read, at most this long. A signal can end the wait early.
pub fn readable(fd: RawFd, limit: Duration) -> bool {
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // Rounded up, or the last bit of a wait would turn into a busy loop.
    let ms = limit.as_micros().div_ceil(1000);
    // SAFETY: one valid pollfd.
    unsafe { libc::poll(&raw mut p, 1, i32::try_from(ms).unwrap_or(i32::MAX)) > 0 }
}

/// One decimal, so that a value that barely moves does not count as a change.
pub fn tenth(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        for text in [
            "GTA VI",
            "it's",
            "a\"b$(id)`id`\\",
            "Zelda (Steam Input); rm -rf /",
        ] {
            let d = run(
                Path::new("/bin/sh"),
                &["-c", &format!("X={} sh -c 'printf %s \"$X\"'", quote(text))],
                Duration::from_secs(5),
                false,
            )
            .unwrap();
            assert_eq!(d.out, text);
        }
        assert_eq!(quote("a\nb"), "'ab'");
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(stamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(stamp(1_798_056_907), "2026-12-23T20:15:07Z");
        assert_eq!(stamp(-1), "1969-12-31T23:59:59Z");
        // As `date -u -R` has them.
        for (t, text) in [
            (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
            (951_782_400, "Tue, 29 Feb 2000 00:00:00 GMT"),
            (1_798_056_907, "Wed, 23 Dec 2026 20:15:07 GMT"),
            (1_814_400_000, "Thu, 01 Jul 2027 00:00:00 GMT"),
        ] {
            assert_eq!(http_date(t), text);
        }
        for t in [0, 951_782_400, 1_798_056_907, 4_102_444_799] {
            assert_eq!(parse_time(&stamp(t)), Some(t));
        }
        assert_eq!(
            parse_time("2026-12-23T21:15:07.123456+01:00"),
            Some(1_798_056_907)
        );
        assert_eq!(parse_time("0001-01-01T00:00:00Z"), Some(-62_135_596_800));
        for bad in [
            "",
            "2026-12-23",
            "2026-13-23T20:15:07Z",
            "2026-12-23T20:15:07",
            "2026-12-23T20:15:07ä",
        ] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn reasons() {
        let say = |out: &str, err: &str| {
            Done {
                code: Some(1),
                out: out.into(),
                err: err.into(),
            }
            .reason()
        };
        assert_eq!(say("", ""), "ohne Meldung");
        assert_eq!(
            say(
                "[2026-12-15 22:51:09] [error] GPU ist belegt\n[2026-12-15 22:51:10] [info] cleaned up\n",
                ""
            ),
            "GPU ist belegt"
        );
        assert_eq!(
            say("x", "2026-12-23T20:15:07Z [info] last word\n"),
            "last word"
        );
    }

    #[test]
    fn crc() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn runs_and_times_out() {
        let sh = |text: &str, limit: u64| {
            run(
                Path::new("/bin/sh"),
                &["-c", text],
                Duration::from_millis(limit),
                false,
            )
        };
        let d = sh(
            "echo hi; echo '2026-01-01T00:00:00Z [error] kaputt' >&2; exit 3",
            5000,
        )
        .unwrap();
        assert_eq!(
            (d.code, d.out.as_str(), d.reason().as_str()),
            (Some(3), "hi\n", "kaputt")
        );
        let t = Instant::now();
        assert!(sh("sleep 30 & sleep 30", 200).is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
        // Something left behind in the background does not hold us.
        assert_eq!(sh("sleep 3 & echo x", 5000).unwrap().out, "x\n");
        assert!(t.elapsed() < Duration::from_secs(3));
        let d = sh(
            "head -c 400000 /dev/zero | tr '\\0' a; head -c 200000 /dev/zero | tr '\\0' b >&2",
            5000,
        )
        .unwrap();
        assert_eq!((d.out.len(), d.err.len()), (262_144, 200_000));
    }

    /// Runs one test of this program once more in a process of its own, with a word that tells it so.
    fn again(test: &str, word: &str) -> std::process::Output {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("util::tests::{test}"), "--nocapture"])
            .env("BOARD_TEST", word)
            .output()
            .unwrap()
    }

    fn is_again(word: &str) -> bool {
        std::env::var("BOARD_TEST").is_ok_and(|w| w == word)
    }

    #[test]
    fn a_fault_ends_the_service_or_only_what_it_read() {
        if is_again("fault") {
            end_on_fault();
            let e = contain(|| -> io::Result<()> { panic!("in a library") }).unwrap_err();
            println!("still here: {e}");
            assert!(contain(|| Ok(7)).is_ok_and(|n| n == 7));
            // On another thread, as almost all of the service is.
            let _ = std::thread::spawn(|| panic!("everywhere else")).join();
            println!("nobody is here");
            return;
        }
        use std::os::unix::process::ExitStatusExt;
        let seen = again("a_fault_ends_the_service_or_only_what_it_read", "fault");
        let out = String::from_utf8_lossy(&seen.stdout);
        assert_eq!(seen.status.signal(), Some(libc::SIGABRT), "{out}");
        assert!(
            out.contains("still here: ") && !out.contains("nobody"),
            "{out}"
        );
        let said = String::from_utf8_lossy(&seen.stderr);
        assert!(said.contains("in a library") && said.contains("everywhere else"));
    }

    #[test]
    fn memory_has_an_end_but_not_for_what_is_started() {
        if is_again("memory") {
            limit_memory(256 << 20);
            let limit = |shell: &str| {
                run(
                    Path::new("/bin/sh"),
                    &["-c", shell],
                    Duration::from_secs(5),
                    false,
                )
                .unwrap()
                .out
            };
            println!(
                "child: {}",
                limit("ulimit -v; ulimit -Hv").replace('\n', " ")
            );
            println!("small: {}", vec![1u8; 100 << 20].len());
            println!("large: {}", vec![1u8; 300 << 20].len());
            return;
        }
        let seen = again("memory_has_an_end_but_not_for_what_is_started", "memory");
        let out = String::from_utf8_lossy(&seen.stdout);
        assert!(
            out.contains("child: unlimited unlimited \nsmall: 104857600"),
            "{out}"
        );
        assert!(!seen.status.success() && !out.contains("large: "), "{out}");
    }

    #[test]
    fn a_command_outlives_us_if_it_must() {
        let mark = std::env::temp_dir().join(format!("board-leave-{}", std::process::id()));
        let text = format!("sleep 0.3; echo spoken; echo done > {}", mark.display());
        assert!(
            run(
                Path::new("/bin/sh"),
                &["-c", &text],
                Duration::from_millis(50),
                true
            )
            .is_err()
        );
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(fs::read_to_string(&mark).unwrap(), "done\n");
        fs::remove_file(&mark).unwrap();
    }

    #[test]
    fn a_link_does_not_lead_out_of_the_root() {
        let dir = std::env::temp_dir().join(format!("board-util-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("in/etc")).unwrap();
        fs::write(dir.join("secret"), "out").unwrap();
        fs::write(dir.join("in/etc/passwd"), "in").unwrap();
        std::os::unix::fs::symlink("../secret", dir.join("in/a")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.join("in/b")).unwrap();
        let root = open_root(&dir.join("in")).unwrap();
        assert!(read_in(&root, "a", 100).is_err());
        assert_eq!(read_in(&root, "b", 100).unwrap(), b"in");
        assert!(read_in(&root, "../secret", 100).is_err());
        assert!(read_in(&root, "etc", 100).is_err());
        assert!(read_in(&root, "b", 1).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
