//! Who else works while somebody plays, and whether the game stutters just then.
//!
//! Every container, the other seats, the virtual machine and the rest of the server are looked at, each as a whole: how much
//! processor time has it used since the last look? With sixty of them somebody is always busy at the wrong moment. So a name
//! is only given if its busy moments and those of the game go together far more often than chance would have it.

use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::host;
use crate::util::tenth;

/// Whoever uses fewer cores than this disturbs nobody.
const BUSY: f64 = 2.0;
/// Hitches that follow each other within so many seconds have one reason between them.
const APART: f64 = 10.0;
/// One reason is no pattern, and neither are two.
const OFTEN: u32 = 3;
/// So probable may it be at the most that all of it is chance.
const CHANCE: f64 = 0.01;
/// This share of its memory, and the card has to move things out before others get in.
const FULL: f64 = 0.95;
/// Tells from one look to the next who has used how much.
#[derive(Default)]
pub struct Crowd {
    used: HashMap<String, u64>,
    at: Option<Instant>,
}

impl Crowd {
    /// So many cores everybody has used since the last look, by name. At the first look nobody knows.
    pub fn look(&mut self, app: &App) -> Vec<(String, f64)> {
        let now = Instant::now();
        let used: HashMap<String, u64> = everybody(app).into_iter().collect();
        let since = self
            .at
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f64());
        let old = std::mem::replace(&mut self.used, used);
        if since < 0.2 {
            return Vec::new();
        }
        let cores = |(n, us): (&String, &u64)| {
            let more = us.checked_sub(*old.get(n)?)?;
            Some((n.clone(), more as f64 / 1e6 / since))
        };
        self.used.iter().filter_map(cores).collect()
    }

    /// Nobody plays, so nobody asks.
    pub fn rest(&mut self) {
        self.used.clear();
        self.at = None;
    }
}

/// The processor time of everybody so far, in microseconds. The names are for people, in the middle of a sentence.
fn everybody(app: &App) -> Vec<(String, u64)> {
    let group = |p: &str| host::used(&app.paths.at("/sys/fs/cgroup").join(p)).unwrap_or(0);
    let containers = app.docker.used(&app.paths).into_iter();
    let mut all: Vec<(String, u64)> = containers.map(|(n, us)| (format!("»{n}«"), us)).collect();
    for (name, label) in app.seats.names() {
        if let Some(us) = host::used(&host::seat_group(&app.paths, &name)) {
            all.push((label, us));
        }
    }
    let (vm, work) = (group("machine"), group("polyseat-unraid-workloads"));
    let known = vm + work + group("docker") + group("polyseat-unraid-canary");
    all.extend([
        ("die VM".into(), vm),
        ("der Dev-Container".into(), work),
        // Backups, checks of the disks, and whatever the server does for others.
        ("der Server selbst".into(), group("").saturating_sub(known)),
    ]);
    all
}

/// The busiest one but the seat itself, if it takes enough to be worth a word.
pub fn busiest<'a>(all: &'a [(String, f64)], seat: &str) -> Option<&'a (String, f64)> {
    all.iter()
        .filter(|(n, cores)| n != seat && *cores >= BUSY)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// What stood out while a game stuttered.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Why {
    /// `who`: somebody else, whose name is in `n`. `own`: the game itself had much to do. `vram`: the card's memory was full.
    /// Empty: somebody has looked, and nothing did.
    pub k: String,
    pub n: String,
    /// So many of the hitches came while it was so, and that was for so many seconds.
    pub hits: u32,
    pub s: u32,
    /// The cores in use then, on average.
    pub cores: f64,
}

#[derive(PartialEq, Eq, Hash, Clone, Debug)]
enum What {
    Who(String),
    Own,
    Vram,
}

/// Puts the hitches of a game beside what else went on. All times are those of the pictures.
#[derive(Default)]
pub struct Watch {
    seconds: f64,
    hits: u32,
    /// The hitches with those left out that came right after others.
    moments: u32,
    /// How long there has been no hitch.
    calm: f64,
    /// The cores the game needs when nothing special happens.
    usual: f64,
    found: HashMap<What, Found>,
}

#[derive(Default)]
struct Found {
    seconds: f64,
    hits: u32,
    moments: u32,
    /// Cores by seconds.
    work: f64,
}

/// What there was to see at one look.
pub struct Look<'a> {
    pub seconds: f64,
    pub hits: u32,
    /// The seat's own name among the others.
    pub seat: &'a str,
    pub all: &'a [(String, f64)],
    /// The share of the card's memory that is taken.
    pub vram: f64,
}

impl Watch {
    pub fn add(&mut self, l: &Look<'_>) {
        // Without anything to compare with there is nothing to be found.
        if l.all.is_empty() || l.seconds <= 0.0 {
            return;
        }
        let moment = l.hits > 0 && (self.hits == 0 || self.calm >= APART);
        self.seconds += l.seconds;
        self.hits += l.hits;
        self.moments += u32::from(moment);
        self.calm = if l.hits > 0 {
            0.0
        } else {
            self.calm + l.seconds
        };
        let own = l.all.iter().find(|(n, _)| n == l.seat).map(|x| x.1);
        let busy = l.all.iter().filter(|(n, c)| n != l.seat && *c >= BUSY);
        let mut now: Vec<(What, f64)> = busy.map(|(n, c)| (What::Who(n.clone()), *c)).collect();
        if let Some(own) = own {
            if self.usual == 0.0 {
                self.usual = own;
            }
            if own > self.usual * 1.5 && own > self.usual + BUSY {
                now.push((What::Own, own));
            }
            let part = (l.seconds / 60.0).min(1.0);
            self.usual += (own.min(self.usual * 1.5 + BUSY) - self.usual) * part;
        }
        if l.vram >= FULL {
            now.push((What::Vram, 0.0));
        }
        for (what, cores) in now {
            let f = self.found.entry(what).or_default();
            f.seconds += l.seconds;
            f.hits += l.hits;
            f.moments += u32::from(moment);
            f.work += cores * l.seconds;
        }
    }

    /// None: the game has hardly stuttered, or nobody knows what else went on.
    pub fn why(&self) -> Option<Why> {
        if self.moments < OFTEN {
            return None;
        }
        let stands_out = |f: &Found| {
            let chance = chance(self.moments, f.seconds / self.seconds, f.moments);
            f.moments >= OFTEN
                && f.hits * 3 >= self.hits
                && chance * (self.found.len() as f64) < CHANCE
        };
        let found = self.found.iter().filter(|(_, f)| stands_out(f));
        // Two of them can have the same moments. The one with more of them is it, and then the one that needed less time.
        let best = found.max_by(|(_, a), (_, b)| {
            let by_time = || b.seconds.total_cmp(&a.seconds);
            a.hits.cmp(&b.hits).then_with(by_time)
        });
        let Some((what, f)) = best else {
            return Some(Why::default());
        };
        let (k, n) = match what {
            What::Who(n) => ("who", n.as_str()),
            What::Own => ("own", ""),
            What::Vram => ("vram", ""),
        };
        Some(Why {
            k: k.into(),
            n: n.into(),
            hits: f.hits,
            s: f.seconds.round() as u32,
            cores: tenth(f.work / f.seconds),
        })
    }
}

/// How probable it is that of `n` moments at least `k` fall into this share of the time, if nothing but chance is at work.
/// As many as one would expect are nothing special, so their number does not matter, and it is one.
fn chance(n: u32, share: f64, k: u32) -> f64 {
    let (n, k) = (f64::from(n), f64::from(k));
    if k <= n * share {
        return 1.0;
    }
    if share <= 0.0 {
        return 0.0;
    }
    // From here on every one is less probable than the one before it.
    let mut log = k * share.ln() + (n - k) * (1.0 - share).ln();
    let mut i = 0.0;
    while i < k {
        log += ((n - i) / (i + 1.0)).ln();
        i += 1.0;
    }
    let (mut one, mut all) = (log.exp(), 0.0);
    while i <= n && one > 0.0 {
        all += one;
        one *= (n - i) / (i + 1.0) * share / (1.0 - share);
        i += 1.0;
    }
    all.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An hour of looks of three seconds each. `at` says for each how often the game stutters and who works how much.
    fn hour(at: impl Fn(u32) -> (u32, Vec<(&'static str, f64)>, f64)) -> Option<Why> {
        let mut w = Watch::default();
        for i in 0..1200 {
            let (hits, who, vram) = at(i);
            let all: Vec<(String, f64)> = who.into_iter().map(|(n, c)| (n.into(), c)).collect();
            w.add(&Look {
                seconds: 3.0,
                hits,
                seat: "Seat 1",
                all: &all,
                vram,
            });
        }
        w.why()
    }

    #[test]
    fn chances() {
        let near = |a: f64, b: f64| (a - b).abs() < b * 1e-6;
        assert!(near(chance(2, 0.4, 1), 0.64) && near(chance(2, 0.5, 2), 0.25));
        assert!(near(chance(10, 0.1, 3), 0.070_190_827_9));
        assert_eq!((chance(5, 0.0, 1), chance(5, 1.0, 5)), (0.0, 1.0));
        assert_eq!((chance(5, 0.5, 0), chance(0, 0.5, 0)), (1.0, 1.0));
        // A game can stutter thousands of times, and that is no reason to blame anybody.
        assert_eq!(
            (chance(5000, 0.001, 4000), chance(5000, 0.5, 1)),
            (0.0, 1.0)
        );
        assert!((0.4..0.5).contains(&chance(5000, 0.5, 2501)));
    }

    #[test]
    fn somebody_works_whenever_the_game_stutters() {
        // Every five minutes something works for nine seconds, and the game stutters twice.
        let busy = |i: u32| i % 100 < 3;
        let who = |i| vec![("Seat 1", 6.0), ("medien", if busy(i) { 5.0 } else { 0.1 })];
        let why = hour(|i| (u32::from(i % 100 < 2), who(i), 0.5));
        let want = Why {
            k: "who".into(),
            n: "medien".into(),
            hits: 24,
            s: 108,
            cores: 5.0,
        };
        assert_eq!(why, Some(want));
        // Half as many come when it does nothing. It is still far too many for chance.
        let hits = |i| u32::from(i % 100 < 2 || i % 100 == 50);
        assert_eq!(hour(|i| (hits(i), who(i), 0.5)).unwrap().hits, 24);
        // They come whenever they like: then nobody is to blame, and that is worth knowing, too.
        let nobody = Some(Why::default());
        assert_eq!(hour(|i| (u32::from(i % 97 == 50), who(i), 0.5)), nobody);
    }

    #[test]
    fn chance_is_no_reason() {
        // Sixty containers, each busy for a tenth of the time, and a dozen hitches somewhere.
        let mut seed = 7_u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            seed >> 33
        };
        let mut blamed = 0;
        for _ in 0..200 {
            let mut w = Watch::default();
            let starts: Vec<u64> = (0..60).map(|_| random() % 1200).collect();
            let hits: Vec<u64> = (0..12).map(|_| random() % 1200).collect();
            for i in 0..1200_u64 {
                let busy = |s: &u64| (i + 1200 - s) % 100 < 10;
                let one = |(n, s): (usize, &u64)| (n.to_string(), if busy(s) { 4.0 } else { 0.0 });
                let all: Vec<(String, f64)> = starts.iter().enumerate().map(one).collect();
                w.add(&Look {
                    seconds: 3.0,
                    hits: u32::from(hits.contains(&i)),
                    seat: "Seat 1",
                    all: &all,
                    vram: 0.0,
                });
            }
            blamed += u32::from(w.why().is_some_and(|y| !y.k.is_empty()));
        }
        assert!(blamed <= 4, "{blamed} of 200");
    }

    #[test]
    fn many_at_once_are_one_moment() {
        // A level loads for half a minute, and in that very half minute something works, too. That happens.
        let who = |i: u32| vec![("medien", if (200..210).contains(&i) { 9.0 } else { 0.0 })];
        assert_eq!(
            hour(|i| (3 * u32::from((200..210).contains(&i)), who(i), 0.0)),
            None
        );
    }

    #[test]
    fn the_game_itself_and_the_card() {
        // Now and then it uses all it can get. What it needs otherwise is no reason, however much that is.
        let own = |i: u32| vec![("Seat 1", if i % 60 < 2 { 19.0 } else { 8.0 })];
        let why = hour(|i| (u32::from(i % 60 == 1), own(i), 0.5)).unwrap();
        // The first time nobody can know yet what is usual.
        assert_eq!((why.k.as_str(), why.hits, why.cores), ("own", 19, 19.0));
        // A game that needs more from now on does not count as busy for ever.
        let more = |i: u32| vec![("Seat 1", if i < 600 { 4.0 } else { 12.0 })];
        let why = hour(|i| (u32::from(i % 60 == 1), more(i), 0.5));
        assert_eq!(why, Some(Why::default()));
        // The memory of the card is full only sometimes, and that is when it happens.
        let full = |i: u32| if i % 60 < 4 { 0.99 } else { 0.8 };
        let why = hour(|i| (u32::from(i % 60 == 1), vec![("Seat 1", 8.0)], full(i))).unwrap();
        assert_eq!((why.k.as_str(), why.s), ("vram", 240));
        // If it is full all the time, it says nothing about a single moment.
        let why = hour(|i| (u32::from(i % 60 == 1), vec![("Seat 1", 8.0)], 0.99));
        assert_eq!(why, Some(Why::default()));
    }

    #[test]
    fn nothing_to_say() {
        assert_eq!(hour(|_| (0, vec![("Seat 1", 8.0)], 0.0)), None);
        // Nobody knows who else was there.
        assert_eq!(hour(|i| (u32::from(i % 60 == 1), vec![], 0.0)), None);
        let all = [("Seat 1".into(), 9.0), ("a".into(), 3.0), ("b".into(), 1.5)];
        assert_eq!(busiest(&all, "Seat 1").unwrap().0, "a");
        assert_eq!(busiest(&all[2..], "Seat 1"), None);
    }
}
