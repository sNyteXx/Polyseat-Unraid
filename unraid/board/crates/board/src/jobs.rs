//! What takes a while: bringing Polyseat up, sending a seat to a screen, handing the card to the virtual machine. One at
//! a time, step by step, and every phone sees the same steps.

use std::fmt;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::app::{App, Note};
use crate::config::{Device, Open};
use crate::devices::{Goal, Told};
use crate::games::{self, Game, Shelf};
use crate::play::{self, State, Tail, start_mark, stop_mark};
use crate::seats::{AppView, DESKTOPS, SUNSHINE, SeatView};
use crate::util::{self, lock, read};
use crate::watch;
use crate::words::{self, DIRTY};

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Wait,
    Now,
    Done,
    Fail,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Step {
    #[serde(skip)]
    key: &'static str,
    pub t: String,
    pub s: Stage,
    /// Seconds it usually takes. The board draws its progress by it.
    pub e: u32,
    /// When it began.
    pub at: i64,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct JobView {
    pub id: u64,
    /// go, start, stop, repair, seat, vm, free
    pub kind: &'static str,
    pub title: String,
    pub steps: Vec<Step>,
    /// What the person has to do now.
    pub hint: String,
    pub error: String,
    /// Called off too late: Polyseat comes up all the same, and it stays until somebody ends it.
    pub stays: bool,
    pub done: bool,
    pub since: i64,
    pub dev: String,
    pub seat: String,
}

#[derive(Default)]
pub struct Jobs {
    now: Mutex<Option<(JobView, Arc<AtomicBool>)>>,
    count: AtomicU64,
}

/// Why something was not begun.
#[derive(Debug, PartialEq)]
pub enum No {
    Because(String),
    /// It can be done if the person says yes to this.
    Ask(String),
}

impl fmt::Display for No {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (No::Because(t) | No::Ask(t)) = self;
        f.write_str(t)
    }
}

impl From<String> for No {
    fn from(t: String) -> No {
        No::Because(t)
    }
}

impl From<&str> for No {
    fn from(t: &str) -> No {
        No::Because(t.into())
    }
}

struct Plan {
    kind: &'static str,
    title: String,
    steps: Vec<(&'static str, String, u32)>,
    dev: String,
    seat: String,
}

impl Plan {
    fn new(kind: &'static str, title: impl Into<String>) -> Plan {
        Plan {
            kind,
            title: title.into(),
            steps: Vec::new(),
            dev: String::new(),
            seat: String::new(),
        }
    }

    fn step(mut self, key: &'static str, text: impl Into<String>, seconds: u32) -> Plan {
        self.steps.push((key, text.into(), seconds));
        self
    }

    /// The times are from the owner's log: the longest part is other programs letting go of the card.
    fn session(self) -> Plan {
        self.step("check", "Pakete prüfen", 6)
            .step("card", "GPU übernehmen", 34)
            .step("base", "Container-Dienst starten", 38)
            .step("daemon", "Polyseat starten", 3)
    }

    fn end(self) -> Plan {
        self.step("end", "Seats beenden", 5)
            .step("tidy", "Aufräumen", 4)
            .step("back", "GPU zurückgeben", 3)
    }
}

pub struct Run {
    pub app: Arc<App>,
    id: u64,
    cancel: Arc<AtomicBool>,
}

const TICK: Duration = Duration::from_millis(400);

const OFF: &str = "Abgebrochen";

impl Run {
    fn change(&self, f: impl FnOnce(&mut JobView)) {
        let mut now = lock(&self.app.jobs.now);
        if let Some((v, _)) = now.as_mut().filter(|(v, _)| v.id == self.id) {
            f(v);
            self.app.hub.put("job", &*v);
        }
    }

    /// This step begins, everything before it is done. A step that was not planned goes unseen.
    fn step(&self, key: &str) {
        self.change(|v| {
            let Some(i) = v.steps.iter().position(|s| s.key == key) else {
                return;
            };
            for s in &mut v.steps[..i] {
                s.s = Stage::Done;
            }
            if v.steps[i].s != Stage::Now {
                v.steps[i].s = Stage::Now;
                v.steps[i].at = util::now();
            }
            v.hint.clear();
        });
    }

    fn hint(&self, text: &str) {
        self.change(|v| text.clone_into(&mut v.hint));
    }

    /// Asks again and again until there is an answer.
    fn wait<T>(
        &self,
        limit: u64,
        late: &str,
        mut f: impl FnMut() -> Option<Result<T, String>>,
    ) -> Result<T, String> {
        let end = Instant::now() + Duration::from_secs(limit);
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(OFF.into());
            }
            if let Some(r) = f() {
                return r;
            }
            if Instant::now() > end {
                return Err(late.into());
            }
            if !self.app.hub.pause(TICK) {
                return Err("Das Board wird beendet".into());
            }
        }
    }

    /// Runs something that cannot be interrupted beside the job, so that the job can still show progress or be cancelled.
    fn beside<T: Send + 'static>(
        &self,
        f: impl FnOnce(&App) -> Result<T, String> + Send + 'static,
    ) -> Arc<Mutex<Option<Result<T, String>>>> {
        let out = Arc::new(Mutex::new(None));
        let (app, to) = (self.app.clone(), out.clone());
        if !util::spawn("beside", move || {
            let r = f(&app);
            *lock(&to) = Some(r);
        }) {
            *lock(&out) = Some(Err("Dem Server fehlt gerade der Platz dafür".into()));
        }
        out
    }
}

impl Jobs {
    /// Stops waiting. What was already asked of the controller or a device goes on.
    pub fn cancel(&self) {
        if let Some((_, c)) = &*lock(&self.now) {
            c.store(true, Ordering::SeqCst);
        }
    }

    /// Takes a finished job off the board.
    pub fn dismiss(&self, app: &App) {
        let mut now = lock(&self.now);
        if now
            .as_ref()
            .is_some_and(|(v, _)| v.done || !v.error.is_empty())
        {
            *now = None;
            app.hub.put("job", &Value::Null);
        }
    }

    fn busy(&self) -> Option<String> {
        lock(&self.now)
            .as_ref()
            .filter(|(v, _)| !v.done && v.error.is_empty())
            .map(|(v, _)| v.title.clone())
    }
}

fn begin(
    app: &Arc<App>,
    plan: Plan,
    work: impl FnOnce(&Run) -> Result<(), String> + Send + 'static,
) -> Result<u64, No> {
    let mut now = lock(&app.jobs.now);
    if let Some((v, _)) = now.as_ref().filter(|(v, _)| !v.done && v.error.is_empty()) {
        return Err(No::Because(format!("Es läuft noch: {}", v.title)));
    }
    let id = app.jobs.count.fetch_add(1, Ordering::SeqCst) + 1;
    let steps = plan
        .steps
        .into_iter()
        .map(|(key, t, e)| Step {
            key,
            t,
            s: Stage::Wait,
            e,
            at: 0,
        })
        .collect();
    let view = JobView {
        id,
        kind: plan.kind,
        title: plan.title,
        steps,
        hint: String::new(),
        error: String::new(),
        stays: false,
        done: false,
        since: util::now(),
        dev: plan.dev,
        seat: plan.seat,
    };
    crate::log!("job {id}: {}", view.title);
    let cancel = Arc::new(AtomicBool::new(false));
    app.hub.put("job", &view);
    *now = Some((view, cancel.clone()));
    drop(now);
    let run = Run {
        app: app.clone(),
        id,
        cancel,
    };
    let started = util::spawn("job", move || {
        let result = work(&run);
        finish(&run, result);
    });
    if !started {
        lock(&app.jobs.now).take();
        return Err("Dem Server fehlt gerade der Platz dafür".into());
    }
    Ok(id)
}

fn finish(run: &Run, result: Result<(), String>) {
    let app = &run.app;
    let mut note = None;
    let unseen = !app.hub.watched();
    run.change(|v| {
        v.hint.clear();
        match &result {
            Ok(()) => {
                v.steps.iter_mut().for_each(|s| s.s = Stage::Done);
                v.done = true;
            }
            Err(e) => {
                v.steps
                    .iter_mut()
                    .filter(|s| s.s == Stage::Now)
                    .for_each(|s| s.s = Stage::Fail);
                v.error.clone_from(e);
            }
        }
        if unseen && v.kind != "stop" {
            let (t, b) = match &result {
                Ok(()) => (v.title.clone(), "Fertig.".to_owned()),
                Err(e) => (format!("{}: nicht geklappt", v.title), e.clone()),
            };
            note = Some(Note {
                k: "job",
                t,
                b,
                u: "start",
                a: vec![],
                ttl: 600,
                urgent: true,
            });
        }
    });
    match &result {
        Ok(()) => crate::log!("job {} is done", run.id),
        Err(e) => crate::log!("job {} failed: {e}", run.id),
    }
    if let Some(n) = note.filter(|_| app.store.get(|c| c.notify.ready)) {
        app.page(n);
    }
    app.hub.nudge();
}

// ------------------------------------------------------------------ session

/// Brings a play session up, or joins one that is already on its way.
fn session(run: &Run) -> Result<(), String> {
    let app = &run.app;
    let mut state = app.play.look().state;
    if matches!(state, State::Stopping | State::Busy) {
        run.step("check");
        run.hint("Polyseat räumt noch auf");
        state = run.wait(
            240,
            "Polyseat ist noch mit etwas anderem beschäftigt",
            || {
                let s = app.play.look().state;
                (!matches!(s, State::Stopping | State::Busy)).then_some(Ok(s))
            },
        )?;
        run.hint("");
    }
    match state {
        State::Running => return Ok(()),
        State::Recover => return Err(DIRTY.into()),
        _ => {}
    }
    let mut tail = Tail::new(&app.paths);
    run.step("check");
    let mut started = None;
    if state == State::Idle {
        let mover = app.hand_over();
        started = Some(run.beside(move |app| {
            let _mover = mover;
            app.play.start(false)
        }));
    }
    let mut gone = None;
    let (mut cause, mut last) = (None, None);
    let up = run.wait(480, "Polyseat kam nicht rechtzeitig hoch", || {
        // How it stands first and the log second: the reason for the one is in the other by then.
        let result = started.as_ref().and_then(|s| lock(s).clone());
        let state = app.play.look().state;
        let said = tail.lines();
        for n in said.iter().filter_map(|l| start_mark(l)) {
            run.step(["check", "card", "base", "daemon", "daemon"][n.min(4)]);
        }
        cause = cause.or_else(|| words::cause(said.iter().map(String::as_str)));
        if let Some(c) = said.iter().rev().find_map(|l| words::complaint(l)) {
            last = Some(c.to_owned());
        }
        if let Some(Err(e)) = result {
            return Some(Err(e));
        }
        match state {
            State::Running => Some(Ok(())),
            State::Recover => Some(Err(cause.map_or_else(
                || DIRTY.into(),
                |c| format!("{}. Bitte erst aufräumen.", c.trim_end_matches('.')),
            ))),
            // Launched, and nothing holds the lock anymore: it ended before it was up.
            State::Idle if started.is_none() || result.is_some() => {
                let since: &mut Instant = gone.get_or_insert_with(Instant::now);
                (since.elapsed() > Duration::from_secs(6))
                    .then(|| Err(cause.map_or_else(|| ended(app, last.take()), str::to_owned)))
            }
            _ => {
                gone = None;
                None
            }
        }
    });
    if !matches!(&up, Err(e) if e == OFF) {
        return up;
    }
    // Unsaid, a session that nobody wants any more would run for hours.
    run.change(|v| v.stays = true);
    Err(
        "Abgebrochen. Polyseat fährt aber noch fertig hoch und bleibt an, bis du es beendest."
            .into(),
    )
}

/// `said` is what the controller complained about last, if nobody here knows what it means.
fn ended(app: &App, said: Option<String>) -> String {
    app.play.forget();
    let last = app.play.look().last.map(|l| l.t).filter(|t| !t.is_empty());
    last.or(said).map_or_else(
        || "Polyseat wurde gleich wieder beendet".into(),
        |r| format!("Polyseat wurde gleich wieder beendet: {r}"),
    )
}

fn end_session(run: &Run) -> Result<(), String> {
    let app = &run.app;
    let state = app.play.look().state;
    if state == State::Idle {
        return Ok(());
    }
    let mut tail = Tail::new(&app.paths);
    run.step("end");
    // One that still comes up gets there first, because only then can it be ended cleanly.
    let early = !matches!(state, State::Running | State::Stopping);
    let asked = run.beside(move |app| app.play.stop(early));
    let limit = if early { 420 } else { 200 };
    let mut up = !early;
    run.wait(limit, "Polyseat beendet sich nicht", || {
        for n in tail.lines().iter().filter_map(|l| stop_mark(l)) {
            run.step(["end", "tidy", "back", "back"][n.min(3)]);
        }
        if let Some(Err(e)) = lock(&asked).clone() {
            return Some(Err(e));
        }
        up = up || app.play.is_up();
        run.hint(if up {
            ""
        } else {
            "Polyseat fährt erst noch fertig hoch"
        });
        match app.play.look().state {
            State::Idle => Some(Ok(())),
            State::Recover => Some(Err(DIRTY.into())),
            _ => None,
        }
    })
}

/// A machine that has the card is never pushed aside by something that only meant to start a game.
fn card_is_free(app: &App) -> Result<(), No> {
    let card = lock(&app.card);
    if card.owner == "vm" {
        return Err(No::Because(format!(
            "Gerade hat die virtuelle Maschine {} die GPU",
            card.who
        )));
    }
    Ok(())
}

pub fn start(app: &Arc<App>) -> Result<u64, No> {
    match app.play.look().state {
        State::Running => return Err("Polyseat läuft schon".into()),
        State::Recover => return Err(DIRTY.into()),
        _ => card_is_free(app)?,
    }
    begin(
        app,
        Plan::new("start", "Polyseat starten").session(),
        session,
    )
}

pub fn stop(app: &Arc<App>) -> Result<u64, No> {
    if app.play.look().state == State::Idle {
        return Err("Polyseat läuft nicht".into());
    }
    begin(
        app,
        Plan::new("stop", "Polyseat beenden").end(),
        end_session,
    )
}

pub fn repair(app: &Arc<App>) -> Result<u64, No> {
    if app.play.look().state != State::Recover {
        return Err("Es gibt nichts aufzuräumen".into());
    }
    begin(
        app,
        Plan::new("repair", "Aufräumen").step("repair", "Reste der letzten Session entfernen", 20),
        |run| {
            run.step("repair");
            let done = run.beside(|app| app.play.recover());
            run.wait(320, "Das Aufräumen dauert zu lange", || {
                lock(&done).clone()
            })
        },
    )
}

// ---------------------------------------------------------- virtual machine

fn script(app: &App) -> Option<std::path::PathBuf> {
    let path = app.store.get(|c| c.vm_script.clone());
    let path = std::path::PathBuf::from(path);
    play::trusted_script(&path).then_some(path)
}

pub fn has_vm(app: &App) -> bool {
    script(app).is_some()
}

fn vm(run: &Run, on: bool) -> Result<(), String> {
    let path = script(&run.app).ok_or(
        "Das Skript für die virtuelle Maschine fehlt oder ist nicht nur für root beschreibbar",
    )?;
    run.step("vm");
    let mover = run.app.hand_over();
    let done = run.beside(move |_| {
        let _mover = mover;
        let word = if on { "start" } else { "stop" };
        crate::log!("{} {word}", path.display());
        let d = util::run(
            &path,
            &[word, "--no-alexa-announce"],
            Duration::from_secs(420),
            true,
        )
        .map_err(|e| e.to_string())?;
        if d.ok() { Ok(()) } else { Err(d.reason()) }
    });
    run.wait(430, "Die virtuelle Maschine braucht zu lange", || {
        lock(&done).clone()
    })
}

/// Who gets the card: `polyseat`, `vm`, or nobody in particular (`frei`), which gives it back to what computes on it.
pub fn mode(app: &Arc<App>, to: &str) -> Result<u64, No> {
    let playing = app.play.look().state != State::Idle;
    let vm_on = lock(&app.card).owner == "vm";
    if (vm_on || to == "vm") && !has_vm(app) {
        return Err("Für die virtuelle Maschine ist kein Skript eingerichtet".into());
    }
    let off = |p: Plan| p.step("vm", "Virtuelle Maschine herunterfahren", 60);
    match to {
        "polyseat" if vm_on => begin(
            app,
            off(Plan::new("start", "Zu Polyseat wechseln")).session(),
            |run| {
                vm(run, false)?;
                session(run)
            },
        ),
        "polyseat" => start(app),
        "frei" if vm_on => begin(app, off(Plan::new("free", "GPU zurückgeben")), |run| {
            vm(run, false)
        }),
        "frei" => stop(app),
        "vm" if vm_on => Err("Die virtuelle Maschine läuft schon".into()),
        "vm" => {
            let plan = Plan::new("vm", "Zur virtuellen Maschine wechseln");
            let plan = if playing { plan.end() } else { plan };
            begin(
                app,
                plan.step("vm", "Virtuelle Maschine starten", 90),
                |run| {
                    end_session(run)?;
                    vm(run, true)
                },
            )
        }
        _ => Err("Diesen Modus gibt es nicht".into()),
    }
}

// -------------------------------------------------------------------- seats

fn listens(ip: Option<IpAddr>, port: u16) -> bool {
    ip.is_some_and(|ip| {
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(300)).is_ok()
    })
}

const SUNSHINE_WEB: u16 = 47990;

fn seat_up(run: &Run, name: &str) -> Result<(), String> {
    let app = &run.app;
    let mut asked = false;
    run.step("seat");
    run.wait(300, "Der Seat kam nicht rechtzeitig hoch", || {
        watch::seats(app);
        let v = app.seats.view(name)?;
        match v.state.as_str() {
            // polyseatd looks at Sunshine every ten seconds, its door opens earlier.
            "running"
                if v.busy.is_empty()
                    && (v.ready || listens(app.seats.addresses(name).0, SUNSHINE)) =>
            {
                Some(Ok(()))
            }
            "stopped" if !asked => {
                asked = true;
                app.daemon
                    .post(&format!("/api/seats/{name}/start"), None, 30)
                    .err()
                    .map(Err)
            }
            "absent" => Some(Err(format!(
                "{} ist noch nicht gebaut. Das geht nur in Unraid.",
                v.label
            ))),
            "error" => Some(Err(format!("{}: {}", v.label, v.error))),
            _ => {
                // That it starts is what the step itself says.
                run.hint(if v.state == "starting" { "" } else { &v.busy });
                None
            }
        }
    })
}

/// Off and on again.
pub fn restart(app: &Arc<App>, name: &str) -> Result<u64, No> {
    let v = app.seats.view(name).ok_or("Diesen Seat gibt es nicht")?;
    if v.state != "running" {
        return Err(No::Because(format!("{} läuft nicht", v.label)));
    }
    let mut plan = Plan::new("seat", format!("{} neu starten", v.label))
        .step("down", "Herunterfahren", 8)
        .step("seat", "Hochfahren", 14);
    name.clone_into(&mut plan.seat);
    let name = name.to_owned();
    begin(app, plan, move |run| {
        run.step("down");
        run.app
            .daemon
            .post(&format!("/api/seats/{name}/stop"), None, 30)?;
        run.wait(120, "Der Seat fährt nicht herunter", || {
            watch::seats(&run.app);
            let v = run.app.seats.view(&name)?;
            match v.state.as_str() {
                "stopped" => Some(Ok(())),
                "error" => Some(Err(v.error)),
                _ => None,
            }
        })?;
        seat_up(run, &name)
    })
}

/// Newer versions of a seat's programs. polyseatd takes this order at once and refuses it only afterwards, so how it went
/// has to be read from the seat's own entry.
pub fn update(app: &Arc<App>, name: &str) -> Result<u64, No> {
    let v = app.seats.view(name).ok_or("Diesen Seat gibt es nicht")?;
    if v.state != "running" {
        return Err(No::Because(format!("{} läuft nicht", v.label)));
    }
    // The seat gets a new session at the end of it, and what runs in the old one ends.
    if v.game.is_some() || app.seats.watched(name)?.is_some() {
        return Err(No::Because(format!(
            "Auf {} wird gerade gespielt. Das Update geht erst danach.",
            v.label
        )));
    }
    let mut plan = Plan::new("seat", format!("{} aktualisieren", v.label)).step(
        "load",
        "Programme laden und einrichten",
        300,
    );
    name.clone_into(&mut plan.seat);
    let name = name.to_owned();
    begin(app, plan, move |run| {
        let app = &run.app;
        run.step("load");
        app.daemon
            .post(&format!("/api/seats/{name}/update-software"), None, 30)?;
        let late = "Das Update ist nach einer halben Stunde noch nicht fertig";
        let result = run.wait(1800, late, || {
            app.hub.pause(Duration::from_secs(2));
            if app.play.look().state != State::Running {
                return Some(Err("Polyseat wurde währenddessen beendet".into()));
            }
            // Asked here and not taken from what the board saw last, which may be older than the order.
            let all = app.daemon.get("/api/state").ok()?;
            let mut seats = all["seats"].as_array()?.iter();
            let s = seats.find(|s| s["name"] == name.as_str())?;
            // Both are left out while there is nothing to say.
            let text = |k: &str| s[k].as_str().unwrap_or("");
            match (text("busy"), text("error")) {
                ("", "") => Some(Ok(())),
                ("", e) => Some(Err(words::refusal(e))),
                _ => None,
            }
        });
        watch::seats(app);
        result
    })
}

/// Ends what Sunshine started, the way Moonlight's own "Quit" does. The next device can then start something else.
fn quit_app(app: &App, name: &str) -> Result<(), String> {
    let ip = app
        .seats
        .addresses(name)
        .0
        .ok_or("Der Seat hat keine Adresse")?;
    let secrets = read(
        &app.daemon.state_dir().join(format!("secrets/{name}.json")),
        4096,
    )
    .ok_or("Die Anmeldung für Sunshine fehlt")?;
    let secrets: Value = serde_json::from_str(&secrets)
        .map_err(|_| "Die Anmeldung für Sunshine ist nicht lesbar")?;
    let word = |k: &str| secrets[k].as_str().unwrap_or("").to_owned();
    let login = format!(
        "Basic {}",
        util::b64(format!("{}:{}", word("sunshine_user"), word("sunshine_password")).as_bytes())
    );
    let root = util::open_root(&games::root(&app.paths, name)).map_err(|e| e.to_string())?;
    let pem = util::read_in(
        &root,
        "/home/player/.config/sunshine/credentials/cacert.pem",
        1 << 16,
    )
    .map_err(|e| format!("Sunshines Zertifikat fehlt: {e}"))?;
    let trust = httpc::Trust::pinned_pem(&pem).map_err(|e| e.to_string())?;
    let req = httpc::Request {
        method: "POST",
        path: "/api/apps/close",
        headers: &[
            ("Authorization", &login),
            ("Content-Type", "application/json"),
        ],
        body: b"{}",
        // Its undo commands give a game ten seconds to end by itself.
        timeout: Duration::from_secs(45),
        max_body: 1 << 16,
    };
    let r = httpc::send(
        &httpc::Target::Tls {
            host: ip.to_string(),
            port: SUNSHINE_WEB,
            trust,
        },
        &req,
    )
    .map_err(|e| format!("Sunshine antwortet nicht: {e}"))?;
    if r.status == 200 {
        Ok(())
    } else {
        Err(format!("Sunshine sagt {}", r.status))
    }
}

/// Starts an entry inside a running seat, the way Sunshine would.
pub fn launch(app: &App, name: &str, game: &Game) -> Result<(), String> {
    let line = match game.run.as_deref() {
        Some("") => return Err(format!("„{}“ startet nichts", game.n)),
        Some(line) => line,
        None => {
            return Err(format!(
                "„{}“ hat zu lange Befehle für das Board. Starte es in Moonlight.",
                game.n
            ));
        }
    };
    let was = app.seats.view(name).and_then(|v| v.app).unwrap_or_default();
    let mut env = format!(
        "export SUNSHINE_APP_ID={} SUNSHINE_APP_NAME={}",
        game.id,
        util::quote(&game.n)
    );
    if was.fps > 0 {
        env.push_str(&format!(" SUNSHINE_CLIENT_WIDTH={} SUNSHINE_CLIENT_HEIGHT={} SUNSHINE_CLIENT_FPS={} SUNSHINE_CLIENT_HDR={}", was.w, was.h, was.fps, was.hdr));
    }
    let seat = app.seats.open(name)?;
    seat.exec(&format!("{env}; {line}"))
        .map_err(|e| e.to_string())
}

fn end_what_runs(run: &Run, v: &SeatView) -> Result<(), String> {
    let app = &run.app;
    run.step("quit");
    if v.game.is_some() {
        app.seats
            .open(&v.n)?
            .end_game()
            .map_err(|e| e.to_string())?;
    }
    if v.app.is_some() {
        quit_app(app, &v.n)?;
        run.wait(45, "Das laufende Spiel lässt sich nicht beenden", || {
            watch::seats(app);
            app.seats
                .view(&v.n)
                .is_none_or(|v| v.app.is_none())
                .then_some(Ok(()))
        })?;
    }
    Ok(())
}

// ------------------------------------------------------------ to the screen

pub struct Go {
    pub device: String,
    pub seat: String,
    /// None: whatever runs there. The picture moves.
    pub app: Option<u32>,
    pub force: bool,
}

/// The game of this entry runs already, whatever entry it was started from: only its picture has to move.
fn runs(v: &SeatView, w: &Game) -> bool {
    v.game.as_ref().is_some_and(|g| g.g == Some(w.id))
}

/// Sunshine still has the entry open, but its game is over. Opened once more it would show a desktop and start nothing.
fn over(v: &SeatView, w: &Game) -> bool {
    let open = |a: &AppView| a.n == w.n && a.since + 60 < util::now();
    w.seen && v.game.is_none() && v.app.as_ref().is_some_and(open)
}

/// What ends when the seat starts something else: its game, or whatever an entry started that the board cannot tell about.
fn at_stake(v: &SeatView, shelf: &Shelf) -> Option<String> {
    if let Some(g) = &v.game {
        return Some(g.n.clone());
    }
    let name = &v.app.as_ref()?.n;
    let nothing =
        DESKTOPS.contains(&name.as_str()) || shelf.games.iter().any(|g| g.n == *name && g.seen);
    (!nothing).then(|| name.clone())
}

pub fn go(app: &Arc<App>, g: Go) -> Result<u64, No> {
    let d = app.device(&g.device).ok_or("Dieses Gerät gibt es nicht")?;
    let v = app
        .seats
        .opened(&g.seat)
        .ok_or("Diesen Seat gibt es nicht")?;
    let shelf = app
        .seats
        .shelf(&g.seat)
        .ok_or("Diesen Seat gibt es nicht")?;
    let find = |id: u32| shelf.games.iter().find(|x| x.id == id).cloned();
    let wanted = match g.app {
        Some(id) => Some(find(id).ok_or("Diesen Eintrag gibt es nicht mehr")?),
        None => None,
    };
    if !shelf
        .clients
        .iter()
        .any(|c| c.on && d.clients.contains(&c.n))
    {
        return Err(No::Because(format!(
            "{} ist mit {} noch nicht gekoppelt. Öffne dort Moonlight und wähle {}, dann fragt das Board hier nach der PIN.",
            d.name, v.label, v.label
        )));
    }
    let state = app.play.look().state;
    match state {
        State::Running => {}
        State::Recover => return Err(DIRTY.into()),
        _ => card_is_free(app)?,
    }
    let up = state == State::Running;
    let here = v.stream.as_ref().is_some_and(|s| s.dev == d.id);
    let start = wanted.as_ref().filter(|w| !runs(&v, w));
    let differs = start.is_some_and(|w| {
        v.app.as_ref().is_some_and(|a| a.n != w.n)
            || v.game.as_ref().is_some_and(|x| x.g != Some(w.id))
    });
    if here && !differs && start.is_none_or(|w| v.app.is_some() && !over(&v, w)) {
        return Err(No::Because(format!(
            "{} läuft schon am {}",
            v.label, d.name
        )));
    }
    let running = at_stake(&v, &shelf);
    if let (true, false, Some(old), Some(new)) = (differs, g.force, &running, start) {
        return Err(No::Ask(format!(
            "„{old}“ läuft noch auf {}. Beenden und „{}“ starten? Nicht gespeicherter Fortschritt ist weg.",
            v.label, new.n
        )));
    }

    let what = wanted
        .as_ref()
        .map(|w| w.n.clone())
        .or_else(|| running.clone())
        .unwrap_or_else(|| v.label.clone());
    let mut plan = Plan::new("go", format!("{what} am {}", d.name));
    if !up {
        plan = plan.session();
    }
    if !up || !v.ready {
        plan = plan.step("seat", format!("{} hochfahren", v.label), 14);
    }
    // A game ends only once the other screen has let go. If the stream there goes on, so does the game.
    if !here && let Some(s) = &v.stream {
        let from = app
            .device(&s.dev)
            .map_or_else(|| "anderen Gerät".into(), |d| d.name);
        plan = plan.step("leave", format!("Bild vom {from} lösen"), 4);
    }
    if differs && let Some(old) = &running {
        plan = plan.step("quit", format!("„{old}“ beenden"), 8);
    }
    plan = if here {
        plan.step("launch", format!("„{what}“ starten"), 2)
    } else {
        plan.step("open", format!("Moonlight am {} öffnen", d.name), 5)
            .step("picture", "Auf das Bild warten", 8)
    };
    plan.dev.clone_from(&d.id);
    plan.seat.clone_from(&v.n);
    begin(app, plan, move |run| {
        to_screen(run, &d, &g.seat, wanted, g.force)
    })
}

fn to_screen(
    run: &Run,
    d: &Device,
    name: &str,
    wanted: Option<Game>,
    force: bool,
) -> Result<(), String> {
    let app = &run.app;
    session(run)?;
    seat_up(run, name)?;
    // Everything may have changed while Polyseat came up, or since the page was drawn.
    watch::seats(app);
    let v = app
        .seats
        .opened(name)
        .ok_or("Diesen Seat gibt es nicht mehr")?;
    let shelf = app
        .seats
        .shelf(name)
        .ok_or("Diesen Seat gibt es nicht mehr")?;
    let here = v.stream.as_ref().is_some_and(|s| s.dev == d.id);
    let wanted = wanted.filter(|w| !runs(&v, w));

    if let Some(w) = &wanted {
        let other = v.app.as_ref().is_some_and(|a| a.n != w.n);
        let game = v.game.as_ref().is_some_and(|g| g.g != Some(w.id));
        if game && !force {
            return Err("Dort läuft inzwischen ein anderes Spiel".into());
        }
        if here {
            if game && let Ok(seat) = app.seats.open(name) {
                run.step("quit");
                seat.end_game().map_err(|e| e.to_string())?;
            }
            run.step("launch");
            return launch(app, name, w);
        }
        if other || game || over(&v, w) {
            leave(run, name, &v, "")?;
            end_what_runs(run, &v)?;
        }
    }
    leave(run, name, &v, " Das Spiel läuft weiter.")?;

    // Taking over needs the entry Sunshine has open, by its own number for it, not the one somebody would like.
    let open = v.app.as_ref().and_then(|a| Some((a.id?, a.n.clone())));
    let desktop = || {
        let listed = |n: &&str| shelf.games.iter().find(|g| g.n == *n);
        let g = DESKTOPS.iter().find_map(listed);
        g.or(shelf.games.first()).map(|g| (g.id, g.n.clone()))
    };
    let (id, entry) = wanted
        .map(|w| (w.id, w.n))
        .or(open)
        .or_else(desktop)
        .ok_or("Der Seat bietet nichts an")?;
    let host = app
        .seats
        .addresses(name)
        .1
        .ok_or("Der Seat hat keine Adresse im Heimnetz")?;
    let goal = Goal {
        uuid: shelf.uuid.clone(),
        host: host.to_string(),
        app: id,
        name: entry.clone(),
    };
    run.step("open");
    // Whoever does not look at the board is told that it is their turn.
    let call = |text: &str| {
        run.hint(text);
        if !app.hub.watched() {
            app.page(Note {
                k: "job",
                t: format!("{} ist bereit", v.label),
                b: text.into(),
                u: "start",
                a: vec![],
                ttl: 600,
                urgent: true,
            });
        }
    };
    // So long as nobody has set the helper up that a device is to have, somebody has to do its work.
    let by_hand = match d.open {
        Open::Hand => true,
        Open::Helper => !app.store.get(|c| c.helped(d)),
        _ => false,
    };
    let mut limit = 60;
    // A laptop or a tablet that sleeps comes by as soon as it wakes up. Nothing is lost if somebody opens Moonlight there
    // before that.
    let mut there = by_hand || app.devices.there(d);
    if !there {
        call(&format!(
            "{} meldet sich nicht. Mach es an oder weck es auf, dann geht es von selbst weiter.",
            d.name
        ));
        let late = format!("{} hat sich nicht gemeldet", d.name);
        there = run.wait(900, &late, || match app.seats.watched(name) {
            Ok(Some(_)) => Some(Ok(false)),
            Err(e) => Some(Err(e)),
            Ok(None) => app.devices.there(d).then_some(Ok(true)),
        })?;
        run.hint("");
    }
    if by_hand {
        run.step("picture");
        call(&format!(
            "Öffne Moonlight am {} und wähle {}, „{entry}“",
            d.name, v.label
        ));
        limit = 900;
    } else if there {
        if !d.proven {
            run.hint(&format!(
                "Fragt der Bildschirm am {} etwas, bestätige es dort einmal",
                d.name
            ));
        }
        let home = app.store.get(|c| c.home.clone());
        let (device, target) = (d.clone(), goal.clone());
        let done = run.beside(move |app| app.devices.open(&device, &home, &target));
        // Up to 40 s for a yes on the screen, and most of a minute for a TV that takes its time.
        let told = run
            .wait(130, "Das Gerät antwortet nicht", || lock(&done).clone())
            .map_err(|e| match e.as_str() {
                OFF => e,
                _ => format!("{}: {e}", d.name),
            })?;
        run.step("picture");
        if told == Told::Locked {
            call(&format!("Entsperr {}, dann kommt das Bild.", d.name));
            limit = 900;
        }
    }
    let late = format!("Am {} kam kein Bild an", d.name);
    let peer = run.wait(limit, &late, || match app.seats.watched(name) {
        Ok(Some(peer)) => Some(Ok(peer)),
        Ok(None) => None,
        Err(e) => Some(Err(e)),
    })?;
    if let Some(ip) = peer {
        app.seats.remember(ip, &d.id);
    }
    if !by_hand && !d.proven {
        let _ = app.store.edit(|c| {
            c.devices
                .iter_mut()
                .filter(|x| x.id == d.id)
                .for_each(|x| x.proven = true);
            Ok(())
        });
        app.show_devices();
    }
    Ok(())
}

/// Sunshine lets nobody in while somebody streams, so the old picture has to go first. Whoever has to end the stream by
/// hand is told what becomes of the game.
fn leave(run: &Run, name: &str, v: &SeatView, game: &str) -> Result<(), String> {
    let app = &run.app;
    if app.seats.watched(name)?.is_none() {
        return Ok(());
    }
    run.step("leave");
    let from = v.stream.as_ref().and_then(|s| app.device(&s.dev));
    let title = from.as_ref().map_or_else(
        || "Gerät, das gerade streamt".to_owned(),
        |d| d.name.clone(),
    );
    let mut limit = 180;
    let home = app.store.get(|c| c.home.clone());
    if let Some(d) = from.filter(|d| !matches!(d.open, Open::Hand)) {
        let done = run.beside(move |app| app.devices.leave(&d, &home));
        match run.wait(40, "keine Antwort", || lock(&done).clone()) {
            Ok(()) => limit = 40,
            Err(e) => crate::log!("the picture did not leave by itself: {e}"),
        }
    }
    if limit > 40 {
        run.hint(&format!("Beende den Stream am {title}.{game}"));
    }
    run.wait(
        limit,
        &format!("Am {title} läuft der Stream noch"),
        || match app.seats.watched(name) {
            Ok(None) => Some(Ok(())),
            Ok(Some(_)) => None,
            Err(e) => Some(Err(e)),
        },
    )
}

/// For actions that must not cross a running job.
pub fn free(app: &App) -> Result<(), No> {
    app.jobs
        .busy()
        .map_or(Ok(()), |t| Err(No::Because(format!("Es läuft noch: {t}"))))
}
