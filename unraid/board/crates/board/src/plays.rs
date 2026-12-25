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
use crate::calm;
use crate::crowd::{self, Crowd, Look, Others, Watch, Why};
use crate::film::{self, Film, Shot};
use crate::frames::{self, Line, Stats};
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
/// After so many seconds a game has shown how fast it can be.
const ENOUGH: f64 = 45.0;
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
    /// The most pictures a second it was allowed to draw, and how many the device gets. The first is 0 if it was started
    /// with a limit of its own: none of those here has any effect then.
    pub cap: u32,
    pub rate: u32,
    /// That was so for most of the time, and for some of it something else.
    pub mixed: bool,
    /// A limit that would let it run evenly, which it did not. None: it did, or nobody could tell.
    pub fit: Option<u32>,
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

impl Report {
    /// The limits that suit the device it was played on.
    pub fn steps(&self) -> Vec<u32> {
        steps(self.cap, self.rate)
    }
}

/// None of them, if they have no effect.
fn steps(cap: u32, rate: u32) -> Vec<u32> {
    frames::limits(rate).filter(|_| cap > 0).collect()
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

/// How something was to be seen: the size, the limit of the frame rate, and what it would be if it were only for Polyseat.
#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Screen {
    w: u32,
    h: u32,
    cap: u32,
    rate: u32,
}

/// A program, and what it has drawn.
#[derive(Default)]
struct Program {
    name: String,
    all: Stats,
    /// The same by where it was to be seen. Another device in the middle of a game changes that, and so does a limit.
    by: BTreeMap<Screen, Stats>,
    /// It was started with a limit of its own.
    bound: bool,
    film: Film,
}

impl Program {
    /// Where it was to be seen for most of the time.
    fn screen(&self) -> Option<(&Screen, &Stats)> {
        let longer = |a: &(_, &Stats), b: &(_, &Stats)| a.1.seconds().total_cmp(&b.1.seconds());
        self.by.iter().max_by(longer)
    }
}

/// The limit that would suit a program there, once there is enough to tell.
fn fit((on, s): (&Screen, &Stats)) -> Option<u32> {
    let enough = s.seconds() >= ENOUGH;
    enough.then(|| frames::fit(on.rate, on.cap, s))?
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
    programs: Vec<Program>,
    dev: Vec<String>,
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
    /// Which of these were hitches, and how long they took.
    hits: Vec<(usize, f32)>,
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
    fn add(&mut self, drawn: Vec<Drawn>, on: Screen) -> Option<Front> {
        let mut front: Option<Front> = None;
        for d in drawn {
            let i = match self.programs.iter().position(|p| p.name == d.program) {
                Some(i) => i,
                None if self.programs.len() < PROGRAMS => {
                    self.programs.push(Program {
                        name: d.program,
                        ..Program::default()
                    });
                    self.programs.len() - 1
                }
                None => continue,
            };
            let p = &mut self.programs[i];
            p.bound = d.bound;
            let cap = if d.bound { 0 } else { on.cap };
            let there = p.by.entry(Screen { cap, ..on }).or_default();
            let mut hits = Vec::new();
            for (n, ms) in d.times.iter().enumerate() {
                there.add(*ms);
                hits.extend(p.all.add(*ms).map(|ms| (n, ms)));
            }
            if rate(&d.times) >= FRONT && front.as_ref().is_none_or(|f| f.i <= i) {
                let times = d.times;
                front = Some(Front { i, times, hits });
            }
        }
        front
    }

    /// The program all of this is about: the one that has drawn the longest. If two have, the one that began last.
    fn main(&self) -> Option<&Program> {
        let all = || {
            let decent = |p: &&Program| p.all.average() >= FRONT;
            self.programs.iter().filter(decent)
        };
        let most = all().map(|p| p.all.seconds()).fold(0.0, f64::max);
        all().rfind(|p| p.all.seconds() >= most * 0.8)
    }

    fn seconds(&self) -> f64 {
        self.main().map_or(0.0, |p| p.all.seconds())
    }

    /// The report, and the pictures that belong to it. None: too little was drawn to say anything.
    fn report(&self, least: f64, test: bool) -> Option<(Report, &Film)> {
        let program = self.main().filter(|p| p.all.seconds() >= least)?;
        let (s, most) = (&program.all, program.screen()?);
        let Screen { w, h, cap, rate } = *most.0;
        let report = Report {
            id: self.start,
            end: self.end,
            seat: self.seat.clone(),
            n: self.name.clone(),
            g: self.entry,
            p: program.name.clone(),
            dev: self.dev.clone(),
            w,
            h,
            cap,
            rate,
            mixed: most.1.seconds() < s.seconds() * 0.95,
            fit: fit(most),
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
        };
        Some((report, &program.film))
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
    /// The limit just now, the one it would be without the owner's, which others there are, and which one would suit it.
    /// The first is 0, and there are no others, if the game was started with a limit of its own.
    cap: u32,
    rate: u32,
    steps: Vec<u32>,
    fit: Option<u32>,
    /// Another number with every look that found something. Two looks can find the same.
    k: u64,
    /// The pictures since the last look, in tenths of a millisecond, and the places of the hitches among them.
    t: Vec<u32>,
    x: Vec<usize>,
    /// Who else works most lately, with how many cores, and whether that one can be slowed down. None: nobody does to
    /// speak of.
    by: Option<(String, f64, bool)>,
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
    /// Since when nobody has watched.
    alone: Option<Instant>,
    /// Somebody else has written what MangoHud is to do.
    own: bool,
    cap: u32,
    rate: u32,
    k: u64,
    /// What the log was told last.
    trouble: String,
}

/// What the programs of a seat are to do.
#[derive(Default, Clone, Copy, PartialEq)]
struct Goal {
    /// Write down how long their pictures take.
    on: bool,
    /// Draw no more of them in a second than that. None: as Polyseat has it.
    limit: Option<u32>,
}

/// What they were told and do not do yet: how often, and when last.
#[derive(Default)]
struct Told {
    goal: Goal,
    times: u32,
    last: Option<Instant>,
}

struct Play {
    take: Take,
    /// Since when there has been nothing to count.
    idle: Option<Instant>,
}

/// Nobody has watched for so long that no program need write anything down. Whoever has lost the connection is back before
/// that, and with a new one everything begins anew anyway.
const ALONE: Duration = Duration::from_secs(10);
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
        let watched = |v: &SeatView| !v.streams.is_empty();
        let playing = |v: &SeatView| {
            let play = || all.get(&v.n).is_some_and(|f| f.play.is_some());
            watched(v) && (v.game.is_some() || play())
        };
        let (somebody, plays) = (views.iter().any(watched), views.iter().any(playing));
        app.calm.tend(app, somebody, plays);
        app.calm.show(&app.hub);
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
            app.calm.end(&app.paths);
            all.values_mut().for_each(|f| f.end(app));
            // Whatever is written from now on, nobody reads it.
            for v in &views {
                if let Some(f) = all.get_mut(&v.n) {
                    f.hush(app, v);
                }
            }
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
        self.alone = (!playing).then(|| self.alone.unwrap_or_else(Instant::now));
        let needed = on && self.alone.is_none_or(|t| t.elapsed() < ALONE);
        let game = v.game.as_ref().map(|g| g.n.as_str());
        let name = game.or(self.play.as_ref().map(|p| p.take.name.as_str()));
        let limit = name.and_then(|n| app.store.get(|c| c.limits.get(n).copied()));
        let drawn = match self.switch(&seat, playing, needed, limit) {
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
            (Some(p), _, true) => self.live(app, v, p, front),
            (_, _, false) => nothing("idle"),
            _ if self.own => nothing("own"),
            _ => nothing("wait"),
        };
        (live.cap, live.rate) = (self.cap, self.rate);
        if live.why.is_empty() {
            let main = self.play.as_ref().and_then(|p| p.take.main());
            if main.is_some_and(|p| p.bound) {
                live.cap = 0;
            }
            live.steps = steps(live.cap, live.rate);
            let by = crowd::busiest(&others.lately, &v.label);
            live.by = by.map(|(n, c)| (n.clone(), tenth(*c), calm::can(n)));
        }
        live.test = self.test.as_ref().map(|t| TestView {
            wait: t.from.saturating_duration_since(Instant::now()).as_secs(),
            left: t.seconds.saturating_sub(t.take.seconds() as u32),
        });
        live
    }

    /// Has the programs of a seat write nothing more. One that does not answer is about to end, and they end with it.
    fn hush(&mut self, app: &App, v: &SeatView) {
        if v.state == "running"
            && let Ok(seat) = app.seats.open(&v.n)
        {
            let _ = self.switch(&seat, false, false, None);
        }
    }

    /// Sees to it that the programs write, and that the game keeps to the limit its owner has given it, for as long as
    /// somebody watches. Whenever a device connects, polyseat-fps undoes both.
    fn switch(
        &mut self,
        seat: &seatio::Seat,
        playing: bool,
        on: bool,
        limit: Option<u32>,
    ) -> std::io::Result<()> {
        let now = seat.timing()?;
        self.own = now.is_none();
        (self.cap, self.rate) = now.map_or((0, 0), |n| (n.limit, n.rate));
        let Some(now) = now else { return Ok(()) };
        let is = Goal {
            on: now.on,
            limit: (now.limit != now.rate).then_some(now.limit),
        };
        let goal = if playing {
            let limit = limit.and_then(|l| frames::held(now.rate, l));
            Goal { on, limit }
        } else {
            Goal {
                on: on && is.on,
                ..is
            }
        };
        if is == goal || self.told.goal != goal {
            self.told = Told {
                goal,
                ..Told::default()
            };
        }
        if is == goal {
            return Ok(());
        }
        // Three times are enough: whatever keeps it from happening will do so again.
        let again = Duration::from_secs(5);
        let told = &mut self.told;
        if told.times < 3 && told.last.is_none_or(|t| t.elapsed() >= again) {
            told.times += 1;
            told.last = Some(Instant::now());
            seat.set_timing(goal.on, goal.limit)?;
        }
        self.own = is.on != goal.on && self.told.times >= 3;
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
        let screen = self.screen(v);
        let front = self.play.as_mut().and_then(|p| {
            let front = p.take.add(drawn, screen);
            if let Some(f) = &front {
                p.idle = None;
                let program = p.take.programs[f.i].name.clone();
                p.take.about(app, v, &program);
                p.take.compare(app, v, f, others);
            } else {
                p.idle.get_or_insert_with(Instant::now);
            }
            front
        });
        self.test(app, v, front.as_ref(), others);
        self.snap(app, v, others);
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

    fn screen(&self, v: &SeatView) -> Screen {
        let (w, h) = v.out.as_ref().map_or((0, 0), |o| (o.w, o.h));
        let (cap, rate) = (self.cap, self.rate);
        Screen { w, h, cap, rate }
    }

    /// Takes a picture of a game that has just stuttered.
    fn snap(&mut self, app: &App, v: &SeatView, others: &Others) {
        let takes = self.play.iter_mut().map(|p| &mut p.take);
        let mut films: Vec<&mut Film> = takes
            .chain(self.test.iter_mut().map(|t| &mut t.take))
            .flat_map(|t| t.programs.iter_mut().map(|p| &mut p.film))
            .filter(|f| f.due.is_some())
            .collect();
        if films.is_empty() {
            return;
        }
        let jpeg = if app.store.get(|c| c.unseen) {
            None
        } else {
            // Without one the next hitch gets its chance. Whatever is wrong with the seat, others say it.
            let jpeg = app.cameras.glimpse(app, &v.n, film::WIDTH);
            jpeg.ok().map(|j| util::b64(&j))
        };
        for f in &mut films {
            let (Some((at, ms)), Some(jpeg)) = (f.due.take(), &jpeg) else {
                continue;
            };
            f.add(Shot {
                at,
                ms,
                by: crowd::busiest(&others.cores, &v.label).map(|b| b.0.clone()),
                jpeg: jpeg.clone(),
            });
        }
    }

    fn live(&self, app: &App, v: &SeatView, p: &Play, front: Option<Front>) -> Live {
        let mut live = Live {
            n: p.take.name.clone(),
            g: p.take.entry,
            since: p.take.start,
            k: self.k,
            ..Live::default()
        };
        if let Some(main) = p.take.main() {
            let s = &main.all;
            live.avg = tenth(s.average());
            live.low = tenth(s.low(0.01));
            live.hits = s.hits();
            live.worst = s.worst().round() as u32;
            live.fit = main.by.get_key_value(&self.screen(v)).and_then(fit);
        }
        if let Some(f) = front {
            live.fps = tenth(f.fps());
            if app.hub.watched() {
                let skip = f.times.len().saturating_sub(SENT);
                let tenths = |ms: &f32| (ms * 10.0).round() as u32;
                live.t = f.times[skip..].iter().map(tenths).collect();
                let hits = f.hits.iter();
                live.x = hits.filter_map(|h| h.0.checked_sub(skip)).collect();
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
        let screen = self.screen(v);
        let Some(t) = self.test.as_mut().filter(|t| t.from <= now) else {
            return;
        };
        if let (Some(f), Some(p)) = (front, &self.play) {
            let program = &p.take.programs[f.i].name;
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
            let part = Drawn {
                program: program.clone(),
                run: String::new(),
                bound: p.take.programs[f.i].bound,
                times: part.copied().collect(),
            };
            let part = t.take.add(vec![part], screen);
            t.take.about(app, v, program);
            if let Some(part) = part {
                t.take.compare(app, v, &part, others);
            }
        }
        let done = t.take.seconds() >= f64::from(t.seconds) - 0.5;
        if done || t.fed.elapsed() >= GONE {
            let Some(t) = self.test.take() else { return };
            match t.take.report(10.0, true) {
                Some((r, film)) => keep(app, r, film),
                None => crate::log!("{}: there was nothing to measure", v.n),
            }
        }
    }

    fn end(&mut self, app: &Arc<App>) {
        self.test = None;
        let Some(p) = self.play.take() else { return };
        if let Some((r, film)) = p.take.report(SHORT, false) {
            keep(app, r, film);
        }
    }
}

impl Take {
    /// What else there is to know while it goes on.
    fn about(&mut self, app: &App, v: &SeatView, program: &str) {
        self.end = util::now();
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
        if let Some((i, ms)) = front.hits.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
            let p = &mut self.programs[front.i];
            let since: f64 = front.times[i + 1..].iter().copied().map(f64::from).sum();
            p.film.stuttered(p.all.seconds() - since / 1000.0, *ms);
        }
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
fn keep(app: &Arc<App>, r: Report, film: &Film) {
    let r = app.plays.add(r);
    app.album.keep(r.id, film);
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
    let fit = match r.fit {
        Some(fps) => format!(" Mit einer Grenze von {fps} FPS liefe es wohl ruhiger."),
        None => String::new(),
    };
    (
        format!("{} lief mit {} FPS", r.n, whole(r.avg)),
        format!(
            "{time}{place}, in den langsamsten Momenten {} FPS, {hits}.{why}{fit}",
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
            bound: false,
            times: vec![ms; (seconds * 1000.0 / ms) as usize],
        }
    }

    const TABLET: Screen = Screen {
        w: 2960,
        h: 1848,
        cap: 120,
        rate: 120,
    };

    #[test]
    fn a_launcher_and_its_game() {
        let mut t = Take::default();
        let add = |t: &mut Take, all| t.add(all, TABLET).map(|f| (f.i, f.fps().round()));
        // First the launcher alone, then its game over it, and in between a moment without either.
        let first = add(&mut t, vec![drawn("Launcher", 20.0, 60.0)]);
        assert_eq!(first, Some((0, 50.0)));
        assert_eq!(add(&mut t, vec![]), None);
        let both = || vec![drawn("GTA6", 10.0, 20.0), drawn("Launcher", 16.0, 20.0)];
        for _ in 0..20 {
            assert_eq!(add(&mut t, both()), Some((1, 100.0)));
        }
        // It has drawn a little longer, and still it is not what somebody played.
        assert_eq!(t.main().unwrap().name, "GTA6");
        assert_eq!(t.report(60.0, false).unwrap().0.avg, 100.0);
        // A window with a cursor that blinks is nothing in front of anything.
        for _ in 0..100 {
            assert_eq!(add(&mut t, vec![drawn("Login", 500.0, 20.0)]), None);
        }
        assert_eq!(t.main().unwrap().name, "GTA6");
        // However many programs somebody starts.
        for i in 0..50 {
            add(&mut t, vec![drawn(&format!("x{i}"), 10.0, 1.0)]);
        }
        assert_eq!(t.programs.len(), PROGRAMS);
    }

    #[test]
    fn too_short_for_a_report() {
        let mut t = Take::default();
        assert!(t.report(0.0, false).is_none());
        t.add(vec![drawn("a", 10.0, 59.0)], TABLET);
        assert!(t.report(60.0, false).is_none() && t.report(10.0, true).unwrap().0.test);
    }

    #[test]
    fn the_limit_that_suits_it() {
        let shield = Screen {
            w: 3840,
            h: 2160,
            ..TABLET
        };
        let mut t = Take::default();
        // On the tablet it does not get to 120, and in its slow moments it makes 62.
        let uneven = |seconds: f32| {
            let mut d = drawn("GTA6", 10.0, seconds);
            d.times.iter_mut().step_by(20).for_each(|ms| *ms = 16.0);
            vec![d]
        };
        t.add(uneven(20.0), TABLET);
        assert_eq!(t.report(10.0, true).unwrap().0.fit, None, "too early");
        t.add(uneven(40.0), TABLET);
        let r = t.report(60.0, false).unwrap().0;
        assert_eq!((r.cap, r.rate, r.fit, r.mixed), (120, 120, Some(60), false));
        // Then for longer with that limit, and it keeps to it.
        let less = Screen { cap: 60, ..TABLET };
        t.add(vec![drawn("GTA6", 16.67, 100.0)], less);
        let r = t.report(60.0, false).unwrap().0;
        assert_eq!((r.cap, r.rate, r.fit, r.mixed), (60, 120, None, true));
        // And for even longer where it is slower.
        let mut d = drawn("GTA6", 20.0, 300.0);
        d.times.iter_mut().step_by(10).for_each(|ms| *ms = 32.0);
        t.add(vec![d], shield);
        let r = t.report(60.0, false).unwrap().0;
        assert_eq!((r.w, r.cap, r.fit), (3840, 120, Some(30)));
        assert_eq!(r.steps(), [60, 40, 30]);
        // It does not care about any of them if it has its own.
        let mut t = Take::default();
        let mut d = uneven(100.0);
        d[0].bound = true;
        t.add(d, TABLET);
        let r = t.report(60.0, false).unwrap().0;
        assert_eq!((r.cap, r.rate, r.fit, r.steps()), (0, 120, None, vec![]));
    }

    #[test]
    fn when_it_stuttered() {
        let mut t = Take::default();
        t.add(vec![drawn("GTA6", 10.0, 30.0)], TABLET);
        let mut d = drawn("GTA6", 10.0, 3.0);
        (d.times[50], d.times[100]) = (70.0, 90.0);
        let f = t.add(vec![d], TABLET).unwrap();
        assert_eq!(f.hits, [(50, 70.0), (100, 90.0)]);
        // A picture that took almost a second is only known as one when the next one is there.
        assert!(t.add(vec![drawn("GTA6", 950.0, 1.0)], TABLET).is_none());
        let f = t.add(vec![drawn("GTA6", 10.0, 1.0)], TABLET).unwrap();
        assert_eq!(f.hits, [(0, 950.0)]);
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
            ..Take::default()
        };
        let mut d = drawn("GTA6", 10.0, 90.0);
        d.times[5000] = 80.0;
        t.add(vec![d], TABLET);
        // For a while it was on another device.
        let shield = Screen {
            w: 3840,
            h: 2160,
            cap: 60,
            rate: 60,
        };
        t.add(vec![drawn("GTA6", 10.0, 10.0)], shield);
        t.temp.add(60.0);
        t.temp.add(71.0);
        let r = t.report(60.0, false).unwrap().0;
        assert_eq!(
            (r.id, r.end, r.s, r.hits, r.worst),
            (1000, 1100, 100, 1, 80)
        );
        assert_eq!((r.w, r.h, r.cap, r.mixed), (2960, 1848, 120, true));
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
            fit: Some(60),
            why: Some(Why {
                k: "who".into(),
                n: "»medien«".into(),
                ..Why::default()
            }),
            ..r
        };
        assert_eq!(
            words(&two).1,
            "1:07 Stunden am Tablet und am Shield, in den langsamsten Momenten 61 FPS, 12 Ruckler. Auffällig oft rechnete dabei »medien«. Mit einer Grenze von 60 FPS liefe es wohl ruhiger."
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
