//! How long every picture of a running program takes.
//!
//! MangoHud is in every game of a seat, because it is what holds the frame rate. It can also write a
//! line for each picture into a file. polyseat-fps writes its settings anew whenever a device
//! connects, and with those it stays silent; [`Seat::set_timing`] changes them after that. MangoHud
//! rereads them while the game runs, and begins a new file each time.
//!
//! The files are the player's, so names and numbers in them are taken as they come, but only so
//! many of them, and nothing but a file of the player's own is ever opened for writing.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::time::{Duration, Instant};

use crate::seat::Seat;
use crate::sway::tidy;
use crate::{below, process};

/// Where polyseat-fps writes what MangoHud is to do.
const SETTINGS: &str = "/home/player/.config/MangoHud/MangoHud.conf";

/// Memory that every program of the seat can write to, also one in a container of Steam's. The
/// settings may outlive the seat's session, so this has to be a directory that is always there.
const PLACE: &str = "/dev/shm";

/// What polyseat-fps writes for an overlay that nobody sees.
const SILENT: &str = "no_display=1";

/// The same for the eye. But MangoHud measures only while it has something to show, so it shows an
/// overlay without anything in it, and that one is transparent.
const RECORDING: [&str; 6] = [
    "alpha=0",
    "background_alpha=0",
    "legacy_layout=0",
    "fps_sampling_period=1000",
    "autostart_log=1",
    "output_folder=/dev/shm",
];

/// What a start command tells MangoHud itself. With "read_cfg" in it the settings count as well, but
/// not where both say something.
const VARIABLE: &str = "MANGOHUD_CONFIG";

/// "_2026-12-24_17-28-40.csv", which follows the name of the program.
const STAMP: &str = "_0000-00-00_00-00-00";
/// MangoHud writes a second file when it has closed one.
const CLOSED: &str = "_summary.csv";

/// More than any seat has at a time.
const NAMES: usize = 4096;
const LOGS: usize = 16;
/// A picture takes a hundred bytes, so this is a minute of a very fast game.
const MOST: usize = 1 << 20;
/// Of a file that was there before the board, only the end is of interest.
const TAIL: u64 = 64 << 10;
/// So much is read before its memory is given back.
const PIECE: u64 = 256 << 10;
/// A program that draws nothing for so long has ended, or begins a new file when it goes on.
const DEAD: Duration = Duration::from_secs(3600);

/// What one program has drawn since the last look.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    /// As MangoHud calls it. That of a Windows program has no ".exe".
    pub program: String,
    /// When it began to write, as text that sorts. It begins anew with every device that connects.
    pub run: String,
    /// It was started with a limit of its own, so the one in the settings means nothing to it.
    pub bound: bool,
    /// The time from one picture to the next, in milliseconds.
    pub times: Vec<f32>,
}

/// What the programs of a seat are told at the moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// They write down how long their pictures take.
    pub on: bool,
    /// So many pictures a second they may draw. 0: as many as they can.
    pub limit: u32,
    /// And so many if it were only for Polyseat, which goes by what the device gets.
    pub rate: u32,
}

/// Follows what the programs of one seat write.
#[derive(Default)]
pub struct Recorder {
    logs: HashMap<String, Log>,
}

struct Log {
    file: File,
    program: String,
    run: String,
    bound: bool,
    /// Read up to here, and the memory given back up to there.
    at: u64,
    free: u64,
    /// The beginning of a line whose end was not there yet.
    rest: Vec<u8>,
    grew: Instant,
}

impl Seat {
    /// None: nobody has written settings yet, or somebody else than Polyseat has.
    pub fn timing(&self) -> io::Result<Option<Timing>> {
        let mut text = String::new();
        match self.open(SETTINGS) {
            Ok(file) => file.take(16 << 10).read_to_string(&mut text)?,
            Err(e) if e.kind() == ErrorKind::NotFound && self.alive() => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(says(&text))
    }

    /// Has programs write down how long their pictures take, or no longer, and draw at most so many
    /// of them a second. None: as many as Polyseat says. Everything else in the settings stays. The
    /// next device that connects undoes it.
    pub fn set_timing(&self, on: bool, limit: Option<u32>) -> io::Result<()> {
        self.exec(&change(on, limit))
    }
}

/// A limit that is not Polyseat's has that one behind it: "fps_limit=60 #120". For MangoHud
/// everything from the "#" on is a comment.
fn says(settings: &str) -> Option<Timing> {
    let has = |line: &str| settings.lines().any(|l| l.trim() == line);
    let on = RECORDING.iter().all(|l| has(l));
    let mut limits = settings
        .lines()
        .find_map(|l| l.trim().strip_prefix("fps_limit="))
        .unwrap_or("")
        .split('#')
        .map(|n| n.trim().parse().ok());
    let limit = limits.next().flatten().unwrap_or(0);
    (on || has(SILENT)).then(|| Timing {
        on,
        limit,
        rate: limits.next().flatten().unwrap_or(limit),
    })
}

/// polyseat-fps puts a whole new file in the place of the old one. If it does so meanwhile, its
/// frame rate counts, and this has to be done once more.
fn change(on: bool, limit: Option<u32>) -> String {
    let mut edit = if on {
        format!("s|^{SILENT}$|{}|", RECORDING.join("\\n"))
    } else {
        let (first, rest) = (RECORDING[0], &RECORDING[1..]);
        let gone: String = rest.iter().map(|l| format!(";\\|^{l}$|d")).collect();
        format!("s|^{first}$|{SILENT}|{gone}")
    };
    // Back to Polyseat's own first, whatever is there.
    edit.push_str(";s|^fps_limit=.*#\\([0-9]*\\)$|fps_limit=\\1|");
    if let Some(limit) = limit {
        edit.push_str(&format!(
            ";s|^fps_limit=\\([0-9]*\\)$|fps_limit={limit} #\\1|"
        ));
    }
    format!(
        "cd \"${{XDG_CONFIG_HOME:-$HOME/.config}}/MangoHud\" && a=$(stat -c %i MangoHud.conf) \
         && sed '{edit}' MangoHud.conf >board.tmp && [ \"$a\" = \"$(stat -c %i MangoHud.conf)\" ] \
         && mv board.tmp MangoHud.conf"
    )
}

impl Recorder {
    /// Everything that was drawn since the last call. A program is in it if it drew at all.
    pub fn look(&mut self, seat: &Seat) -> io::Result<Vec<Drawn>> {
        let root = seat.root()?;
        let place = below::locate(root.as_fd(), PLACE)?;
        // Costs a look at what the seat's programs have open, so it is only done for a new log.
        let bound = |log: &File| {
            let variable = process::variable(seat.writer(log)?.as_fd(), VARIABLE)?;
            Some(names_limit(&variable))
        };
        self.read(place.as_fd(), seat.player()?, &|log| {
            bound(log).unwrap_or(false)
        })
    }

    fn read(
        &mut self,
        place: BorrowedFd<'_>,
        player: u32,
        bound: &dyn Fn(&File) -> bool,
    ) -> io::Result<Vec<Drawn>> {
        let names: Vec<String> = fs::read_dir(below::link(place))?
            .take(NAMES)
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        let mut here: Vec<(&str, &str, &String)> = names
            .iter()
            .filter_map(|n| parts(n).map(|(program, run)| (run, program, n)))
            .collect();
        // The newest ones, if somebody has filled the place with others.
        here.sort_unstable();
        let here = &here[here.len().saturating_sub(LOGS)..];
        self.logs.retain(|n, _| here.iter().any(|h| h.2 == n));
        let mut all = Vec::new();
        for (run, program, name) in here {
            if !self.logs.contains_key(*name) {
                // One that cannot be opened is none of MangoHud's.
                let Ok(file) = below::owned(place, name, player) else {
                    continue;
                };
                let bound = bound(&file);
                self.logs
                    .insert((*name).clone(), Log::new(file, program, run, bound)?);
            }
            let Some(log) = self.logs.get_mut(*name) else {
                continue;
            };
            let closed = format!("{}{CLOSED}", name.trim_end_matches(".csv"));
            // Asked first: whatever is written before the second file is there is in the first one.
            let closed = names.contains(&closed).then_some(closed);
            let times = log.read()?;
            let dead = log.grew.elapsed() > DEAD;
            if !times.is_empty() {
                all.push(Drawn {
                    program: log.program.clone(),
                    run: log.run.clone(),
                    bound: log.bound,
                    times,
                });
            } else if closed.is_some() || dead {
                self.logs.remove(*name);
                for n in [Some((*name).clone()), closed].into_iter().flatten() {
                    remove(place, &n);
                }
            }
        }
        Ok(all)
    }
}

impl Log {
    fn new(file: File, program: &str, run: &str, bound: bool) -> io::Result<Log> {
        let size = file.metadata()?.size();
        let at = if size > 2 * TAIL { size - TAIL } else { 0 };
        Ok(Log {
            file,
            program: tidy(program),
            run: run.into(),
            bound,
            at,
            free: 0,
            // Cut in the middle, the first line makes no sense, and that is how it is told.
            rest: if at > 0 { b"?".to_vec() } else { Vec::new() },
            grew: Instant::now(),
        })
    }

    fn read(&mut self) -> io::Result<Vec<f32>> {
        let mut times = Vec::new();
        let mut buffer = vec![0; 32 << 10];
        let mut sum = 0;
        while sum < MOST {
            let n = self.file.read_at(&mut buffer, self.at)?;
            if n == 0 {
                break;
            }
            self.at += n as u64;
            sum += n;
            self.rest.extend_from_slice(&buffer[..n]);
            let end = self.rest.iter().rposition(|b| *b == b'\n');
            if let Some(end) = end {
                times.extend(self.rest[..end].split(|b| *b == b'\n').filter_map(took));
                self.rest.drain(..=end);
            }
            // No line of MangoHud's is that long.
            if self.rest.len() > 4096 {
                self.rest.clear();
            }
        }
        if sum > 0 {
            self.grew = Instant::now();
        }
        if self.at - self.free >= PIECE || sum == 0 && self.at - self.free >= 4096 {
            self.give_back();
        }
        Ok(times)
    }

    /// The file would grow by fifty megabytes an hour, and all of it is memory. What was read goes
    /// back to the system, while MangoHud writes on at the end.
    fn give_back(&mut self) {
        let (from, to) = (self.free, self.at & !4095);
        // SAFETY: a plain system call on a descriptor that is ours.
        unsafe {
            libc::fallocate(
                self.file.as_raw_fd(),
                libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                from as libc::off_t,
                (to - from) as libc::off_t,
            );
        }
        self.free = to;
    }
}

/// "GTA6_2026-12-24_17-28-40.csv": the program, and since when.
fn parts(name: &str) -> Option<(&str, &str)> {
    let name = name.strip_suffix(".csv")?;
    let (program, stamp) = name.split_at_checked(name.len().checked_sub(STAMP.len())?)?;
    let fits = |(a, b): (u8, u8)| {
        if b == b'0' {
            a.is_ascii_digit()
        } else {
            a == b
        }
    };
    let ok = !program.is_empty() && stamp.bytes().zip(STAMP.bytes()).all(fits);
    ok.then(|| (program, &stamp[1..]))
}

/// "read_cfg,fps_limit=0": it is a limit of its own even if that one lets it draw as much as it can.
fn names_limit(variable: &[u8]) -> bool {
    let mut words = variable.split(|b| b",:;=".contains(b));
    words.any(|w| w.trim_ascii() == b"fps_limit")
}

/// The second number of a line, if it is one about a picture: "118.2,8.46,...". The first lines of a
/// file are about the machine.
fn took(line: &[u8]) -> Option<f32> {
    let mut numbers = line
        .split(|b| *b == b',')
        .map(|w| std::str::from_utf8(w).ok()?.parse::<f32>().ok());
    numbers.next()??;
    numbers.next()?.filter(|ms| *ms > 0.0 && *ms < 1e7)
}

fn remove(place: BorrowedFd<'_>, name: &str) {
    if let Ok(name) = CString::new(name) {
        // SAFETY: the name ends in a zero byte. It has no slash, so it is right in this directory.
        unsafe { libc::unlinkat(place.as_raw_fd(), name.as_ptr(), 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    const HEAD: &str = "os,cpu,gpu,ram,kernel,driver,cpuscheduler\nArch Linux,Intel Core i7-14700K,Intel(R) Graphics (RPL-S),82116276,6.18.64,,powersave\nfps,frametime,cpu_load,cpu_power,gpu_load,cpu_temp,gpu_temp,gpu_core_clock,gpu_mem_clock,gpu_vram_used,gpu_power,ram_used,swap_used,process_rss,cpu_mhz,elapsed\n";

    /// A directory like the one in the seat, on a file system of its own: only there can memory be given back.
    struct Shelf(PathBuf);

    impl Shelf {
        fn new(name: &str) -> Shelf {
            let dir = PathBuf::from(format!("/dev/shm/seatio-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Shelf(dir)
        }

        fn log(&self, name: &str) -> File {
            File::options()
                .create(true)
                .append(true)
                .open(self.0.join(name))
                .unwrap()
        }

        fn look(&self, r: &mut Recorder) -> Vec<Drawn> {
            let place: OwnedFd = File::open(&self.0).unwrap().into();
            // SAFETY: asks for a number.
            r.read(place.as_fd(), unsafe { libc::geteuid() }, &|_| false)
                .unwrap()
        }

        fn names(&self) -> Vec<String> {
            let mut all: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            all.sort();
            all
        }
    }

    impl Drop for Shelf {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn line(ms: f32) -> String {
        format!(
            "{},{ms},8.35455,0,97,37,64,2535,1250,11.2,212,47.1782,0,0,5500,33976994\n",
            1000.0 / ms
        )
    }

    #[test]
    fn names_of_files() {
        assert_eq!(
            parts("vkcube_2026-12-24_17-28-40.csv"),
            Some(("vkcube", "2026-12-24_17-28-40"))
        );
        assert_eq!(
            parts("The Game_ 2_2026-12-24_17-28-40.csv"),
            Some(("The Game_ 2", "2026-12-24_17-28-40"))
        );
        for no in [
            "vkcube_2026-12-24_17-28-40_summary.csv",
            "_2026-12-24_17-28-40.csv",
            "2026-12-24_17-28-40.csv",
            "vkcube_2026-12-24_17-28-4x.csv",
            "vkcube_2026-12-24.csv",
            "u1000-Shm_125376fc",
            "spü_026-12-24_17-28-40.csv",
            ".csv",
            "",
        ] {
            assert_eq!(parts(no), None, "{no}");
        }
    }

    #[test]
    fn numbers() {
        assert_eq!(
            took(b"60.0009,16.6664,8.35,0,0,37,0,0,0,0,0,47.1,0,0,5500,33976994"),
            Some(16.6664)
        );
        assert_eq!(took(b"1.00015,999.848"), Some(999.848));
        for no in [
            &b"fps,frametime,cpu_load"[..],
            b"Arch Linux,8.0",
            b"60.0",
            b"60.0,",
            b"60.0,nan",
            b"60.0,-1",
            b"60.0,inf",
            b"60.0,0",
            b"\xff,\xfe",
            b"",
        ] {
            assert_eq!(took(no), None, "{:?}", String::from_utf8_lossy(no));
        }
    }

    #[test]
    fn whoever_has_a_limit_already() {
        for yes in [
            "read_cfg,fps_limit=0,vulkan_present_mode=mailbox",
            "fps_limit=60+30",
            "no_display; fps_limit = 60",
        ] {
            assert!(names_limit(yes.as_bytes()), "{yes}");
        }
        for no in [
            "",
            "read_cfg",
            "read_cfg,fps_limit_method=late,position=fps_limits",
        ] {
            assert!(!names_limit(no.as_bytes()), "{no}");
        }
        // It is asked about once for each log, and that is where it stays.
        let shelf = Shelf::new("limit");
        let place: OwnedFd = File::open(&shelf.0).unwrap().into();
        let (mut r, asked) = (Recorder::default(), std::cell::Cell::new(0));
        let mut look = || {
            let bound = |log: &File| {
                asked.set(asked.get() + 1);
                log.metadata().unwrap().size() > 0
            };
            // SAFETY: asks for a number.
            r.read(place.as_fd(), unsafe { libc::geteuid() }, &bound)
                .unwrap()
        };
        let (mut a, mut b) = (
            shelf.log("a_2026-12-24_17-28-40.csv"),
            shelf.log("b_2026-12-24_17-28-40.csv"),
        );
        write!(a, "{HEAD}").unwrap();
        assert_eq!(look(), []);
        for _ in 0..3 {
            write!(a, "{}", line(8.0)).unwrap();
            write!(b, "{}", line(8.0)).unwrap();
            let all: Vec<_> = look().into_iter().map(|d| (d.program, d.bound)).collect();
            assert_eq!(all, [("a".into(), true), ("b".into(), false)]);
        }
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn every_picture_counts_once() {
        let shelf = Shelf::new("once");
        let mut r = Recorder::default();
        assert_eq!(shelf.look(&mut r), []);
        let mut log = shelf.log("GTA6_2026-12-24_17-28-40.csv");
        write!(log, "{HEAD}{}{}", line(8.5), line(8.25)).unwrap();
        let drawn = |times: &[f32]| Drawn {
            program: "GTA6".into(),
            run: "2026-12-24_17-28-40".into(),
            bound: false,
            times: times.into(),
        };
        assert_eq!(shelf.look(&mut r), [drawn(&[8.5, 8.25])]);
        assert_eq!(shelf.look(&mut r), []);
        // Half a line is no line yet.
        let next = line(40.5);
        write!(log, "{}{}", line(8.0), &next[..6]).unwrap();
        assert_eq!(shelf.look(&mut r), [drawn(&[8.0])]);
        write!(log, "{}", &next[6..]).unwrap();
        assert_eq!(shelf.look(&mut r), [drawn(&[40.5])]);
    }

    #[test]
    fn a_closed_log_is_read_to_its_end_and_goes() {
        let shelf = Shelf::new("closed");
        let mut r = Recorder::default();
        write!(
            shelf.log("a_2026-12-24_17-28-40.csv"),
            "{HEAD}{}",
            line(8.0)
        )
        .unwrap();
        write!(shelf.log("a_2026-12-24_17-28-40_summary.csv"), "x").unwrap();
        write!(
            shelf.log("a_2026-12-24_17-30-00.csv"),
            "{HEAD}{}",
            line(9.0)
        )
        .unwrap();
        write!(shelf.log("u1000-Shm_125376fc"), "Steam's own").unwrap();
        let all = shelf.look(&mut r);
        assert_eq!(
            all.iter().map(|d| d.times[0]).collect::<Vec<_>>(),
            [8.0, 9.0]
        );
        assert_eq!(shelf.names().len(), 4);
        assert_eq!(shelf.look(&mut r), []);
        assert_eq!(
            shelf.names(),
            ["a_2026-12-24_17-30-00.csv", "u1000-Shm_125376fc"]
        );
    }

    #[test]
    fn memory_goes_back_while_the_program_writes_on() {
        let shelf = Shelf::new("memory");
        let mut r = Recorder::default();
        let mut log = shelf.log("a_2026-12-24_17-28-40.csv");
        write!(log, "{HEAD}").unwrap();
        shelf.look(&mut r);
        let second = line(8.0).repeat(120);
        let mut sum = 0;
        for _ in 0..120 {
            write!(log, "{second}").unwrap();
            sum += shelf.look(&mut r)[0].times.len();
        }
        let m = log.metadata().unwrap();
        assert_eq!(sum, 120 * 120);
        assert!(m.size() > 1_000_000, "{}", m.size());
        assert!(m.blocks() * 512 < 2 * PIECE, "{}", m.blocks() * 512);
        // And all of it once nothing comes any more.
        shelf.look(&mut r);
        assert!(log.metadata().unwrap().blocks() * 512 <= 8192);
        write!(log, "{}", line(7.0)).unwrap();
        assert_eq!(shelf.look(&mut r)[0].times, [7.0]);
    }

    #[test]
    fn of_an_old_log_only_the_end() {
        let shelf = Shelf::new("old");
        let mut log = shelf.log("a_2026-12-24_17-28-40.csv");
        write!(log, "{HEAD}{}{}", line(8.0).repeat(20_000), line(9.0)).unwrap();
        let times = shelf.look(&mut Recorder::default())[0].times.clone();
        assert!(times.len() < 1000, "{}", times.len());
        assert_eq!(times.last(), Some(&9.0));
        assert!(times.iter().rev().skip(1).all(|t| *t == 8.0));
    }

    #[test]
    fn nothing_but_a_file_of_the_player() {
        let shelf = Shelf::new("others");
        let secret = shelf.0.join("secret");
        fs::write(&secret, line(8.0)).unwrap();
        symlink(&secret, shelf.0.join("a_2026-12-24_17-28-40.csv")).unwrap();
        fs::hard_link(&secret, shelf.0.join("b_2026-12-24_17-28-40.csv")).unwrap();
        fs::create_dir(shelf.0.join("c_2026-12-24_17-28-40.csv")).unwrap();
        let fifo = CString::new(
            shelf
                .0
                .join("d_2026-12-24_17-28-40.csv")
                .into_os_string()
                .into_encoded_bytes(),
        )
        .unwrap();
        // SAFETY: the name ends in a zero byte.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(shelf.look(&mut Recorder::default()), []);
        // And of somebody else.
        write!(shelf.log("e_2026-12-24_17-28-40.csv"), "{}", line(8.0)).unwrap();
        assert_eq!(shelf.look(&mut Recorder::default()).len(), 1);
        let place: OwnedFd = File::open(&shelf.0).unwrap().into();
        let mut r = Recorder::default();
        let nobody = |_: &File| panic!("nobody asks about a file that is not read");
        assert_eq!(r.read(place.as_fd(), 4242, &nobody).unwrap(), []);
    }

    #[test]
    fn a_full_place() {
        let shelf = Shelf::new("full");
        for i in 0..40 {
            write!(
                shelf.log(&format!("a_2026-12-24_17-28-{i:02}.csv")),
                "{}",
                line(8.0)
            )
            .unwrap();
        }
        let all = shelf.look(&mut Recorder::default());
        assert_eq!(all.len(), LOGS);
        assert_eq!(all[0].run, "2026-12-24_17-28-24");
        // Whatever somebody writes there, it costs only so much.
        let mut log = shelf.log("z_2026-12-24_17-28-40.csv");
        log.write_all(&vec![b'x'; 100_000]).unwrap();
        write!(log, "\n{}", line(8.0)).unwrap();
        let mut r = Recorder::default();
        let all = shelf.look(&mut r);
        assert_eq!(all.last().unwrap().program, "z");
        assert!(r.logs.values().all(|l| l.rest.len() <= 4096));
    }

    #[test]
    fn settings() {
        let plain = "# Generated by polyseat-fps.\n\nno_display=1\nfps_limit=120\nfps_limit_method=late\nvulkan_present_mode=mailbox\n";
        let timing = |on, limit, rate| Some(Timing { on, limit, rate });
        assert_eq!(says(plain), timing(false, 120, 120));
        assert_eq!(says(SILENT), timing(false, 0, 0));
        assert_eq!(says("no_display=1\nfps_limit=x #y"), timing(false, 0, 0));
        assert_eq!(says(""), None);
        assert_eq!(says("position=top-left\nfps_limit=60\n"), None);
        // As the seat itself does it.
        let shelf = Shelf::new("settings");
        let dir = shelf.0.join("MangoHud");
        let file = dir.join("MangoHud.conf");
        fs::create_dir(&dir).unwrap();
        fs::write(&file, plain).unwrap();
        let run = |on: bool, limit: Option<u32>| {
            let done = std::process::Command::new("sh")
                .args(["-c", &change(on, limit)])
                .env("XDG_CONFIG_HOME", &shelf.0)
                .status()
                .unwrap();
            assert!(done.success());
            fs::read_to_string(&file).unwrap()
        };
        let loud = run(true, None);
        assert_eq!(says(&loud), timing(true, 120, 120));
        assert!(
            loud.contains("\nfps_limit=120\n") && !loud.contains(SILENT),
            "{loud}"
        );
        // Once more changes nothing, and back is back.
        assert_eq!(run(true, None), loud);
        assert_eq!(run(false, None), plain);
        assert_eq!(run(false, None), plain);
        // A limit that is not Polyseat's, another one, and back again. Each by itself or with the rest.
        let less = run(false, Some(60));
        assert!(less.contains("\nfps_limit=60 #120\n"), "{less}");
        assert_eq!(says(&less), timing(false, 60, 120));
        assert_eq!(says(&run(true, Some(60))), timing(true, 60, 120));
        assert_eq!(says(&run(true, Some(40))), timing(true, 40, 120));
        assert_eq!(run(true, None), loud);
        assert_eq!(says(&run(true, Some(30))), timing(true, 30, 120));
        assert_eq!(run(false, None), plain);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
