//! Who else works while somebody plays, and whether the game stutters just then.
//!
//! Every container, the other seats, the virtual machine and the rest of the server are looked at, each as a whole: how much
//! processor time has it used since the last look? With sixty of them somebody is always busy at the wrong moment. So a name
//! is only given if its busy moments and those of the game go together far more often than chance would have it.
//!
//! Some are never idle. What such a one does all the time says nothing about a single moment, but what it does on top of
//! that may, and so there are several steps of being busy.

use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::host;
use crate::util::tenth;

/// Whoever uses fewer cores than this disturbs nobody.
const BUSY: f64 = 2.0;
/// So many cores or more are a step. Each is looked at by itself.
const STEPS: [f64; 6] = [BUSY, 3.0, 5.0, 8.0, 12.0, 18.0];
/// With this share of all cores in use whoever wants one has to wait for it.
const PACKED: f64 = 0.9;
/// Hitches that follow each other within so many seconds have one reason between them.
const APART: f64 = 10.0;
/// One reason is no pattern, and neither are two.
const OFTEN: u32 = 3;
/// So probable may it be at the most that all of it is chance.
const CHANCE: f64 = 0.01;
/// If this is how probable it is for one of them alone, it is too much to say that there was nobody.
const PERHAPS: f64 = 0.1;
/// This share of its memory, and the card has to move things out before others get in.
const FULL: f64 = 0.95;
/// What somebody works lately is an average over about so many seconds.
const LATELY: f64 = 10.0;

/// What the workloads daemon is called, with everything in it.
pub const WORK: &str = "der Dev-Container";

/// And a container.
fn called(container: &str) -> String {
    format!("»{container}«")
}

/// The container that is called so. None: it is somebody else.
pub fn container(who: &str) -> Option<&str> {
    who.strip_prefix('»')?.strip_suffix('«')
}

/// Tells from one look to the next who has used how much.
#[derive(Default)]
pub struct Crowd {
    used: HashMap<String, u64>,
    lately: HashMap<String, f64>,
    total: u64,
    at: Option<Instant>,
    threads: usize,
}

/// What everybody has done since the last look.
#[derive(Default)]
pub struct Others {
    /// So many cores each has used, by name. Empty at the first look, for nobody knows yet.
    pub cores: Vec<(String, f64)>,
    /// Those who have been busy for some seconds now, and how much on average.
    pub lately: Vec<(String, f64)>,
    /// The share of all cores that was in use.
    pub load: f64,
}

impl Crowd {
    pub fn look(&mut self, app: &App) -> Others {
        if self.threads == 0 {
            self.threads = host::threads(&app.paths).max(1);
        }
        let now = Instant::now();
        let (all, total) = everybody(app);
        let since = self
            .at
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f64());
        let old = std::mem::replace(&mut self.used, all.into_iter().collect());
        let before = std::mem::replace(&mut self.total, total);
        if since < 0.2 {
            return Others::default();
        }
        let cores = |us: u64| us as f64 / 1e6 / since;
        let more = |(n, us): (&String, &u64)| {
            let more = us.checked_sub(*old.get(n)?)?;
            Some((n.clone(), cores(more)))
        };
        let all: Vec<(String, f64)> = self.used.iter().filter_map(more).collect();
        self.lately = lately(&self.lately, &all, since);
        let busy = self.lately.iter().filter(|(_, c)| **c >= BUSY);
        Others {
            lately: busy.map(|(n, c)| (n.clone(), *c)).collect(),
            cores: all,
            load: cores(total.saturating_sub(before)) / self.threads as f64,
        }
    }

    /// Nobody plays, so nobody asks.
    pub fn rest(&mut self) {
        *self = Crowd::default();
    }
}

/// The averages with what everybody has done in these seconds. Whoever is gone is not in them any more.
fn lately(old: &HashMap<String, f64>, now: &[(String, f64)], seconds: f64) -> HashMap<String, f64> {
    let part = 1.0 - (-seconds / LATELY).exp();
    let next = |(n, cores): &(String, f64)| {
        let before = old.get(n).copied().unwrap_or(0.0);
        (n.clone(), before + (cores - before) * part)
    };
    now.iter().map(next).collect()
}

/// The processor time of everybody so far, in microseconds, and that of all of them together. The names are for people, in
/// the middle of a sentence.
fn everybody(app: &App) -> (Vec<(String, u64)>, u64) {
    let group = |p: &str| host::used(&app.paths.at("/sys/fs/cgroup").join(p)).unwrap_or(0);
    let containers = app.docker.used(&app.paths).into_iter();
    let mut all: Vec<(String, u64)> = containers.map(|(n, us)| (called(&n), us)).collect();
    for (name, label) in app.seats.names() {
        if let Some(us) = host::used(&host::seat_group(&app.paths, &name)) {
            all.push((label, us));
        }
    }
    let (vm, work) = (group("machine"), group("polyseat-unraid-workloads"));
    let known = vm + work + group("docker") + group("polyseat-unraid-canary");
    let total = group("");
    all.extend([
        ("die VM".into(), vm),
        (WORK.into(), work),
        // Backups, checks of the disks, and whatever the server does for others.
        ("der Server selbst".into(), total.saturating_sub(known)),
    ]);
    (all, total)
}

/// The busiest one but the seat itself, if it takes enough to be worth a word.
pub fn busiest<'a>(all: &'a [(String, f64)], seat: &str) -> Option<&'a (String, f64)> {
    let busy = |(n, cores): &&(String, f64)| n != seat && *cores >= BUSY;
    all.iter().filter(busy).max_by(|a, b| a.1.total_cmp(&b.1))
}

/// What stood out while a game stuttered.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Why {
    /// `who`: somebody else, whose name is in `n`. `own`: the game itself had much to do. `vram`: the card's memory was full.
    /// `cpu`: all cores had work, then or most of the time, and most of it was for `n`. Empty: somebody has looked, and
    /// nothing did.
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
    /// Somebody, and the step.
    Who(String, usize),
    Own,
    Vram,
    Cpu,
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
    /// Who has worked how much while all cores had work: cores by seconds.
    most: HashMap<String, f64>,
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
    pub others: &'a Others,
    /// The share of the card's memory that is taken.
    pub vram: f64,
}

impl Watch {
    pub fn add(&mut self, l: &Look<'_>) {
        // Without anything to compare with there is nothing to be found.
        let all = &l.others.cores;
        if all.is_empty() || l.seconds <= 0.0 {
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
        let own = all.iter().find(|(n, _)| n == l.seat).map(|x| x.1);
        let mut now: Vec<(What, f64)> = Vec::new();
        for (n, cores) in all.iter().filter(|(n, _)| n != l.seat) {
            let steps = STEPS.iter().take_while(|s| cores >= s).count();
            now.extend((0..steps).map(|step| (What::Who(n.clone(), step), *cores)));
        }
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
        if l.others.load >= PACKED {
            now.push((What::Cpu, 0.0));
            for (n, cores) in all {
                *self.most.entry(n.clone()).or_default() += cores * l.seconds;
            }
        }
        for (what, cores) in now {
            let f = self.found.entry(what).or_default();
            f.seconds += l.seconds;
            f.hits += l.hits;
            f.moments += u32::from(moment);
            f.work += cores * l.seconds;
        }
    }

    /// None: the game has hardly stuttered, nobody knows what else went on, or there was too little of it to tell.
    pub fn why(&self) -> Option<Why> {
        if self.moments < OFTEN {
            return None;
        }
        let there = |f: &Found| f.moments >= OFTEN && f.hits * 3 >= self.hits;
        let by_chance = |f: &Found| chance(self.moments, f.seconds / self.seconds, f.moments);
        let stands_out = |f: &Found| there(f) && by_chance(f) * (self.found.len() as f64) < CHANCE;
        let found = self.found.iter().filter(|(_, f)| stands_out(f));
        // Two of them can have the same moments. The one with more of them is it, then whoever has a name, and then the one
        // that needed less time.
        let best = found.max_by(|(x, a), (y, b)| {
            let by_name = || (**x != What::Cpu).cmp(&(**y != What::Cpu));
            let by_time = || b.seconds.total_cmp(&a.seconds);
            a.hits.cmp(&b.hits).then_with(by_name).then_with(by_time)
        });
        // If all cores have work most of the time, no moment stands out. That is not nothing, though.
        let packed = || {
            let cpu = self.found.get_key_value(&What::Cpu);
            cpu.filter(|(_, f)| f.seconds * 2.0 >= self.seconds)
        };
        let Some((what, f)) = best.or_else(packed) else {
            // In a minute somebody can be there every time, and it is still no proof. But it is not nobody either.
            let perhaps = |f: &Found| there(f) && by_chance(f) < PERHAPS;
            return (!self.found.values().any(perhaps)).then(Why::default);
        };
        let most = self.most.iter().max_by(|a, b| a.1.total_cmp(b.1));
        let (k, n, work) = match what {
            What::Who(n, _) => ("who", n.as_str(), f.work),
            What::Own => ("own", "", f.work),
            What::Vram => ("vram", "", 0.0),
            What::Cpu => most.map_or(("cpu", "", 0.0), |(n, w)| ("cpu", n.as_str(), *w)),
        };
        Some(Why {
            k: k.into(),
            n: n.into(),
            hits: f.hits,
            s: f.seconds.round() as u32,
            cores: tenth(work / f.seconds),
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

    /// On a server with 28 threads.
    fn others(who: Vec<(&str, f64)>) -> Others {
        let load = who.iter().map(|w| w.1).sum::<f64>() / 28.0;
        let cores = who.into_iter().map(|(n, c)| (n.into(), c)).collect();
        Others {
            cores,
            load,
            ..Others::default()
        }
    }

    #[test]
    fn who_has_been_busy_for_a_while() {
        let of = |n: &str, c| vec![(n.to_owned(), c)];
        let mut all = HashMap::new();
        // Six cores for a second are nothing yet.
        all = lately(&all, &of("»a«", 6.0), 1.0);
        assert!(all["»a«"] < 1.0);
        for _ in 0..4 {
            all = lately(&all, &of("»a«", 6.0), 1.0);
        }
        assert!((2.0..3.0).contains(&all["»a«"]));
        // However long it is from one look to the next.
        let once = lately(&HashMap::new(), &of("»a«", 6.0), 5.0);
        assert!((once["»a«"] - all["»a«"]).abs() < 1e-9);
        // And it does not go with the first moment of rest.
        all = lately(&once, &of("»a«", 0.0), 1.0);
        assert!(all["»a«"] > 2.0);
        assert!(lately(&all, &of("»b«", 1.0), 3.0).keys().eq(["»b«"]));
        let two = [("Seat 1".to_owned(), 9.0), ("»a«".to_owned(), 3.0)];
        assert_eq!(busiest(&two, "Seat 1"), Some(&two[1]));
        assert_eq!(busiest(&[("»a«".to_owned(), 1.9)], "Seat 1"), None);
    }

    #[test]
    fn a_name_for_people_and_back() {
        assert_eq!(container(&called("medien")), Some("medien"));
        assert!(container(WORK).is_none() && container("»x").is_none());
    }

    /// An hour of looks of three seconds each. `at` says for each how often the game stutters and who works how much.
    fn hour(at: impl Fn(u32) -> (u32, Vec<(&'static str, f64)>, f64)) -> Option<Why> {
        let mut w = Watch::default();
        for i in 0..1200 {
            let (hits, who, vram) = at(i);
            w.add(&Look {
                seconds: 3.0,
                hits,
                seat: "Seat 1",
                others: &others(who),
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
                // The harder one works, the more steps there are to stumble on.
                let busy = |s: &u64| (i + 1200 - s) % 100 < 10;
                let much = |n: usize, s: &u64| if busy(s) { 2.0 + n as f64 / 3.0 } else { 0.0 };
                let one = |(n, s): (usize, &u64)| (n.to_string(), much(n, s));
                let cores = starts.iter().enumerate().map(one).collect();
                w.add(&Look {
                    seconds: 3.0,
                    hits: u32::from(hits.contains(&i)),
                    seat: "Seat 1",
                    others: &Others {
                        cores,
                        load: 0.5,
                        ..Others::default()
                    },
                    vram: 0.0,
                });
            }
            blamed += u32::from(w.why().is_some_and(|y| !y.k.is_empty()));
        }
        assert!(blamed <= 4, "{blamed} of 200");
    }

    #[test]
    fn whoever_is_never_idle_can_still_stand_out() {
        // As it was on a real server: for five minutes it does one thing or another with one to three cores, and six times
        // it wants seven for two seconds. Somebody else has thirteen to fourteen all the time. A second is a look.
        let mut w = Watch::default();
        for i in 0..300 {
            let burst = i < 78 && i % 13 >= 11;
            let own = [1.1, 2.4, 1.3, 2.6, 2.2][i % 5];
            let who = vec![
                ("Seat 1", 0.9),
                ("der Dev-Container", 13.0 + (i % 7) as f64 / 6.0),
                ("der Server selbst", if burst { 7.2 } else { own }),
            ];
            w.add(&Look {
                seconds: 1.0,
                hits: u32::from(burst && i % 13 == 11),
                seat: "Seat 1",
                others: &others(who),
                vram: 0.0,
            });
        }
        let want = Why {
            k: "who".into(),
            n: "der Server selbst".into(),
            hits: 6,
            s: 12,
            cores: 7.2,
        };
        assert_eq!(w.why(), Some(want));
    }

    #[test]
    fn a_minute_is_short() {
        // Every fifteen seconds something works for six, and that is when the game stutters. Somebody else always works.
        let play = |times: u32, much: f64| {
            let mut w = Watch::default();
            for i in 0..times * 5 {
                let a = if i % 5 < 2 { much } else { 1.0 };
                w.add(&Look {
                    seconds: 3.0,
                    hits: u32::from(i % 5 == 1),
                    seat: "Seat 1",
                    others: &others(vec![("Seat 1", 1.0), ("a", a), ("b", 13.0)]),
                    vram: 0.0,
                });
            }
            w.why()
        };
        // After a minute that can be chance, and nobody may be blamed. That there was nobody would be wrong as well.
        assert_eq!(play(5, 7.0), None);
        assert_eq!(play(5, 1.5), Some(Why::default()));
        assert_eq!(play(12, 7.0).unwrap().n, "a");
    }

    #[test]
    fn all_cores_have_work() {
        // Three do a little more than usual at the same time, and nobody has done much. Together it is too much.
        let who = |i: u32, more: f64| {
            let c = if i % 60 < 2 { 9.0 } else { more };
            vec![("Seat 1", 7.0), ("a", c), ("b", c), ("c", c + 0.5)]
        };
        let at = |more: f64| move |i: u32| (u32::from(i % 60 == 1), who(i, more), 0.5);
        let why = hour(at(8.9)).unwrap();
        assert_eq!((why.k.as_str(), why.n.as_str()), ("cpu", "c"));
        assert_eq!((why.hits, why.s, why.cores), (20, 3600, 9.4));
        // It is so most of the time: no moment stands out, but the reader should know. Not if it is so now and then.
        let idle = |i: u32| if i % 5 < 2 { 1.0 } else { 9.0 };
        let some = |i: u32, n| {
            (
                u32::from(i % 97 == 50),
                vec![("a", idle(i)), ("b", 9.0), ("c", n)],
                0.5,
            )
        };
        assert_eq!(hour(|i| some(i, 9.0)).unwrap().k, "cpu");
        assert_eq!(hour(|i| some(i, 5.0)), Some(Why::default()));
        // Whoever has a name is the better answer, if it explains as much.
        let one = |i: u32| if i % 60 < 2 { 22.0 } else { 0.5 };
        let why = hour(|i| (u32::from(i % 60 == 1), vec![("a", one(i)), ("b", 5.0)], 0.5));
        assert_eq!(why.unwrap().n, "a");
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
    }
}
