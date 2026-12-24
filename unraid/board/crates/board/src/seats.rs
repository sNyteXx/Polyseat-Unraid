//! The seats: what polyseatd says about them, what is on their screens, and what they offer to start.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::config::{Device, Open};
use crate::daemon::Daemon;
use crate::games::{self, Client, Game, Shelf};
use crate::host::{self, GB, Paths};
use crate::util::{self, cut, read, tenth};
use crate::words;

/// Where Moonlight asks a seat what it has.
pub const SUNSHINE: u16 = 47989;

/// What Polyseat's own hook in the seat wrote down when Sunshine started the entry that runs.
const SESSION: &str = "/home/player/.local/share/polyseat/session.json";

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct SeatView {
    pub n: String,
    pub label: String,
    /// absent, stopped, starting, running, stopping, building, error; off while Polyseat does not run.
    pub state: String,
    /// Moonlight can connect.
    pub ready: bool,
    /// What polyseatd is doing with it, and how far that is.
    pub busy: String,
    pub pct: Option<i64>,
    pub error: String,
    /// Starts with Polyseat.
    pub auto: bool,
    /// Software in it that has a newer version.
    pub updates: i64,
    /// The entry Sunshine has open, whether somebody watches or not.
    pub app: Option<AppView>,
    pub stream: Option<StreamView>,
    pub out: Option<OutView>,
    pub mem: Option<f64>,
    pub cores: Option<f64>,
    pub windows: Vec<WindowView>,
    pub game: Option<GameView>,
    /// When polyseatd switches it off because nobody watches.
    pub off: Option<i64>,
    pub pads: Vec<String>,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct AppView {
    pub n: String,
    pub id: Option<u32>,
    /// 0: opened before the board looked.
    pub since: i64,
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub hdr: bool,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct StreamView {
    /// The board's id of the device the picture goes to. Empty: one it does not know.
    pub dev: String,
    pub client: String,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct OutView {
    pub w: u32,
    pub h: u32,
    pub hz: f64,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct WindowView {
    pub id: i64,
    pub t: String,
    pub a: String,
    /// In front, or at least to be seen.
    pub f: bool,
    pub v: bool,
    /// The entry whose cover fits.
    pub g: Option<u32>,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct GameView {
    pub n: String,
    pub g: Option<u32>,
    pub since: i64,
    /// Out of Steam's library: polyseatd does not switch its seat off.
    #[serde(skip)]
    pub steam: bool,
}

/// What a seat offers, for the start page.
#[derive(Serialize, Clone, PartialEq)]
pub struct Offer {
    pub games: Vec<Game>,
    pub clients: Vec<Client>,
}

/// The size a device asks for, which Sunshine tells when it starts an entry.
#[derive(Clone, PartialEq, Debug)]
pub struct Wish {
    pub device: String,
    pub mode: String,
}

#[derive(Default, Clone)]
struct Slot {
    view: SeatView,
    stamp: games::Stamp,
    shelf: Arc<Shelf>,
    run: Option<Arc<seatio::Seat>>,
    used: Option<(Instant, u64)>,
    /// The way from this host, and the address the devices use.
    near: Option<IpAddr>,
    lan: Option<IpAddr>,
    /// Since when polyseatd counts towards switching it off. None: it does not, or the board did not see it begin.
    rests: Option<i64>,
    trouble: String,
}

pub struct Seats {
    paths: Paths,
    io: seatio::Paths,
    all: Mutex<BTreeMap<String, Slot>>,
    /// One look at a time; the list stays readable meanwhile.
    looking: Mutex<()>,
    /// Which device last streamed from an address. A picture that moved is told apart by this: Sunshine names the client
    /// only when it starts an entry, not when another one takes it over.
    from: Mutex<HashMap<IpAddr, String>>,
}

/// What is known without looking into the seat.
#[derive(Default)]
struct Known {
    view: SeatView,
    near: Option<IpAddr>,
    lan: Option<IpAddr>,
}

impl Seats {
    pub fn new(paths: &Paths) -> Seats {
        let io = seatio::Paths {
            root: paths.root.clone(),
            cgroup: paths.at("/sys/fs/cgroup/polyseat-unraid-canary"),
        };
        Seats {
            paths: paths.clone(),
            io,
            all: Mutex::default(),
            looking: Mutex::default(),
            from: Mutex::default(),
        }
    }

    /// (name, label), in order.
    pub fn names(&self) -> Vec<(String, String)> {
        util::lock(&self.all)
            .values()
            .map(|s| (s.view.n.clone(), s.view.label.clone()))
            .collect()
    }

    pub fn views(&self) -> Vec<SeatView> {
        util::lock(&self.all)
            .values()
            .map(|s| s.view.clone())
            .collect()
    }

    pub fn view(&self, name: &str) -> Option<SeatView> {
        util::lock(&self.all).get(name).map(|s| s.view.clone())
    }

    pub fn shelf(&self, name: &str) -> Option<Arc<Shelf>> {
        util::lock(&self.all).get(name).map(|s| s.shelf.clone())
    }

    pub fn offers(&self) -> BTreeMap<String, Offer> {
        let all = util::lock(&self.all);
        all.iter()
            .map(|(n, s)| {
                (
                    n.clone(),
                    Offer {
                        games: s.shelf.games.clone(),
                        clients: s.shelf.clients.clone(),
                    },
                )
            })
            .collect()
    }

    /// The running seat, to look into or to act on. Only a name from the list gets here.
    pub fn open(&self, name: &str) -> Result<Arc<seatio::Seat>, String> {
        let known = {
            let all = util::lock(&self.all);
            let slot = all.get(name).ok_or("Diesen Seat gibt es nicht")?;
            slot.run.clone()
        };
        if let Some(s) = known.filter(|s| s.alive()) {
            return Ok(s);
        }
        let found = seatio::Seat::find(&self.io, name)
            .map_err(|e| e.to_string())?
            .map(Arc::new);
        let found = found.ok_or_else(|| "Der Seat läuft nicht".to_owned())?;
        if let Some(slot) = util::lock(&self.all).get_mut(name) {
            slot.run = Some(found.clone());
        }
        Ok(found)
    }

    /// Where this host reaches the seat's Sunshine, and where a device in the home network does.
    pub fn addresses(&self, name: &str) -> (Option<IpAddr>, Option<IpAddr>) {
        util::lock(&self.all)
            .get(name)
            .map_or((None, None), |s| (s.near.or(s.lan), s.lan.or(s.near)))
    }

    pub fn remember(&self, peer: IpAddr, device: &str) {
        util::lock(&self.from).insert(peer, device.to_owned());
    }

    /// Whether somebody streams from the seat right now, asked fresh, and from where.
    pub fn watched(&self, name: &str) -> Result<Option<Option<IpAddr>>, String> {
        self.open(name)?.stream().map_err(|e| e.to_string())
    }

    /// The device a stream goes to: by address if that is known, otherwise by the name Sunshine wrote down.
    fn device(
        &self,
        devices: &[Device],
        peer: Option<IpAddr>,
        session: Option<&Session>,
    ) -> String {
        let by_name = |name: &str| {
            devices
                .iter()
                .find(|d| d.clients.iter().any(|c| c == name))
                .map(|d| d.id.clone())
        };
        if let Some(ip) = peer {
            let adb = |d: &&Device| matches!(&d.open, Open::Adb { addr, .. } if addr.split(':').next() == Some(&ip.to_string()));
            if let Some(d) = devices.iter().find(adb) {
                return d.id.clone();
            }
            if let Some(id) = util::lock(&self.from)
                .get(&ip)
                .filter(|id| devices.iter().any(|d| d.id == **id))
            {
                return id.clone();
            }
            // Started by one machine, watched from another, and neither is known.
            if session.is_some_and(|s| s.peer.is_some_and(|p| p != ip)) {
                return String::new();
            }
        }
        session.and_then(|s| by_name(&s.client)).unwrap_or_default()
    }

    /// Looks at everything once. `api` is polyseatd's answer while a session runs. Returns the sizes devices asked for.
    pub fn refresh(&self, daemon: &Daemon, api: Option<&Value>, devices: &[Device]) -> Vec<Wish> {
        let known = match api {
            Some(v) => from_api(v),
            None => from_disk(&daemon.state_dir()),
        };
        let standby = daemon.standby();
        let _one = util::lock(&self.looking);
        let mut old = util::lock(&self.all).clone();
        let mut new = BTreeMap::new();
        let mut wishes = Vec::new();
        for k in known {
            let mut slot = old.remove(&k.view.n).unwrap_or_default();
            (slot.near, slot.lan) = (k.near, k.lan);
            let name = k.view.n.clone();
            let was = std::mem::replace(&mut slot.view, k.view);
            let stamp = games::stamp(&self.paths, &name);
            if stamp != slot.stamp {
                match games::load(&self.paths, &name) {
                    Ok(shelf) => {
                        slot.shelf = Arc::new(shelf);
                        slot.stamp = stamp;
                    }
                    Err(e) => slot.trouble(&name, &format!("its files are not readable: {e}")),
                }
            }
            if api.is_some() && slot.view.state == "running" {
                match self.inside(&mut slot, devices, was.app.as_ref()) {
                    Ok(wish) => {
                        slot.trouble.clear();
                        wishes.extend(wish);
                        slot.rest(&was, standby, util::now());
                    }
                    Err(e) => {
                        slot.trouble(&name, &e.to_string());
                        slot.rests = None;
                    }
                }
            } else {
                slot.run = None;
                slot.used = None;
                slot.rests = None;
            }
            new.insert(name, slot);
        }
        *util::lock(&self.all) = new;
        wishes
    }

    fn inside(
        &self,
        slot: &mut Slot,
        devices: &[Device],
        was: Option<&AppView>,
    ) -> io::Result<Option<Wish>> {
        let group = host::seat_group(&self.paths, &slot.view.n);
        slot.view.mem = host::group_memory(&group).map(|b| tenth(b as f64 / GB));
        slot.view.cores = slot.cores(&group);
        let run = match slot.run.take().filter(|s| s.alive()) {
            Some(s) => s,
            None => match seatio::Seat::find(&self.io, &slot.view.n)? {
                Some(s) => Arc::new(s),
                // Its desktop is not up yet.
                None => return Ok(None),
            },
        };
        slot.run = Some(run.clone());
        let session = session(&run);
        let asked = slot.near.filter(|_| slot.view.ready).and_then(open);
        let v = &mut slot.view;
        v.app = entry(&slot.shelf, asked, session.as_ref().map(|s| &s.view), was);
        let mut wish = None;
        if let Some(peer) = run.stream()? {
            let dev = self.device(devices, peer, session.as_ref());
            if let Some(s) = &session
                && let (Some(ip), true) = (peer, util::now() - s.view.since < 60)
                && s.peer == Some(ip)
                && let Some(d) = devices.iter().find(|d| d.clients.contains(&s.client))
            {
                self.remember(ip, &d.id);
                if s.view.w > 0 && s.view.h > 0 {
                    // The output runs at twice the rate the client asked for; see polyseat-resize.
                    let mode = format!("{}x{}@{}Hz", s.view.w, s.view.h, s.view.fps.max(30) * 2);
                    wish = Some(Wish {
                        device: d.id.clone(),
                        mode,
                    });
                }
            }
            v.stream = Some(StreamView {
                dev,
                client: session
                    .as_ref()
                    .map(|s| s.client.clone())
                    .unwrap_or_default(),
            });
        }
        v.out = run.output()?.map(|o| OutView {
            w: o.width,
            h: o.height,
            hz: tenth(f64::from(o.millihertz) / 1000.0),
        });
        v.windows = run
            .windows()?
            .into_iter()
            .map(|w| WindowView {
                g: fits(&slot.shelf, &w.app, &w.title),
                id: w.id,
                t: cut(&w.title),
                a: cut(&w.app),
                f: w.focused,
                v: w.visible,
            })
            .collect();
        v.game = run.game()?.map(|g| {
            let app = if let seatio::Kind::Steam { appid } = &g.kind {
                format!("steam_app_{appid}")
            } else {
                String::new()
            };
            GameView {
                g: fits(&slot.shelf, &app, &g.name),
                n: cut(&g.name),
                since: i64::try_from(g.since).unwrap_or(0),
                // Programs the player added to Steam have the numbers above.
                steam: matches!(g.kind, seatio::Kind::Steam { appid } if appid < 1 << 31),
            }
        });
        // What Sunshine started is what runs: its entry has the name and the cover the owner gave it.
        if let (Some(game), Some(app)) = (&mut v.game, &v.app)
            && game.g.is_none()
            && app.since - 15 <= game.since
            && !["Desktop", "Steam Big Picture"].contains(&app.n.as_str())
        {
            (game.g, game.n) = (app.id, app.n.clone());
        }
        Ok(wish)
    }
}

impl Slot {
    /// Said once, not every two seconds.
    fn trouble(&mut self, name: &str, text: &str) {
        if self.trouble != text {
            crate::log!("{name}: {text}");
            text.clone_into(&mut self.trouble);
        }
    }

    /// Follows polyseatd's clock for a seat nobody uses. It starts with the seat, or a minute after the last picture.
    fn rest(&mut self, was: &SeatView, limit: i64, now: i64) {
        let idle = |v: &SeatView| v.ready && v.busy.is_empty() && v.stream.is_none();
        self.rests = if !idle(&self.view) || was.n.is_empty() {
            // The first look does not tell since when.
            None
        } else if idle(was) {
            self.rests
        } else {
            Some(now + if was.stream.is_some() { 60 } else { 0 })
        };
        let steam = self.view.game.as_ref().is_some_and(|g| g.steam);
        // Still there after its time: something used Steam's library, and it counts anew.
        if let Some(t) = self
            .rests
            .as_mut()
            .filter(|t| limit > 0 && **t + limit + 90 < now)
        {
            *t += limit;
        }
        self.view.off = self
            .rests
            .filter(|_| limit > 0 && !steam)
            .map(|t| t + limit);
    }

    /// Processor cores in use since the last look.
    fn cores(&mut self, group: &Path) -> Option<f64> {
        let text = read(&group.join("cpu.stat"), 4096)?;
        let us: u64 = text
            .lines()
            .find_map(|l| l.strip_prefix("usage_usec "))?
            .trim()
            .parse()
            .ok()?;
        let (then, old) = self.used.replace((Instant::now(), us))?;
        let secs = then.elapsed().as_secs_f64();
        (secs > 0.2 && us >= old).then(|| tenth((us - old) as f64 / 1e6 / secs))
    }
}

struct Session {
    view: AppView,
    client: String,
    peer: Option<IpAddr>,
}

/// The entry Sunshine has open, asked for the way every Moonlight does. 0: none.
fn open(ip: IpAddr) -> Option<u32> {
    let r = httpc::send(
        &httpc::Target::Tcp {
            host: ip.to_string(),
            port: SUNSHINE,
        },
        &httpc::Request {
            method: "GET",
            path: "/serverinfo",
            headers: &[],
            body: b"",
            timeout: Duration::from_millis(1500),
            max_body: 1 << 16,
        },
    )
    .ok()?;
    current(std::str::from_utf8(&r.body).ok()?)
}

fn current(info: &str) -> Option<u32> {
    let (_, rest) = info.split_once("<currentgame>")?;
    rest.split_once('<')?.0.parse().ok()
}

/// Sunshine keeps an entry open for somebody who left without quitting, and Moonlight starts no other one before that is
/// closed. So Sunshine says what is open. Polyseat's note adds for whom and how large, but is gone a minute after they left.
fn entry(
    shelf: &Shelf,
    asked: Option<u32>,
    note: Option<&AppView>,
    was: Option<&AppView>,
) -> Option<AppView> {
    let id = match (asked, note) {
        (Some(0), _) | (None, None) => return None,
        (Some(id), _) => Some(id),
        (None, Some(n)) => shelf.games.iter().find(|g| g.n == n.n).map(|g| g.id),
    };
    let name = shelf
        .games
        .iter()
        .find(|g| Some(g.id) == id)
        .map(|g| g.n.clone());
    let mut v = match note.filter(|n| name.as_ref().is_none_or(|x| *x == n.n)) {
        Some(n) => AppView { id, ..n.clone() },
        None => AppView {
            n: name.unwrap_or_else(|| "Ein alter Eintrag".into()),
            id,
            ..AppView::default()
        },
    };
    // A picture that comes back writes the note anew.
    if let Some(w) = was.filter(|w| w.id == v.id && w.since > 0) {
        v.since = w.since;
    }
    Some(v)
}

fn session(seat: &seatio::Seat) -> Option<Session> {
    let mut text = String::new();
    seat.open(SESSION)
        .ok()?
        .take(8192)
        .read_to_string(&mut text)
        .ok()?;
    parse_session(&text)
}

fn parse_session(text: &str) -> Option<Session> {
    let j: Value = serde_json::from_str(text).ok()?;
    let num = |k: &str| {
        j[k].as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n < 100_000)
            .unwrap_or(0)
    };
    let name = j["app"].as_str().filter(|a| !a.is_empty())?;
    let view = AppView {
        n: cut(name),
        id: None,
        since: j["started"]
            .as_str()
            .and_then(util::parse_time)
            .unwrap_or(0),
        w: num("width"),
        h: num("height"),
        fps: num("fps"),
        hdr: matches!(j["hdr"].as_str(), Some("1" | "true")),
    };
    Some(Session {
        view,
        client: cut(j["client"].as_str().unwrap_or("")),
        peer: j["peer"].as_str().and_then(|p| p.parse().ok()),
    })
}

/// The entry a window or a running game belongs to.
fn fits(shelf: &Shelf, app: &str, title: &str) -> Option<u32> {
    let steam: Option<u64> = app
        .strip_prefix("steam_app_")
        .and_then(|id| id.parse().ok());
    let by_id = steam.and_then(|id| shelf.games.iter().find(|g| g.steam == Some(id)));
    let key = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let title = key(title);
    by_id
        .or_else(|| {
            shelf
                .games
                .iter()
                .find(|g| title.len() > 2 && key(&g.n) == title)
        })
        .map(|g| g.id)
}

pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn from_api(api: &Value) -> Vec<Known> {
    let none = Vec::new();
    let seats = api["seats"].as_array().unwrap_or(&none);
    seats
        .iter()
        .filter_map(|s| {
            let text = |k: &str| s[k].as_str().unwrap_or("").to_owned();
            let name = text("name");
            if !name_ok(&name) {
                return None;
            }
            // eth0 is the bridge to this host, eth1 the home network. See managementAddress in polyseatd.
            let ip = |iface: &str| {
                let all = s["addresses"][iface].as_array()?;
                all.iter()
                    .filter_map(|a| a.as_str()?.parse().ok())
                    .find(|a: &IpAddr| a.is_ipv4() && !a.is_loopback())
            };
            let pads = s["devices"]
                .as_array()
                .unwrap_or(&none)
                .iter()
                .filter_map(|d| d["name"].as_str())
                .map(cut)
                .collect();
            let state = text("state");
            let view = SeatView {
                label: Some(cut(&text("label")))
                    .filter(|l| !l.is_empty())
                    .unwrap_or_else(|| name.clone()),
                ready: state == "running" && s["sunshine"] == "active",
                busy: cut(&words::work(&text("busy"))),
                pct: s["progress"]
                    .as_i64()
                    .filter(|p| (0..=100).contains(p) && !text("busy").is_empty()),
                error: s["error"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(300)
                    .collect(),
                auto: s["autostart"].as_bool().unwrap_or(false),
                updates: s["updates"]["packages"].as_i64().unwrap_or(0)
                    + s["updates"]["flatpaks"].as_i64().unwrap_or(0),
                n: name,
                state,
                pads,
                ..SeatView::default()
            };
            Some(Known {
                view,
                near: ip("eth0"),
                lan: ip("eth1"),
            })
        })
        .collect()
}

/// While Polyseat does not run its definitions are still there.
fn from_disk(state_dir: &Path) -> Vec<Known> {
    let Ok(dir) = fs::read_dir(state_dir.join("seats")) else {
        return Vec::new();
    };
    let mut out: Vec<Known> = dir
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let name = file
                .strip_suffix(".json")
                .filter(|n| name_ok(n))?
                .to_owned();
            let j: Value = serde_json::from_str(&read(&e.path(), 1 << 16)?).ok()?;
            let label = j["label"]
                .as_str()
                .filter(|l| !l.is_empty())
                .map_or_else(|| name.clone(), cut);
            let auto = j["autostart"].as_bool().unwrap_or(false);
            Some(Known {
                view: SeatView {
                    n: name,
                    label,
                    state: "off".into(),
                    auto,
                    ..SeatView::default()
                },
                ..Known::default()
            })
        })
        .collect();
    out.sort_by(|a, b| a.view.n.cmp(&b.view.n));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(id: &str, client: &str, addr: &str) -> Device {
        let open = if addr.is_empty() {
            Open::Hand
        } else {
            Open::Adb {
                addr: addr.into(),
                package: "p".into(),
            }
        };
        Device {
            id: id.into(),
            clients: vec![client.into()],
            open,
            ..Device::default()
        }
    }

    #[test]
    fn who_is_watching() {
        let paths = Paths {
            root: "/nonexistent".into(),
            run: "/nonexistent".into(),
            state: "/nonexistent".into(),
        };
        let s = Seats::new(&paths);
        let devices = [
            device("tv", "SHIELD", "192.168.1.9:5555"),
            device("tab", "Tab", ""),
            device("pc", "PC", ""),
        ];
        let ip = |t: &str| Some(t.parse::<IpAddr>().unwrap());
        let started = parse_session(
            r#"{"app":"X","client":"Tab","peer":"192.168.1.8","started":"2026-12-23T20:15:07Z"}"#,
        )
        .unwrap();
        // The address of a device the board opens Moonlight on settles it.
        assert_eq!(s.device(&devices, ip("192.168.1.9"), Some(&started)), "tv");
        assert_eq!(s.device(&devices, ip("192.168.1.8"), Some(&started)), "tab");
        // Taken over by a machine nobody has seen: better no name than the wrong one.
        assert_eq!(s.device(&devices, ip("192.168.1.7"), Some(&started)), "");
        s.remember("192.168.1.7".parse().unwrap(), "pc");
        assert_eq!(s.device(&devices, ip("192.168.1.7"), Some(&started)), "pc");
        assert_eq!(
            s.device(&devices[..2], ip("192.168.1.7"), Some(&started)),
            "",
            "a device that was removed"
        );
        assert_eq!(s.device(&devices, None, Some(&started)), "tab");
        assert_eq!(s.device(&devices, None, None), "");
    }

    #[test]
    fn what_somebody_left_open() {
        // From a real seat, shortened.
        let info = |id: &str| {
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<root status_code=\"200\"><hostname>Seat 1</hostname><PairStatus>0</PairStatus><currentgame>{id}</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"
            )
        };
        assert_eq!(
            [
                current(&info("31389422")),
                current(&info("0")),
                current(&info("")),
                current(&info("-1")),
                current(""),
                current("<currentgame>12"),
            ],
            [Some(31_389_422), Some(0), None, None, None, None]
        );

        let shelf = Shelf {
            games: vec![Game::plain(1, "Desktop"), Game::plain(7, "GTA VI")],
            ..Shelf::default()
        };
        let note = |n: &str, since| AppView {
            n: n.into(),
            since,
            w: 3840,
            ..AppView::default()
        };
        let see = |asked, n: Option<&AppView>, was: Option<&AppView>| {
            entry(&shelf, asked, n, was).map(|v| (v.n, v.id, v.since, v.w))
        };
        let gta = note("GTA VI", 500);
        // While somebody streams, and while Sunshine does not answer.
        let both = Some(("GTA VI".to_owned(), Some(7), 500, 3840));
        assert_eq!(see(Some(7), Some(&gta), None), both);
        assert_eq!(see(None, Some(&gta), None), both);
        // Left without quitting, and quit.
        let left = entry(&shelf, Some(7), Some(&gta), None);
        assert_eq!(
            see(Some(7), None, left.as_ref()),
            Some(("GTA VI".into(), Some(7), 500, 0))
        );
        assert_eq!(see(Some(0), Some(&gta), left.as_ref()), None);
        assert_eq!(see(None, None, left.as_ref()), None);
        // Back again: open since the first time. Another one: since now.
        let again = note("GTA VI", 900);
        assert_eq!(
            see(Some(7), Some(&again), left.as_ref()).map(|v| v.2),
            Some(500)
        );
        let desk = note("Desktop", 900);
        assert_eq!(
            see(Some(1), Some(&desk), left.as_ref()),
            Some(("Desktop".into(), Some(1), 900, 3840))
        );
        // A note about something else, and an entry that is no longer in the list.
        assert_eq!(
            see(Some(7), Some(&desk), None),
            Some(("GTA VI".into(), Some(7), 0, 0))
        );
        assert_eq!(
            see(Some(9), None, None),
            Some(("Ein alter Eintrag".into(), Some(9), 0, 0))
        );
        assert_eq!(
            see(Some(9), Some(&gta), None).map(|v| v.0),
            Some("GTA VI".into())
        );
    }

    #[test]
    fn a_seat_nobody_watches_goes_off() {
        let view = |ready, stream: bool, game: Option<bool>| SeatView {
            n: "seat1".into(),
            ready,
            stream: stream.then(StreamView::default),
            game: game.map(|steam| GameView {
                steam,
                ..GameView::default()
            }),
            ..SeatView::default()
        };
        let mut slot = Slot::default();
        let mut was = SeatView::default();
        let mut look = |v: SeatView, now| {
            slot.view = v;
            slot.rest(&was, 1800, now);
            was = slot.view.clone();
            was.off
        };
        let idle = || view(true, false, None);
        // Idle before the board looked, so nobody knows since when.
        assert_eq!(look(idle(), 0), None);
        assert_eq!(look(idle(), 10), None);
        // A minute after the picture is gone the time runs, whatever happens in the seat.
        assert_eq!(look(view(true, true, Some(false)), 20), None);
        assert_eq!(look(view(true, false, Some(false)), 100), Some(1960));
        assert_eq!(look(idle(), 200), Some(1960));
        // Steam's own game keeps it awake for as long as it runs, not longer.
        assert_eq!(look(view(true, false, Some(true)), 300), None);
        assert_eq!(look(idle(), 400), Some(1960));
        assert_eq!(look(idle(), 2050), Some(1960));
        assert_eq!(look(idle(), 2051), Some(3760));
        // Somebody comes back, polyseatd works on it, it starts anew.
        assert_eq!(look(view(true, true, None), 2100), None);
        assert_eq!(look(idle(), 2200), Some(4060));
        let mut busy = idle();
        busy.busy = "x".into();
        assert_eq!(look(busy, 2300), None);
        assert_eq!(look(idle(), 2400), Some(4200));
        assert_eq!(look(view(false, false, None), 2500), None);
        assert_eq!(look(idle(), 2600), Some(4400));
        // And never, if the owner wants it that way.
        slot.rest(&was, 0, 9000);
        assert_eq!(slot.view.off, None);
    }

    #[test]
    fn sessions() {
        let s = parse_session(r#"{"app":"GTA VI","width":3840,"height":2160,"fps":60,"hdr":"1","client":"SHIELD","peer":"192.168.1.9","started":"2026-12-23T20:15:07Z"}"#).unwrap();
        assert_eq!(
            (
                s.view.w,
                s.view.fps,
                s.view.hdr,
                s.view.since,
                s.client.as_str()
            ),
            (3840, 60, true, 1_798_056_907, "SHIELD")
        );
        assert!(parse_session(r#"{"app":"","width":1}"#).is_none());
        assert!(parse_session("no json").is_none());
        let s = parse_session(
            r#"{"app":"X","width":-5,"height":99999999999,"hdr":"false","peer":"x"}"#,
        )
        .unwrap();
        assert_eq!(
            (s.view.w, s.view.h, s.view.hdr, s.peer),
            (0, 0, false, None)
        );
    }

    #[test]
    fn a_window_finds_its_cover() {
        let game = |id, n: &str, steam| {
            let mut g: Game = Game::plain(id, n);
            g.steam = steam;
            g
        };
        let shelf = Shelf {
            games: vec![
                game(1, "Crimson Desert Enhanced", Some(3_321_460)),
                game(2, "Once Human", Some(21)),
                game(3, "Heroic", None),
            ],
            ..Shelf::default()
        };
        assert_eq!(fits(&shelf, "steam_app_3321460", "whatever"), Some(1));
        assert_eq!(fits(&shelf, "steam_app_1460", ""), None);
        assert_eq!(fits(&shelf, "x", "once  human™"), Some(2));
        assert_eq!(fits(&shelf, "", "He"), None);
        assert_eq!(fits(&shelf, "", ""), None);
    }

    #[test]
    fn what_polyseatd_says() {
        let api = json!({"seats":[
            {"name":"seat1","label":"Seat 1","state":"running","sunshine":"active","autostart":true,"progress":-1,"busy":"",
             "addresses":{"eth0":["fe80::1","10.0.0.5"],"eth1":["192.168.1.40"]},"devices":[{"node":"/dev/input/event3","name":"Pad"}],"updates":{"packages":3,"flatpaks":1}},
            {"name":"seat2","state":"building","busy":"Installing","progress":40,"error":"x"},
            {"name":"../etc","state":"running"}]});
        let k = from_api(&api);
        assert_eq!(k.len(), 2);
        assert_eq!(
            (k[0].near, k[0].lan),
            (
                Some("10.0.0.5".parse().unwrap()),
                Some("192.168.1.40".parse().unwrap())
            )
        );
        assert!(
            k[0].view.ready
                && k[0].view.pct.is_none()
                && k[0].view.updates == 4
                && k[0].view.pads == ["Pad"]
        );
        assert_eq!(
            (k[1].view.label.as_str(), k[1].view.pct, k[1].view.ready),
            ("seat2", Some(40), false)
        );
        assert!(from_api(&json!({"ready":false,"reason":"x"})).is_empty());
    }

    #[test]
    fn without_polyseatd() {
        let dir = std::env::temp_dir().join(format!("board-seats-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("seats")).unwrap();
        fs::write(
            dir.join("seats/seat2.json"),
            r#"{"name":"seat2","label":"","autostart":false}"#,
        )
        .unwrap();
        fs::write(
            dir.join("seats/seat1.json"),
            r#"{"name":"seat1","label":"Wohnzimmer","autostart":true}"#,
        )
        .unwrap();
        fs::write(dir.join("seats/seat2.json.before"), "{}").unwrap();
        fs::write(
            dir.join("polyseatd.json"),
            r#"{"state_dir":"/","idle_stop_minutes":30}"#,
        )
        .unwrap();
        let paths = Paths {
            root: dir.clone(),
            run: dir.clone(),
            state: dir.clone(),
        };
        let (s, daemon) = (Seats::new(&paths), Daemon::new(&paths));
        assert_eq!(daemon.standby(), 1800);
        assert!(s.refresh(&daemon, None, &[]).is_empty());
        assert_eq!(
            s.names(),
            [
                ("seat1".into(), "Wohnzimmer".into()),
                ("seat2".into(), "seat2".into())
            ]
        );
        assert!(
            s.view("seat1")
                .is_some_and(|v| v.auto && v.state == "off" && !v.ready)
        );
        assert!(s.open("seat9").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
