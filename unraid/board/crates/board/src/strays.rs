//! Controllers that Polyseat has left at the door.
//!
//! For every controller at the other end of a stream Sunshine makes one on this host, and Polyseat has to find out whose it
//! is before a seat gets it. The part of Polyseat that watches them being made cannot run on Unraid. So it looks which seat
//! has opened the way through which they are made since it last looked. If one is made just while it looks, it sees that too
//! early, does not know whose the controller is, and never looks again.
//!
//! The board can take its time. The maker has that way open for as long as the controller is there, so if nobody else has,
//! it is theirs. This is told where Polyseat looks first, and it does so again and again.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::host::Paths;
use crate::pads::{Devices, called};
use crate::seats::say;
use crate::util::{read, write_atomic};

/// Everything that programs have made and that is still there, each under a name the kernel never gives again:
/// `0005:045E:0B13.001C`.
const MADE: &str = "/sys/devices/virtual/misc/uhid";
/// Polyseat's note of who made which: the name of a seat, or null for anybody else on this host.
const NOTE: &str = "/run/polyseat/uhid-owners.json";
/// Only there while Polyseat watches them being made by itself.
const WATCHED: &str = "/run/polyseat/uhid-observer.json";
/// Those that Polyseat knows are in their seat by then.
const FIRST: Duration = Duration::from_secs(1);
/// As long as somebody waits for one.
const NEW: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Strays {
    all: BTreeMap<String, Stray>,
    trouble: String,
}

struct Stray {
    since: Instant,
    /// How often the board has looked for its maker, waiting twice as long each time.
    tries: u32,
}

impl Stray {
    fn due(&self) -> bool {
        let wait = FIRST.saturating_mul(2u32.saturating_pow(self.tries));
        self.since.elapsed() >= wait
    }
}

/// What programs have made, with the files each has in `/dev/input`. One without any is of no use to a game.
type Made = BTreeMap<String, Vec<String>>;

impl Strays {
    /// `seats`: all that run, with what is in them. True: there is one that came only just now.
    pub fn look(&mut self, paths: &Paths, seats: &[(&seatio::Seat, &Devices)]) -> bool {
        if seats.is_empty() {
            self.all.clear();
            return false;
        }
        let made = made(paths);
        let stray = |id: &str| home(seats, id).is_none();
        self.all.retain(|id, _| made.contains_key(id) && stray(id));
        for (id, _) in made
            .iter()
            .filter(|(id, files)| !files.is_empty() && stray(id))
        {
            self.all.entry(id.clone()).or_insert_with(|| Stray {
                since: Instant::now(),
                tries: 0,
            });
        }
        if self.all.values().any(Stray::due) {
            let done = self.settle(paths, seats, &made).err();
            say(&mut self.trouble, "controllers", &done.unwrap_or_default());
            for s in self.all.values_mut().filter(|s| s.due()) {
                s.tries += 1;
            }
        }
        self.all.values().any(|s| s.since.elapsed() < NEW)
    }

    /// Finds the maker of all that have no place yet, and tells Polyseat.
    fn settle(
        &self,
        paths: &Paths,
        seats: &[(&seatio::Seat, &Devices)],
        made: &Made,
    ) -> Result<(), String> {
        if paths.at(WATCHED).exists() {
            return Ok(());
        }
        let file = paths.at(NOTE);
        let note = read(&file, 1 << 20).and_then(|t| serde_json::from_str(&t).ok());
        let mut note: Map<String, Value> =
            note.ok_or("one is in no seat, and Polyseat keeps no note of whose it is")?;
        if self.all.keys().all(|id| note.contains_key(id)) {
            return Ok(());
        }
        let way = read(&paths.at(MADE).join("dev"), 64).and_then(|t| numbers(&t));
        let way = way.ok_or("the kernel does not say how they are made")?;
        let who: Vec<_> = seats.iter().map(|(seat, _)| *seat).collect();
        let (held, others) =
            seatio::holders(&who, way).map_err(|e| format!("cannot find out whose one is: {e}"))?;
        // Only what was there all the time was seen by whoever looked for its maker.
        let still = self::made(paths);
        let (mut placed, mut open) = (vec![0; seats.len()], Vec::new());
        for id in made.keys().filter(|id| still.contains_key(*id)) {
            match home(seats, id) {
                Some(n) => placed[n] += 1,
                None => open.push(id),
            }
        }
        let names = |ids: Vec<&String>| -> String {
            let first = |id| Some(called(paths, still.get(id)?.first()?));
            let all: Vec<_> = ids.into_iter().filter_map(first).collect();
            all.join(", ")
        };
        let Some(n) = maker(&held, others, &placed, open.len()) else {
            // It may be clear in a moment, when the other one that came is in its seat.
            let late = self.all.iter().filter(|(_, s)| s.due() && s.tries == 2);
            let late = names(late.map(|(id, _)| id).collect());
            if !late.is_empty() {
                let all = who
                    .iter()
                    .zip(&held)
                    .map(|(s, n)| format!("{n} by {}", s.name));
                let all: Vec<_> = all.collect();
                let all = all.join(", ");
                crate::log!("nobody can tell who made {late}: open {all}, {others} by others");
            }
            return Ok(());
        };
        // What Polyseat says itself is never changed.
        note.retain(|id, _| still.contains_key(id));
        open.retain(|id| !note.contains_key(*id));
        for id in &open {
            note.insert((*id).clone(), who[n].name.clone().into());
        }
        let text = Value::Object(note).to_string();
        write_atomic(&file, text.as_bytes(), 0o600)
            .map_err(|e| format!("cannot tell Polyseat whose one is: {e}"))?;
        let told = names(open);
        crate::log!(
            "{}: Polyseat has been told whose this is: {told}",
            who[n].name
        );
        Ok(())
    }
}

/// The seat that must have made everything without a place, if there is only one that can have. Each needs an open file of
/// its own, and so does each that is in its seat. So whoever has no more open than that has made nothing else.
fn maker(held: &[usize], others: usize, placed: &[usize], strays: usize) -> Option<usize> {
    let left = |n: &usize| held[*n].saturating_sub(placed[*n]);
    let mut able = (0..held.len()).filter(|n| left(n) > 0);
    let one = able.next().filter(|n| left(n) >= strays)?;
    (others == 0 && able.next().is_none()).then_some(one)
}

/// The seat that has one of its files in `/dev/input`. The numbers of the raw ones say nothing: some seats have a few of
/// them for good, whatever is behind them.
fn home(seats: &[(&seatio::Seat, &Devices)], id: &str) -> Option<usize> {
    let is = |(path, (place, _)): (&String, &(PathBuf, u64))| {
        path.starts_with("/dev/input/") && name(place) == Some(id)
    };
    seats.iter().position(|(_, all)| all.iter().any(is))
}

/// What the kernel calls the thing a program has made, from the place of one of its devices.
fn name(place: &Path) -> Option<&str> {
    let (_, rest) = place.to_str()?.split_once("/uhid/")?;
    rest.split('/').next()
}

fn made(paths: &Paths) -> Made {
    let names = |dir: &Path| {
        let all = fs::read_dir(dir).into_iter().flatten();
        all.filter_map(|e| e.ok()?.file_name().into_string().ok())
    };
    let root = paths.at(MADE);
    let files = |id: &str| -> Vec<String> {
        let inputs = root.join(id).join("input");
        let all = names(&inputs).flat_map(|n| names(&inputs.join(n)));
        all.filter(|n| n.starts_with("event")).collect()
    };
    let ids = names(&root).filter(|n| is_id(n));
    ids.map(|id| (files(&id), id))
        .map(|(f, id)| (id, f))
        .collect()
}

/// `0005:045E:0B13.001C`: the bus, the vendor, the product, and a number that only ever grows.
fn is_id(name: &str) -> bool {
    let hex = |s: &str| s.len() >= 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
    name.split_once('.')
        .is_some_and(|(kind, n)| hex(n) && kind.split(':').count() == 3 && kind.split(':').all(hex))
}

/// `10:239`
fn numbers(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_it_is() {
        // The usual evening: one seat plays, and one more controller comes or comes back.
        assert_eq!(maker(&[1], 0, &[0], 1), Some(0));
        assert_eq!(maker(&[2, 0], 0, &[1, 0], 1), Some(0));
        assert_eq!(maker(&[0, 3], 0, &[0, 1], 2), Some(1));
        // The other seat has made only what it has.
        assert_eq!(maker(&[1, 1], 0, &[1, 0], 1), Some(1));
        // Either can have made it.
        assert_eq!(maker(&[1, 1], 0, &[0, 0], 1), None);
        assert_eq!(maker(&[2, 1], 0, &[1, 0], 1), None);
        // Or somebody else, who is no seat.
        assert_eq!(maker(&[1], 1, &[0], 1), None);
        // More of them than open files: somebody hides.
        assert_eq!(maker(&[1], 0, &[0], 2), None);
        assert_eq!(maker(&[2], 0, &[1], 2), None);
        // One that is about to go.
        assert_eq!(maker(&[0], 0, &[0], 1), None);
        assert_eq!(maker(&[0], 0, &[1], 0), None);
        assert_eq!(maker(&[], 0, &[], 1), None);
        // A file that was handed on counts more than once.
        assert_eq!(maker(&[4], 0, &[1], 1), Some(0));
        assert_eq!(maker(&[2, 1], 0, &[1, 0], 1), None);
    }

    #[test]
    fn what_the_kernel_calls_them() {
        for id in ["0005:045E:0B13.001C", "0003:054C:0CE6.1A2B3"] {
            assert!(is_id(id), "{id}");
        }
        for no in [
            "dev",
            "power",
            "uevent",
            "0005:045E:0B13",
            "0005:045E.001C",
            "0005:045E:0B13.",
            "0005:045E:0B13.1",
            "0005:045E:0B13:0001.001C",
            "0005:045E:0B1G.001C",
            "",
        ] {
            assert!(!is_id(no), "{no}");
        }
        let place = "../../devices/virtual/misc/uhid/0005:045E:0B13.0019/input/input172/event259";
        assert_eq!(name(Path::new(place)), Some("0005:045E:0B13.0019"));
        let other = "../../devices/virtual/input/input173/event260";
        assert_eq!(name(Path::new(other)), None);
        assert_eq!(numbers("10:239\n"), Some((10, 239)));
        assert_eq!(numbers("10\n"), None);
    }
}
