//! Pictures: sending a seat to a device, showing it on two of them, ending one without ending the game.
//!
//! What Sunshine does about more than one device, as tried out with the one in the seats:
//!
//! - It opens an entry only while none is open. Everybody after that joins the one that is.
//! - Its commands for the size, the frame rate and the note about who plays run for whoever comes while nobody else is
//!   there. For one who joins they do not.
//! - A device that is not to be reached for five seconds loses its stream. The others do not notice, and the game goes on
//!   even if it was the last one. [`seatio::Seat::cut`] is that.
//! - A device whose permission is taken away loses its stream at once. But if it is the last one, the entry ends too, and
//!   with it the game, and whoever else was there may have left a second ago without anybody knowing it yet.
//! - When the entry is closed, every stream ends.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{App, Note};
use crate::config::{Device, Open};
use crate::devices::{Goal, Told};
use crate::games::{self, Game, Shelf};
use crate::jobs::{self, No, OFF, Plan, Run, Way, begin};
use crate::play::State;
use crate::seats::{AppView, DESKTOPS, SeatView, Turn};
use crate::util::{self, lock, read};
use crate::watch;
use crate::words::DIRTY;

const SUNSHINE_WEB: u16 = 47990;

/// How the programs begin that Sunshine runs in a seat.
const BIN: &str = "/usr/local/bin/polyseat";

pub struct Go {
    pub device: String,
    pub seat: String,
    /// None: whatever runs there. The picture moves.
    pub app: Option<u32>,
    /// Whatever has to end for it may end.
    pub force: bool,
    pub other: Option<Other>,
}

/// What becomes of the picture where it is now.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Other {
    Leave,
    Stay,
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

/// Everybody who shows the seat but this one.
fn others(v: &SeatView, id: &str) -> Vec<String> {
    v.streams.iter().filter(|s| *s != id).cloned().collect()
}

/// "am Tablet und am Shield"
fn at(app: &App, ids: &[String]) -> String {
    let one = |id: &String| {
        app.device(id).map_or_else(
            || "an einem unbekannten Gerät".into(),
            |d| format!("am {}", d.name),
        )
    };
    ids.iter().map(one).collect::<Vec<_>>().join(" und ")
}

/// Somebody has to open Moonlight there. So long as nobody has set the helper up that a device is to have, that is so, too.
fn by_hand(app: &App, d: &Device) -> bool {
    match d.open {
        Open::Hand => true,
        Open::Helper => !app.store.get(|c| c.helped(d)),
        _ => false,
    }
}

/// The board could open it there, if only the device were awake.
fn sleeps(app: &App, d: &Device) -> bool {
    !by_hand(app, d) && !app.devices.there(d)
}

/// Whether the board can make every one of these end its stream.
fn obey(app: &App, ids: &[String]) -> bool {
    ids.iter().all(|id| {
        app.device(id)
            .is_some_and(|d| d.open != Open::Hand && app.devices.there(&d))
    })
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
        _ => jobs::card_is_free(app)?,
    }
    let up = state == State::Running;
    let here = v.streams.contains(&d.id);
    // Where the picture is already it stays, whoever else has it.
    let others = if here { vec![] } else { others(&v, &d.id) };
    let start = wanted.as_ref().filter(|w| !runs(&v, w));
    let differs = start.is_some_and(|w| {
        v.app.as_ref().is_some_and(|a| a.n != w.n)
            || v.game.as_ref().is_some_and(|x| x.g != Some(w.id))
    });
    let starts = differs || start.is_some_and(|w| v.app.is_none() || over(&v, w));
    let fronts = here && app.devices.fronts(&d);
    if here && !starts && !fronts {
        return Err(No::Because(format!(
            "{} läuft schon am {}",
            v.label, d.name
        )));
    }
    let running = at_stake(&v, &shelf);
    let joins = !others.is_empty();
    let two = joins && games::shares(&app.paths, &g.seat);
    let ends = running.as_deref().filter(|_| differs);
    if !g.force && (ends.is_some() || joins && g.other.is_none()) {
        let new = start.filter(|_| ends.is_some());
        return Err(question(app, &v, running.as_deref(), new, &others, two));
    }
    let stays = joins && g.other == Some(Other::Stay);
    if stays && !two {
        return Err(No::Because(format!(
            "Zwei Geräte zugleich kann das Sunshine auf {} noch nicht",
            v.label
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
    if !here && sleeps(app, &d) {
        plan = plan.step("wake", format!("Warten, bis {} wach ist", d.name), 10);
    }
    if let Some(old) = ends {
        plan = plan.step("quit", format!("„{old}“ beenden"), 8);
    }
    // What is closed takes every picture with it.
    if joins && !stays && !differs {
        plan = plan.step(
            "leave",
            format!("Bild {} beenden", at(app, &others)),
            ending(app, &others),
        );
    }
    if starts && (here || stays) {
        plan = plan.step("launch", format!("„{what}“ starten"), 2);
    }
    if !here {
        plan = plan
            .step("open", format!("Moonlight am {} öffnen", d.name), 5)
            .step("picture", "Auf das Bild warten", 8);
        // Whoever opens it there may well take the desktop.
        if starts && !stays && by_hand(app, &d) {
            plan = plan.step("launch", format!("„{what}“ starten"), 5);
        }
    }
    if fronts {
        plan = plan.step(
            "front",
            format!("Moonlight am {} nach vorne holen", d.name),
            2,
        );
    }
    plan.dev.clone_from(&d.id);
    plan.seat.clone_from(&v.n);
    begin(app, plan, move |run| {
        to_screen(run, &d, &g.seat, wanted, g.force, stays)
    })
}

/// What has to be settled first. `running` ends if there is something `new`, and `others` have the picture now.
fn question(
    app: &App,
    v: &SeatView,
    running: Option<&str>,
    new: Option<&Game>,
    others: &[String],
    two: bool,
) -> No {
    let place = at(app, others);
    let all = if others.len() == 1 { "beiden" } else { "allen" };
    let what = running.map_or_else(|| v.label.clone(), |n| format!("„{n}“"));
    let (text, leave, stay) = if let Some(new) = new {
        let seen = if others.is_empty() {
            String::new()
        } else {
            format!(" und ist {place} zu sehen")
        };
        (
            format!(
                "{what} läuft noch auf {}{seen}. Beenden und „{}“ starten? Nicht gespeicherter Fortschritt ist weg.",
                v.label, new.n
            ),
            "Beenden und starten",
            format!("Beenden und auf {all} zeigen"),
        )
    } else {
        let goes_on = if v.game.is_some() {
            " Das Spiel läuft auf jeden Fall weiter."
        } else {
            ""
        };
        (
            format!("{what} ist gerade {place} zu sehen. Soll das Bild dort enden?{goes_on}"),
            "Dort beenden",
            format!("Auf {all} zeigen"),
        )
    };
    if others.is_empty() {
        return No::yes(text, leave);
    }
    let force = new.is_some();
    let mut ways = vec![Way::new(leave, json!({ "force": force, "other": "leave" }))];
    if two {
        ways.push(Way::new(stay, json!({ "force": force, "other": "stay" })));
    }
    No::Ask(text, ways)
}

fn to_screen(
    run: &Run,
    d: &Device,
    name: &str,
    wanted: Option<Game>,
    force: bool,
    stays: bool,
) -> Result<(), String> {
    let app = &run.app;
    let look = || {
        watch::seats(app);
        let v = app.seats.opened(name);
        v.ok_or("Diesen Seat gibt es nicht mehr")
    };
    jobs::session(run)?;
    jobs::seat_up(run, name)?;
    // Everything may have changed while Polyseat came up, or since the page was drawn.
    let mut v = look()?;
    let had = v.streams.contains(&d.id);
    let mut here = had;
    // Until the new device is awake, everything stays as it is.
    if !had && sleeps(app, d) {
        here = awake(run, d, &v)?;
        v = look()?;
    }
    let shelf = app.seats.shelf(name).unwrap_or_default();
    let others = if had { vec![] } else { others(&v, &d.id) };
    let entry = |w: &Game| v.app.as_ref().is_some_and(|a| a.n != w.n) || over(&v, w);
    let game = |w: &Game| v.game.as_ref().is_some_and(|g| g.g != Some(w.id));
    // What has to be started, and whether something ends for it.
    let new = wanted.filter(|w| !runs(&v, w) && (v.app.is_none() || entry(w) || game(w)));
    let ends = new.as_ref().is_some_and(|w| entry(w) || game(w));
    if new.as_ref().is_some_and(game) && !force {
        return Err("Dort läuft inzwischen ein anderes Spiel".into());
    }
    // In the entry that is open, and so in every picture there is.
    let inside = here || stays && !others.is_empty();
    if inside && let Some(w) = &new {
        if game(w) {
            run.step("quit");
            let seat = app.seats.open(name)?;
            seat.end_game().map_err(|e| e.to_string())?;
        }
        run.step("launch");
        launch(app, name, w)?;
    }
    if had {
        return match front(run, d) {
            // It has started, and there is a picture. That something else covers it is no reason to call this a failure.
            Err(e) if new.is_some() => {
                crate::log!("the picture stays where it is: {e}");
                Ok(())
            }
            r => r,
        };
    }
    let leaves = !stays && !others.is_empty();
    if here {
        // Somebody has opened it there while the others still had the picture.
        if leaves {
            end(run, &v, |id| id != d.id)?;
            resize(app, name, d);
        }
        return Ok(());
    }
    let new = new.filter(|_| !inside);
    let goal = goal(app, &v, &shelf, new.as_ref())?;
    if ends && !inside {
        close(run, &v)?;
    } else if leaves {
        end(run, &v, |_| true)?;
    }
    show(run, d, &v, &goal)?;
    match &new {
        Some(w) if by_hand(app, d) => meant(run, d, name, w),
        _ => Ok(()),
    }
}

/// Whoever opens Moonlight by hand easily takes the desktop, and that starts no game: they would look at it and wait, while
/// the board says that all is done. Then it starts from here. With another game they have made up their mind.
fn meant(run: &Run, d: &Device, name: &str, w: &Game) -> Result<(), String> {
    let app = &run.app;
    let look = || {
        watch::seats(app);
        app.seats.view(name)
    };
    let Some(v) = look() else { return Ok(()) };
    let Some(open) = v.app.as_ref().filter(|a| a.n != w.n && !runs(&v, w)) else {
        return Ok(());
    };
    if !DESKTOPS.contains(&open.n.as_str()) {
        return Err(format!(
            "Am {} ist „{}“ offen und nicht „{}“",
            d.name, open.n, w.n
        ));
    }
    run.step("launch");
    launch(app, name, w)?;
    // Of the others nothing tells whether they run.
    if !w.seen {
        return Ok(());
    }
    run.hint(&format!(
        "Am {} ist der Desktop offen. „{}“ startet dort gleich von selbst.",
        d.name, w.n
    ));
    let late = format!("„{}“ ist nicht gestartet", w.n);
    run.wait(LOADS, &late, || {
        look().filter(|v| runs(v, w)).map(|_| Ok(()))
    })
}

/// What Moonlight has to open: the new entry, or else the one Sunshine has open, by its own number for it. A desktop if
/// there is none.
fn goal(app: &App, v: &SeatView, shelf: &Shelf, new: Option<&Game>) -> Result<Goal, String> {
    let named = |g: &Game| (g.id, g.n.clone());
    let open = || v.app.as_ref().and_then(|a| Some((a.id?, a.n.clone())));
    let desktop = || {
        let listed = |n: &&str| shelf.games.iter().find(|g| g.n == *n);
        let g = DESKTOPS.iter().find_map(listed);
        g.or(shelf.games.first()).map(named)
    };
    let (id, name) = new
        .map(named)
        .or_else(open)
        .or_else(desktop)
        .ok_or("Der Seat bietet nichts an")?;
    let lan = app.seats.addresses(&v.n).1;
    let host = lan.ok_or("Der Seat hat keine Adresse im Heimnetz")?;
    Ok(Goal {
        uuid: shelf.uuid.clone(),
        host: host.to_string(),
        app: id,
        name,
    })
}

/// Says that it is somebody's turn, also to whoever does not look at the board.
fn call(run: &Run, v: &SeatView, text: &str) {
    run.hint(text);
    if !run.app.hub.watched() {
        run.app.page(Note {
            k: "job",
            t: format!("{} ist bereit", v.label),
            b: text.into(),
            u: "start",
            a: vec![],
            ttl: 600,
            urgent: true,
        });
    }
}

/// Whoever comes to a seat from now on.
struct Arrival<'a> {
    app: &'a App,
    seat: &'a SeatView,
    device: &'a Device,
    before: Vec<IpAddr>,
    devices: Vec<Device>,
}

impl<'a> Arrival<'a> {
    fn new(run: &'a Run, device: &'a Device, seat: &'a SeatView) -> Result<Arrival<'a>, String> {
        let app = &*run.app;
        // Those who are there have to be known first. The first look at a stream takes a moment.
        let late = "Das Board hört nicht, wer gerade zuschaut";
        let before = run.wait(5, late, || match app.seats.watched(&seat.n) {
            Ok(Some(all)) if all.is_empty() => None,
            r => Some(r.map(Option::unwrap_or_default)),
        })?;
        Ok(Arrival {
            app,
            seat,
            device,
            before,
            devices: app.store.get(|c| c.devices.clone()),
        })
    }

    /// Whether the picture is on the device. The board remembers where that is.
    fn look(&self) -> Option<Result<(), String>> {
        let new = match self.app.seats.watched(&self.seat.n) {
            Ok(now) => arrived(&self.before, now)?,
            Err(e) => return Some(Err(e)),
        };
        if let Some(ip) = new {
            match self.app.seats.at(&self.devices, ip) {
                // Somebody has made up their mind and opened it elsewhere.
                Some(id) if id != self.device.id => {
                    return Some(Err(format!(
                        "{} ist inzwischen {} zu sehen",
                        self.seat.label,
                        at(self.app, &[id])
                    )));
                }
                _ => self.app.seats.remember(ip, &self.device.id),
            }
        }
        Some(Ok(()))
    }
}

/// Waits for a laptop or a tablet that sleeps: it comes by as soon as it wakes up. True: before that somebody has opened
/// Moonlight there, which is as good.
fn awake(run: &Run, d: &Device, v: &SeatView) -> Result<bool, String> {
    run.step("wake");
    let text = format!(
        "{} meldet sich nicht. Mach es an oder weck es auf, dann geht es von selbst weiter.",
        d.name
    );
    call(run, v, &text);
    let arrival = Arrival::new(run, d, v)?;
    let late = format!("{} hat sich nicht gemeldet", d.name);
    let opened = run.wait(900, &late, || match arrival.look() {
        Some(r) => Some(r.map(|()| true)),
        None => run.app.devices.there(d).then_some(Ok(false)),
    })?;
    run.hint("");
    Ok(opened)
}

/// Has Moonlight opened on a device, and waits for the picture.
fn show(run: &Run, d: &Device, v: &SeatView, goal: &Goal) -> Result<(), String> {
    let app = &run.app;
    let arrival = Arrival::new(run, d, v)?;
    run.step("open");
    let mut limit = 60;
    let hand = by_hand(app, d);
    if hand {
        run.step("picture");
        let text = format!(
            "Öffne Moonlight am {} und wähle {}, „{}“",
            d.name, v.label, goal.name
        );
        call(run, v, &text);
        limit = 900;
    } else {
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
            .map_err(|e| of(d, e))?;
        run.step("picture");
        if told == Told::Locked {
            let text = format!("Entsperr {}, dann kommt das Bild.", d.name);
            call(run, v, &text);
            limit = 900;
        }
    }
    let late = format!("Am {} kam kein Bild an", d.name);
    run.wait(limit, &late, || arrival.look())?;
    if !hand && !d.proven {
        let _ = app.store.edit(|c| {
            let mut all = c.devices.iter_mut();
            if let Some(x) = all.find(|x| x.id == d.id) {
                x.proven = true;
            }
            Ok(())
        });
        app.show_devices();
    }
    Ok(())
}

/// Who has come since `before`. Nothing in it: somebody nobody can tell anything about.
fn arrived(before: &[IpAddr], now: Option<Vec<IpAddr>>) -> Option<Option<IpAddr>> {
    let now = now?;
    if now.is_empty() {
        return before.is_empty().then_some(None);
    }
    now.into_iter().find(|ip| !before.contains(ip)).map(Some)
}

/// What went wrong on a device, with its name.
fn of(d: &Device, e: String) -> String {
    if e == OFF {
        e
    } else {
        format!("{}: {e}", d.name)
    }
}

/// Brings the picture on a device that has it to the front, if that is something that can be done there.
fn front(run: &Run, d: &Device) -> Result<(), String> {
    if !run.app.devices.fronts(d) {
        return Ok(());
    }
    run.step("front");
    let device = d.clone();
    let done = run.beside(move |app| app.devices.front(&device));
    run.wait(25, "Das Gerät antwortet nicht", || lock(&done).clone())
        .map_err(|e| of(d, e))
}

// ------------------------------------------------------------ ending pictures

/// The one of the pictures that somebody means. If there is more than one they have to say which.
fn which(app: &App, v: &SeatView, device: Option<String>, question: &str) -> Result<String, No> {
    match (device, &v.streams[..]) {
        (_, []) => Err("Gerade schaut niemand zu".into()),
        (Some(id), all) if all.contains(&id) => Ok(id),
        (Some(_), _) => Err("Dort ist das Bild nicht mehr zu sehen".into()),
        (None, [one]) => Ok(one.clone()),
        (None, all) => {
            let way = |id: &String| {
                let name = app
                    .device(id)
                    .map_or_else(|| "Unbekanntes Gerät".into(), |d| d.name);
                Way::new(name, json!({ "device": id }))
            };
            Err(No::Ask(question.into(), all.iter().map(way).collect()))
        }
    }
}

/// How long it takes to end these, in seconds.
fn ending(app: &App, ids: &[String]) -> u32 {
    if obey(app, ids) { 4 } else { 7 }
}

/// Ends the picture on one device. The game goes on.
pub fn leave(app: &Arc<App>, name: &str, device: Option<String>) -> Result<u64, No> {
    let v = app.seats.view(name).ok_or("Diesen Seat gibt es nicht")?;
    let id = which(app, &v, device, "Wo soll das Bild enden?")?;
    let ids = std::slice::from_ref(&id);
    let mut plan = Plan::new("leave", format!("Bild {} beenden", at(app, ids))).step(
        "leave",
        "Den Stream dort beenden",
        ending(app, ids),
    );
    plan.dev.clone_from(&id);
    plan.seat.clone_from(&v.n);
    begin(app, plan, move |run| {
        let (app, name) = (&run.app, &v.n);
        // A game may have begun since somebody asked for this, or another device come.
        let look = || {
            watch::seats(app);
            app.seats.view(name).ok_or("Diesen Seat gibt es nicht mehr")
        };
        end(run, &look()?, |x| x == id)?;
        // The one that is left gets the size it would have had alone.
        let v = look()?;
        if let [last] = &v.streams[..]
            && v.app.as_ref().is_some_and(|a| a.dev != *last)
            && let Some(d) = app.device(last)
        {
            resize(app, name, &d);
        }
        Ok(())
    })
}

/// Ends the pictures on some of the devices, for whom `which` is true. Whatever game there is goes on.
fn end(run: &Run, v: &SeatView, which: impl Fn(&str) -> bool) -> Result<(), String> {
    let (app, name) = (&run.app, &v.n);
    run.step("leave");
    let devices = app.store.get(|c| c.devices.clone());
    let Some(all) = app.seats.viewers(name, &devices)? else {
        return Ok(());
    };
    // Somebody is there, but nobody can tell who.
    let unknown = all.is_empty();
    let named: Vec<_> = if unknown {
        v.streams.clone()
    } else {
        all.iter().map(|(_, id)| id.clone()).collect()
    };
    let mut ids: Vec<String> = Vec::new();
    for id in named.into_iter().filter(|id| which(id)) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let last = all.iter().all(|(_, id)| which(id));
    let all = all.into_iter().filter(|(_, id)| which(id));
    let these: Vec<_> = all.map(|(ip, _)| ip).collect();
    // The device itself does it best: its Moonlight does not take it for an error then.
    if obey(app, &ids) && dismissed(run, name, &ids, &these)? {
        return Ok(());
    }
    let shelf = app.seats.shelf(name).unwrap_or_default();
    if last && at_stake(v, &shelf).is_none() {
        return close(run, v);
    }
    if !unknown {
        let (seat, who) = (app.seats.open(name)?, these.clone());
        let done = run.beside(move |_| seat.cut(&who).map_err(|e| e.to_string()));
        match run.wait(60, "it takes too long", || lock(&done).clone()) {
            Err(e) if e != OFF => crate::log!("the picture cannot be ended: {e}"),
            r => return r,
        }
    }
    let place = at(app, &ids);
    run.hint(&format!(
        "Beende den Stream {place}. Das Spiel läuft weiter."
    ));
    run.wait(
        180,
        &format!("Der Stream {place} läuft noch"),
        || match app.seats.watched(name) {
            Ok(now) => gone(now, &these).then_some(Ok(())),
            Err(e) => Some(Err(e)),
        },
    )
}

/// Whether nothing is heard any more of `these`. If it is not known who they are, nobody at all may be there.
fn gone(now: Option<Vec<IpAddr>>, these: &[IpAddr]) -> bool {
    // An empty list is somebody, and nobody can tell who.
    now.is_none_or(|now| {
        !now.is_empty() && !these.is_empty() && !now.iter().any(|ip| these.contains(ip))
    })
}

/// Tells these devices to end their streams, and waits until nothing is heard of them any more. False if one does not.
fn dismissed(run: &Run, name: &str, ids: &[String], these: &[IpAddr]) -> Result<bool, String> {
    let app = &run.app;
    let home = app.store.get(|c| c.home.clone());
    let told: Vec<_> = ids
        .iter()
        .filter_map(|id| app.device(id))
        .map(|d| {
            let home = home.clone();
            run.beside(move |app| app.devices.leave(&d, &home).map_err(|e| of(&d, e)))
        })
        .collect();
    let heard = told
        .iter()
        .try_for_each(|done| run.wait(40, "keine Antwort", || lock(done).clone()))
        .and_then(|()| {
            run.wait(20, "der Stream läuft weiter", || {
                match app.seats.watched(name) {
                    Ok(now) => gone(now, these).then_some(Ok(())),
                    Err(e) => Some(Err(e)),
                }
            })
        });
    match heard {
        Ok(()) => Ok(true),
        Err(e) if e == OFF => Err(e),
        Err(e) => {
            crate::log!("the picture did not leave by itself: {e}");
            Ok(false)
        }
    }
}

// ---------------------------------------------------------------------- size

/// "2960x1848@240Hz", as `seats` writes it down: the size, and the frame rate the device asked for, which is half of it.
fn mode(m: &str) -> Option<(u32, u32, u32)> {
    let (size, hz) = m.strip_suffix("Hz")?.split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let number = |s: &str, most: u32| {
        let n: u32 = s
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())??;
        (1..=most).contains(&n).then_some(n)
    };
    Some((
        number(w, 16384)?,
        number(h, 16384)?,
        number(hz, 1000)?.div_ceil(2),
    ))
}

/// Has the picture take the size of a device that shows it.
pub fn fit(app: &App, name: &str, device: Option<String>) -> Result<(), No> {
    let v = app.seats.view(name).ok_or("Diesen Seat gibt es nicht")?;
    let id = which(
        app,
        &v,
        device,
        "Nach welchem Gerät soll sich das Bild richten?",
    )?;
    let d = app.device(&id).filter(|d| mode(&d.mode).is_some()).ok_or(
        "Dieses Gerät hat seine Bildgröße noch nie genannt. Starte dort einmal etwas direkt in Moonlight.",
    )?;
    if v.streams.len() > 1 && !games::shares(&app.paths, name) {
        return Err(No::Because(format!(
            "Solange mehrere Geräte zuschauen, kann das Sunshine auf {} dabei abstürzen. Beende das Bild erst auf den anderen.",
            v.label
        )));
    }
    Ok(settle(app, name, &d)?)
}

/// After every look at the seats: whoever joins a stream or stays behind has no way to tell the seat.
pub fn tend(app: &App) {
    let rate = |id: &str| app.device(id).and_then(|d| mode(&d.mode)).map(|m| m.2);
    for (name, turn) in app.seats.turns(rate) {
        match turn {
            Turn::Alone(id) => {
                if let Some(d) = app.device(&id) {
                    resize(app, &name, &d);
                }
            }
            // A game that would draw more of them only has a longer queue on the slower screen.
            Turn::Rate(fps) => {
                let line = format!("{BIN}-fps {fps}");
                let told = app.seats.open(&name).map(|s| s.exec(&line));
                if let Err(e) = told.and_then(|r| r.map_err(|e| e.to_string())) {
                    crate::log!("{name} keeps its frame rate: {e}");
                }
            }
        }
    }
}

/// The same for a picture that has moved. What cannot be done stays as it is: there is a picture, only not as large as it
/// could be.
fn resize(app: &App, name: &str, d: &Device) {
    if let Err(e) = settle(app, name, d) {
        crate::log!("{name} keeps the size of the picture: {e}");
    }
}

/// Does for a device what Sunshine does for one that comes while nobody else is there: the seat takes its size and its frame
/// rate, and the note says who plays.
fn settle(app: &App, name: &str, d: &Device) -> Result<(), String> {
    let (w, h, fps) =
        mode(&d.mode).ok_or_else(|| format!("nobody knows the size of {}", d.name))?;
    let shelf = app.seats.shelf(name).unwrap_or_default();
    let client = shelf
        .clients
        .iter()
        .find(|c| c.on && d.clients.contains(&c.n));
    let v = app.seats.view(name).unwrap_or_default();
    let of = v.app.unwrap_or_default();
    // Sunshine takes up another frame rate only along with another size. If the size stays, it is a little smaller for a
    // moment.
    let first = if of.fps != fps && v.out.is_some_and(|o| (o.w, o.h) == (w, h)) {
        let less = w.saturating_sub(2);
        format!("SUNSHINE_CLIENT_WIDTH={less} {BIN}-resize; sleep 0.4; ")
    } else {
        String::new()
    };
    let env = environment(
        &AppView {
            w,
            h,
            fps,
            hdr: false,
            ..of
        },
        client.map(|c| c.n.as_str()),
    );
    app.seats
        .open(name)?
        .exec(&format!(
            "{env}; {first}{BIN}-resize; {BIN}-fps; {BIN}-session"
        ))
        .map_err(|e| e.to_string())?;
    app.seats.fits(name);
    Ok(())
}

/// What Sunshine tells the programs it starts.
fn environment(a: &AppView, client: Option<&str>) -> String {
    let mut env = format!(
        "export SUNSHINE_APP_ID={} SUNSHINE_APP_NAME={}",
        a.id.unwrap_or(0),
        util::quote(&a.n)
    );
    if a.fps > 0 {
        env.push_str(&format!(" SUNSHINE_CLIENT_WIDTH={} SUNSHINE_CLIENT_HEIGHT={} SUNSHINE_CLIENT_FPS={} SUNSHINE_CLIENT_HDR={}", a.w, a.h, a.fps, a.hdr));
    }
    if let Some(n) = client {
        env.push_str(&format!(" SUNSHINE_CLIENT_NAME={}", util::quote(n)));
    }
    env
}

// ------------------------------------------------------------------- entries

/// Until a game is to be seen after the desktop was opened, in seconds. Steam starts anew for that, and may have to load.
const LOADS: u64 = 240;

/// The desktop has Steam start anew, for half a minute. Whoever asks it for a game meanwhile gets a second Steam, or nothing
/// at all. Polyseat's script holds this lock for as long as it is at it.
const STEAM: &str = "l=\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/polyseat-steam.lock\"; [ ! -e \"$l\" ] || flock -w 120 \"$l\" true";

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
    let env = environment(
        &AppView {
            id: Some(game.id),
            n: game.n.clone(),
            ..was
        },
        None,
    );
    let seat = app.seats.open(name)?;
    seat.exec(&format!("{STEAM}; {env}; {line}"))
        .map_err(|e| e.to_string())
}

/// Ends the game and closes the entry, and with it every picture.
fn close(run: &Run, v: &SeatView) -> Result<(), String> {
    let app = &run.app;
    run.step("quit");
    if v.game.is_some() {
        app.seats
            .open(&v.n)?
            .end_game()
            .map_err(|e| e.to_string())?;
    }
    if v.app.is_some() || !v.streams.is_empty() {
        // Its undo commands give a game ten seconds to end by itself.
        sunshine(app, &v.n, "/api/apps/close", &json!({}), 45)?;
        run.wait(45, "Das laufende Spiel lässt sich nicht beenden", || {
            watch::seats(app);
            app.seats
                .view(&v.n)
                .is_none_or(|v| v.app.is_none() && v.streams.is_empty())
                .then_some(Ok(()))
        })?;
    }
    Ok(())
}

/// Asks the Sunshine of a seat for something, as its own web page would.
fn sunshine(app: &App, name: &str, path: &str, body: &Value, limit: u64) -> Result<(), String> {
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
    let body = body.to_string();
    let req = httpc::Request {
        method: "POST",
        path,
        headers: &[
            ("Authorization", &login),
            ("Content-Type", "application/json"),
        ],
        body: body.as_bytes(),
        timeout: Duration::from_secs(limit),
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
    let said: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    match r.status {
        // It also says 200 when it has not done it.
        200 if said["status"] != false => Ok(()),
        200 => Err(format!(
            "Sunshine lehnt ab: {}",
            said["error"].as_str().unwrap_or("ohne Grund")
        )),
        s => Err(format!("Sunshine sagt {s}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_comes_is_not_whoever_was_there() {
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        assert_eq!(arrived(&[], None), None);
        assert_eq!(arrived(&[], Some(vec![])), Some(None));
        assert_eq!(arrived(&[], Some(vec![ip(1)])), Some(Some(ip(1))));
        let before = [ip(1), ip(2)];
        assert_eq!(arrived(&before, Some(vec![ip(2)])), None);
        assert_eq!(arrived(&before, Some(vec![])), None, "it may be them");
        let now = vec![ip(2), ip(3)];
        assert_eq!(arrived(&before, Some(now)), Some(Some(ip(3))));
    }

    #[test]
    fn who_has_to_be_gone() {
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        assert!(gone(None, &[ip(1)]));
        assert!(gone(None, &[]));
        assert!(gone(Some(vec![ip(2)]), &[ip(1)]));
        assert!(!gone(Some(vec![ip(2), ip(1)]), &[ip(1)]));
        assert!(!gone(Some(vec![]), &[ip(1)]), "it may be the one");
        assert!(!gone(Some(vec![ip(2)]), &[]), "so may this");
    }

    #[test]
    fn sizes() {
        assert_eq!(mode("2960x1820@240Hz"), Some((2960, 1820, 120)));
        assert_eq!(mode("1920x1080@60Hz"), Some((1920, 1080, 30)));
        for bad in [
            "",
            "2960x1820",
            "2960x1820@240",
            "x1820@240Hz",
            "2960x@240Hz",
            "x@Hz",
            "0x1820@240Hz",
            "2960x18200000@240Hz",
            "+2960x1820@240Hz",
            "2960x1820@2400Hz",
            "2960x1820@240Hz; reboot",
        ] {
            assert_eq!(mode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn what_a_program_is_told() {
        let a = AppView {
            n: "Baldur's Gate".into(),
            id: Some(7),
            w: 2960,
            h: 1820,
            fps: 120,
            ..AppView::default()
        };
        let size = "SUNSHINE_CLIENT_WIDTH=2960 SUNSHINE_CLIENT_HEIGHT=1820 SUNSHINE_CLIENT_FPS=120 SUNSHINE_CLIENT_HDR=false";
        let start = r"export SUNSHINE_APP_ID=7 SUNSHINE_APP_NAME='Baldur'\''s Gate'";
        assert_eq!(environment(&a, None), format!("{start} {size}"));
        assert_eq!(
            environment(&a, Some("Tab $(x)")),
            format!("{start} {size} SUNSHINE_CLIENT_NAME='Tab $(x)'")
        );
        assert_eq!(
            environment(&AppView { fps: 0, ..a }, None),
            start,
            "nobody knows the size"
        );
    }
}
