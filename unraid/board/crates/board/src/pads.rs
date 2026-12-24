//! Controllers that come while a game runs, or come back.
//!
//! Steam and its games are in a sandbox. They hear of a device only by what happens to its file, and in a seat that is a
//! moment too early for most games, see [`seatio::Seat::announce`]. So the board looks once a second which devices a seat
//! has, and has its programs look again at those that are new.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io};

use crate::app::App;
use crate::host::Paths;
use crate::seats::say;
use crate::util::{cut, read};

/// The files of a seat's devices, and the place the kernel has for each. The numbers of a controller that went are given to
/// the next one, a place never is.
type Devices = BTreeMap<String, PathBuf>;

#[derive(Default)]
struct Known {
    /// The desktop the seat's programs belong to. They begin and end with it.
    run: i32,
    /// None: it was there before the board looked for the first time. Programs have found by themselves what there was, and
    /// some would let go of a controller for a moment if they heard of it again.
    had: Option<Devices>,
    trouble: String,
}

pub fn watch(app: &Arc<App>) {
    let mut all: BTreeMap<String, Known> = BTreeMap::new();
    let mut begun = false;
    loop {
        let views = app.seats.views();
        let mut long = Duration::from_secs(10);
        for v in views.iter().filter(|v| v.state == "running") {
            long = Duration::from_secs(1);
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
                Ok(()) => known.trouble.clear(),
                // It has just ended.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    let text = format!("its programs may miss a new controller: {e}");
                    say(&mut known.trouble, &v.n, &text);
                }
            }
        }
        begun |= !views.is_empty();
        if !app.hub.rest(Duration::from_secs(1), long) {
            return;
        }
    }
}

impl Known {
    fn look(&mut self, paths: &Paths, seat: &seatio::Seat) -> io::Result<()> {
        let place = |n: seatio::Node| {
            let link = paths.at(&format!("/sys/dev/char/{}:{}", n.major, n.minor));
            // Without one the device is gone, and its file soon will be.
            Some((n.path, fs::read_link(link).ok()?))
        };
        let mut now: Devices = seat.nodes()?.into_iter().filter_map(place).collect();
        let new = self.had.as_ref().map(|had| news(had, &now));
        let (mut told, mut done) = (Vec::new(), Ok(()));
        for path in new.unwrap_or_default() {
            match seat.announce(&path) {
                Ok(()) => told.push(called(paths, &path)),
                // It stays new, and only this one is tried again.
                Err(e) => {
                    now.remove(&path);
                    done = Err(e);
                }
            }
        }
        if !told.is_empty() {
            crate::log!("{}: new for its programs: {}", seat.name, told.join(", "));
        }
        self.had = Some(now);
        done
    }
}

/// Another device behind the same file is a new one.
fn news(had: &Devices, now: &Devices) -> Vec<String> {
    now.iter()
        .filter(|(path, place)| had.get(*path) != Some(place))
        .map(|(path, _)| path.clone())
        .collect()
}

/// A device for the log: `event257 (Microsoft X-Box 360 pad 0)`.
fn called(paths: &Paths, path: &str) -> String {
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
        let of = |all: &[(&str, &str)]| -> Devices {
            let one = |(path, place): &(&str, &str)| ((*path).into(), PathBuf::from(place));
            all.iter().map(one).collect()
        };
        let (none, first) = (of(&[]), of(&[("event7", "input31"), ("hidraw3", "0012")]));
        assert_eq!(news(&none, &first), ["event7", "hidraw3"]);
        assert_eq!(news(&first, &first), [""; 0]);
        assert_eq!(news(&first, &none), [""; 0]);
        // It went and another one came, which got the same numbers.
        let next = of(&[
            ("event7", "input32"),
            ("event8", "input33"),
            ("hidraw3", "0012"),
        ]);
        assert_eq!(news(&first, &next), ["event7", "event8"]);
    }
}
