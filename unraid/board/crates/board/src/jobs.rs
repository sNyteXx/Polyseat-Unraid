//! What takes a while: bringing Polyseat up, sending a seat to a screen (see screens.rs), handing the card to the virtual
//! machine. One at a time, step by step, and every phone sees the same steps.

use std::fmt;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::app::{App, Note};
use crate::play::{self, State, Tail, start_mark, stop_mark};
use crate::seats::SUNSHINE;
use crate::util::{self, lock};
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
    /// go, leave, start, stop, repair, seat, vm, free
    pub kind: &'static str,
    pub title: String,
    pub steps: Vec<Step>,
    /// What the person has to do now.
    pub hint: String,
    pub error: String,
    /// Called off too late: Polyseat comes up all the same, and it stays until somebody ends it.
    pub stays: bool,
    /// For so many seconds nothing is touched, and calling it off costs nothing. 0: that is over.
    pub grace: u8,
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
    /// It can be done if the person says which of these it is to be.
    Ask(String, Vec<Way>),
}

/// One answer to a question, and what the request has to say on top for it.
#[derive(Serialize, Debug, PartialEq)]
pub struct Way {
    t: String,
    with: Value,
}

impl Way {
    pub fn new(t: impl Into<String>, with: Value) -> Way {
        Way { t: t.into(), with }
    }
}

impl No {
    /// A question that only has a yes.
    pub fn yes(question: String, yes: &str) -> No {
        No::Ask(question, vec![Way::new(yes, json!({ "force": true }))])
    }
}

impl fmt::Display for No {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (No::Because(t) | No::Ask(t, _)) = self;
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

pub struct Plan {
    kind: &'static str,
    title: String,
    steps: Vec<(&'static str, String, u32)>,
    pub dev: String,
    pub seat: String,
}

impl Plan {
    pub fn new(kind: &'static str, title: impl Into<String>) -> Plan {
        Plan {
            kind,
            title: title.into(),
            steps: Vec::new(),
            dev: String::new(),
            seat: String::new(),
        }
    }

    pub fn step(mut self, key: &'static str, text: impl Into<String>, seconds: u32) -> Plan {
        self.steps.push((key, text.into(), seconds));
        self
    }

    /// The times are from the owner's log: the longest part is other programs letting go of the card.
    pub fn session(self) -> Plan {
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

pub const OFF: &str = "Abgebrochen";

impl Run {
    fn change(&self, f: impl FnOnce(&mut JobView)) {
        let mut now = lock(&self.app.jobs.now);
        if let Some((v, _)) = now.as_mut().filter(|(v, _)| v.id == self.id) {
            f(v);
            self.app.hub.put("job", &*v);
        }
    }

    /// This step begins, everything before it is done. A step that was not planned goes unseen.
    pub fn step(&self, key: &str) {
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

    pub fn hint(&self, text: &str) {
        self.change(|v| text.clone_into(&mut v.hint));
    }

    /// Leaves everything as it is for a while. A start cannot be called back once it has begun, and by then other
    /// programs have lost the card for it. Whoever has tapped by mistake notices at once.
    pub fn grace(&self, seconds: u8) -> Result<(), String> {
        if seconds == 0 {
            return Ok(());
        }
        self.step("soon");
        self.change(|v| v.grace = seconds);
        let end = Instant::now() + Duration::from_secs(seconds.into());
        let over = self.wait(u64::from(seconds) + 5, "", || {
            (Instant::now() >= end).then_some(Ok(()))
        });
        self.change(|v| {
            v.grace = 0;
            if over.is_err() {
                // Nothing has failed. It never began.
                v.steps.iter_mut().for_each(|s| s.s = Stage::Wait);
            }
        });
        over.map_err(|e| match e.as_str() {
            OFF => "Abgebrochen. Es ist noch nichts passiert.".into(),
            _ => e,
        })
    }

    /// Asks again and again until there is an answer.
    pub fn wait<T>(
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
    pub fn beside<T: Send + 'static>(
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

pub fn begin(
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
        grace: 0,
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
pub fn session(run: &Run) -> Result<(), String> {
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
pub fn card_is_free(app: &App) -> Result<(), No> {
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

pub fn seat_up(run: &Run, name: &str) -> Result<(), String> {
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

/// For actions that must not cross a running job.
pub fn free(app: &App) -> Result<(), No> {
    app.jobs
        .busy()
        .map_or(Ok(()), |t| Err(No::Because(format!("Es läuft noch: {t}"))))
}
