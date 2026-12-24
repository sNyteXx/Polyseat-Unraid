//! The eyes: a small thread for each thing worth looking at, quick while somebody watches the board and rare otherwise.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::alerts::{self, FLOOR, german};
use crate::app::{App, Note, Pairing};
use crate::host::{self, Cpu, CpuView, GB, History, MINUTE, MemView};
use crate::play::{State, flocked};
use crate::seats::SeatView;
use crate::util::{self, lock, tenth};
use crate::{games, jobs, last, pads, plays, screens};

const fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// What one thread found and another one needs.
#[derive(Default)]
pub struct Shared {
    cpu: Mutex<Option<CpuView>>,
    free: Mutex<Option<f64>>,
    /// Containers that share the card and run.
    sharing: Mutex<Vec<String>>,
}

pub fn start(app: &Arc<App>) {
    let shared = Arc::new(Shared::default());
    let go = |name: &str, f: fn(&Arc<App>, &Shared)| {
        let (app, shared) = (app.clone(), shared.clone());
        util::spawn(name, move || f(&app, &shared));
    };
    go("cpu", cpu);
    go("card", card);
    go("play", play);
    go("seats", |app, _| {
        while {
            seats(app);
            app.hub.rest(s(2), s(10))
        } {}
    });
    go("pairs", |app, _| pairs(app));
    go("frames", |app, _| plays::watch(app));
    go("pads", |app, _| pads::watch(app));
    go("slow", slow);
}

#[derive(Serialize)]
struct Mem<'a> {
    #[serde(flatten)]
    view: &'a MemView,
    /// Where the controller ends a session, and where this board warns.
    floor: (f64, f64),
    warn: f64,
}

fn cpu(app: &Arc<App>, shared: &Shared) {
    let mut cpu = Cpu::new(&app.paths);
    let mut parts: Option<Instant> = None;
    loop {
        if let Some(v) = cpu.sample() {
            app.hub.put("cpu", &v);
            *lock(&shared.cpu) = Some(v);
        }
        if let Some((_, free)) = host::memory(&app.paths) {
            let free = tenth(free as f64 / GB);
            *lock(&shared.free) = Some(free);
            let playing = matches!(app.play.look().state, State::Running | State::Starting);
            app.alerts.memory(app, playing, free, || biggest(app));
            app.alerts
                .room(app, playing, host::room(&app.paths).map(|r| r.1));
        }
        if app.hub.watched() && parts.is_none_or(|t| t.elapsed() >= s(3)) {
            parts = Some(Instant::now());
            memory(app);
        }
        if !app.hub.rest(s(1), s(10)) {
            return;
        }
    }
}

fn memory(app: &App) {
    if let Some(view) = host::memory_view(&app.paths, &app.seats.names()) {
        app.hub.put(
            "mem",
            &Mem {
                view: &view,
                floor: FLOOR,
                warn: app.store.get(|c| c.notify.ram_gb),
            },
        );
    }
}

/// Everything that holds memory by itself, the biggest first.
fn top(app: &App) -> Vec<(String, f64)> {
    let gb = |b: u64| tenth(b as f64 / GB);
    let mut all: Vec<(String, f64)> = app
        .docker
        .memory(&app.paths)
        .into_iter()
        .map(|(n, b)| (n, gb(b)))
        .collect();
    let view = host::memory_view(&app.paths, &app.seats.names()).unwrap_or_default();
    // Docker as a whole is already in the list, piece by piece.
    all.extend(
        view.parts
            .into_iter()
            .filter(|p| p.k != "docker" && p.k != "rest")
            .map(|p| (p.n, p.v)),
    );
    all.retain(|(_, v)| *v >= 0.1);
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    all.truncate(8);
    all
}

fn biggest(app: &App) -> String {
    let top: Vec<String> = top(app)
        .into_iter()
        .take(3)
        .map(|(n, v)| format!("{n} {} GB", german(v)))
        .collect();
    if top.is_empty() {
        String::new()
    } else {
        format!("Am meisten belegen: {}.", top.join(", "))
    }
}

/// Whether the card is about to change hands, by this board or by somebody else. The order matters: when a call of the
/// board's own is over, the session it launched can be seen.
fn quiet(app: &App) -> bool {
    app.moving()
        || matches!(app.play.look().state, State::Starting | State::Stopping)
        || flocked(
            &app.paths,
            &app.paths.at("/var/run/gamingvm-transition.lock"),
        )
}

pub fn look_at_card(app: &App, sharing: &[String]) -> crate::gpu::GpuView {
    let play = app.play.look();
    let v = app.gpu.look(play.state, &play.gpu, || quiet(app), sharing);
    app.card_seen(&v);
    v
}

fn card(app: &Arc<App>, shared: &Shared) {
    let mut history = History::default();
    let mut last: Option<Instant> = None;
    loop {
        let sharing = lock(&shared.sharing).clone();
        let v = look_at_card(app, &sharing);
        if last.is_none_or(|t| t.elapsed() >= MINUTE - s(1)) {
            last = Some(Instant::now());
            history.push(
                v.ok.then_some((v.temp, v.load)),
                lock(&shared.cpu).as_ref(),
                *lock(&shared.free),
            );
            app.hub.put("hist", &history);
        }
        if !app.hub.rest(s(2), MINUTE) {
            return;
        }
    }
}

fn play(app: &Arc<App>, _: &Shared) {
    let mut was = State::Idle;
    loop {
        let mut v = app.play.look();
        v.sleep = app.alerts.sleep();
        app.hub.put("play", &v);
        app.alerts.session(app, &v);
        if v.state != was {
            crate::log!("play: {:?} -> {:?}", was, v.state);
            was = v.state;
            app.hub.nudge();
        }
        if !app.hub.rest(s(1), s(5)) {
            return;
        }
    }
}

/// One look at every seat. Jobs call this too when they wait for something.
pub fn seats(app: &App) {
    let api = if matches!(app.play.look().state, State::Running | State::Stopping) {
        match app.daemon.get("/api/state") {
            Ok(v) if v["seats"].is_array() => Some(v),
            // Not there for a moment: what was seen last is closer to the truth than an empty list.
            _ if !app.seats.names().is_empty() => return,
            _ => None,
        }
    } else {
        None
    };
    let devices = app.store.get(|c| c.devices.clone());
    let before = playing(app);
    let wishes = app.seats.refresh(&app.daemon, api.as_ref(), &devices);
    app.seats.tend();
    screens::tend(app);
    for w in wishes {
        if devices.iter().any(|d| d.id == w.device && d.mode != w.mode) {
            let saved = app.store.edit(|c| {
                c.devices
                    .iter_mut()
                    .filter(|d| d.id == w.device)
                    .for_each(|d| d.mode.clone_from(&w.mode));
                Ok(())
            });
            if let Err(e) = saved {
                crate::log!("{e}");
            }
        }
    }
    app.adopt_devices();
    app.hub.put("seats", &app.seats.views());
    app.hub.put("games", &app.seats.offers());
    last::tend(app);
    app.show_devices();
    if playing(app) != before {
        // Some things are only done while somebody plays, and those begin and end with it.
        app.hub.nudge();
    }
}

/// Of each seat whether somebody watches, and since when its game runs.
fn playing(app: &App) -> Vec<(bool, i64)> {
    let views = app.seats.views();
    let one = |v: &SeatView| {
        let since = v.game.as_ref().map_or(0, |g| g.since);
        (!v.streams.is_empty(), since)
    };
    views.iter().map(one).collect()
}

fn pairs(app: &Arc<App>) {
    loop {
        let mut now = Vec::new();
        for v in app.seats.views().into_iter().filter(|v| v.ready) {
            // A Sunshine that does not answer is no news here; its seat says so itself.
            let Ok(j) = app.daemon.get(&format!("/api/seats/{}/pending", v.n)) else {
                continue;
            };
            now.extend(pending(&v.n, &j));
        }
        let new: Vec<Pairing> = {
            let mut old = lock(&app.pairs);
            for p in &mut now {
                if let Some(o) = old.iter().find(|o| o.seat == p.seat && o.id == p.id) {
                    p.since = o.since;
                }
            }
            let new = now
                .iter()
                .filter(|p| !old.iter().any(|o| o.seat == p.seat && o.id == p.id))
                .cloned()
                .collect();
            old.clone_from(&now);
            new
        };
        app.hub.put("pair", &now);
        if app.store.get(|c| c.notify.pair) {
            for p in new {
                let label = app
                    .seats
                    .view(&p.seat)
                    .map_or_else(|| p.seat.clone(), |v| v.label);
                app.page(Note {
                    k: "pair",
                    t: format!("{} möchte zu {label}", p.name),
                    b: "Tippe hier und gib die PIN ein, die es zeigt.".into(),
                    u: "pair",
                    a: vec![],
                    // Sunshine forgets the request after five minutes.
                    ttl: 280,
                    urgent: true,
                });
            }
        }
        if !app.hub.rest(s(4), s(10)) {
            return;
        }
    }
}

fn pending(seat: &str, j: &Value) -> Vec<Pairing> {
    let text = |v: &Value| {
        v.as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect::<String>()
    };
    let all = j["pairings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    all.iter()
        .take(8)
        .map(|p| {
            // Moonlight calls itself "roth" on most devices, which tells nobody anything.
            let name = Some(text(&p["name"]))
                .filter(|n| !n.is_empty() && n != "roth")
                .unwrap_or_else(|| "Ein neues Gerät".into());
            Pairing {
                seat: seat.into(),
                id: text(&p["id"]),
                name,
                since: util::now(),
            }
        })
        .filter(|p| !p.id.is_empty())
        .collect()
}

fn slow(app: &Arc<App>, shared: &Shared) {
    let mut about = host::about(&app.paths);
    // Each with its own pace; all of them only while somebody looks, except who shares the card.
    let mut last: [Option<Instant>; 3] = [None; 3];
    loop {
        let watched = app.hub.watched();
        let mut due = |i: usize, time: Duration| {
            let yes = last[i].is_none_or(|t| t.elapsed() >= time);
            if yes {
                last[i] = Some(Instant::now());
            }
            yes
        };
        if due(0, s(6)) {
            *lock(&shared.sharing) = app.docker.yielding();
        }
        if watched && due(1, s(15)) {
            let list: Vec<Value> = top(app)
                .into_iter()
                .map(|(n, v)| json!({ "n": n, "v": v }))
                .collect();
            app.hub.put("top", &list);
        }
        if watched && due(2, MINUTE) {
            app.hub.put("pools", &host::pools(&app.paths));
        }
        about.gpu = app.gpu.name();
        let mut host = serde_json::to_value(&about).unwrap_or(Value::Null);
        host["vm"] = jobs::has_vm(app).into();
        app.hub.put("host", &host);
        app.cameras.rest();
        if !app.hub.rest(s(3), MINUTE) {
            return;
        }
    }
}

/// One look at everything, for a person at a terminal. Starts nothing, writes nothing.
pub fn probe(app: &App) -> Value {
    let mut cpu = Cpu::new(&app.paths);
    cpu.sample();
    std::thread::sleep(Duration::from_millis(700));
    let sharing = app.docker.yielding();
    let play = app.play.look();
    let api = (play.state == State::Running).then(|| app.daemon.get("/api/state"));
    let error = api.as_ref().and_then(|a| a.as_ref().err().cloned());
    app.seats.refresh(
        &app.daemon,
        api.and_then(Result::ok).as_ref(),
        &app.store.get(|c| c.devices.clone()),
    );
    let gpu = look_at_card(app, &sharing);
    let mut about = host::about(&app.paths);
    about.gpu = app.gpu.name();
    let shelves: Vec<Value> = app
        .seats
        .names()
        .iter()
        .filter_map(|(n, _)| {
            let s = app.seats.shelf(n)?;
            let drawn = s.games.iter().filter(|g| matches!(games::art(&app.paths, n, g), Ok(Some(_)))).count();
            Some(json!({ "seat": n, "games": s.games, "with_picture": drawn, "clients": s.clients.len(), "uuid": !s.uuid.is_empty() }))
        })
        .collect();
    json!({
        "host": about, "cpu": cpu.sample(), "gpu": gpu, "play": play, "polyseatd": error, "seats": app.seats.views(), "shelves": shelves,
        "mem": host::memory_view(&app.paths, &app.seats.names()), "top": top(app), "pools": host::pools(&app.paths), "alerts": alerts::FLOOR,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_that_wait() {
        let j = json!({"supported":true,"pairings":[{"id":"a1","name":"SHIELD","address":"192.168.1.9"},{"id":"","name":"x"},{"id":"b2"}]});
        let p = pending("seat1", &j);
        assert_eq!(
            p.iter()
                .map(|p| (p.id.as_str(), p.name.as_str()))
                .collect::<Vec<_>>(),
            [("a1", "SHIELD"), ("b2", "Ein neues Gerät")]
        );
        assert!(!serde_json::to_string(&p).unwrap().contains("192.168"));
        assert!(pending("seat1", &json!({"supported":false})).is_empty());
    }
}
