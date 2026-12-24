//! What the board shows, in named sections. A phone gets everything once and then only the sections that changed.
//! Anybody may come here with whatever locks they hold: with its own one held, the hub calls nobody.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::util;

pub struct Hub {
    inner: Mutex<Inner>,
    changed: Condvar,
    /// Wakes the samplers when somebody starts looking or an action wants fresh values.
    looked: Condvar,
}

struct Inner {
    version: u64,
    sections: Vec<Section>,
    viewers: u32,
    last_view: Option<Instant>,
    nudges: u64,
    stop: bool,
}

struct Section {
    name: &'static str,
    version: u64,
    json: String,
}

pub enum Wake {
    Changed,
    Idle,
    Stop,
}

/// Somebody looks for as long as this lives.
pub struct Viewer<'a>(&'a Hub);

impl Drop for Viewer<'_> {
    fn drop(&mut self) {
        let mut i = util::lock(&self.0.inner);
        i.viewers -= 1;
        i.last_view = Some(Instant::now());
    }
}

/// A page that reloads or a request without a stream counts as looking for this long.
const LINGER: Duration = Duration::from_secs(12);

impl Hub {
    pub fn new() -> Hub {
        let inner = Inner {
            version: 1,
            sections: Vec::new(),
            viewers: 0,
            last_view: None,
            nudges: 0,
            stop: false,
        };
        Hub {
            inner: Mutex::new(inner),
            changed: Condvar::new(),
            looked: Condvar::new(),
        }
    }

    /// Publishes a section if it differs from what is there.
    pub fn put(&self, name: &'static str, value: &impl Serialize) {
        let Ok(json) = serde_json::to_string(value) else {
            return;
        };
        let mut i = util::lock(&self.inner);
        let version = i.version + 1;
        match i.sections.iter_mut().find(|s| s.name == name) {
            Some(s) if s.json == json => return,
            Some(s) => {
                s.json = json;
                s.version = version;
            }
            None => i.sections.push(Section {
                name,
                version,
                json,
            }),
        }
        i.version = version;
        drop(i);
        self.changed.notify_all();
    }

    /// The sections newer than `seen` as one JSON object, and the version they bring the reader to.
    pub fn since(&self, seen: u64) -> (u64, String) {
        let i = util::lock(&self.inner);
        let mut out = String::from("{");
        for s in i.sections.iter().filter(|s| s.version > seen) {
            if out.len() > 1 {
                out.push(',');
            }
            out.push('"');
            out.push_str(s.name);
            out.push_str("\":");
            out.push_str(&s.json);
        }
        out.push('}');
        (i.version, out)
    }

    pub fn wait(&self, seen: u64, limit: Duration) -> Wake {
        let end = Instant::now() + limit;
        let mut i = util::lock(&self.inner);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match (i.stop, i.version > seen) {
                (true, _) => return Wake::Stop,
                (_, true) => return Wake::Changed,
                _ if left.is_zero() => return Wake::Idle,
                _ => i = util::doze(&self.changed, i, left),
            }
        }
    }

    pub fn view(&self) -> Viewer<'_> {
        let mut i = util::lock(&self.inner);
        i.viewers += 1;
        drop(i);
        self.looked.notify_all();
        Viewer(self)
    }

    /// One look without staying: a plain request for the state.
    pub fn glance(&self) {
        util::lock(&self.inner).last_view = Some(Instant::now());
        self.looked.notify_all();
    }

    pub fn watched(&self) -> bool {
        let i = util::lock(&self.inner);
        i.viewers > 0 || i.last_view.is_some_and(|t| t.elapsed() < LINGER)
    }

    /// Something was done: the samplers look now and not at their next turn.
    pub fn nudge(&self) {
        util::lock(&self.inner).nudges += 1;
        self.looked.notify_all();
    }

    /// Sleeps for `short` while somebody looks and for `long` while nobody does. Returns early when somebody starts to
    /// look or an action nudges. False: the service ends.
    pub fn rest(&self, short: Duration, long: Duration) -> bool {
        let start = Instant::now();
        let mut i = util::lock(&self.inner);
        let nudges = i.nudges;
        loop {
            if i.stop {
                return false;
            }
            let looking = i.viewers > 0 || i.last_view.is_some_and(|t| t.elapsed() < LINGER);
            let goal = if looking { short } else { long };
            let gone = start.elapsed();
            // A nudge shortens the wait but does not turn a burst of actions into a busy loop.
            if gone >= goal || (i.nudges != nudges && gone >= Duration::from_millis(150)) {
                return true;
            }
            let left = if i.nudges != nudges {
                Duration::from_millis(150).saturating_sub(gone)
            } else {
                goal - gone
            };
            i = util::doze(&self.looked, i, left);
        }
    }

    /// Sleeps, but not past the end of the service. False: it ends.
    pub fn pause(&self, time: Duration) -> bool {
        let end = Instant::now() + time;
        let mut i = util::lock(&self.inner);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if i.stop || left.is_zero() {
                return !i.stop;
            }
            i = util::doze(&self.changed, i, left);
        }
    }

    pub fn free(&self) -> bool {
        util::free(&self.inner)
    }

    pub fn stop(&self) {
        util::lock(&self.inner).stop = true;
        self.changed.notify_all();
        self.looked.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn only_changes_travel() {
        let h = Hub::new();
        h.put("a", &1);
        h.put("b", &"x");
        let (v, all) = h.since(0);
        assert_eq!(all, r#"{"a":1,"b":"x"}"#);
        h.put("a", &1);
        assert_eq!(h.since(v), (v, "{}".into()));
        assert!(matches!(h.wait(v, Duration::from_millis(5)), Wake::Idle));
        h.put("a", &2);
        assert_eq!(h.since(v).1, r#"{"a":2}"#);
        assert!(matches!(h.wait(v, Duration::from_secs(5)), Wake::Changed));
    }

    #[test]
    fn rest_follows_the_viewer() {
        let h = Arc::new(Hub::new());
        let (short, long) = (Duration::from_millis(30), Duration::from_secs(30));
        let t = Instant::now();
        let other = h.clone();
        let j = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let v = other.view();
            std::thread::sleep(Duration::from_millis(100));
            drop(v);
        });
        assert!(h.rest(short, long));
        assert!(t.elapsed() < Duration::from_secs(5));
        j.join().unwrap();
        assert!(h.watched());
        h.stop();
        assert!(!h.rest(short, long));
        assert!(matches!(h.wait(0, long), Wake::Stop));
    }
}
