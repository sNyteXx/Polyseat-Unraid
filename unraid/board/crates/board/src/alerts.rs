//! What the owner should know before it happens: memory running out, a session about to end.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::app::{App, Note};
use crate::host::Paths;
use crate::play::{PlayView, State};
use crate::seats::SeatView;
use crate::util;

/// Below this many gigabytes the controller ends a session: gently at first, at once below the second.
pub const FLOOR: (f64, f64) = (4.0, 2.0);
/// Close enough to the floor to interrupt somebody.
const URGENT: f64 = 5.0;
/// Memory has to come back this far over the limit before the next warning.
const AGAIN: f64 = 1.5;
/// With less than this many gigabytes on the seats' storage the controller starts nothing, and it ends a session at once.
pub const ROOM: f64 = 8.0;
const ROOM_SOON: f64 = 12.0;
const END_SOON: i64 = 15 * 60;
const SLEEP_SOON: i64 = 5 * 60;
const OFF_SOON: i64 = 5 * 60;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Alert {
    pub k: &'static str,
    /// 1 to know, 2 to act on, 3 now
    pub lv: u8,
    pub t: String,
    pub b: String,
}

pub struct Alerts {
    file: PathBuf,
    mind: Mutex<Mind>,
}

#[derive(Default)]
struct Mind {
    /// When the sleep timer ends the session.
    sleep: Option<i64>,
    /// 0 fine, 1 warned, 2 warned urgently
    ram: u8,
    ram_alert: Option<Alert>,
    room: Option<Alert>,
    room_said: bool,
    /// The end that was announced, so that a later one is announced again.
    end_said: i64,
    sleep_said: i64,
    off_said: i64,
    was: State,
    ending: bool,
}

impl Alerts {
    pub fn load(paths: &Paths) -> Alerts {
        let file = paths.run.join("board-sleep");
        // Kept in memory-backed storage: it survives an update of the board and ends with the machine.
        let sleep = util::read(&file, 32).and_then(|t| t.trim().parse().ok());
        Alerts {
            file,
            mind: Mutex::new(Mind {
                sleep,
                ..Mind::default()
            }),
        }
    }

    pub fn sleep(&self) -> Option<i64> {
        util::lock(&self.mind).sleep
    }

    pub fn set_sleep(&self, at: Option<i64>) {
        util::lock(&self.mind).sleep = at;
        let done = match at {
            Some(t) => util::write_atomic(&self.file, t.to_string().as_bytes(), 0o600),
            None => fs::remove_file(&self.file).or_else(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(e)
                }
            }),
        };
        if let Err(e) = done {
            crate::log!("the sleep timer will not survive a restart of the board: {e}");
        }
    }

    /// Called with every look at the memory. `who` names the biggest users and is asked only when it is needed.
    pub fn memory(&self, app: &Arc<App>, playing: bool, free: f64, who: impl Fn() -> String) {
        let (on, limit) = app
            .store
            .get(|c| (c.notify.ram, c.notify.ram_gb.clamp(FLOOR.0 + 0.5, 40.0)));
        let mut m = util::lock(&self.mind);
        let level = level(m.ram, playing, free, limit);
        if level == 0 {
            (m.ram, m.ram_alert) = (0, None);
            return;
        }
        let said = m.ram;
        m.ram = level;
        if level > said {
            drop(m);
            let who = who();
            m = util::lock(&self.mind);
            let b = format!("Unter {} GB beendet Polyseat die Session. {who}", FLOOR.0);
            m.ram_alert = Some(Alert {
                k: "ram",
                lv: level + 1,
                t: String::new(),
                b,
            });
        }
        let title = format!("Nur noch {} GB RAM frei", german(free));
        if let Some(a) = &mut m.ram_alert {
            a.t.clone_from(&title);
            if level > said && on {
                let note = Note {
                    k: "ram",
                    t: title,
                    b: a.b.clone(),
                    u: "system",
                    a: vec![],
                    ttl: 600,
                    urgent: true,
                };
                drop(m);
                app.page(note);
            }
        }
    }

    /// The same for the seats' storage. The page says it while nobody plays, too: the next start would fail. A phone rings
    /// only when somebody could lose something.
    pub fn room(&self, app: &Arc<App>, playing: bool, free: Option<f64>) {
        let on = app.store.get(|c| c.notify.ram);
        let mut m = util::lock(&self.mind);
        let limit = ROOM_SOON + if m.room.is_some() { AGAIN } else { 0.0 };
        let Some(free) = free.filter(|f| *f < limit) else {
            (m.room, m.room_said) = (None, false);
            return;
        };
        let t = format!("Nur noch {} GB Platz", german(free));
        let b = if free < ROOM {
            format!("Erst ab {ROOM} GB startet Polyseat wieder.")
        } else {
            format!("Unter {ROOM} GB gehen die Seats sofort aus.")
        };
        m.room = Some(Alert {
            k: "disk",
            lv: if free < ROOM + 1.0 { 3 } else { 2 },
            t: t.clone(),
            b: b.clone(),
        });
        if playing && on && !m.room_said {
            m.room_said = true;
            drop(m);
            app.page(Note {
                k: "disk",
                t,
                b,
                u: "system",
                a: vec![],
                ttl: 600,
                urgent: true,
            });
        }
    }

    /// Called with every look at the session. Ends it when the sleep timer says so.
    pub fn session(&self, app: &Arc<App>, v: &PlayView) {
        let now = util::now();
        let notify = app.store.get(|c| c.notify.clone());
        let mut notes = Vec::new();
        let mut end = false;
        let mut list: Vec<Alert> = Vec::new();
        let left = left(&app.seats.views(), now);
        {
            let mut m = util::lock(&self.mind);
            let up = matches!(v.state, State::Running | State::Starting);
            if let Some(at) = m.sleep {
                if !up && !matches!(v.state, State::Stopping | State::Busy) {
                    // The session is over without it.
                    drop(m);
                    self.set_sleep(None);
                    m = util::lock(&self.mind);
                } else if v.state == State::Running && now >= at && !m.ending {
                    (m.ending, end) = (true, true);
                } else if v.state == State::Running && at - now <= SLEEP_SOON {
                    list.push(Alert {
                        k: "sleep",
                        lv: 2,
                        t: format!("Polyseat geht {} schlafen", minutes(at - now)),
                        b: String::new(),
                    });
                    if m.sleep_said != at {
                        m.sleep_said = at;
                        notes.push(Note {
                            k: "sleep",
                            t: format!("Polyseat geht {} schlafen", minutes(at - now)),
                            b: "Noch wach?".into(),
                            u: "start",
                            a: vec![("sleep30", "+30 min"), ("sleepoff", "Anlassen")],
                            ttl: 280,
                            urgent: true,
                        });
                    }
                }
            }
            if v.state != State::Running {
                m.ending = false;
            }
            if let (State::Running, Some(until)) = (v.state, v.until)
                && until - now <= END_SOON
                // The sleep timer is sooner and says so itself.
                && m.sleep.is_none_or(|s| s >= until)
            {
                let t = format!("Die Session endet {}", minutes(until - now));
                list.push(Alert {
                    k: "end",
                    lv: 2,
                    t: t.clone(),
                    b: String::new(),
                });
                if m.end_said != until {
                    m.end_said = until;
                    if notify.end {
                        let (a, b) = if v.extend {
                            (
                                vec![("extend60", "+1 h")],
                                "Verlängern geht mit einem Tipp.",
                            )
                        } else {
                            (vec![], "Speichere rechtzeitig.")
                        };
                        notes.push(Note {
                            k: "end",
                            t,
                            b: b.into(),
                            u: "start",
                            a,
                            ttl: 800,
                            urgent: true,
                        });
                    }
                }
            }
            if let Some((off, t, b)) = left {
                if m.off_said != off {
                    m.off_said = off;
                    if notify.end {
                        notes.push(Note {
                            k: "off",
                            t: t.clone(),
                            b: format!(
                                "{b} Hol es auf einen Bildschirm, wenn es weitergehen soll."
                            ),
                            u: "start",
                            a: vec![],
                            ttl: 280,
                            urgent: true,
                        });
                    }
                }
                list.push(Alert {
                    k: "off",
                    lv: 2,
                    t,
                    b,
                });
            }
            if v.state == State::Recover {
                let b = if v.reason.is_empty() {
                    "Einmal aufräumen, dann geht es wieder.".into()
                } else {
                    v.reason.clone()
                };
                list.push(Alert {
                    k: "recover",
                    lv: 3,
                    t: "Die letzte Session endete unsauber".into(),
                    b: b.clone(),
                });
                if matches!(
                    m.was,
                    State::Running | State::Stopping | State::Starting | State::Busy
                ) && notify.broken
                {
                    notes.push(Note {
                        k: "broken",
                        t: "Polyseat ist unsauber beendet worden".into(),
                        b,
                        u: "start",
                        a: vec![],
                        ttl: 3600,
                        urgent: false,
                    });
                }
            }
            // Ended well, but nobody asked for it: whoever was playing wonders why the picture is gone.
            if let (State::Idle, true, true, Some(last)) = (
                v.state,
                matches!(m.was, State::Running | State::Stopping),
                notify.broken,
                &v.last,
            ) && last.reason.starts_with("memory-floor")
            {
                notes.push(Note {
                    k: "broken",
                    t: "Polyseat hat sich beendet".into(),
                    b: last.t.clone(),
                    u: "start",
                    a: vec![],
                    ttl: 3600,
                    urgent: false,
                });
            }
            list.extend(m.ram_alert.clone());
            list.extend(m.room.clone());
            m.was = v.state;
        }
        app.hub.put("alerts", &list);
        for n in notes {
            app.page(n);
        }
        if end {
            crate::log!("the sleep timer ends the session");
            if let Err(e) = crate::jobs::stop(app) {
                crate::log!("the sleep timer could not end the session: {e}");
                util::lock(&self.mind).ending = false;
            }
        }
    }
}

/// A game somebody left without quitting ends with its seat: when that is, if it is soon, and in words.
fn left(seats: &[SeatView], now: i64) -> Option<(i64, String, String)> {
    let soon = |s: &&SeatView| s.game.is_some() && s.off.is_some_and(|t| t - now <= OFF_SOON);
    let s = seats.iter().filter(soon).min_by_key(|s| s.off)?;
    let (off, game) = (s.off?, s.game.as_ref()?);
    Some((
        off,
        format!("{} geht {} aus", s.label, minutes(off - now)),
        format!("{} läuft dort noch ohne Bild.", game.n),
    ))
}

/// How bad it is, given how bad it was: a value that wavers around a limit must not ring twice.
fn level(was: u8, playing: bool, free: f64, limit: f64) -> u8 {
    if !playing {
        return 0;
    }
    let now = if free < URGENT.min(limit) {
        2
    } else {
        u8::from(free < limit)
    };
    match was {
        2 if free < URGENT + AGAIN => 2,
        1 | 2 if free < limit + AGAIN => now.max(1),
        _ => now,
    }
}

fn minutes(s: i64) -> String {
    match (s + 30) / 60 {
        ..=0 => "gleich".into(),
        1 => "in einer Minute".into(),
        n => format!("in {n} Minuten"),
    }
}

pub fn german(x: f64) -> String {
    format!("{x:.1}").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seats::GameView;

    #[test]
    fn memory_levels() {
        // The path a session takes: fine, low, wavering, urgent, wavering, back.
        let mut was = 0;
        let mut seen = Vec::new();
        for free in [12.0, 6.9, 7.1, 6.8, 4.9, 5.1, 6.4, 6.6, 8.4, 8.6, 6.9] {
            was = level(was, true, free, 7.0);
            seen.push(was);
        }
        assert_eq!(seen, [0, 1, 1, 1, 2, 2, 2, 1, 1, 0, 1]);
        assert_eq!(level(2, false, 1.0, 7.0), 0);
        // A limit below the urgent one: the first warning is the urgent one.
        assert_eq!((level(0, true, 4.8, 4.5), level(0, true, 4.4, 4.5)), (0, 2));
    }

    #[test]
    fn a_game_without_a_picture() {
        let seat = |n: &str, off, game: Option<&str>| SeatView {
            label: n.into(),
            off,
            game: game.map(|g| GameView {
                n: g.into(),
                ..GameView::default()
            }),
            ..SeatView::default()
        };
        let all = [
            seat("Seat 1", Some(1000), Some("GTA VI")),
            seat("Seat 2", Some(900), None),
            seat("Seat 3", None, Some("Lutris")),
        ];
        assert_eq!(left(&all, 699), None);
        let said = (1000, "GTA VI läuft dort noch ohne Bild.".to_owned());
        for (now, t) in [
            (700, "Seat 1 geht in 5 Minuten aus"),
            (1010, "Seat 1 geht gleich aus"),
        ] {
            assert_eq!(
                left(&all, now),
                Some((said.0, t.to_owned(), said.1.clone()))
            );
        }
        // Two of them: the one that goes first.
        let two = [
            seat("Seat 1", Some(1000), Some("a")),
            seat("Seat 2", Some(950), Some("b")),
        ];
        assert_eq!(left(&two, 800).map(|x| x.0), Some(950));
    }

    #[test]
    fn words() {
        assert_eq!(
            (
                minutes(20).as_str(),
                minutes(61).as_str(),
                minutes(300).as_str()
            ),
            ("gleich", "in einer Minute", "in 5 Minuten")
        );
        assert_eq!(german(6.84), "6,8");
    }
}
