//! Who gets the processor while somebody plays.
//!
//! For Linux a game is worth no more than a backup or a build. The session is one control group, all of Docker is another
//! one, and what the server does by itself stands beside them, each process with the weight of a whole group. Two things
//! are changed here for as long as somebody plays, and both are taken back afterwards:
//!
//! - The session weighs more, from the moment a device has its picture. Waiting for a game would not do: one that is
//!   started by hand, out of the desktop, is not known as one. And it takes nothing from anybody while there are cores to
//!   spare. Once all of them have work, the game gets what it needs first, and the others share the rest.
//! - Whoever is on the owner's list has to make do with a core, once a game is known to run. That is for those who disturb
//!   it in other ways, too: the memory, the cache and the power of the processor are shared by all of its cores.
//!
//! Docker and the controller are not asked. A container that starts again has its own settings back, and is slowed down
//! again at the next look.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::crowd;
use crate::host::Paths;
use crate::hub::Hub;
use crate::util::{self, lock, read};

const GROUPS: &str = "/sys/fs/cgroup";
const SESSION: &str = "polyseat-unraid-canary";
const WORK: &str = "polyseat-unraid-workloads";

/// What the session weighs while somebody watches it, and what every group weighs otherwise.
///
/// Tried on two cores: on each a thread that needs 12 of every 16.7 ms like that of a game, and three loops that want all
/// they can get. With the loops in a container it made 36 to 50 pictures a second, and 60 from a weight of 1000 on. With
/// the loops outside of every group it made 12, with 1000 it was 47 to 58, and with 2000 it was 60. More would do harm: a
/// small service beside a game that wants everything is late one time in a hundred with 2000, one in five with 5000.
const FIRST: &str = "2000";
const USUAL: &str = "100";

/// The cores that are left to a container, and to the workloads daemon with everything in it.
const ONE: u64 = 1;
const FOUR: u64 = 4;
/// Of each of these spans, in microseconds, somebody gets their share. With the usual ten times as many a container with
/// twenty threads would have used it up in a moment, and would be a gust ten times a second.
const SPAN: u64 = 10_000;

/// So many can be on the list.
pub const MOST: usize = 16;

pub struct Calm {
    /// Outlives this service, but not the server, like the groups themselves.
    file: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The session comes first.
    first: bool,
    held: Held,
    /// The service ends: nobody is held from here on.
    over: bool,
    /// What the log was told last.
    trouble: String,
}

/// Whoever is slowed down at the moment, by their group.
type Held = BTreeMap<String, Was>;

/// What is so just now, and not what the owner wants to have.
#[derive(Serialize)]
struct View<'a> {
    first: bool,
    held: Vec<&'a str>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Was {
    who: String,
    /// What `cpu.max` said before, and what it says now.
    max: String,
    now: String,
}

/// Whether this one can be slowed down. The server itself, the virtual machine and the other seats cannot.
pub fn can(who: &str) -> bool {
    who == crowd::WORK
        || crowd::container(who).is_some_and(|n| {
            // What Docker takes for a name.
            let plain = |c: u8| c.is_ascii_alphanumeric() || b"_.-".contains(&c);
            (1..=128).contains(&n.len()) && n.bytes().all(plain)
        })
}

/// What is left to somebody on the list.
pub fn cores(who: &str) -> u64 {
    if who == crowd::WORK { FOUR } else { ONE }
}

impl Calm {
    pub fn load(paths: &Paths) -> Calm {
        let file = paths.run.join("board-calm.json");
        let held = read(&file, 1 << 16).and_then(|t| serde_json::from_str(&t).ok());
        Calm {
            file,
            inner: Mutex::new(Inner {
                held: held.unwrap_or_default(),
                ..Inner::default()
            }),
        }
    }

    /// Called with every look at the seats: whether somebody has the picture of one, and whether that is one of a game.
    pub fn tend(&self, app: &App, watched: bool, playing: bool) {
        let (first, list) = app.store.get(|c| (!c.equal, c.quiet.clone()));
        let mut wanted = Vec::new();
        if playing && !list.is_empty() {
            let ids = app.docker.ids(&app.paths);
            for who in list {
                let group = match crowd::container(&who) {
                    Some(name) => ids.get(name).map(|id| format!("docker/{id}")),
                    None => (who == crowd::WORK).then(|| WORK.into()),
                };
                wanted.extend(group.map(|g| (g, who)));
            }
        }
        self.set(&app.paths, first && watched, &wanted);
    }

    /// Takes everything back, for good.
    pub fn end(&self, paths: &Paths) {
        self.set(paths, false, &[]);
        lock(&self.inner).over = true;
    }

    pub fn show(&self, hub: &Hub) {
        let inner = lock(&self.inner);
        let held = inner.held.values().map(|w| w.who.as_str()).collect();
        let first = inner.first;
        hub.put("calm", &View { first, held });
    }

    fn set(&self, paths: &Paths, first: bool, wanted: &[(String, String)]) {
        let mut inner = lock(&self.inner);
        if inner.over {
            return;
        }
        let groups = paths.at(GROUPS);
        // Whatever goes wrong with one of them, the others have their turn.
        let (weight, brakes) = (
            weigh(&groups, first),
            self.slow(&groups, &mut inner.held, wanted),
        );
        let done = weight.map(|w| inner.first = w).and(brakes);
        let trouble = done.err().map_or(String::new(), |e| e.to_string());
        if inner.trouble != trouble {
            if !trouble.is_empty() {
                crate::log!("the processor cannot be shared out anew: {trouble}");
            }
            inner.trouble = trouble;
        }
    }

    fn slow(&self, groups: &Path, held: &mut Held, wanted: &[(String, String)]) -> io::Result<()> {
        let mut done = Ok(());
        let old: Vec<String> = held
            .keys()
            .filter(|g| !wanted.iter().any(|w| w.0 == **g))
            .cloned()
            .collect();
        for group in old {
            let file = groups.join(&group).join("cpu.max");
            // The container may be gone, or somebody has given it something else meanwhile.
            if let Some(was) = held.get(&group)
                && limit(&file).as_ref() == Some(&was.now)
            {
                if let Err(e) = fs::write(&file, &was.max) {
                    // It stays written down, and the next look tries again.
                    done = done.and(Err(e));
                    continue;
                }
                crate::log!("{} may work again as it likes", was.who);
            }
            held.remove(&group);
            done = done.and(self.save(held));
        }
        for (group, who) in wanted {
            let (file, cores) = (groups.join(group).join("cpu.max"), cores(who));
            let now = format!("{} {SPAN}", cores * SPAN);
            let Some(max) = limit(&file).filter(|max| *max != now && more(max, cores)) else {
                continue;
            };
            // Written down first: whatever happens from here on, it can be taken back.
            let was = Was {
                who: who.clone(),
                max,
                now: now.clone(),
            };
            held.insert(group.clone(), was);
            match self.save(held).and_then(|()| fs::write(&file, now)) {
                Ok(()) => crate::log!("{who} is slowed down while somebody plays"),
                Err(e) => {
                    held.remove(group);
                    done = done.and(Err(e));
                    let _ = self.save(held);
                }
            }
        }
        done
    }

    fn save(&self, held: &Held) -> io::Result<()> {
        if held.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        util::write_atomic(&self.file, &serde_json::to_vec(held)?, 0o600)
    }
}

/// Whether the session comes first from here on. A weight that is neither of the two is somebody else's, and stays.
fn weigh(groups: &Path, first: bool) -> io::Result<bool> {
    let file = groups.join(SESSION).join("cpu.weight");
    let (from, to) = if first {
        (USUAL, FIRST)
    } else {
        (FIRST, USUAL)
    };
    let now = limit(&file);
    if now.as_deref() == Some(from) {
        fs::write(&file, to)?;
        return Ok(first);
    }
    Ok(first && now.as_deref() == Some(to))
}

fn limit(file: &Path) -> Option<String> {
    Some(read(file, 64)?.trim().to_owned())
}

/// Whether that is more than so many cores: "max 100000", or a time and the span it is for.
fn more(max: &str, cores: u64) -> bool {
    let mut words = max.split_ascii_whitespace();
    let (time, span) = (words.next(), words.next().and_then(|s| s.parse().ok()));
    match (time.map(str::parse::<u64>), span) {
        (Some(Ok(time)), Some(span)) => time > cores.saturating_mul(span),
        _ => time == Some("max"),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    struct Server(Paths);

    impl Server {
        fn new(name: &str) -> Server {
            let root =
                std::env::temp_dir().join(format!("board-calm-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let s = Server(Paths {
                run: root.join("run"),
                state: root.join("state"),
                root,
            });
            fs::create_dir_all(&s.0.run).unwrap();
            s
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.0.at(GROUPS).join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn get(&self, file: &str) -> String {
            fs::read_to_string(self.0.at(GROUPS).join(file)).unwrap()
        }

        fn max(&self, group: &str) -> String {
            self.get(&format!("{group}/cpu.max"))
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    fn held(calm: &Calm) -> Vec<String> {
        let who = |w: &Was| w.who.clone();
        lock(&calm.inner).held.values().map(who).collect()
    }

    fn list(all: &[(&str, &str)]) -> Vec<(String, String)> {
        let one = |(g, n): &(&str, &str)| ((*g).to_owned(), (*n).to_owned());
        all.iter().map(one).collect()
    }

    #[test]
    fn the_session_comes_first() {
        let s = Server::new("first");
        let calm = Calm::load(&s.0);
        let weight = "polyseat-unraid-canary/cpu.weight";
        // There is none.
        calm.set(&s.0, true, &[]);
        assert!(!s.0.at(GROUPS).exists());
        s.put(weight, "100\n");
        calm.set(&s.0, false, &[]);
        assert_eq!(s.get(weight), "100\n");
        for _ in 0..2 {
            calm.set(&s.0, true, &[]);
            assert_eq!(s.get(weight), "2000");
            assert!(lock(&calm.inner).first);
        }
        calm.set(&s.0, false, &[]);
        assert_eq!(s.get(weight), "100");
        // What somebody has set by hand is theirs.
        s.put(weight, "300\n");
        calm.set(&s.0, true, &[]);
        assert_eq!(s.get(weight), "300\n");
        assert!(!lock(&calm.inner).first);
        // Nobody plays when the service comes back, and it is still so from before.
        s.put(weight, "2000\n");
        Calm::load(&s.0).set(&s.0, false, &[]);
        assert_eq!(s.get(weight), "100");
    }

    #[test]
    fn whoever_is_on_the_list_makes_do_with_less() {
        let s = Server::new("list");
        let calm = Calm::load(&s.0);
        for (group, max) in [
            ("docker/aa", "max 100000\n"),
            ("docker/bb", "1800000 100000\n"),
            ("docker/cc", "50000 100000\n"),
            (WORK, "max 100000\n"),
        ] {
            s.put(&format!("{group}/cpu.max"), max);
        }
        let all = list(&[
            ("docker/aa", "»a«"),
            ("docker/bb", "»b«"),
            ("docker/cc", "»c«"),
            ("docker/dd", "»gone«"),
            (WORK, crowd::WORK),
        ]);
        calm.set(&s.0, false, &all);
        assert_eq!(
            (s.max("docker/aa"), s.max(WORK)),
            ("10000 10000".into(), "40000 10000".into())
        );
        assert_eq!(s.max("docker/bb"), "10000 10000");
        // This one has less already.
        assert_eq!(s.max("docker/cc"), "50000 100000\n");
        assert_eq!(held(&calm), ["»a«", "»b«", crowd::WORK]);
        // Again and again changes nothing.
        calm.set(&s.0, false, &all);
        assert_eq!(held(&calm).len(), 3);
        let hub = Hub::new();
        calm.show(&hub);
        assert_eq!(
            hub.since(0).1,
            r#"{"calm":{"first":false,"held":["»a«","»b«","der Dev-Container"]}}"#
        );
        // One comes off the list, and one was started again meanwhile.
        fs::remove_dir_all(s.0.at(GROUPS).join("docker/bb")).unwrap();
        s.put("docker/ee/cpu.max", "1800000 100000\n");
        let less = list(&[("docker/ee", "»b«"), (WORK, crowd::WORK)]);
        calm.set(&s.0, false, &less);
        assert_eq!(s.max("docker/aa"), "max 100000");
        assert_eq!(s.max("docker/ee"), "10000 10000");
        assert_eq!(held(&calm), ["»b«", crowd::WORK]);
        // The game is over.
        calm.set(&s.0, false, &[]);
        assert_eq!(
            (s.max("docker/ee"), s.max(WORK)),
            ("1800000 100000".into(), "max 100000".into())
        );
        assert!(held(&calm).is_empty() && !s.0.run.join("board-calm.json").exists());
    }

    #[test]
    fn one_that_fails_does_not_keep_the_others() {
        let s = Server::new("fails");
        let calm = Calm::load(&s.0);
        for g in ["docker/aa", "docker/bb", "docker/cc"] {
            s.put(&format!("{g}/cpu.max"), "max 100000\n");
        }
        let all = list(&[
            ("docker/aa", "»a«"),
            ("docker/bb", "»b«"),
            ("docker/cc", "»c«"),
        ]);
        let max = |g: &str| s.0.at(GROUPS).join(g).join("cpu.max");
        let mode = |g: &str, to| fs::set_permissions(max(g), fs::Permissions::from_mode(to));
        // For root every file can be written, and then there is nothing to see here.
        mode("docker/bb", 0o400).unwrap();
        if fs::OpenOptions::new()
            .write(true)
            .open(max("docker/bb"))
            .is_ok()
        {
            return;
        }
        calm.set(&s.0, false, &all);
        assert_eq!(held(&calm), ["»a«", "»c«"]);
        assert!(!lock(&calm.inner).trouble.is_empty());
        mode("docker/bb", 0o600).unwrap();
        calm.set(&s.0, false, &all);
        assert_eq!(held(&calm).len(), 3);
        assert_eq!(lock(&calm.inner).trouble, "");
        // It cannot be taken back from one of them. That is not forgotten.
        mode("docker/aa", 0o400).unwrap();
        calm.set(&s.0, false, &[]);
        assert_eq!(held(&calm), ["»a«"]);
        assert_eq!(s.max("docker/cc"), "max 100000");
        mode("docker/aa", 0o600).unwrap();
        calm.set(&s.0, false, &[]);
        assert_eq!(s.max("docker/aa"), "max 100000");
        assert!(held(&calm).is_empty());
    }

    #[test]
    fn it_is_taken_back_whatever_happens() {
        let s = Server::new("back");
        s.put("docker/aa/cpu.max", "max 100000\n");
        s.put("docker/bb/cpu.max", "max 100000\n");
        let all = list(&[("docker/aa", "»a«"), ("docker/bb", "»b«")]);
        // This one is killed in the middle of a game.
        Calm::load(&s.0).set(&s.0, false, &all);
        // Meanwhile somebody has given one of them something else.
        s.put("docker/bb/cpu.max", "300000 100000\n");
        let calm = Calm::load(&s.0);
        assert_eq!(held(&calm), ["»a«", "»b«"]);
        calm.set(&s.0, false, &[]);
        assert_eq!(
            (s.max("docker/aa"), s.max("docker/bb")),
            ("max 100000".into(), "300000 100000\n".into())
        );
        // While a game runs, too. The new value is the one that comes back.
        calm.set(&s.0, false, &all);
        s.put("docker/aa/cpu.max", "500000 100000\n");
        calm.set(&s.0, false, &all);
        assert_eq!(s.max("docker/aa"), "10000 10000");
        // And after the end nothing begins anew.
        calm.end(&s.0);
        assert_eq!(
            (s.max("docker/aa"), s.max("docker/bb")),
            ("500000 100000".into(), "300000 100000".into())
        );
        calm.set(&s.0, true, &all);
        assert_eq!(s.max("docker/aa"), "500000 100000");
    }

    #[test]
    fn how_much_somebody_has() {
        assert!(more("max 100000", 1) && more("100001 100000", 1) && more("20000 10000", 1));
        assert!(!more("100000 100000", 1) && !more("5000 100000", 1) && !more("300000 100000", 4));
        assert!(!more("", 1) && !more("x y", 1) && !more("100000", 1) && !more("9 0x", 1));
    }

    #[test]
    fn who_can_be_on_it() {
        assert!(can("»medien«") && can("»Media-Server_2.x«") && can(crowd::WORK));
        for no in [
            "medien",
            "»«",
            "»a b«",
            "»../x«",
            "die VM",
            "der Server selbst",
            "Seat 2",
            "",
        ] {
            assert!(!can(no), "{no}");
        }
        assert!(!can(&format!("»{}«", "a".repeat(129))));
        assert_eq!((cores("»medien«"), cores(crowd::WORK)), (1, 4));
    }
}
