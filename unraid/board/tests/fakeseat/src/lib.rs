//! A seat that is a file. What it shows stands in `ROOT/seatio/NAME.json`, what is done to it is written to
//! `ROOT/seatio/NAME.log`, one JSON line each. Both belong to tests/host.mjs.

use std::fs::{self, File};
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub struct Paths {
    pub root: PathBuf,
    pub cgroup: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Seat {
    pub name: String,
    pub pid: i32,
    pub uid: u32,
    root: PathBuf,
    cut: Arc<Mutex<Vec<IpAddr>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: i64,
    pub title: String,
    pub app: String,
    pub pid: i32,
    pub workspace: i32,
    pub focused: bool,
    pub visible: bool,
    pub beside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub millihertz: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub path: String,
    pub major: u32,
    pub minor: u32,
    pub file: u64,
    pub since: (i64, i64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Steam { appid: u32 },
    Scope { unit: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub kind: Kind,
    pub name: String,
    pub pids: Vec<i32>,
    pub since: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ended {
    pub name: Option<String>,
    pub killed: usize,
    pub left: usize,
}

/// Who has a device open stands in `ROOT/seatio/open.json`: `{"seat1": 2, "": 1}`, the latter is anybody else. Each question
/// is a line in `ROOT/seatio/open.log`.
pub fn holders(seats: &[&Seat], device: (u32, u32)) -> io::Result<(Vec<usize>, usize)> {
    let root = seats.first().ok_or(io::ErrorKind::InvalidInput)?.root();
    let mut f = File::options().create(true).append(true).open(root.join("seatio/open.log"))?;
    f.write_all(format!("{}\n", json!([device.0, device.1, seats.iter().map(|s| &s.name).collect::<Vec<_>>()])).as_bytes())?;
    let v: Value = serde_json::from_slice(&fs::read(root.join("seatio/open.json"))?)?;
    let n = |name: &str| v[name].as_u64().unwrap_or(0) as usize;
    Ok((seats.iter().map(|s| n(&s.name)).collect(), n("")))
}

fn gone() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "the session has ended")
}

impl Seat {
    pub fn find(paths: &Paths, name: &str) -> io::Result<Option<Seat>> {
        let seat = Seat { name: name.into(), pid: 0, uid: 1000, root: paths.root.clone(), cut: Arc::default() };
        Ok(seat.now().ok().and_then(|v| v["run"].as_i64()).map(|run| Seat { pid: run as i32, ..seat }))
    }

    fn now(&self) -> io::Result<Value> {
        let b = fs::read(self.root.join(format!("seatio/{}.json", self.name)))?;
        let v: Value = serde_json::from_slice(&b)?;
        if self.pid != 0 && v["run"].as_i64() != Some(self.pid.into()) { Err(gone()) } else { Ok(v) }
    }

    fn told(&self, what: &Value) -> io::Result<()> {
        self.now()?;
        let mut f = File::options().create(true).append(true).open(self.root.join(format!("seatio/{}.log", self.name)))?;
        f.write_all(format!("{what}\n").as_bytes())
    }

    pub fn alive(&self) -> bool {
        self.now().is_ok()
    }

    pub fn open(&self, path: &str) -> io::Result<File> {
        self.now()?;
        File::open(self.root.join(format!("mnt/cache/polyseat/incus/incus/storage-pools/default/containers/{}/rootfs{path}", self.name)))
    }

    pub fn streams(&self) -> io::Result<Option<Vec<IpAddr>>> {
        // One address or a list of them, and "?" is somebody whose address cannot be told.
        let now = self.now()?;
        let all: Vec<&str> = match &now["peer"] {
            Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
            one => one.as_str().into_iter().collect(),
        };
        let cut = self.cut.lock().unwrap().clone();
        Ok((!all.is_empty()).then(|| all.iter().filter_map(|p| p.parse().ok()).filter(|p| !cut.contains(p)).collect()))
    }

    /// Like the real one it returns when Sunshine has let go, which is said by the test: these are no longer in the list.
    pub fn cut(&self, who: &[IpAddr]) -> io::Result<()> {
        self.told(&json!(["cut", who]))?;
        if self.now()?["uncut"] == true {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let set = |to: &[IpAddr]| *self.cut.lock().unwrap() = to.to_vec();
        set(who);
        let there = |all: Value| who.iter().any(|ip| all["peer"].to_string().contains(&format!("\"{ip}\"")));
        for _ in 0..100 {
            if !there(self.now()?) {
                set(&[]);
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        set(&[]);
        Err(io::ErrorKind::TimedOut.into())
    }

    pub fn pardon(&self) -> io::Result<()> {
        fs::write(self.root.join(format!("seatio/{}.pardon", self.name)), self.pid.to_string())
    }

    pub fn windows(&self) -> io::Result<Vec<Window>> {
        let v = self.now()?;
        let text = |w: &Value, k: &str| w[k].as_str().unwrap_or("").to_owned();
        let all = v["windows"].as_array().cloned().unwrap_or_default();
        Ok(all
            .iter()
            .map(|w| Window {
                id: w["id"].as_i64().unwrap_or(0),
                title: text(w, "title"),
                app: text(w, "app"),
                pid: 1,
                workspace: w["workspace"].as_i64().map_or(1, |n| n as i32),
                focused: w["focused"] == true,
                visible: w["visible"] == true,
                beside: w["beside"] == true,
            })
            .collect())
    }

    pub fn focus(&self, id: i64) -> io::Result<()> {
        self.told(&json!(["focus", id]))
    }

    pub fn close(&self, id: i64) -> io::Result<()> {
        self.told(&json!(["close", id]))
    }

    pub fn tabs(&self, id: i64) -> io::Result<()> {
        self.told(&json!(["tabs", id]))
    }

    pub fn exec(&self, command: &str) -> io::Result<()> {
        self.told(&json!(["exec", command]))
    }

    pub fn timing(&self) -> io::Result<Option<Timing>> {
        let v = self.now()?;
        let t = &v["timing"];
        let limit = t["limit"].as_u64().unwrap_or(0) as u32;
        let rate = t["rate"].as_u64().map_or(limit, |r| r as u32);
        Ok(t["on"].as_bool().map(|on| Timing { on, limit, rate }))
    }

    /// The test has to say that it is so.
    pub fn set_timing(&self, on: bool, limit: Option<u32>) -> io::Result<()> {
        self.told(&json!(["timing", on, limit]))
    }

    pub fn nodes(&self) -> io::Result<Vec<Node>> {
        let v = self.now()?;
        let n = |v: &Value| v.as_u64().unwrap_or(0) as u32;
        let one = |d: &Value| Node { path: d[0].as_str().unwrap_or("").into(), major: n(&d[1]), minor: n(&d[2]), file: d[3].as_u64().unwrap_or(0), since: (0, 0) };
        let mut all: Vec<_> = v["nodes"].as_array().into_iter().flatten().map(one).collect();
        all.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(all)
    }

    /// All of them, but those the test says are `closed`.
    pub fn handed_over(&self, node: &Node) -> bool {
        self.now().is_ok_and(|v| !v["closed"].as_array().into_iter().flatten().any(|path| *path == *node.path))
    }

    /// The seats need not be running for it.
    fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn announce(&self, path: &str) -> io::Result<()> {
        if self.now()?["deaf"] == path { Err(io::ErrorKind::InvalidInput.into()) } else { self.told(&json!(["announce", path])) }
    }

    pub fn output(&self) -> io::Result<Option<Output>> {
        let v = self.now()?;
        let n = |i: usize| v["output"][i].as_u64().and_then(|n| u32::try_from(n).ok());
        Ok(n(0).zip(n(1)).zip(n(2)).map(|((width, height), millihertz)| Output { width, height, millihertz }))
    }

    pub fn game(&self) -> io::Result<Option<Game>> {
        let v = self.now()?;
        let g = &v["game"];
        Ok(g["name"].as_str().map(|name| Game {
            kind: g["appid"].as_u64().map_or_else(|| Kind::Scope { unit: "x.scope".into() }, |n| Kind::Steam { appid: n as u32 }),
            name: name.into(),
            pids: vec![1],
            since: g["since"].as_u64().unwrap_or(0),
        }))
    }

    pub fn end_game(&self) -> io::Result<Ended> {
        self.told(&json!(["end_game"]))?;
        // The real one returns when the game is gone.
        for _ in 0..50 {
            if self.game()?.is_none() {
                return Ok(Ended::default());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub on: bool,
    pub limit: u32,
    pub rate: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub program: String,
    pub run: String,
    pub bound: bool,
    pub times: Vec<f32>,
}

/// What the programs draw stands in `ROOT/seatio/NAME.frames`, one JSON line each: the program, the times, and true if it
/// has a limit of its own.
#[derive(Default)]
pub struct Recorder(usize);

impl Recorder {
    pub fn look(&mut self, seat: &Seat) -> io::Result<Vec<Drawn>> {
        seat.now()?;
        let text = fs::read_to_string(seat.root.join(format!("seatio/{}.frames", seat.name))).unwrap_or_default();
        let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let new = lines.get(self.0..).unwrap_or_default();
        self.0 = lines.len();
        let one = |l: &Value| Drawn {
            program: l[0].as_str().unwrap_or("").into(),
            run: String::new(),
            bound: l[2] == true,
            times: l[1].as_array().into_iter().flatten().filter_map(|t| t.as_f64()).map(|t| t as f32).collect(),
        };
        Ok(new.iter().map(one).collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

pub struct Remote(Seat);

impl Remote {
    pub fn connect(seat: &Seat) -> io::Result<Remote> {
        seat.told(&json!(["remote"]))?;
        Ok(Remote(seat.clone()))
    }
    pub fn motion(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        self.0.told(&json!(["motion", dx, dy]))
    }
    pub fn button(&mut self, button: Button, down: bool) -> io::Result<()> {
        self.0.told(&json!(["button", format!("{button:?}"), down]))
    }
    pub fn scroll(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        self.0.told(&json!(["scroll", dx, dy]))
    }
    pub fn key(&mut self, evdev: u32, down: bool) -> io::Result<()> {
        if self.0.now()?["nokeys"] == true {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.0.told(&json!(["key", evdev, down]))
    }
    pub fn text(&mut self, text: &str) -> io::Result<Vec<char>> {
        self.0.told(&json!(["text", text]))?;
        Ok(text.chars().filter(|c| *c == '€').collect())
    }
    pub fn release(&mut self) -> io::Result<()> {
        self.0.told(&json!(["release"]))
    }
}

pub fn key_code(name: &str) -> Option<u32> {
    [("Escape", 1), ("Enter", 28), ("Ctrl", 29)].iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

pub struct Camera(Seat);

impl Camera {
    pub fn connect(seat: &Seat) -> io::Result<Camera> {
        seat.told(&json!(["camera"]))?;
        Ok(Camera(seat.clone()))
    }

    pub fn shot(&mut self, max_width: u32, quality: u8) -> io::Result<Shot> {
        self.0.now()?;
        let (width, height) = (max_width.min(1920), max_width.min(1920) * 9 / 16);
        let pixels: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| [(x * 255 / width) as u8, (y * 255 / height) as u8, 90])).collect();
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, quality)
            .encode(&pixels, width as u16, height as u16, jpeg_encoder::ColorType::Rgb)
            .map_err(io::Error::other)?;
        Ok(Shot { width, height, jpeg })
    }
}
