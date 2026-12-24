//! The game that runs in a seat, and its end.
//!
//! Steam starts every game through a program of its own called reaper, which stays above whatever
//! the game starts and leaves after the last of it. Everything else is started by polyseat-game in
//! a systemd scope, which is a cgroup of its own. Both are certain signs, and nothing else is one:
//! an emulator or a launcher started from the desktop is not known as a game here.

use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::process::{self, Stat};
use crate::seat::Seat;
use crate::sway::tidy;
use crate::{below, vdf};

/// How long a game has to end by itself, and how long the kernel to clear away one that did not.
const GRACE: Duration = Duration::from_secs(6);
const CLEAR: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// Never part of a game, wherever they turn up: ending them ends more than the game.
const NOT_A_GAME: [&[u8]; 9] = [
    b"steam",
    b"steamwebhelper",
    b"sway",
    b"sunshine",
    b"Xwayland",
    b"gamescope",
    b"gamescope-wl",
    b"gamescopereaper",
    b"systemd",
];

const STEAM: &str = "/home/player/.local/share/Steam";
/// Where polyseatd puts the library that games are installed to by default.
const GAMES: &str = "/home/player/games";

/// Steam's lists have some kilobytes.
const LIST: u64 = 1 << 20;

/// How a game was started, which is also what tells it from the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// By Steam. Programs the player added to Steam have numbers from 2147483648 on.
    Steam { appid: u32 },
    /// By polyseat-game, for an entry in Moonlight's list.
    Scope { unit: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub kind: Kind,
    pub name: String,
    /// All its processes, numbered as on the host.
    pub pids: Vec<i32>,
    /// When it was started, in seconds after 1970.
    pub since: u64,
}

/// What came of ending a game.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// The game. None if there was none.
    pub name: Option<String>,
    /// How many of its processes did not listen and were killed.
    pub killed: usize,
    /// How many are still there after that. Only the kernel can hold them, mostly in a driver.
    pub left: usize,
}

struct Process {
    stat: Stat,
    /// The unit of the scope it is in, if that is one of polyseat-game.
    scope: Option<String>,
}

/// A process and when it started, which together mean that one only.
type Id = (i32, u64);

struct Found {
    kind: Kind,
    start: u64,
    members: Vec<Id>,
    /// What the members hang on, for a game of Steam.
    reapers: Vec<Id>,
}

impl Seat {
    /// The game that runs, or the one that was started last if there are several.
    pub fn game(&self) -> io::Result<Option<Game>> {
        let all = self.processes()?;
        let Some(found) = self.find_game(&all) else {
            return Ok(None);
        };
        let name = self.name_of(&found.kind);
        let since = process::since(&self.proc, found.start)?;
        let mut pids: Vec<i32> = found.members.iter().map(|(pid, _)| *pid).collect();
        pids.sort_unstable();
        Ok(Some(Game {
            kind: found.kind,
            name,
            pids,
            since,
        }))
    }

    /// Ends the game that [`game`](Seat::game) names, and nothing else.
    ///
    /// It is asked to end, and what still runs after six seconds is killed. What it did not save is
    /// lost either way. Returns when it is gone, so within nine seconds.
    pub fn end_game(&self) -> io::Result<Ended> {
        let all = self.processes()?;
        let Some(game) = self.find_game(&all) else {
            return Ok(Ended::default());
        };
        let name = Some(self.name_of(&game.kind));

        // A game that ends may start something to report that. It gets the same treatment.
        let mut told: Vec<Id> = Vec::new();
        let start = Instant::now();
        loop {
            let running = remaining(&self.processes()?, &game, &told);
            if running.is_empty() {
                return Ok(Ended {
                    name,
                    killed: 0,
                    left: 0,
                });
            }
            if start.elapsed() >= GRACE {
                break;
            }
            for id in running {
                if !told.contains(&id) {
                    self.send(id, libc::SIGTERM);
                    told.push(id);
                }
            }
            std::thread::sleep(LOOK_AGAIN);
        }

        let mut killed: Vec<Id> = Vec::new();
        let start = Instant::now();
        loop {
            let running = remaining(&self.processes()?, &game, &told);
            let late = start.elapsed() >= CLEAR;
            if running.is_empty() || late {
                return Ok(Ended {
                    name,
                    killed: killed.len(),
                    left: running.len(),
                });
            }
            for id in running {
                if self.send(id, libc::SIGKILL) && !killed.contains(&id) {
                    killed.push(id);
                }
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// False if it is gone, or somebody else by now.
    fn send(&self, (pid, start): Id, signal: libc::c_int) -> bool {
        let same = |home: BorrowedFd<'_>| self.owns(home) && is_still(home, start);
        process::signal(&self.proc, pid, signal, same).unwrap_or(false)
    }

    fn processes(&self) -> io::Result<Vec<Process>> {
        let mut all = Vec::new();
        process::walk(&self.payload, &mut |dir| {
            let scope = dir.strip_prefix(&self.payload).ok().and_then(scope_of);
            for pid in process::listed(dir)? {
                // One that ended in between is none that we are after.
                let Ok(home) = process::home(&self.proc, pid) else {
                    continue;
                };
                let Ok(stat) = process::stat(home.as_fd()) else {
                    continue;
                };
                if !stat.ended() {
                    all.push(Process {
                        stat,
                        scope: scope.clone(),
                    });
                }
            }
            Ok(())
        })?;
        Ok(all)
    }

    fn find_game(&self, all: &[Process]) -> Option<Found> {
        let mut games: Vec<Found> = Vec::new();
        for process in all {
            let id = (process.stat.pid, process.stat.start);
            let (kind, members, reapers) = if let Some(appid) = self.steam_launch(&process.stat) {
                (
                    Kind::Steam { appid },
                    descendants(all, process.stat.pid),
                    vec![id],
                )
            } else if let Some(unit) = process.scope.clone() {
                (Kind::Scope { unit }, vec![id], Vec::new())
            } else {
                continue;
            };
            // Two starts of the same game are one: some start themselves again through Steam.
            match games.iter_mut().find(|game| game.kind == kind) {
                Some(game) => {
                    game.start = game.start.min(id.1);
                    game.members.extend(members);
                    game.reapers.extend(reapers);
                }
                None => games.push(Found {
                    kind,
                    start: id.1,
                    members,
                    reapers,
                }),
            }
        }
        for game in &mut games {
            let others = others(all, &game.kind);
            game.members.retain(|(pid, _)| !others.contains(pid));
        }
        games
            .into_iter()
            .filter(|game| !game.members.is_empty())
            .max_by_key(|game| game.start)
    }

    /// The number of the game this process looks after, if it is a reaper of Steam's.
    fn steam_launch(&self, stat: &Stat) -> Option<u32> {
        if stat.name != b"reaper" {
            return None;
        }
        let home = process::home(&self.proc, stat.pid).ok()?;
        launch(&process::read(home.as_fd(), "cmdline").ok()?)
    }

    fn name_of(&self, kind: &Kind) -> String {
        match kind {
            Kind::Steam { appid } => {
                let name = self.steam_name(*appid).filter(|name| !name.is_empty());
                name.unwrap_or_else(|| format!("Steam app {appid}"))
            }
            Kind::Scope { unit } => {
                let path = format!("{}/systemd/transient/{unit}", self.runtime_dir());
                let name = self.read(&path).as_deref().and_then(description);
                name.filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "Game".to_string())
            }
        }
    }

    fn steam_name(&self, appid: u32) -> Option<String> {
        let mut libraries = vec![STEAM.to_string(), GAMES.to_string()];
        for list in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
            let list = self.read(&format!("{STEAM}/{list}")).unwrap_or_default();
            libraries.extend(
                vdf::pairs(&list)
                    .filter(|(depth, key, _)| *depth == 2 && key == "path")
                    .map(|p| p.2)
                    .take(64),
            );
        }
        let manifest =
            |library: &String| self.read(&format!("{library}/steamapps/appmanifest_{appid}.acf"));
        if let Some(text) = libraries.iter().find_map(manifest) {
            return vdf::pairs(&text)
                .find(|(depth, key, _)| *depth == 1 && key == "name")
                .map(|p| tidy(&p.2));
        }
        // One file for every account that ever signed in here.
        let root = self.root().ok()?;
        let accounts = below::locate(root.as_fd(), &format!("{STEAM}/userdata")).ok()?;
        let accounts = std::fs::read_dir(below::link(accounts.as_fd())).ok()?;
        accounts.flatten().take(64).find_map(|account| {
            let account = account.file_name().into_string().ok()?;
            let path = format!("{STEAM}/userdata/{account}/config/shortcuts.vdf");
            let mut bytes = Vec::new();
            self.open(&path)
                .ok()?
                .take(LIST)
                .read_to_end(&mut bytes)
                .ok()?;
            vdf::shortcut(&bytes, appid).map(|name| tidy(&name))
        })
    }

    fn read(&self, path: &str) -> Option<String> {
        let mut bytes = Vec::new();
        self.open(path)
            .ok()?
            .take(LIST)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Whether this is the process that was started then, and may still be ended.
fn is_still(home: BorrowedFd<'_>, start: u64) -> bool {
    process::stat(home).is_ok_and(|stat| stat.start == start && !is_other(&stat))
}

fn is_other(stat: &Stat) -> bool {
    NOT_A_GAME.contains(&stat.name.as_slice())
}

/// The processes that are not part of a game of this kind: some never are, and what Steam started
/// is one of its games only below a reaper, and never one of polyseat-game's.
fn others(all: &[Process], kind: &Kind) -> Vec<i32> {
    let reapers: Vec<i32> = match kind {
        Kind::Steam { .. } => all
            .iter()
            .filter(|p| p.stat.name == b"reaper")
            .map(|p| p.stat.pid)
            .collect(),
        Kind::Scope { .. } => Vec::new(),
    };
    let mut others = Vec::new();
    for process in all.iter().filter(|p| is_other(&p.stat)) {
        others.push(process.stat.pid);
        if process.stat.name == b"steam" {
            let below = descendants_until(all, process.stat.pid, &reapers);
            others.extend(below.into_iter().map(|(pid, _)| pid));
        }
    }
    others
}

fn descendants(all: &[Process], of: i32) -> Vec<Id> {
    descendants_until(all, of, &[])
}

/// Everything below a process, but not below the ones given, nor those themselves.
fn descendants_until(all: &[Process], of: i32, stops: &[i32]) -> Vec<Id> {
    let mut found: Vec<Id> = Vec::new();
    let mut parents = vec![of];
    while let Some(parent) = parents.pop() {
        for process in all.iter().filter(|p| p.stat.parent == parent) {
            let id = (process.stat.pid, process.stat.start);
            // A number given away again while the list was read could close a circle.
            if stops.contains(&id.0) || id.0 == of || found.contains(&id) {
                continue;
            }
            found.push(id);
            parents.push(id.0);
        }
    }
    found
}

/// What there is of a game now: what belongs to it, and what did when it was told to end.
fn remaining(all: &[Process], game: &Found, told: &[Id]) -> Vec<Id> {
    let runs = |id: &Id| all.iter().any(|p| (p.stat.pid, p.stat.start) == *id);
    let mut ids: Vec<Id> = match &game.kind {
        // Only below the reapers of this start. Whoever starts the game again meanwhile keeps it.
        Kind::Steam { .. } => game
            .reapers
            .iter()
            .filter(|id| runs(id))
            .flat_map(|(pid, _)| descendants(all, *pid))
            .collect(),
        Kind::Scope { unit } => all
            .iter()
            .filter(|p| p.scope.as_ref() == Some(unit))
            .map(|p| (p.stat.pid, p.stat.start))
            .collect(),
    };
    ids.extend(told.iter().filter(|id| runs(id)));
    let others = others(all, &game.kind);
    ids.retain(|(pid, _)| !others.contains(pid));
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The number in the command line `reaper SteamLaunch AppId=N -- COMMAND`.
fn launch(cmdline: &[u8]) -> Option<u32> {
    let mut words = cmdline
        .split(|b| *b == 0)
        .skip(1)
        .take_while(|word| *word != b"--");
    if words.next()? != b"SteamLaunch" {
        return None;
    }
    let id = words.find_map(|word| word.strip_prefix(b"AppId="))?;
    std::str::from_utf8(id)
        .ok()?
        .parse()
        .ok()
        .filter(|id| *id != 0)
}

/// The unit in the path of a cgroup below a seat, if polyseat-game made it.
fn scope_of(path: &Path) -> Option<String> {
    path.iter().find_map(|part| {
        let part = part.to_str()?;
        let number = part
            .strip_prefix("polyseat-game-")?
            .strip_suffix(".scope")?;
        let good = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        good.then(|| part.to_string())
    })
}

/// The name polyseat-game gave its scope, from the file systemd keeps about it.
fn description(unit: &str) -> Option<String> {
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("Description="))?;
    let name = line.strip_prefix("polyseat:").unwrap_or(line);
    // systemd reads a single one as the start of something it puts in.
    Some(tidy(&name.replace("%%", "%")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_process_may_be_ended() {
        let dir = std::env::temp_dir().join(format!("seatio-{}-still", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, mine) in [("game", true), ("steam", false), ("gamescope-wl", false)] {
            let program = dir.join(name);
            std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
            // Waits for a line that never comes.
            let mut child = std::process::Command::new(&program)
                .args(["-c", "read line"])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let home = process::home(Path::new("/proc"), child.id() as i32).unwrap();
            while process::stat(home.as_fd()).unwrap().name != name.as_bytes() {
                std::thread::yield_now();
            }
            let start = process::stat(home.as_fd()).unwrap().start;
            assert_eq!(is_still(home.as_fd(), start), mine, "{name}");
            // The number is the same, but it was given to somebody else since.
            assert!(!is_still(home.as_fd(), start - 1));
            assert!(!is_still(home.as_fd(), start + 1));
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(!is_still(home.as_fd(), start));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn process(pid: i32, parent: i32, name: &str, scope: Option<&str>) -> Process {
        let stat = Stat {
            pid,
            name: name.into(),
            state: b'S',
            parent,
            start: 1000 + pid as u64,
        };
        Process {
            stat,
            scope: scope.map(str::to_string),
        }
    }

    fn pids(ids: &[Id]) -> Vec<i32> {
        let mut pids: Vec<i32> = ids.iter().map(|(pid, _)| *pid).collect();
        pids.sort_unstable();
        pids
    }

    #[test]
    fn the_line_of_a_reaper() {
        let line = |words: &[&str]| launch(words.join("\0").as_bytes());
        assert_eq!(
            line(&[
                "/x/ubuntu12_32/reaper",
                "SteamLaunch",
                "AppId=413080",
                "--",
                "/x/proton",
                "run",
                "a.exe",
                ""
            ]),
            Some(413080)
        );
        assert_eq!(
            line(&["reaper", "SteamLaunch", "AppId=3142341234", "--", "x", ""]),
            Some(3142341234)
        );
        for other in [
            &["reaper"][..],
            &["reaper", "SteamLaunch"],
            &["reaper", "SteamLaunch", "--", "AppId=5"],
            &["reaper", "AppId=5", "SteamLaunch"],
            &["reaper", "SteamLaunch", "AppId="],
            &["reaper", "SteamLaunch", "AppId=0", "--"],
            &["reaper", "SteamLaunch", "AppId=-5", "--"],
            &["reaper", "SteamLaunch", "AppId=99999999999", "--"],
            &["reaper", "SteamLaunch", "AppId=5x", "--"],
        ] {
            assert_eq!(line(other), None, "{other:?}");
        }
        assert_eq!(launch(b"\xff\0\xff\0\0\0"), None);
    }

    #[test]
    fn scopes() {
        let scope = |path: &str| scope_of(Path::new(path));
        let unit = "polyseat-game-1766444400123456789.scope";
        assert_eq!(
            scope(&format!(
                "user.slice/user-1000.slice/user@1000.service/app.slice/{unit}"
            ))
            .as_deref(),
            Some(unit)
        );
        assert_eq!(
            scope(&format!("app.slice/{unit}/below")).as_deref(),
            Some(unit)
        );
        for other in [
            "",
            "app.slice",
            "polyseat-game-.scope",
            "polyseat-game-1x.scope",
            "polyseat-game-12.service",
            "xpolyseat-game-12.scope",
        ] {
            assert_eq!(scope(other), None, "{other}");
        }
    }

    #[test]
    fn names_of_scopes() {
        let unit = "# made by systemd\n[Unit]\nDescription=polyseat: Schlong & S\u{f6}hne 100%% \"x\"\nDescription=other\n";
        assert_eq!(
            description(unit).unwrap(),
            "Schlong & S\u{f6}hne 100% \"x\""
        );
        assert_eq!(description("[Unit]\nDescription=\n").unwrap(), "");
        assert_eq!(description("[Unit]\n"), None);
    }

    #[test]
    fn a_game_is_what_hangs_on_its_reaper() {
        let all = [
            process(10, 1, "gamescope-wl", None),
            process(11, 10, "gamescopereaper", None),
            process(12, 11, "steam", None),
            process(13, 12, "steamwebhelper", None),
            process(14, 12, "fossilize_repla", None),
            process(20, 12, "reaper", None),
            process(21, 20, "python3", None),
            process(22, 21, "wineserver", None),
            process(23, 20, "steam.exe", None),
            process(24, 23, "game.exe", None),
            // A wrapper of its own around the game, as some put into the launch options.
            process(25, 20, "gamescope-wl", None),
            process(26, 25, "other.exe", None),
            process(30, 1, "Xwayland", None),
        ];
        assert_eq!(pids(&descendants(&all, 20)), [21, 22, 23, 24, 25, 26]);
        let mut others = others(&all, &Kind::Steam { appid: 5 });
        others.sort_unstable();
        others.dedup();
        assert_eq!(others, [10, 11, 12, 13, 14, 25, 30]);
        let game = Found {
            kind: Kind::Steam { appid: 5 },
            start: 0,
            members: vec![],
            reapers: vec![(20, 1020)],
        };
        assert_eq!(pids(&remaining(&all, &game, &[])), [21, 22, 23, 24, 26]);
        // The reaper's number is somebody else's now, and so is that of one that was told to end.
        let game = Found {
            reapers: vec![(20, 999)],
            ..game
        };
        assert!(remaining(&all, &game, &[(24, 5)]).is_empty());
        assert_eq!(
            pids(&remaining(&all, &game, &[(24, 1024), (13, 1013)])),
            [24]
        );
    }

    #[test]
    fn a_scope_ends_where_steam_begins() {
        let unit = Some("polyseat-game-1.scope");
        let all = [
            process(1, 0, "systemd", None),
            process(10, 1, "bash", unit),
            process(11, 10, "steam", unit),
            process(12, 11, "steamwebhelper", unit),
            process(13, 11, "reaper", unit),
            process(14, 13, "game.exe", unit),
            process(15, 1, "orphan.exe", unit),
            process(16, 1, "foot", None),
        ];
        let game = Found {
            kind: Kind::Scope {
                unit: "polyseat-game-1.scope".into(),
            },
            start: 0,
            members: vec![],
            reapers: vec![],
        };
        assert_eq!(pids(&remaining(&all, &game, &[])), [10, 15]);
        let steam = Found {
            kind: Kind::Steam { appid: 5 },
            reapers: vec![(13, 1013)],
            ..game
        };
        assert_eq!(pids(&remaining(&all, &steam, &[])), [14]);
    }

    #[test]
    fn a_circle_ends() {
        let all = [
            process(5, 6, "a", None),
            process(6, 5, "b", None),
            process(7, 7, "c", None),
        ];
        assert_eq!(pids(&descendants(&all, 5)), [6]);
        assert!(descendants(&all, 7).is_empty());
    }
}
