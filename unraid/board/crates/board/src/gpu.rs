//! The graphics card: what it does and who has it. nvidia-smi is the only program started regularly, and never while the
//! card changes hands: the controller refuses a session if it sees any process on the card, this one included.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::host::{self, Paths, group_memory};
use crate::play::State;
use crate::util::{self, read, tenth};

#[derive(Serialize, Clone, PartialEq, Default)]
pub struct GpuView {
    /// Whether the numbers are fresh. While a virtual machine has the card nobody here can read it.
    pub ok: bool,
    pub temp: u32,
    pub load: u32,
    pub watt: u32,
    pub limit: u32,
    pub vram: f64,
    pub total: f64,
    pub mhz: u32,
    /// polyseat, vm, ki or frei
    pub owner: &'static str,
    /// The machine or container that has it, for people.
    pub who: String,
    /// On its way from one owner to the next.
    pub moving: bool,
}

pub struct Gpu {
    paths: Paths,
    pci: Option<PathBuf>,
    /// Held while nvidia-smi runs.
    call: Mutex<Last>,
}

#[derive(Default)]
struct Last {
    name: String,
    values: Option<[f64; 7]>,
}

impl Gpu {
    pub fn new(paths: &Paths) -> Gpu {
        let pci = fs::read_dir(paths.at("/sys/bus/pci/devices"))
            .ok()
            .and_then(|d| {
                let mut all: Vec<PathBuf> = d.flatten().map(|e| e.path()).collect();
                all.sort();
                all.into_iter().find(|p| {
                    let is = |f: &str, want: &str| {
                        read(&p.join(f), 32).is_some_and(|t| t.trim().starts_with(want))
                    };
                    is("vendor", "0x10de") && is("class", "0x0300")
                })
            });
        Gpu {
            paths: paths.clone(),
            pci,
            call: Mutex::new(Last::default()),
        }
    }

    /// The driver that has the card: nvidia, vfio-pci or nothing.
    fn driver(&self) -> String {
        let link = self
            .pci
            .as_ref()
            .and_then(|p| fs::read_link(p.join("driver")).ok());
        link.and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default()
    }

    /// Who announced that they take the card: `polyseat-play`, `vm-NAME`.
    fn holds(&self) -> Vec<String> {
        let dir = fs::read_dir(self.paths.at("/var/run/gpu-holds"));
        dir.map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
    }

    /// Waits until no nvidia-smi of ours runs. The caller has made sure that no new one starts.
    pub fn settle(&self) {
        drop(util::lock(&self.call));
    }

    /// `quiet`: a job of the board is moving the card. `yielding`: the containers that share the card and run.
    pub fn look(
        &self,
        play: State,
        play_gpu: &str,
        quiet: impl Fn() -> bool,
        yielding: &[String],
    ) -> GpuView {
        let driver = self.driver();
        let holds = self.holds();
        let vm = holds
            .iter()
            .find_map(|h| h.strip_prefix("vm-"))
            .map(str::to_owned);
        let session = matches!(play, State::Starting | State::Running | State::Stopping)
            && play_gpu != "intel";
        let mut v = GpuView::default();
        (v.owner, v.who) = if driver == "vfio-pci" || (vm.is_some() && !session) {
            (
                "vm",
                vm.clone().or_else(|| self.machine()).unwrap_or_default(),
            )
        } else if session || holds.iter().any(|h| h == "polyseat-play") {
            ("polyseat", String::new())
        } else if let Some(name) = yielding.first() {
            ("ki", name.clone())
        } else {
            ("frei", String::new())
        };
        v.moving = quiet()
            || matches!(play, State::Starting | State::Stopping)
            || (vm.is_some() && driver == "nvidia");
        let mut last = util::lock(&self.call);
        // Asked again under the lock: a job may have started while this thread waited for it.
        if driver == "nvidia" && !v.moving && !quiet() {
            last.values = self.ask(&mut last.name);
        } else if driver != "nvidia" {
            last.values = None;
        }
        if let Some([temp, load, watt, limit, used, total, mhz]) = last.values {
            v.ok = !v.moving;
            (v.temp, v.load, v.watt, v.limit) = (
                temp as u32,
                load as u32,
                watt.round() as u32,
                limit.round() as u32,
            );
            (v.vram, v.total, v.mhz) = (tenth(used / 1024.0), (total / 1024.0).round(), mhz as u32);
            if v.owner == "frei" && v.vram > 1.5 {
                // Something else computes on it: a container without the label, or a program on the host.
                (v.owner, v.who) = ("ki", "Docker".into());
            }
        }
        v
    }

    /// The card's name for people, once it is known.
    pub fn name(&self) -> String {
        util::lock(&self.call).name.clone()
    }

    fn ask(&self, name: &mut String) -> Option<[f64; 7]> {
        const FIELDS: &str = "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,enforced.power.limit,memory.used,memory.total,clocks.gr";
        let done = util::run(
            &self.paths.at("/usr/bin/nvidia-smi"),
            &[FIELDS, "--format=csv,noheader,nounits"],
            Duration::from_secs(4),
            false,
        )
        .ok()
        .filter(util::Done::ok)?;
        let (card, values) = parse(&done.out)?;
        *name = card;
        Some(values)
    }

    /// A running virtual machine, from libvirt's own records.
    fn machine(&self) -> Option<String> {
        fs::read_dir(self.paths.at("/var/run/libvirt/qemu"))
            .ok()?
            .flatten()
            .find_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".pid")
                    .filter(|n| *n != "driver")
                    .map(str::to_owned)
            })
    }
}

/// "NVIDIA GeForce RTX 5070 Ti, 35, 0, 6.03, 250.00, 12700, 16303, 180". A value the card does not have is "[N/A]".
fn parse(line: &str) -> Option<(String, [f64; 7])> {
    let mut f = line.lines().next()?.split(',').map(str::trim);
    let name = f
        .next()?
        .replace("NVIDIA", "")
        .replace("GeForce", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut v = [0.0; 7];
    for x in &mut v {
        *x = f.next()?.parse().unwrap_or(0.0);
    }
    (v[5] > 0.0).then_some((name, v))
}

// -------------------------------------------------------------------- docker

pub struct Docker {
    socket: PathBuf,
    /// Names by id. Asked for again only when a container appears that is not in it.
    names: Mutex<HashMap<String, String>>,
}

/// Only what is needed: the full answer has a hundred kilobytes.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Container {
    id: String,
    #[serde(default)]
    names: Vec<String>,
}

impl Docker {
    pub fn new(paths: &Paths) -> Docker {
        Docker {
            socket: paths.at("/var/run/docker.sock"),
            names: Mutex::default(),
        }
    }

    fn list(&self, query: &str) -> Vec<(String, String)> {
        let path = format!("/containers/json{query}");
        let req = httpc::Request {
            method: "GET",
            path: &path,
            headers: &[("Host", "docker")],
            body: b"",
            timeout: Duration::from_secs(4),
            max_body: 4 << 20,
        };
        let Ok(r) = httpc::send(&httpc::Target::Unix(self.socket.clone()), &req) else {
            return Vec::new();
        };
        let all: Vec<Container> = serde_json::from_slice(&r.body).unwrap_or_default();
        all.into_iter()
            .map(|c| {
                (
                    c.id,
                    c.names
                        .first()
                        .map_or("", |n| n.trim_start_matches('/'))
                        .to_owned(),
                )
            })
            .collect()
    }

    /// Running containers that carry the owner's label for sharing the card.
    pub fn yielding(&self) -> Vec<String> {
        self.list("?filters=%7B%22label%22%3A%5B%22polyseat.gpu-yield%3Dtrue%22%5D%7D")
            .into_iter()
            .map(|c| c.1)
            .collect()
    }

    /// The ids of the running containers by name.
    pub fn ids(&self, paths: &Paths) -> HashMap<String, String> {
        let id = |dir: &Path| dir.file_name()?.to_str().map(str::to_owned);
        self.each(paths, id).into_iter().collect()
    }

    /// What every running container holds, by name, in bytes.
    pub fn memory(&self, paths: &Paths) -> Vec<(String, u64)> {
        self.each(paths, group_memory)
    }

    /// The processor time every running container has used, by name, in microseconds.
    pub fn used(&self, paths: &Paths) -> Vec<(String, u64)> {
        self.each(paths, host::used)
    }

    fn each<T>(&self, paths: &Paths, ask: impl Fn(&Path) -> Option<T>) -> Vec<(String, T)> {
        let Ok(dir) = fs::read_dir(paths.at("/sys/fs/cgroup/docker")) else {
            return Vec::new();
        };
        let held: Vec<(String, T)> = dir
            .flatten()
            .filter_map(|e| Some((e.file_name().into_string().ok()?, ask(&e.path())?)))
            .collect();
        let mut names = util::lock(&self.names);
        if held.iter().any(|(id, _)| !names.contains_key(id)) {
            *names = self.list("").into_iter().collect();
            // One that cannot be named is not asked about again and again.
            for (id, _) in &held {
                names
                    .entry(id.clone())
                    .or_insert_with(|| id.chars().take(12).collect());
            }
        }
        held.into_iter()
            .map(|(id, b)| (names.get(&id).cloned().unwrap_or_default(), b))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn values() {
        let (n, v) =
            parse("NVIDIA GeForce RTX 5070 Ti, 35.79, 0, 6.03, 250.00, 12700, 16303, 180\n")
                .unwrap();
        assert_eq!(
            (n.as_str(), v),
            (
                "RTX 5070 Ti",
                [35.79, 0.0, 6.03, 250.0, 12700.0, 16303.0, 180.0]
            )
        );
        assert!(parse("NVIDIA X, 1, 2").is_none());
        assert!(parse("Unable to determine the device handle").is_none());
        assert_eq!(
            parse("NVIDIA T400, 50, 1, [N/A], [N/A], 10, 2048, 300")
                .unwrap()
                .1[2],
            0.0
        );
    }

    struct Fake(Paths);
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    fn fake(name: &str) -> Fake {
        let root = std::env::temp_dir().join(format!("board-gpu-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in [
            "usr/bin",
            "var/run/gpu-holds",
            "var/run/libvirt/qemu",
            "sys/bus/pci/devices/0000:01:00.0",
            "sys/bus/pci/drivers/nvidia",
            "sys/bus/pci/drivers/vfio-pci",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let dev = root.join("sys/bus/pci/devices/0000:01:00.0");
        fs::write(dev.join("vendor"), "0x10de\n").unwrap();
        fs::write(dev.join("class"), "0x030000\n").unwrap();
        symlink("../../../../bus/pci/drivers/nvidia", dev.join("driver")).unwrap();
        let smi = root.join("usr/bin/nvidia-smi");
        fs::write(&smi, format!("#!/bin/sh\necho x >> {}/asked\necho 'NVIDIA GeForce RTX 5070 Ti, 64, 93, 221.4, 250.00, 12902, 16303, 2700'\n", root.display())).unwrap();
        fs::set_permissions(&smi, fs::Permissions::from_mode(0o755)).unwrap();
        Fake(Paths {
            run: root.join("var/run/p"),
            state: root.join("s"),
            root,
        })
    }

    #[test]
    fn who_has_it() {
        let f = fake("who");
        let g = Gpu::new(&f.0);
        let asked = || {
            fs::read_to_string(f.0.root.join("asked"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let ai = ["strata".to_owned()];
        let v = g.look(State::Idle, "", || false, &ai);
        assert_eq!(
            (v.owner, v.who.as_str(), v.ok, v.temp, v.vram, v.total),
            ("ki", "strata", true, 64, 12.6, 16.0)
        );
        assert_eq!(
            g.look(State::Idle, "", || false, &[]).owner,
            "ki",
            "memory in use means somebody computes"
        );
        assert_eq!(
            g.look(State::Running, "nvidia", || false, &[]).owner,
            "polyseat"
        );
        assert_eq!(
            g.look(State::Running, "intel", || false, &ai).owner,
            "ki",
            "a session on the other card leaves this one alone"
        );
        assert_eq!((g.name().as_str(), asked()), ("RTX 5070 Ti", 4));
        // While it moves nobody asks the card, but the last values stay readable.
        for (state, quiet) in [
            (State::Starting, false),
            (State::Stopping, false),
            (State::Idle, true),
        ] {
            let v = g.look(state, "nvidia", || quiet, &ai);
            assert_eq!((v.ok, v.moving, v.temp), (false, true, 64));
        }
        fs::write(f.0.at("/var/run/gpu-holds/vm-GamingVM"), "").unwrap();
        let v = g.look(State::Idle, "", || false, &ai);
        assert_eq!(
            (v.owner, v.who.as_str(), v.moving, asked()),
            ("vm", "GamingVM", true, 4)
        );
        let link = f.0.at("/sys/bus/pci/devices/0000:01:00.0/driver");
        fs::remove_file(&link).unwrap();
        symlink("../../../../bus/pci/drivers/vfio-pci", &link).unwrap();
        let v = g.look(State::Idle, "", || false, &ai);
        assert_eq!(
            (v.owner, v.ok, v.moving, v.temp, asked()),
            ("vm", false, false, 0, 4)
        );
    }
}
