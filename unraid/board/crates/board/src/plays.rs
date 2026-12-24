//! What is played: its numbers while it runs, and a report when it is over.
//!
//! Everything comes from the seat's own MangoHud, which every game there has in it anyway. It writes down how long each
//! picture took, this reads that along, and nothing of it is to be seen in the game. See crates/seatio/src/frames.rs.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use seatio::{Drawn, Recorder};
use serde::{Deserialize, Serialize};

use crate::app::{App, Note};
use crate::crowd::{self, Crowd, Look, Others, Watch, Why};
use crate::frames::{Line, Stats};
use crate::hub::Hub;
use crate::play::State;
use crate::seats::{GameView, SeatView};
use crate::util::{self, lock, tenth};

/// So many reports are kept, the newest ones.
const MOST: usize = 60;
/// Whoever has played for less does not want to read about it, in seconds.
const SHORT: f64 = 60.0;
/// And it is worth a notification from this on.
const LONG: u32 = 300;
/// Fewer pictures a second than that are those of a launcher that waits for somebody.
const FRONT: f64 = 10.0;
/// More programs than that never draw in one game.
const PROGRAMS: usize = 6;
/// Between the tap on the phone and the start of a measurement: time to take the controller.
const HANDS: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Report {
    /// The second in which it began. No other report has the same.
    pub id: i64,
    pub end: i64,
    pub seat: String,
    /// The game, the entry with its cover, and the program that drew it.
    pub n: String,
    pub g: Option<u32>,
    pub p: String,
    /// Where it was to be seen, by the names the devices had then.
    pub dev: Vec<String>,
    pub w: u32,
    pub h: u32,
    /// The most pictures a second it was allowed to draw.
    pub cap: u32,
    /// Only this part of the game was measured, because somebody wanted that.
    pub test: bool,
    /// The seconds for which there were pictures.
    pub s: u32,
    pub avg: f64,
    /// What 99 of 100 pictures reach, and 999 of 1000.
    pub low: f64,
    pub low1: f64,
    pub hits: u32,
    /// The longest picture, in milliseconds.
    pub worst: u32,
    /// On average and at the most: degrees, watts, percent, gigabytes, and processor cores of the seat.
    pub temp: Option<(f64, f64)>,
    pub watt: Option<(f64, f64)>,
    pub load: Option<(f64, f64)>,
    pub vram: Option<(f64, f64)>,
    pub cores: Option<(f64, f64)>,
    /// What stood out whenever it stuttered. None: it hardly did, or nobody could tell.
    pub why: Option<Why>,
    /// Only in the report itself and not in the list of them.
    #[serde(skip_serializing_if = "Line::is_empty")]
    pub line: Line,
}

pub struct Plays {
    dir: PathBuf,
    /// The one that ended last is the last one.
    all: Mutex<Vec<Report>>,
    /// What somebody wants to have measured: the seat, and for how many seconds. Zero calls it off.
    wishes: Mutex<HashMap<String, u32>>,
    over: AtomicBool,
}

impl Plays {
    pub fn load(dir: PathBuf) -> Plays {
        let mut all: Vec<Report> = Vec::new();
        for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = file.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let text = util::read(&path, 1 << 16).unwrap_or_default();
            match serde_json::from_str::<Report>(&text) {
                Ok(r) if path == dir.join(name(r.id)) => all.push(r),
                // Left where it is. Nobody misses the numbers of one evening enough to stop the board for it.
                _ => crate::log!("{} is no report", path.display()),
            }
        }
        all.sort_by_key(|r| (r.end, r.id));
        Plays {
            dir,
            all: Mutex::new(all),
            wishes: Mutex::default(),
            over: AtomicBool::new(false),
        }
    }

    pub fn show(&self, hub: &Hub) {
        let brief = |r: &Report| Report {
            line: Line::default(),
            ..r.clone()
        };
        let list: Vec<Report> = lock(&self.all).iter().rev().map(brief).collect();
        hub.put("plays", &list);
    }

    pub fn get(&self, id: i64) -> Option<Report> {
        lock(&self.all).iter().find(|r| r.id == id).cloned()
    }

    /// Keeps a report, under a number that no other one has.
    fn add(&self, mut r: Report) -> Report {
        let mut all = lock(&self.all);
        while all.iter().any(|x| x.id == r.id) {
            r.id += 1;
        }
        let text = serde_json::to_vec(&r).unwrap_or_default();
        let saved = fs::create_dir_all(&self.dir)
            .and_then(|()| util::write_atomic(&self.dir.join(name(r.id)), &text, 0o600));
        if let Err(e) = saved {
            crate::log!(
                "the report on {} is only kept until the board ends: {e}",
                r.n
            );
        }
        all.push(r.clone());
        all.sort_by_key(|r| (r.end, r.id));
        let old = all.len().saturating_sub(MOST);
        for r in all.drain(..old) {
            self.remove(r.id);
        }
        r
    }

    pub fn forget(&self, id: i64) -> bool {
        let mut all = lock(&self.all);
        let had = all.len();
        all.retain(|r| r.id != id);
        self.remove(id);
        all.len() < had
    }

    fn remove(&self, id: i64) {
        match fs::remove_file(self.dir.join(name(id))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                crate::log!("an old report cannot be removed: {e}");
            }
            _ => {}
        }
    }

    pub fn measure(&self, seat: &str, seconds: u32) {
        lock(&self.wishes).insert(seat.into(), seconds);
    }

    /// Whoever ends the board waits until the last report is written, but not forever.
    pub fn finish(&self, limit: Duration) {
        let start = Instant::now();
        while !self.over.load(Ordering::SeqCst) && start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn name(id: i64) -> String {
    format!("{id}.json")
}

// ------------------------------------------------------------------ counting

/// An average, and the highest value.
#[derive(Default)]
struct Mean {
    sum: f64,
    n: u32,
    most: f64,
}

impl Mean {
    fn add(&mut self, v: f64) {
        self.sum += v;
        self.n += 1;
        self.most = self.most.max(v);
    }

    fn get(&self) -> Option<(f64, f64)> {
        (self.n > 0).then(|| (tenth(self.sum / f64::from(self.n)), tenth(self.most)))
    }
}

/// A play as it goes on, or the part of it that is measured.
#[derive(Default)]
struct Take {
    seat: String,
    name: String,
    entry: Option<u32>,
    /// Since when the game runs. 0: something draws that is no game.
    since: i64,
    start: i64,
    end: i64,
    programs: Vec<(String, Stats)>,
    dev: Vec<String>,
    /// Width, height and limit of the frame rate, and how often it was that. Another device in the middle of it changes them.
    screen: BTreeMap<(u32, u32, u32), u32>,
    temp: Mean,
    watt: Mean,
    load: Mean,
    vram: Mean,
    cores: Mean,
    watch: Watch,
}

/// What the program in front has drawn since the last look.
struct Front {
    /// Its place in the list of programs.
    i: usize,
    times: Vec<f32>,
    /// Which of these were hitches.
    hits: Vec<usize>,
}

impl Front {
    fn fps(&self) -> f64 {
        rate(&self.times)
    }
}

fn rate(times: &[f32]) -> f64 {
    let ms: f64 = times.iter().copied().map(f64::from).sum();
    if ms > 0.0 {
        times.len() as f64 / ms * 1000.0
    } else {
        0.0
    }
}

impl Take {
    /// Counts what was drawn. The one in front is the program that began last of all that draw at a decent rate: a
    /// launcher comes before its game and may go on behind it.
    fn add(&mut self, drawn: Vec<Drawn>) -> Option<Front> {
        let mut front: Option<Front> = None;
        for d in drawn {
            let i = match self.programs.iter().position(|p| p.0 == d.program) {
                Some(i) => i,
                None if self.programs.len() < PROGRAMS => {
                    self.programs.push((d.program, Stats::default()));
                    self.programs.len() - 1
                }
                None => continue,
            };
            let mut hits = Vec::new();
            for (n, ms) in d.times.iter().enumerate() {
                if self.programs[i].1.add(*ms) {
                    hits.push(n);
                }
            }
            if rate(&d.times) >= FRONT && front.as_ref().is_none_or(|f| f.i <= i) {
                let times = d.times;
                front = Some(Front { i, times, hits });
            }
        }
        front
    }

    /// The program all of this is about: the one that has drawn the longest. If two have, the one that began last.
    fn main(&self) -> Option<&(String, Stats)> {
        let all = || {
            let decent = |p: &&(String, Stats)| p.1.average() >= FRONT;
            self.programs.iter().filter(decent)
        };
        let most = all().map(|p| p.1.seconds()).fold(0.0, f64::max);
        all().rfind(|p| p.1.seconds() >= most * 0.8)
    }

    fn seconds(&self) -> f64 {
        self.main().map_or(0.0, |p| p.1.seconds())
    }

    /// None: too little was drawn to say anything.
    fn report(&self, least: f64, test: bool) -> Option<Report> {
        let (program, s) = self.main().filter(|p| p.1.seconds() >= least)?;
        let most = self.screen.iter().max_by_key(|x| x.1);
        let (w, h, cap) = most.map_or((0, 0, 0), |x| *x.0);
        Some(Report {
            id: self.start,
            end: self.end,
            seat: self.seat.clone(),
            n: self.name.clone(),
            g: self.entry,
            p: program.clone(),
            dev: self.dev.clone(),
            w,
            h,
            cap,
            test,
            s: s.seconds().round() as u32,
            avg: tenth(s.average()),
            low: tenth(s.low(0.01)),
            low1: tenth(s.low(0.001)),
            hits: s.hits(),
            worst: s.worst().round() as u32,
            temp: self.temp.get(),
            watt: self.watt.get(),
            load: self.load.get(),
            vram: self.vram.get(),
            cores: self.cores.get(),
            // Those of a launcher in front of the game are not in the number the report has.
            why: self.watch.why().map(|w| Why {
                hits: w.hits.min(s.hits()),
                ..w
            }),
            line: s.line(),
        })
    }
}

// ------------------------------------------------------------------ watching

/// What the page shows of a seat while it is played.
#[derive(Serialize, Default)]
struct Live {
    /// Why there are no numbers: `off`, `idle`, `own` or `wait`. Empty if there are.
    why: &'static str,
    n: String,
    g: Option<u32>,
    since: i64,
    fps: f64,
    /// All of these since the play began.
    avg: f64,
    low: f64,
    hits: u32,
    worst: u32,
    cap: u32,
    /// Another number with every look that found something. Two looks can find the same.
    k: u64,
    /// The pictures since the last look, in tenths of a millisecond, and the places of the hitches among them.
    t: Vec<u32>,
    x: Vec<usize>,
    /// Who else works most at the moment, and with how many cores. None: nobody does to speak of.
    by: Option<(String, f64)>,
    test: Option<TestView>,
}

#[derive(Serialize)]
struct TestView {
    /// Seconds until it begins.
    wait: u64,
    /// So much is still to be measured.
    left: u32,
}

/// So many pictures go to the page at most. A loading screen can have thousands a second.
const SENT: usize = 1000;

struct Test {
    from: Instant,
    seconds: u32,
    take: Take,
    /// When it last got a picture.
    fed: Instant,
}

#[derive(Default)]
struct Follow {
    recorder: Recorder,
    play: Option<Play>,
    test: Option<Test>,
    told: Told,
    /// Somebody else has written what MangoHud is to do.
    own: bool,
    cap: u32,
    k: u64,
    /// What the log was told last.
    trouble: String,
}

/// What the programs of the seat were told to do and do not do yet: how often, and when last.
#[derive(Default)]
struct Told {
    on: bool,
    times: u32,
    last: Option<Instant>,
}

struct Play {
    take: Take,
    /// Since when there has been nothing to count.
    idle: Option<Instant>,
}

/// The game is over.
const OVER: Duration = Duration::from_secs(10);
/// Something that is no game does not draw any more.
const GONE: Duration = Duration::from_secs(30);
/// The game goes on, but nobody watches or it draws nothing.
const LEFT: Duration = Duration::from_secs(300);

pub fn watch(app: &Arc<App>) {
    let mut all: HashMap<String, Follow> = HashMap::new();
    let mut crowd = Crowd::default();
    app.plays.show(&app.hub);
    loop {
        let on = app.store.get(|c| !c.unmeasured);
        let views = app.seats.views();
        all.retain(|n, f| {
            let there = views.iter().any(|v| v.n == *n);
            if !there {
                f.end(app);
            }
            there
        });
        // Sixty files to read, so only while there is something to compare them with.
        let others = if all.values().any(|f| f.play.is_some()) {
            crowd.look(app)
        } else {
            crowd.rest();
            Others::default()
        };
        let mut live = BTreeMap::new();
        for v in &views {
            let f = all.entry(v.n.clone()).or_default();
            live.insert(&v.n, f.look(app, v, on, &others));
        }
        app.hub.put("fps", &live);
        let busy = views.iter().any(|v| !v.streams.is_empty())
            || all.values().any(|f| f.play.is_some() || f.test.is_some());
        let long = Duration::from_secs(if busy { 3 } else { 10 });
        if !app.hub.rest(Duration::from_secs(1), long) {
            all.values_mut().for_each(|f| f.end(app));
            app.plays.over.store(true, Ordering::SeqCst);
            return;
        }
    }
}

impl Follow {
    fn look(&mut self, app: &Arc<App>, v: &SeatView, on: bool, others: &Others) -> Live {
        let nothing = |why| Live {
            why,
            ..Live::default()
        };
        let seat = (v.state == "running").then(|| app.seats.open(&v.n));
        let Some(Ok(seat)) = seat else {
            self.end(app);
            self.recorder = Recorder::default();
            return nothing(if on { "idle" } else { "off" });
        };
        let playing = !v.streams.is_empty();
        let drawn = match self.switch(&seat, playing, on) {
            Ok(()) => self.recorder.look(&seat),
            Err(e) => Err(e),
        };
        let drawn = drawn.unwrap_or_else(|e| {
            let text = e.to_string();
            if self.trouble != text {
                crate::log!("{}: its frame times cannot be read: {text}", v.n);
                self.trouble = text;
            }
            Vec::new()
        });
        // What nobody has seen does not count.
        let drawn = if playing { drawn } else { Vec::new() };
        let front = self.count(app, v, drawn, others);
        let mut live = match (&self.play, on, playing) {
            (_, false, _) => nothing("off"),
            (Some(p), _, true) => self.live(app, p, front),
            (_, _, false) => nothing("idle"),
            _ if self.own => nothing("own"),
            _ => nothing("wait"),
        };
        live.cap = self.cap;
        if live.why.is_empty() {
            live.by = crowd::busiest(others, &v.label).map(|(n, c)| (n.clone(), tenth(*c)));
        }
        live.test = self.test.as_ref().map(|t| TestView {
            wait: t.from.saturating_duration_since(Instant::now()).as_secs(),
            left: t.seconds.saturating_sub(t.take.seconds() as u32),
        });
        live
    }

    /// Sees to it that the programs write, for as long as somebody watches. Whenever a device connects, polyseat-fps
    /// undoes it.
    fn switch(&mut self, seat: &seatio::Seat, playing: bool, on: bool) -> std::io::Result<()> {
        let now = seat.timing()?;
        self.own = now.is_none();
        self.cap = now.map_or(0, |n| n.limit);
        let Some(now) = now else { return Ok(()) };
        if now.on == on || on && !playing || self.told.on != on {
            self.told = Told {
                on,
                ..Told::default()
            };
        }
        if now.on == on || on && !playing {
            return Ok(());
        }
        // Three times are enough: whatever keeps it from happening will do so again.
        let again = Duration::from_secs(5);
        let told = &mut self.told;
        if told.times < 3 && told.last.is_none_or(|t| t.elapsed() >= again) {
            told.times += 1;
            told.last = Some(Instant::now());
            seat.record(on)?;
        }
        self.own = self.told.times >= 3;
        Ok(())
    }

    /// Puts what was drawn where it belongs, and ends what is over.
    fn count(
        &mut self,
        app: &Arc<App>,
        v: &SeatView,
        drawn: Vec<Drawn>,
        others: &Others,
    ) -> Option<Front> {
        let since = v.game.as_ref().map_or(0, |g| g.since);
        if let Some(p) = &mut self.play {
            if p.take.since == 0 && since != 0 {
                // Something of it has drawn before the game was there.
                p.take.since = since;
            }
            if since != 0 && p.take.since != since {
                self.end(app);
            }
        }
        // The game that is measured is over. What draws now is something else.
        let after = self.play.as_ref().is_some_and(|p| p.take.since != since);
        let drawn = if after { Vec::new() } else { drawn };
        if self.play.is_none() && drawn.iter().any(|d| rate(&d.times) >= FRONT) {
            self.play = Some(Play {
                take: Take {
                    seat: v.n.clone(),
                    since,
                    start: util::now(),
                    ..Take::default()
                },
                idle: None,
            });
        }
        let cap = self.cap;
        let front = self.play.as_mut().and_then(|p| {
            let front = p.take.add(drawn);
            if let Some(f) = &front {
                p.idle = None;
                let program = p.take.programs[f.i].0.clone();
                p.take.about(app, v, &program, cap);
                p.take.compare(app, v, f, others);
            } else {
                p.idle.get_or_insert_with(Instant::now);
            }
            front
        });
        self.test(app, v, front.as_ref(), others);
        let limit = match since {
            _ if after => OVER,
            0 => GONE,
            _ => LEFT,
        };
        let idle = |p: &Play| p.idle.is_some_and(|t| t.elapsed() >= limit);
        if self.play.as_ref().is_some_and(idle) {
            self.end(app);
        }
        front
    }

    fn live(&self, app: &App, p: &Play, front: Option<Front>) -> Live {
        let mut live = Live {
            n: p.take.name.clone(),
            g: p.take.entry,
            since: p.take.start,
            k: self.k,
            ..Live::default()
        };
        if let Some((_, s)) = p.take.main() {
            live.avg = tenth(s.average());
            live.low = tenth(s.low(0.01));
            live.hits = s.hits();
            live.worst = s.worst().round() as u32;
        }
        if let Some(f) = front {
            live.fps = tenth(f.fps());
            if app.hub.watched() {
                let skip = f.times.len().saturating_sub(SENT);
                let tenths = |ms: &f32| (ms * 10.0).round() as u32;
                live.t = f.times[skip..].iter().map(tenths).collect();
                live.x = f.hits.iter().filter_map(|i| i.checked_sub(skip)).collect();
            }
        }
        live
    }

    /// The part of a play that somebody wants to have by itself.
    fn test(&mut self, app: &Arc<App>, v: &SeatView, front: Option<&Front>, others: &Others) {
        self.k += u64::from(front.is_some());
        let now = Instant::now();
        if let Some(seconds) = lock(&app.plays.wishes).remove(&v.n) {
            self.test = (seconds > 0).then(|| Test {
                from: now + HANDS,
                seconds,
                take: Take {
                    seat: v.n.clone(),
                    ..Take::default()
                },
                fed: now + HANDS,
            });
        }
        let Some(t) = self.test.as_mut().filter(|t| t.from <= now) else {
            return;
        };
        if let (Some(f), Some(p)) = (front, &self.play) {
            let program = &p.take.programs[f.i].0;
            t.fed = now;
            if t.take.start == 0 {
                t.take.start = util::now();
            }
            // To the picture, however many of them this look has found.
            let mut left = f64::from(t.seconds) * 1000.0 - t.take.seconds() * 1000.0;
            let part = f.times.iter().take_while(|ms| {
                let more = left > 0.0;
                left -= f64::from(**ms);
                more
            });
            let part = t.take.add(vec![Drawn {
                program: program.clone(),
                run: String::new(),
                times: part.copied().collect(),
            }]);
            t.take.about(app, v, program, self.cap);
            if let Some(part) = part {
                t.take.compare(app, v, &part, others);
            }
        }
        let done = t.take.seconds() >= f64::from(t.seconds) - 0.5;
        if done || t.fed.elapsed() >= GONE {
            let Some(t) = self.test.take() else { return };
            match t.take.report(10.0, true) {
                Some(r) => keep(app, r),
                None => crate::log!("{}: there was nothing to measure", v.n),
            }
        }
    }

    fn end(&mut self, app: &Arc<App>) {
        self.test = None;
        if let Some(r) = self.play.take().and_then(|p| p.take.report(SHORT, false)) {
            keep(app, r);
        }
    }
}

impl Take {
    /// What else there is to know while it goes on.
    fn about(&mut self, app: &App, v: &SeatView, program: &str, cap: u32) {
        self.end = util::now();
        let (w, h) = v.out.as_ref().map_or((0, 0), |o| (o.w, o.h));
        *self.screen.entry((w, h, cap)).or_default() += 1;
        (self.name, self.entry) = called(v.game.as_ref(), program, &self.name, self.entry);
        for name in v.streams.iter().filter_map(|id| Some(app.device(id)?.name)) {
            if !self.dev.contains(&name) {
                self.dev.push(name);
            }
        }
        let play = app.play.look();
        // In a session on the graphics of the processor these numbers would be about something else.
        if play.state == State::Running && play.gpu != "intel" {
            let g = lock(&app.card);
            if g.ok {
                self.temp.add(f64::from(g.temp));
                self.watt.add(f64::from(g.watt));
                self.load.add(f64::from(g.load));
                self.vram.add(g.vram);
            }
        }
        if let Some(c) = v.cores {
            self.cores.add(c);
        }
    }

    /// Puts what the program has drawn beside what everybody else has done meanwhile.
    fn compare(&mut self, app: &App, v: &SeatView, front: &Front, others: &Others) {
        let g = lock(&app.card);
        let nvidia = app.play.look().gpu != "intel" && g.ok && g.total > 0.0;
        self.watch.add(&Look {
            seconds: front.times.iter().copied().map(f64::from).sum::<f64>() / 1000.0,
            hits: front.hits.len() as u32,
            seat: &v.label,
            others,
            vram: if nvidia { g.vram / g.total } else { 0.0 },
        });
    }
}

/// The game's name, or that of the program as long as there is no game. A name stays when the game is over.
fn called(
    game: Option<&GameView>,
    program: &str,
    name: &str,
    entry: Option<u32>,
) -> (String, Option<u32>) {
    match game {
        Some(g) => (g.n.clone(), g.g),
        None if name.is_empty() => (program.into(), None),
        None => (name.into(), entry),
    }
}

/// Puts a report to the others and tells whoever wants to know.
fn keep(app: &Arc<App>, r: Report) {
    let r = app.plays.add(r);
    app.plays.show(&app.hub);
    crate::log!(
        "{} in {}: {} s, {} fps, {} hitches",
        r.n,
        r.seat,
        r.s,
        r.avg,
        r.hits
    );
    let wanted = app.store.get(|c| c.notify.report) && (r.test || r.s >= LONG);
    if wanted && !app.hub.watched() {
        let (t, b) = words(&r);
        app.page(Note {
            k: "report",
            t,
            b,
            u: "plays",
            a: vec![],
            ttl: 6 * 3600,
            urgent: false,
        });
    }
}

/// "GTA VI lief mit 97 FPS", and what else there is to say.
fn words(r: &Report) -> (String, String) {
    let whole = |x: f64| x.round() as u32;
    let time = match r.s {
        s if s < 90 => format!("{s} Sekunden"),
        s if s < 3570 => format!("{} Minuten", (s + 30) / 60),
        s => format!("{}:{:02} Stunden", (s + 30) / 3600, (s + 30) / 60 % 60),
    };
    let place = match &r.dev[..] {
        [] => String::new(),
        [one] => format!(" am {one}"),
        all => format!(" am {}", all.join(" und am ")),
    };
    let hits = match r.hits {
        0 => "kein Ruckler".into(),
        1 => "ein Ruckler".into(),
        n => format!("{n} Ruckler"),
    };
    let why = match &r.why {
        Some(w) if w.k == "who" => format!(" Auffällig oft rechnete dabei {}.", w.n),
        Some(w) if w.k == "cpu" => {
            format!(" Der Prozessor war oft voll, am meisten rechnete {}.", w.n)
        }
        _ => String::new(),
    };
    (
        format!("{} lief mit {} FPS", r.n, whole(r.avg)),
        format!(
            "{time}{place}, in den langsamsten Momenten {} FPS, {hits}.{why}",
            whole(r.low)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(program: &str, ms: f32, seconds: f32) -> Drawn {
        Drawn {
            program: program.into(),
            run: String::new(),
            times: vec![ms; (seconds * 1000.0 / ms) as usize],
        }
    }

    #[test]
    fn a_launcher_and_its_game() {
        let mut t = Take::default();
        // First the launcher alone, then its game over it, and in between a moment without either.
        assert_eq!(
            t.add(vec![drawn("Launcher", 16.0, 60.0)]).map(|f| f.i),
            Some(0)
        );
        assert!(t.add(vec![]).is_none());
        let both = || vec![drawn("GTA6", 10.0, 20.0), drawn("Launcher", 16.0, 20.0)];
        for _ in 0..20 {
            let f = t.add(both()).unwrap();
            assert_eq!((f.i, f.fps().round()), (1, 100.0));
        }
        // It has drawn a little longer, and still it is not what somebody played.
        assert_eq!(t.main().unwrap().0, "GTA6");
        assert_eq!(t.report(60.0, false).unwrap().avg, 100.0);
        // A window with a cursor that blinks is nothing in front of anything.
        assert!(t.add(vec![drawn("Login", 500.0, 20.0)]).is_none());
        for _ in 0..100 {
            t.add(vec![drawn("Login", 500.0, 20.0)]);
        }
        assert_eq!(t.main().unwrap().0, "GTA6");
        // However many programs somebody starts.
        for i in 0..50 {
            t.add(vec![drawn(&format!("x{i}"), 10.0, 1.0)]);
        }
        assert_eq!(t.programs.len(), PROGRAMS);
    }

    #[test]
    fn too_short_for_a_report() {
        let mut t = Take::default();
        assert_eq!(t.report(0.0, false), None);
        t.add(vec![drawn("a", 10.0, 59.0)]);
        assert!(t.report(60.0, false).is_none() && t.report(10.0, true).unwrap().test);
    }

    #[test]
    fn a_report_says_everything() {
        let mut t = Take {
            seat: "seat1".into(),
            name: "GTA VI".into(),
            entry: Some(7),
            start: 1000,
            end: 1100,
            dev: vec!["Tablet".into()],
            // For a while it was on another device.
            screen: BTreeMap::from([((2960, 1848, 120), 90), ((3840, 2160, 60), 10)]),
            ..Take::default()
        };
        let mut d = drawn("GTA6", 10.0, 100.0);
        d.times[5000] = 80.0;
        t.add(vec![d]);
        t.temp.add(60.0);
        t.temp.add(71.0);
        let r = t.report(60.0, false).unwrap();
        assert_eq!(
            (r.id, r.end, r.s, r.hits, r.worst),
            (1000, 1100, 100, 1, 80)
        );
        assert_eq!((r.w, r.h, r.cap), (2960, 1848, 120));
        assert_eq!(
            (r.n.as_str(), r.p.as_str(), r.g),
            ("GTA VI", "GTA6", Some(7))
        );
        assert_eq!((r.temp, r.watt), (Some((65.5, 71.0)), None));
        assert_eq!(r.line.avg.len(), 100);
        // As it goes over the wire and comes back from the flash drive.
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Report>(&text).unwrap(), r);
        assert_eq!(
            words(&r),
            (
                "GTA VI lief mit 100 FPS".into(),
                "2 Minuten am Tablet, in den langsamsten Momenten 100 FPS, ein Ruckler.".into()
            )
        );
        let two = Report {
            s: 4000,
            dev: vec!["Tablet".into(), "Shield".into()],
            hits: 12,
            low: 61.4,
            why: Some(Why {
                k: "who".into(),
                n: "»medien«".into(),
                ..Why::default()
            }),
            ..r
        };
        assert_eq!(
            words(&two).1,
            "1:07 Stunden am Tablet und am Shield, in den langsamsten Momenten 61 FPS, 12 Ruckler. Auffällig oft rechnete dabei »medien«."
        );
    }

    #[test]
    fn reports_are_kept() {
        let dir = std::env::temp_dir().join(format!("board-plays-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let report = |id| Report {
            id,
            n: "x".into(),
            line: Line {
                s: 1.0,
                avg: vec![60],
                low: vec![50],
            },
            ..Report::default()
        };
        let p = Plays::load(dir.clone());
        // Two that began in the same second.
        assert_eq!((p.add(report(5)).id, p.add(report(5)).id), (5, 6));
        assert!(p.forget(5) && !p.forget(5));
        for i in 0..MOST as i64 {
            p.add(report(100 + i));
        }
        assert!(p.get(6).is_none() && p.get(100) == Some(report(100)));
        fs::write(dir.join("7.json"), "{broken").unwrap();
        fs::write(dir.join("8.json"), r#"{"id":9}"#).unwrap();
        fs::write(dir.join("notes.txt"), "mine").unwrap();
        let p = Plays::load(dir.clone());
        assert_eq!(lock(&p.all).len(), MOST);
        assert_eq!(p.get(159).unwrap().line.avg, [60]);
        assert!(dir.join("7.json").exists() && dir.join("notes.txt").exists());
        // The list goes to every page that opens, and has no lines in it.
        let hub = Hub::new();
        p.show(&hub);
        let list = hub.since(0).1;
        assert!(list.contains(r#""id":159"#) && !list.contains("line"));
        fs::remove_dir_all(&dir).unwrap();
        // Nothing there yet.
        assert!(lock(&Plays::load(dir).all).is_empty());
    }
}
