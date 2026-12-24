//! The machine itself: processor, memory, pools. Reads /proc, /sys and Unraid's own state files, starts nothing.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::daemon::DATA;
use crate::util::{self, read, read_num, tenth};

/// Every path the service knows is below `root`. That is `/`, except in tests.
#[derive(Clone)]
pub struct Paths {
    pub root: PathBuf,
    /// The controller's private directory in RAM; the board's socket lies in it.
    pub run: PathBuf,
    /// The board's settings on the flash drive.
    pub state: PathBuf,
}

impl Paths {
    pub fn at(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }
}

pub const GB: f64 = 1024.0 * 1024.0 * 1024.0;

// ----------------------------------------------------------------- processor

#[derive(Serialize, Clone, PartialEq)]
pub struct CpuView {
    pub load: u32,
    pub temp: Option<u32>,
    pub watt: Option<u32>,
    pub mhz: Option<u64>,
    /// The first `p` entries of `t` are threads of performance cores.
    pub p: usize,
    pub t: Vec<u32>,
}

pub struct Cpu {
    root: Paths,
    /// Thread numbers in the order shown: performance cores first.
    order: Vec<usize>,
    p: usize,
    temp: Option<PathBuf>,
    last: Vec<(u64, u64)>,
    energy: Option<(Instant, u64)>,
    pub at: Option<Instant>,
}

impl Cpu {
    pub fn new(paths: &Paths) -> Cpu {
        let mut order: Vec<usize> = stat(paths).into_iter().map(|(n, ..)| n).collect();
        let strong = read(&paths.at("/sys/devices/cpu_core/cpus"), 256)
            .map(|t| list(&t))
            .unwrap_or_default();
        order.sort_by_key(|n| (!strong.is_empty() && !strong.contains(n), *n));
        let p = if strong.is_empty() {
            order.len()
        } else {
            order.iter().filter(|n| strong.contains(n)).count()
        };
        Cpu {
            root: paths.clone(),
            order,
            p,
            temp: sensor(paths),
            last: Vec::new(),
            energy: None,
            at: None,
        }
    }

    /// What happened since the last call. The first call only takes the baseline.
    pub fn sample(&mut self) -> Option<CpuView> {
        let now: BTreeMap<usize, (u64, u64)> = stat(&self.root)
            .into_iter()
            .map(|(n, busy, all)| (n, (busy, all)))
            .collect();
        let new: Vec<(u64, u64)> = self
            .order
            .iter()
            .map(|n| now.get(n).copied().unwrap_or((0, 0)))
            .collect();
        let old = std::mem::replace(&mut self.last, new);
        self.at = Some(Instant::now());
        let watt = self.watts();
        if old.len() != self.last.len() || old.is_empty() {
            return None;
        }
        let part = |(b0, a0): (u64, u64), (b1, a1): (u64, u64)| match a1.saturating_sub(a0) {
            0 => 0.0,
            all => (b1.saturating_sub(b0) as f64 / all as f64).min(1.0),
        };
        let t: Vec<f64> = old
            .iter()
            .zip(&self.last)
            .map(|(a, b)| part(*a, *b))
            .collect();
        let mhz = self.order[..self.p]
            .iter()
            .step_by(2)
            .filter_map(|n| {
                read_num(&self.root.at(&format!(
                    "/sys/devices/system/cpu/cpu{n}/cpufreq/scaling_cur_freq"
                )))
            })
            .max()
            .map(|khz| (khz + 50_000) / 100_000 * 100);
        Some(CpuView {
            load: (t.iter().sum::<f64>() / t.len().max(1) as f64 * 100.0).round() as u32,
            temp: self
                .temp
                .as_deref()
                .and_then(read_num)
                .map(|m| ((m + 500) / 1000) as u32),
            watt,
            mhz,
            p: self.p,
            t: t.iter().map(|x| (x * 100.0).round() as u32).collect(),
        })
    }

    /// The package's energy counter, as power since the last look.
    fn watts(&mut self) -> Option<u32> {
        let dir = self.root.at("/sys/class/powercap/intel-rapl:0");
        let uj = read_num(&dir.join("energy_uj"))?;
        let (then, old) = self.energy.replace((Instant::now(), uj))?;
        let spent = if uj >= old {
            uj - old
        } else {
            uj + read_num(&dir.join("max_energy_range_uj"))?.checked_sub(old)?
        };
        let secs = then.elapsed().as_secs_f64();
        (secs > 0.05 && secs < 600.0).then(|| (spent as f64 / 1e6 / secs).round() as u32)
    }
}

/// So many things can run at once.
pub fn threads(paths: &Paths) -> usize {
    stat(paths).len()
}

/// thread number, busy ticks, all ticks
fn stat(paths: &Paths) -> Vec<(usize, u64, u64)> {
    let text = read(&paths.at("/proc/stat"), 1 << 20).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            // "cpu0 ...", not the sum in the first line, "cpu  ..."
            let l = l
                .strip_prefix("cpu")
                .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))?;
            let mut f = l.split_ascii_whitespace();
            let n = f.next()?.parse().ok()?;
            // user nice system idle iowait irq softirq steal; guest is already in user
            let v: Vec<u64> = f.take(8).filter_map(|x| x.parse().ok()).collect();
            let all: u64 = v.iter().sum();
            (v.len() == 8).then(|| (n, all - v[3] - v[4], all))
        })
        .collect()
}

/// "0-3,8" as numbers
fn list(text: &str) -> Vec<usize> {
    text.trim()
        .split(',')
        .filter_map(|r| {
            let (a, b) = r.split_once('-').unwrap_or((r, r));
            Some(a.parse().ok()?..=b.parse::<usize>().ok()?.min(4096))
        })
        .flatten()
        .collect()
}

/// The package temperature of an Intel or AMD processor.
fn sensor(paths: &Paths) -> Option<PathBuf> {
    fs::read_dir(paths.at("/sys/class/hwmon"))
        .ok()?
        .flatten()
        .find_map(|d| {
            let name = read(&d.path().join("name"), 64)?;
            let want = match name.trim() {
                "coretemp" => "Package id 0",
                "k10temp" => "Tctl",
                _ => return None,
            };
            (1..=4).find_map(|i| {
                let label = read(&d.path().join(format!("temp{i}_label")), 64)?;
                (label.trim() == want).then(|| d.path().join(format!("temp{i}_input")))
            })
        })
}

// -------------------------------------------------------------------- memory

#[derive(Serialize, Clone, PartialEq)]
pub struct Part {
    pub k: String,
    pub n: String,
    pub v: f64,
}

#[derive(Serialize, Clone, PartialEq, Default)]
pub struct MemView {
    pub total: f64,
    pub free: f64,
    pub parts: Vec<Part>,
}

/// Total and available memory in bytes.
pub fn memory(paths: &Paths) -> Option<(u64, u64)> {
    let text = read(&paths.at("/proc/meminfo"), 16384)?;
    Some((field(&text, "MemTotal")?, field(&text, "MemAvailable")?))
}

fn field(meminfo: &str, name: &str) -> Option<u64> {
    let v = meminfo
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?;
    let n: u64 = v.split_ascii_whitespace().next()?.parse().ok()?;
    Some(if v.ends_with("kB") { n * 1024 } else { n })
}

/// What a control group really holds: memory that only comes back when it lets go. Its file cache does not count.
pub fn group_memory(dir: &Path) -> Option<u64> {
    let text = read(&dir.join("memory.stat"), 65536)?;
    let get = |k: &str| {
        text.lines()
            .find_map(|l| {
                l.strip_prefix(k)?
                    .strip_prefix(' ')?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0)
    };
    Some(get("anon") + get("shmem") + get("kernel").saturating_sub(get("slab_reclaimable")))
}

/// The processor time a control group has used, in microseconds.
pub fn used(dir: &Path) -> Option<u64> {
    let text = read(&dir.join("cpu.stat"), 4096)?;
    let line = text.lines().find_map(|l| l.strip_prefix("usage_usec "))?;
    line.trim().parse().ok()
}

pub const SEATS: &str = "/sys/fs/cgroup/polyseat-unraid-canary/daemon";

pub fn seat_group(paths: &Paths, seat: &str) -> PathBuf {
    paths.at(SEATS).join(format!("lxc.payload.{seat}"))
}

/// Who holds the memory. `seats` are (name, label).
pub fn memory_view(paths: &Paths, seats: &[(String, String)]) -> Option<MemView> {
    let (total, free) = memory(paths)?;
    let info = read(&paths.at("/proc/meminfo"), 16384)?;
    let mut parts = Vec::new();
    let mut known = 0;
    let mut add = |k: &str, n: &str, bytes: u64| {
        known += bytes;
        if bytes > 100 << 20 {
            parts.push(Part {
                k: k.into(),
                n: n.into(),
                v: tenth(bytes as f64 / GB),
            });
        }
    };
    for (name, label) in seats {
        add(
            name,
            label,
            group_memory(&seat_group(paths, name)).unwrap_or(0),
        );
    }
    // A machine with huge pages takes them out of the pool, not out of its control group.
    let huge = field(&info, "HugePages_Total")
        .unwrap_or(0)
        .saturating_sub(field(&info, "HugePages_Free").unwrap_or(0));
    let vm = group_memory(&paths.at("/sys/fs/cgroup/machine")).unwrap_or(0)
        + huge * field(&info, "Hugepagesize").unwrap_or(0);
    add("vm", "VM", vm);
    add(
        "work",
        "Dev-Container",
        group_memory(&paths.at("/sys/fs/cgroup/polyseat-unraid-workloads")).unwrap_or(0),
    );
    add(
        "docker",
        "Docker",
        group_memory(&paths.at("/sys/fs/cgroup/docker")).unwrap_or(0),
    );
    add("arc", "ZFS-Cache", arc(paths));
    let used = total.saturating_sub(free);
    let rest = used.saturating_sub(known);
    if rest > 100 << 20 {
        parts.push(Part {
            k: "rest".into(),
            n: "System".into(),
            v: tenth(rest as f64 / GB),
        });
    }
    Some(MemView {
        total: tenth(total as f64 / GB),
        free: tenth(free as f64 / GB),
        parts,
    })
}

fn arc(paths: &Paths) -> u64 {
    let text = read(&paths.at("/proc/spl/kstat/zfs/arcstats"), 65536).unwrap_or_default();
    text.lines()
        .find_map(|l| {
            l.strip_prefix("size ")?
                .split_ascii_whitespace()
                .last()?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

// --------------------------------------------------------------------- pools

#[derive(Serialize, Clone, PartialEq)]
pub struct Pool {
    pub n: String,
    pub used: f64,
    pub size: f64,
    pub temp: Option<u32>,
}

/// How big the storage of the seats is and what is left of it, in gigabytes. It has a quota, so the pool it lies on can
/// have plenty of room when this has none. None if it is no file system of its own.
pub fn room(paths: &Paths) -> Option<(f64, f64)> {
    let at = paths.at(DATA);
    let device = |p: &Path| fs::metadata(p).ok().map(|m| m.dev());
    if device(&at)? == device(at.parent()?)? {
        return None;
    }
    let path = CString::new(at.as_os_str().as_bytes()).ok()?;
    let mut v = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends with a zero, and the answer is read only if there is one.
    let v = unsafe {
        if libc::statvfs(path.as_ptr(), v.as_mut_ptr()) != 0 {
            return None;
        }
        v.assume_init()
    };
    let gb = |blocks: u64| blocks as f64 * v.f_frsize as f64 / GB;
    Some((gb(v.f_blocks), gb(v.f_bavail)))
}

/// Pools and the array, from what Unraid itself keeps up to date: asking the disks could wake them. The seats' own
/// storage comes first.
pub fn pools(paths: &Paths) -> Vec<Pool> {
    let text = read(&paths.at("/var/local/emhttp/disks.ini"), 1 << 20).unwrap_or_default();
    let seats = room(paths).map(|(size, free)| Pool {
        n: "Seats".into(),
        used: (size - free).round(),
        size: size.round(),
        temp: None,
    });
    let mut out: Vec<Pool> = seats.into_iter().collect();
    let mut array: Option<Pool> = None;
    for disk in ini(&text) {
        let get = |k: &str| disk.get(k).copied().unwrap_or("");
        let kb = |k: &str| get(k).parse::<f64>().unwrap_or(0.0);
        let (size, free, temp) = (kb("fsSize"), kb("fsFree"), get("temp").parse().ok());
        if size <= 0.0 || get("fsStatus") != "Mounted" {
            continue;
        }
        let gb = |kb: f64| (kb / 1024.0 / 1024.0).round();
        match get("type") {
            "Cache" => out.push(Pool {
                n: get("name").into(),
                used: gb(size - free),
                size: gb(size),
                temp,
            }),
            "Data" => {
                let a = array.get_or_insert(Pool {
                    n: "Array".into(),
                    used: 0.0,
                    size: 0.0,
                    temp: None,
                });
                a.used += gb(size - free);
                a.size += gb(size);
                a.temp = a.temp.max(temp);
            }
            _ => {}
        }
    }
    out.extend(array);
    out
}

/// Sections of `key="value"` lines.
fn ini(text: &str) -> Vec<BTreeMap<&str, &str>> {
    let mut out: Vec<BTreeMap<&str, &str>> = Vec::new();
    for line in text.lines() {
        if line.starts_with('[') {
            out.push(BTreeMap::new());
        } else if let (Some(sec), Some((k, v))) = (out.last_mut(), line.split_once('=')) {
            sec.insert(k, v.trim_matches('"'));
        }
    }
    out
}

// -------------------------------------------------------------------- basics

#[derive(Serialize)]
pub struct About {
    pub name: String,
    pub cpu: String,
    pub gpu: String,
    pub unraid: String,
    pub version: &'static str,
}

pub fn about(paths: &Paths) -> About {
    let var = read(&paths.at("/var/local/emhttp/var.ini"), 1 << 18).unwrap_or_default();
    let get = |k: &str| {
        var.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .map_or("", |v| v.trim_matches('"'))
            .to_owned()
    };
    let cpu = read(&paths.at("/proc/cpuinfo"), 8192)
        .or_else(|| fs::read_to_string(paths.at("/proc/cpuinfo")).ok())
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("model name")?
                    .split_once(':')
                    .map(|(_, v)| v.trim().to_owned())
            })
        })
        .unwrap_or_default();
    let cpu = cpu
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("Intel Core ", "")
        .replace("CPU", "");
    About {
        name: get("NAME"),
        cpu: cpu
            .split('@')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        gpu: String::new(),
        unraid: get("version"),
        version: env!("CARGO_PKG_VERSION"),
    }
}

// ------------------------------------------------------------------- history

/// The last hour, one point a minute.
#[derive(Serialize, Clone, Default)]
pub struct History {
    pub at: i64,
    pub gt: Vec<Option<u32>>,
    pub gl: Vec<Option<u32>>,
    pub ct: Vec<Option<u32>>,
    pub cl: Vec<Option<u32>>,
    pub rf: Vec<Option<f64>>,
}

pub const HISTORY: usize = 60;

impl History {
    pub fn push(&mut self, gpu: Option<(u32, u32)>, cpu: Option<&CpuView>, free: Option<f64>) {
        fn add<T>(v: &mut Vec<Option<T>>, x: Option<T>) {
            if v.len() >= HISTORY {
                v.remove(0);
            }
            v.push(x);
        }
        add(&mut self.gt, gpu.map(|g| g.0));
        add(&mut self.gl, gpu.map(|g| g.1));
        add(&mut self.ct, cpu.and_then(|c| c.temp));
        add(&mut self.cl, cpu.map(|c| c.load));
        add(&mut self.rf, free);
        self.at = util::now();
    }
}

pub const MINUTE: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("board-host-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        Paths {
            run: root.join("run"),
            state: root.join("state"),
            root,
        }
    }

    fn put(p: &Paths, path: &str, text: &str) {
        let f = p.at(path);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    #[test]
    fn processor() {
        let p = fake("cpu");
        put(
            &p,
            "/proc/stat",
            "cpu  9 0 0 9 0 0 0 0 0 0\ncpu0 0 0 0 100 0 0 0 0 0 0\ncpu1 0 0 0 100 0 0 0 0 0 0\ncpu2 0 0 0 100 0 0 0 0 0 0\nintr 5\n",
        );
        put(&p, "/sys/devices/cpu_core/cpus", "2\n");
        put(&p, "/sys/class/hwmon/hwmon0/name", "nvme\n");
        put(&p, "/sys/class/hwmon/hwmon3/name", "coretemp\n");
        put(&p, "/sys/class/hwmon/hwmon3/temp1_label", "Package id 0\n");
        put(&p, "/sys/class/hwmon/hwmon3/temp1_input", "47600\n");
        put(
            &p,
            "/sys/devices/system/cpu/cpu2/cpufreq/scaling_cur_freq",
            "5487000\n",
        );
        let mut c = Cpu::new(&p);
        assert!(c.sample().is_none());
        put(
            &p,
            "/proc/stat",
            "cpu0 50 0 0 150 0 0 0 0 9 0\ncpu1 0 0 0 100 100 0 0 0 0 0\ncpu2 60 0 20 110 0 5 5 0 0 0\n",
        );
        let v = c.sample().unwrap();
        assert_eq!((v.p, v.t, v.load), (1, vec![90, 50, 0], 47));
        assert_eq!((v.temp, v.mhz, v.watt), (Some(48), Some(5500), None));
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn lists() {
        assert_eq!(list("0-3,8\n"), [0, 1, 2, 3, 8]);
        assert!(list("x-").is_empty());
    }

    #[test]
    fn who_holds_the_memory() {
        let p = fake("mem");
        let g = 1u64 << 30;
        put(
            &p,
            "/proc/meminfo",
            &format!(
                "MemTotal: {} kB\nMemFree: 1 kB\nMemAvailable: {} kB\nHugePages_Total: 0\n",
                80 << 20,
                20 << 20
            ),
        );
        put(
            &p,
            "/sys/fs/cgroup/docker/memory.stat",
            &format!(
                "anon {}\nfile {}\nkernel {}\nshmem {}\nslab_reclaimable {}\nanon_thp 7\n",
                10 * g,
                50 * g,
                2 * g,
                g,
                g
            ),
        );
        put(
            &p,
            "/sys/fs/cgroup/polyseat-unraid-canary/daemon/lxc.payload.seat1/memory.stat",
            &format!("anon {}\n", 14 * g),
        );
        put(
            &p,
            "/proc/spl/kstat/zfs/arcstats",
            &format!(
                "13 1 0x01\nname type data\nsize                            4    {}\n",
                4 * g
            ),
        );
        let v = memory_view(
            &p,
            &[
                ("seat1".into(), "Seat 1".into()),
                ("seat2".into(), "Seat 2".into()),
            ],
        )
        .unwrap();
        assert_eq!((v.total, v.free), (80.0, 20.0));
        let got: Vec<_> = v.parts.iter().map(|x| (x.k.as_str(), x.v)).collect();
        assert_eq!(
            got,
            [
                ("seat1", 14.0),
                ("docker", 12.0),
                ("arc", 4.0),
                ("rest", 30.0)
            ]
        );
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn pools_and_array() {
        let p = fake("pools");
        put(
            &p,
            "/var/local/emhttp/disks.ini",
            "[\"parity\"]\nname=\"parity\"\ntype=\"Parity\"\n[\"disk1\"]\nname=\"disk1\"\ntype=\"Data\"\nfsStatus=\"Mounted\"\nfsSize=\"2097152\"\nfsFree=\"1048576\"\ntemp=\"26\"\n\
             [\"disk2\"]\ntype=\"Data\"\nfsStatus=\"Mounted\"\nfsSize=\"2097152\"\nfsFree=\"0\"\ntemp=\"*\"\n[\"cache\"]\nname=\"cache\"\ntype=\"Cache\"\nfsStatus=\"Mounted\"\nfsSize=\"10485760\"\nfsFree=\"4194304\"\ntemp=\"47\"\n\
             [\"cache2\"]\nname=\"cache2\"\ntype=\"Cache\"\n[\"flash\"]\ntype=\"Boot\"\nfsStatus=\"Mounted\"\nfsSize=\"5\"\n",
        );
        let v = pools(&p);
        let got: Vec<_> = v
            .iter()
            .map(|x| (x.n.as_str(), x.used, x.size, x.temp))
            .collect();
        assert_eq!(
            got,
            [
                ("cache", 6.0, 10.0, Some(47)),
                ("Array", 3.0, 4.0, Some(26))
            ]
        );
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn history_keeps_an_hour() {
        let mut h = History::default();
        for i in 0..70 {
            h.push(Some((i, 1)), None, Some(1.0));
        }
        assert_eq!(
            (h.gt.len(), h.gt[0], h.gt[59], h.ct[0]),
            (60, Some(10), Some(69), None)
        );
    }
}
