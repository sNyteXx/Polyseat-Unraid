//! Controllers that come while a game runs, or come back.
//!
//! Steam and its games are in a sandbox. They hear of a device only by what happens to its file, and in a seat that is a
//! moment too early for them, see [`seatio::Seat::announce`]. So the board looks once a second which devices a seat has, and
//! has its programs look again at those that are new, once they can open them. Those that never get into their seat are for
//! [`strays`].
//!
//! [`strays`]: crate::strays

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{fs, io};

use crate::app::App;
use crate::host::Paths;
use crate::seats::say;
use crate::strays::Strays;
use crate::util::{cut, read};

/// The files of a seat's devices, each with the place the kernel has for the device and the number of the file. The numbers
/// of a controller that went are given to the next one, a place never is. And if a seat gets the same one twice, it is
/// another file.
pub type Devices = BTreeMap<String, (PathBuf, u64)>;

const SECOND: Duration = Duration::from_secs(1);
/// Where one has come, more may follow: Polyseat makes another one of it for Steam, and Steam one for the game. Whoever has
/// just switched a controller on waits for the last of them.
const SOON: Duration = Duration::from_millis(100);
const MORE: Duration = Duration::from_secs(10);
/// Polyseat says of those that it has given to a seat when they can be opened. That takes it a tenth of this. Of others
/// nobody says it.
const LATE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Known {
    /// The desktop the seat's programs belong to. They begin and end with it.
    run: i32,
    /// None: it was there before the board looked for the first time. Programs have found by themselves what there was, and
    /// some would let go of a controller for a moment if they heard of it again.
    had: Option<Devices>,
    /// Those that the seat's programs have not been told of yet, and since when they are there.
    fresh: BTreeMap<String, Instant>,
    trouble: String,
}

pub fn watch(app: &Arc<App>) {
    let mut all: BTreeMap<String, Known> = BTreeMap::new();
    let mut strays = Strays::default();
    let mut begun = false;
    let mut last: Option<Instant> = None;
    loop {
        let views = app.seats.views();
        let mut seats = Vec::new();
        for v in views.iter().filter(|v| v.state == "running") {
            // Why a seat cannot be looked into is told by whoever keeps the list.
            let Ok(seat) = app.seats.open(&v.n) else {
                continue;
            };
            let known = all.entry(v.n.clone()).or_default();
            if known.run != seat.pid {
                *known = Known {
                    run: seat.pid,
                    had: begun.then(Devices::new),
                    ..Known::default()
                };
            }
            match known.look(&app.paths, &seat) {
                Ok(new) => {
                    known.trouble.clear();
                    if new {
                        last = Some(Instant::now());
                    }
                }
                // It has just ended.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    let text = format!("its programs may miss a new controller: {e}");
                    say(&mut known.trouble, &v.n, &text);
                }
            }
            seats.push(seat);
        }
        begun |= !views.is_empty();
        let has = |s: &Arc<seatio::Seat>| all.get(&s.name)?.had.as_ref();
        let full = seats.iter().filter_map(|s| Some((&**s, has(s)?)));
        if strays.look(&app.paths, &full.collect::<Vec<_>>()) {
            last = Some(Instant::now());
        }
        let long = match last {
            _ if seats.is_empty() => Duration::from_secs(10),
            Some(t) if t.elapsed() < MORE => SOON,
            _ => SECOND,
        };
        if !app.hub.rest(long.min(SECOND), long) {
            return;
        }
    }
}

impl Known {
    /// True: there is something new.
    fn look(&mut self, paths: &Paths, seat: &seatio::Seat) -> io::Result<bool> {
        let nodes = seat.nodes()?;
        let place = |n: &seatio::Node| {
            let link = paths.at(&format!("/sys/dev/char/{}:{}", n.major, n.minor));
            // Without one the device is gone, and its file soon will be.
            Some((n.path.clone(), (fs::read_link(link).ok()?, n.file)))
        };
        let now: Devices = nodes.iter().filter_map(place).collect();
        let new = self.had.as_ref().map(|had| news(had, &now));
        let new = new.into_iter().flatten().map(|path| (path, Instant::now()));
        self.fresh.extend(new);
        self.fresh.retain(|path, _| now.contains_key(path));
        self.had = Some(now);
        let (mut told, mut done) = (Vec::new(), Ok(()));
        for node in &nodes {
            let ready = |t: &Instant| t.elapsed() >= LATE || seat.handed_over(node);
            if !self.fresh.get(&node.path).is_some_and(ready) {
                continue;
            }
            match seat.announce(&node.path) {
                Ok(()) => {
                    self.fresh.remove(&node.path);
                    told.push(called(paths, &node.path));
                }
                // Only this one is tried again.
                Err(e) => done = Err(e),
            }
        }
        if !told.is_empty() {
            crate::log!("{}: new for its programs: {}", seat.name, told.join(", "));
        }
        done.map(|()| !told.is_empty() || !self.fresh.is_empty())
    }
}

/// Another device under the same name is a new one, and so is one that was away.
fn news(had: &Devices, now: &Devices) -> Vec<String> {
    now.iter()
        .filter(|(path, it)| had.get(*path) != Some(it))
        .map(|(path, _)| path.clone())
        .collect()
}

/// A device for the log: `event257 (Microsoft X-Box 360 pad 0)`.
pub fn called(paths: &Paths, path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    match read(
        &paths.at(&format!("/sys/class/input/{file}/device/name")),
        256,
    ) {
        Some(name) => format!("{file} ({})", cut(name.trim())),
        None => file.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_new_to_a_game() {
        let of = |all: &[(&str, &str, u64)]| -> Devices {
            let one = |(path, place, file): &(&str, &str, u64)| {
                ((*path).into(), (PathBuf::from(place), *file))
            };
            all.iter().map(one).collect()
        };
        let none = of(&[]);
        let first = of(&[("event7", "input31", 41), ("hidraw3", "0012", 42)]);
        assert_eq!(news(&none, &first), ["event7", "hidraw3"]);
        assert_eq!(news(&first, &first), [""; 0]);
        assert_eq!(news(&first, &none), [""; 0]);
        // It went and another one came, which got the same numbers.
        let next = of(&[
            ("event7", "input32", 43),
            ("event8", "input33", 44),
            ("hidraw3", "0012", 42),
        ]);
        assert_eq!(news(&first, &next), ["event7", "event8"]);
        // The seat got the same one once more. Whoever had it has let go of it.
        let again = of(&[("event7", "input31", 45), ("hidraw3", "0012", 42)]);
        assert_eq!(news(&first, &again), ["event7"]);
    }
}
