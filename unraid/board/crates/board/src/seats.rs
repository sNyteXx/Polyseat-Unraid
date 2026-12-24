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
use crate::inputs::{self, InputView};
use crate::shortcuts;
use crate::util::{self, cut, read, tenth};
use crate::words;

/// Where Moonlight asks a seat what it has.
pub const SUNSHINE: u16 = 47989;

/// Entries that are no game and hold nothing worth asking about.
pub const DESKTOPS: [&str; 2] = ["Desktop", "Steam Big Picture"];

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
    /// The entry Sunshine started, for as long as Polyseat's note about it is there. See `opened`.
    pub app: Option<AppView>,
    /// The devices that show it, by the board's ids, the first one first. An empty text is one the board does not know.
    pub streams: Vec<String>,
    pub out: Option<OutView>,
    pub mem: Option<f64>,
    pub cores: Option<f64>,
    pub windows: Vec<WindowView>,
    pub game: Option<GameView>,
    /// When polyseatd switches it off because nobody watches.
    pub off: Option<i64>,
    /// Keyboards, mice and controllers plugged into this server that are its own.
    pub pads: Vec<InputView>,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
pub struct AppView {
    pub n: String,
    pub id: Option<u32>,
    /// The device that opened it, which has set the size.
    pub dev: String,
    /// 0: not known.
    pub since: i64,
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub hdr: bool,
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

/// What a seat needs because of who watches. Sunshine sees to that only for whoever comes while nobody else is there.
#[derive(Clone, PartialEq, Debug)]
pub enum Turn {
    /// The slowest of several devices shows no more pictures a second than this.
    Rate(u32),
    /// Of several devices only this one is left.
    Alone(String),
}

/// By then Sunshine has let go of a device that is not heard any more. Before that it is not to be disturbed.
const LET_GO: i64 = 10;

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
    /// Windows that share the width of their workspace, one for each of those.
    beside: Vec<(i32, i64)>,
    /// When more than one device was last seen to show it, and the frame rate it has because of that.
    shared: Option<i64>,
    rate: Option<u32>,
    /// The sway that was told last to look for programs that were added to Steam, and what there was to see then.
    added: Option<(i32, shortcuts::Stamp)>,
    /// What the log was told last: why the seat cannot be looked into, and what does not work in it.
    trouble: String,
    refused: String,
}

pub struct Seats {
    paths: Paths,
    io: seatio::Paths,
    all: Mutex<BTreeMap<String, Slot>>,
    /// One look at a time; the list stays readable meanwhile.
    looking: Mutex<()>,
    /// Which device has which address. Sunshine's note has one name, that of whoever came last while nobody else was there.
    /// Everybody who joined is told apart by this.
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

    /// The same with the entry Sunshine has open, for whoever is about to send the seat to a screen. While somebody streams
    /// Polyseat's note tells. A minute after they left without quitting the note is gone, but Sunshine keeps the entry, and
    /// Moonlight starts no other one before that is closed. A Sunshine that has crashed has none, but leaves the note. It is
    /// asked only here and only then. To polyseatd every connection to this port is somebody who watches, and it starts anew
    /// with the time after which it switches a seat off. Sunshine also collects its children that ended, which must not
    /// cross the commands it runs for a stream.
    pub fn opened(&self, name: &str) -> Option<SeatView> {
        let (mut v, shelf, near) = {
            let all = util::lock(&self.all);
            let s = all.get(name)?;
            (s.view.clone(), s.shelf.clone(), s.near)
        };
        if v.ready
            && v.streams.is_empty()
            && let Some(id) = near.and_then(open)
        {
            let noted = v.app.take().filter(|a| a.id == Some(id));
            v.app = noted.or_else(|| (id != 0).then(|| listed(&shelf, id)));
        }
        Some(v)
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
        let found = self.find(name).map_err(|e| e.to_string())?;
        let found = found.ok_or_else(|| "Der Seat läuft nicht".to_owned())?;
        if let Some(slot) = util::lock(&self.all).get_mut(name) {
            slot.run = Some(found.clone());
        }
        Ok(found)
    }

    /// The seat's desktop, if it is up, for the first time since either of them was started.
    fn find(&self, name: &str) -> io::Result<Option<Arc<seatio::Seat>>> {
        let found = seatio::Seat::find(&self.io, name)?;
        if let Some(Err(e)) = found.as_ref().map(seatio::Seat::pardon) {
            crate::log!("{name}: a device may still be cut off: {e}");
        }
        Ok(found.map(Arc::new))
    }

    /// Where this host reaches the seat's Sunshine, and where a device in the home network does.
    pub fn addresses(&self, name: &str) -> (Option<IpAddr>, Option<IpAddr>) {
        util::lock(&self.all)
            .get(name)
            .map_or((None, None), |s| (s.near.or(s.lan), s.lan.or(s.near)))
    }

    /// What the board does in a seat without being asked. Windows go behind each other: sway places them side by side, and
    /// most programs are not made for a third of a screen. And what was added to Steam gets its entry.
    pub fn tend(&self) {
        // Two threads that see the same would do it twice.
        let _one = util::lock(&self.looking);
        let all: Vec<_> = util::lock(&self.all)
            .iter()
            .filter_map(|(n, s)| {
                Some((n.clone(), s.run.clone()?, s.beside.clone(), s.added.clone()))
            })
            .collect();
        for (name, run, beside, before) in all {
            let mut wrong = Vec::new();
            for (_, window) in beside {
                match run.tabs(window) {
                    // It went away in the meantime. The next look sees who is left.
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        wrong.push(format!("its windows cannot be arranged: {e}"));
                    }
                    _ => {}
                }
            }
            let mut added = Some((run.pid, shortcuts::stamp(&self.paths, &name)));
            if added != before
                && let Err(e) = run.exec(&shortcuts::command())
            {
                wrong.push(format!("cannot look for what was added to Steam: {e}"));
                added = before;
            }
            if let Some(slot) = util::lock(&self.all).get_mut(&name) {
                slot.added = added;
                say(&mut slot.refused, &name, &wrong.join("; "));
            }
        }
    }

    pub fn remember(&self, peer: IpAddr, device: &str) {
        util::lock(&self.from).insert(peer, device.to_owned());
    }

    /// What is to be done since the last look because somebody joined a stream or left the others. `rate` is what a device
    /// asks for.
    pub fn turns(&self, rate: impl Fn(&str) -> Option<u32>) -> Vec<(String, Turn)> {
        let now = util::now();
        let mut all = util::lock(&self.all);
        let turn = |(n, s): (&String, &mut Slot)| Some((n.clone(), s.turn(&rate, now)?));
        all.iter_mut().filter_map(turn).collect()
    }

    /// The seat has the size and the frame rate of the device that shows it.
    pub fn fits(&self, name: &str) {
        if let Some(s) = util::lock(&self.all).get_mut(name) {
            (s.shared, s.rate) = (None, None);
        }
    }

    /// Who streams from the seat right now, asked fresh. None: nobody. An empty list: somebody, but nobody can tell who.
    pub fn watched(&self, name: &str) -> Result<Option<Vec<IpAddr>>, String> {
        self.open(name)?.streams().map_err(|e| e.to_string())
    }

    /// The same, each with the device as `streams` has it.
    pub fn viewers(
        &self,
        name: &str,
        devices: &[Device],
    ) -> Result<Option<Vec<(IpAddr, String)>>, String> {
        let Some(all) = self.watched(name)? else {
            return Ok(None);
        };
        let app = self.view(name).and_then(|v| v.app).unwrap_or_default();
        let who = self.who(devices, &all, devices.iter().find(|d| d.id == app.dev));
        Ok(Some(all.into_iter().zip(who).collect()))
    }

    /// The device with this address, if the board has ever met it there.
    pub fn at(&self, devices: &[Device], ip: IpAddr) -> Option<String> {
        let text = ip.to_string();
        let adb = |d: &&Device| matches!(&d.open, Open::Adb { addr, .. } if addr.split(':').next() == Some(&text));
        if let Some(d) = devices.iter().find(adb) {
            return Some(d.id.clone());
        }
        let known = util::lock(&self.from).get(&ip).cloned();
        known.filter(|id| devices.iter().any(|d| d.id == *id))
    }

    /// The devices the streams go to. An address nobody knows may be that of the one that Sunshine has written down, unless
    /// that one has another.
    fn who(&self, devices: &[Device], peers: &[IpAddr], noted: Option<&Device>) -> Vec<String> {
        let mut who: Vec<_> = peers.iter().map(|ip| self.at(devices, *ip)).collect();
        let elsewhere = |d: &Device| {
            !peers.is_empty()
                && (matches!(d.open, Open::Adb { .. })
                    || util::lock(&self.from).values().any(|id| *id == d.id))
        };
        if who.is_empty() {
            who.push(None);
        }
        if let Some(d) = noted.filter(|d| !elsewhere(d))
            && let Some(place) = who.iter_mut().find(|w| w.is_none())
        {
            *place = Some(d.id.clone());
        }
        who.into_iter().map(Option::unwrap_or_default).collect()
    }

    /// Looks at everything once. `api` is polyseatd's answer while a session runs. Returns the sizes devices asked for.
    pub fn refresh(&self, daemon: &Daemon, api: Option<&Value>, devices: &[Device]) -> Vec<Wish> {
        let known = match api {
            Some(v) => from_api(v),
            None => from_disk(&daemon.state_dir()),
        };
        let standby = daemon.standby();
        let mut plugged = inputs::plugged(&self.paths);
        let _one = util::lock(&self.looking);
        let mut old = util::lock(&self.all).clone();
        let mut new = BTreeMap::new();
        let mut wishes = Vec::new();
        for k in known {
            let mut slot = old.remove(&k.view.n).unwrap_or_default();
            (slot.near, slot.lan) = (k.near, k.lan);
            let name = k.view.n.clone();
            let was = std::mem::replace(&mut slot.view, k.view);
            slot.view.pads = plugged.remove(&name).unwrap_or_default();
            let stamp = games::stamp(&self.paths, &name);
            if stamp != slot.stamp {
                match games::load(&self.paths, &name) {
                    Ok(shelf) => {
                        slot.shelf = Arc::new(shelf);
                        slot.stamp = stamp;
                    }
                    Err(e) => say(
                        &mut slot.trouble,
                        &name,
                        &format!("its files are not readable: {e}"),
                    ),
                }
            }
            if api.is_some() && slot.view.state == "running" {
                match self.inside(&mut slot, devices, &was) {
                    Ok(wish) => {
                        slot.trouble.clear();
                        wishes.extend(wish);
                        slot.rest(&was, standby, util::now());
                    }
                    Err(e) => {
                        say(&mut slot.trouble, &name, &e.to_string());
                        slot.rests = None;
                    }
                }
            } else {
                slot.run = None;
                slot.used = None;
                slot.rests = None;
                slot.beside.clear();
                slot.refused.clear();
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
        was: &SeatView,
    ) -> io::Result<Option<Wish>> {
        let group = host::seat_group(&self.paths, &slot.view.n);
        slot.view.mem = host::group_memory(&group).map(|b| tenth(b as f64 / GB));
        slot.view.cores = slot.cores(&group);
        let run = match slot.run.take().filter(|s| s.alive()) {
            Some(s) => s,
            None => match self.find(&slot.view.n)? {
                Some(s) => s,
                // Its desktop is not up yet.
                None => return Ok(None),
            },
        };
        slot.run = Some(run.clone());
        let session = session(&run);
        let noted = session
            .as_ref()
            .and_then(|s| devices.iter().find(|d| d.clients.contains(&s.client)));
        let v = &mut slot.view;
        v.app = session.as_ref().map(|s| AppView {
            id: slot
                .shelf
                .games
                .iter()
                .find(|g| g.n == s.view.n)
                .map(|g| g.id),
            dev: noted.map(|d| d.id.clone()).unwrap_or_default(),
            ..s.view.clone()
        });
        let wish = v
            .app
            .as_ref()
            .filter(|a| !a.dev.is_empty() && a.w > 0 && a.h > 0)
            .map(|a| Wish {
                device: a.dev.clone(),
                // The output runs at twice the rate the client asked for; see polyseat-resize.
                mode: format!("{}x{}@{}Hz", a.w, a.h, a.fps.max(30) * 2),
            });
        if let Some(peers) = run.streams()? {
            // A stream that has just begun is that of whoever is in a note that has just been written.
            if let ([ip], Some(d), Some(s)) = (&peers[..], noted, &session)
                && was.streams.is_empty()
                && util::now() - s.view.since < 60
            {
                self.remember(*ip, &d.id);
            }
            v.streams = self.who(devices, &peers, noted);
        }
        v.out = run.output()?.map(|o| OutView {
            w: o.width,
            h: o.height,
            hz: tenth(f64::from(o.millihertz) / 1000.0),
        });
        let windows = run.windows()?;
        slot.beside = windows
            .iter()
            .filter(|w| w.beside)
            .map(|w| (w.workspace, w.id))
            .collect();
        slot.beside.dedup_by_key(|(workspace, _)| *workspace);
        v.windows = windows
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
        if let Some(game) = v.game.as_mut().filter(|g| g.g.is_none()) {
            called(game, v.app.as_ref(), was.game.as_ref());
        }
        Ok(wish)
    }
}

impl Slot {
    fn turn(&mut self, rate: impl Fn(&str) -> Option<u32>, now: i64) -> Option<Turn> {
        if self.view.streams.is_empty() {
            (self.shared, self.rate) = (None, None);
        }
        let app = self.view.app.as_ref()?;
        match &self.view.streams[..] {
            [] => None,
            [last] => {
                self.shared.filter(|t| *t + LET_GO <= now)?;
                self.shared = None;
                let other = self.rate.take().is_some() || app.dev != *last;
                other.then(|| Turn::Alone(last.clone()))
            }
            all => {
                self.shared = Some(now);
                // Everybody gets as many as the first one asked for, if there are so many.
                let least = all.iter().filter_map(|id| rate(id)).fold(app.fps, u32::min);
                if self.rate.unwrap_or(app.fps) == least {
                    return None;
                }
                self.rate = Some(least);
                Some(Turn::Rate(least))
            }
        }
    }

    /// Follows polyseatd's clock for a seat nobody uses. It starts with the seat, or a minute after the last picture.
    fn rest(&mut self, was: &SeatView, limit: i64, now: i64) {
        let idle = |v: &SeatView| v.ready && v.busy.is_empty() && v.streams.is_empty();
        self.rests = if !idle(&self.view) || was.n.is_empty() {
            // The first look does not tell since when.
            None
        } else if idle(was) {
            self.rests
        } else {
            Some(now + if was.streams.is_empty() { 0 } else { 60 })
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

/// For the log, once and not every two seconds. Nothing: it works again.
fn say(before: &mut String, name: &str, text: &str) {
    if before != text {
        if !text.is_empty() {
            crate::log!("{name}: {text}");
        }
        text.clone_into(before);
    }
}

struct Session {
    view: AppView,
    client: String,
}

/// A game that fits no entry by itself is the one Sunshine started, and has the name and the cover the owner gave that
/// entry. It keeps them when the note about the entry is gone, or was written anew for somebody who came back.
fn called(game: &mut GameView, app: Option<&AppView>, was: Option<&GameView>) {
    let app = app
        .filter(|a| a.since - 15 <= game.since && !DESKTOPS.contains(&a.n.as_str()))
        .map(|a| (a.id, a.n.clone()));
    let before = || {
        was.filter(|w| w.since == game.since)
            .map(|w| (w.g, w.n.clone()))
    };
    if let Some(name) = app.or_else(before) {
        (game.g, game.n) = name;
    }
}

/// The number of the entry Sunshine has open, asked for the way every Moonlight does. 0: it has none.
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

/// What is known about an entry by its number.
fn listed(shelf: &Shelf, id: u32) -> AppView {
    let game = shelf.games.iter().find(|g| g.id == id);
    AppView {
        n: game.map_or_else(|| "Ein alter Eintrag".into(), |g| g.n.clone()),
        id: Some(id),
        ..AppView::default()
    }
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
        dev: String::new(),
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
        let who = |last: &[&str], noted: Option<&str>| {
            let ip = |n: &&str| format!("192.168.1.{n}").parse().unwrap();
            let peers: Vec<IpAddr> = last.iter().map(ip).collect();
            let noted = noted.and_then(|id| devices.iter().find(|d| d.id == id));
            s.who(&devices, &peers, noted)
        };
        // The address of a device the board opens Moonlight on settles it, whatever Sunshine has written down.
        assert_eq!(who(&["9"], Some("tab")), ["tv"]);
        // Nobody else can be meant.
        assert_eq!(who(&["8"], Some("tab")), ["tab"]);
        assert_eq!(
            who(&[], Some("tab")),
            ["tab"],
            "nobody can tell the address"
        );
        assert_eq!(who(&["8"], None), [""]);
        assert_eq!(who(&[], None), [""]);
        // Two of them, and the note is about one.
        assert_eq!(who(&["9", "8"], Some("tab")), ["tv", "tab"]);
        assert_eq!(who(&["9", "8"], Some("tv")), ["tv", ""]);
        s.remember("192.168.1.7".parse().unwrap(), "pc");
        assert_eq!(who(&["8", "7"], Some("tab")), ["tab", "pc"]);
        assert_eq!(who(&["7", "8", "9"], Some("pc")), ["pc", "", "tv"]);
        assert_eq!(who(&["8"], Some("pc")), [""], "that one is elsewhere");
        assert_eq!(who(&["8"], Some("tv")), [""]);
        assert_eq!(who(&[], Some("pc")), ["pc"]);
        let ip = "192.168.1.7".parse().unwrap();
        assert_eq!(s.at(&devices, ip).as_deref(), Some("pc"));
        assert_eq!(s.at(&devices[..2], ip), None, "a device that was removed");
    }

    #[test]
    fn whoever_joins_and_whoever_stays() {
        let rate = |id: &str| {
            [("tv", 60), ("tab", 120), ("pc", 90)]
                .into_iter()
                .find(|r| r.0 == id)
                .map(|r| r.1)
        };
        let mut s = Slot::default();
        let app = |dev: &str, fps| {
            Some(AppView {
                dev: dev.into(),
                fps,
                ..AppView::default()
            })
        };
        let mut look = |now, app: Option<AppView>, streams: &[&str]| {
            s.view.app = app;
            s.view.streams = streams.iter().map(|x| (*x).into()).collect();
            s.turn(rate, now)
        };
        let alone = |id: &str| Some(Turn::Alone(id.into()));
        assert_eq!(look(0, None, &[]), None);
        assert_eq!(look(1, app("tab", 120), &["tab"]), None);
        assert_eq!(look(99, app("tab", 120), &["tab"]), None);
        // The television cannot show as many as the tablet, whoever is to blame for that.
        assert_eq!(
            look(100, app("tab", 120), &["tab", "pc", "tv"]),
            Some(Turn::Rate(60))
        );
        assert_eq!(look(102, app("tab", 120), &["tab", "pc", "tv"]), None);
        assert_eq!(
            look(104, app("tab", 120), &["tab", "pc"]),
            Some(Turn::Rate(90))
        );
        // One of them is left, and its own size is there. Sunshine may still have the other one for a while.
        assert_eq!(look(106, app("tab", 120), &["tab"]), None);
        assert_eq!(look(113, app("tab", 120), &["tab"]), None);
        assert_eq!(look(114, app("tab", 120), &["tab"]), alone("tab"));
        assert_eq!(look(116, app("tab", 120), &["tab"]), None, "once");
        // The one that is left is the one that came later, and nobody knows of any rate.
        assert_eq!(look(200, app("tab", 120), &["tab", "tab2"]), None);
        assert_eq!(look(210, app("tab", 120), &["tab2"]), alone("tab2"));
        // Whoever comes back within a moment was only hard to hear.
        assert_eq!(
            look(300, app("tv", 60), &["tv", "tab"]),
            None,
            "it is slow enough"
        );
        assert_eq!(look(309, app("tv", 60), &["tab"]), None);
        assert_eq!(look(311, app("tv", 60), &["tv", "tab"]), None);
        assert_eq!(look(320, app("tv", 60), &["tv"]), None);
        assert_eq!(
            look(330, app("tv", 60), &["tv"]),
            None,
            "nothing has changed for it"
        );
        // All of them leave. Whoever comes next has a size of their own.
        assert_eq!(
            look(400, app("tab", 120), &["tab", "tv"]),
            Some(Turn::Rate(60))
        );
        assert_eq!(look(402, None, &[]), None);
        assert_eq!(look(420, app("pc", 90), &["pc"]), None);
    }

    #[test]
    fn what_somebody_left_open() {
        // From a real seat, shortened.
        let info = |id: &str| {
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<root status_code=\"200\"><hostname>Seat 1</hostname><PairStatus>0</PairStatus><currentgame>{id}</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"
            )
        };
        assert_eq!(current(&info("31389422")), Some(31_389_422));
        assert_eq!(current(&info("0")), Some(0));
        for nothing in [&*info(""), &*info("-1"), "", "<currentgame>12"] {
            assert_eq!(current(nothing), None);
        }

        let shelf = Shelf {
            games: vec![Game::plain(1, "Desktop"), Game::plain(7, "GTA VI")],
            ..Shelf::default()
        };
        for (id, name) in [(7, "GTA VI"), (9, "Ein alter Eintrag")] {
            let v = listed(&shelf, id);
            assert_eq!((v.n.as_str(), v.id, v.since), (name, Some(id), 0));
        }
    }

    #[test]
    fn what_a_game_is_called() {
        let game = |n: &str, g, since| GameView {
            n: n.into(),
            g,
            since,
            steam: false,
        };
        let app = |n: &str, since| AppView {
            n: n.into(),
            id: Some(7),
            since,
            ..AppView::default()
        };
        let named = |app: Option<&AppView>, was: Option<&GameView>| {
            let mut g = game("astrohybrid.bin", None, 1000);
            called(&mut g, app, was);
            (g.n, g.g)
        };
        let raw = || ("astrohybrid.bin".to_owned(), None);
        let good = || ("Astro Bot".to_owned(), Some(7));
        assert_eq!(named(None, None), raw());
        assert_eq!(named(Some(&app("Astro Bot", 990)), None), good());
        // The entry was opened long after the game had started, or it is a desktop from which anything can be started.
        assert_eq!(named(Some(&app("Astro Bot", 1016)), None), raw());
        assert_eq!(named(Some(&app("Desktop", 990)), None), raw());
        // The note is gone, or somebody came back to the same game, by whatever entry.
        let was = game("Astro Bot", Some(7), 1000);
        assert_eq!(named(None, Some(&was)), good());
        assert_eq!(named(Some(&app("Desktop", 2000)), Some(&was)), good());
        // Another one that started since.
        assert_eq!(named(None, Some(&game("Astro Bot", Some(7), 400))), raw());
    }

    #[test]
    fn a_seat_nobody_watches_goes_off() {
        let view = |ready, stream: bool, game: Option<bool>| SeatView {
            n: "seat1".into(),
            ready,
            streams: if stream { vec!["tv".into()] } else { vec![] },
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
        let s = parse_session(r#"{"app":"GTA VI","width":3840,"height":2160,"fps":60,"hdr":"1","client":"SHIELD","started":"2026-12-23T20:15:07Z"}"#).unwrap();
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
            r#"{"app":"X","width":-5,"height":99999999999,"hdr":"false","client":7}"#,
        )
        .unwrap();
        assert_eq!(
            (s.view.w, s.view.h, s.view.hdr, s.client.as_str()),
            (0, 0, false, "")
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
                // Its list of devices is the kernel's; see inputs.rs.
                && k[0].view.pads.is_empty()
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
