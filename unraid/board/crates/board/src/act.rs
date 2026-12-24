//! Everything the board can do for a phone. This list is the whole of it: a request that is not one of these is refused,
//! and nothing in it becomes a path, a command or an address without being looked up or checked first.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::access::{self, Who};
use crate::alerts::FLOOR;
use crate::app::{App, Note};
use crate::config::{Device, Key, Notify, Open, Push, slug};
use crate::devices::{self, Known, MOONLIGHT};
use crate::door::Sign;
use crate::frames::SLOWEST;
use crate::http::Reply;
use crate::jobs::{self, No};
use crate::play::State;
use crate::screens::{self, Go, Other};
use crate::util::{self, lock};
use crate::{calm, last, watch, web};

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Do {
    PlayStart,
    PlayStop,
    PlayRecover,
    PlayExtend {
        minutes: u32,
    },
    /// Zero switches the timer off.
    Sleep {
        minutes: u32,
    },
    Mode {
        to: String,
    },
    Go {
        device: String,
        seat: String,
        app: Option<u32>,
        #[serde(default)]
        force: bool,
        /// What becomes of the picture where it is now.
        other: Option<Other>,
        #[serde(default)]
        grace: u8,
    },
    /// The game that was played last, where it was played last or on another device.
    Resume {
        device: Option<String>,
        #[serde(default)]
        force: bool,
        other: Option<Other>,
        #[serde(default)]
        grace: u8,
    },
    /// Ends the picture on a device. The game goes on.
    Leave {
        seat: String,
        device: Option<String>,
    },
    Cancel,
    Dismiss,
    SeatStart {
        seat: String,
    },
    SeatStop {
        seat: String,
    },
    SeatRestart {
        seat: String,
    },
    SeatUpdate {
        seat: String,
    },
    SteamRefresh {
        seat: String,
    },
    Focus {
        seat: String,
        id: i64,
    },
    CloseWindow {
        seat: String,
        id: i64,
    },
    Launch {
        seat: String,
        app: u32,
        #[serde(default)]
        force: bool,
    },
    KillGame {
        seat: String,
    },
    Fit {
        seat: String,
        device: Option<String>,
    },
    /// A report on the next seconds of a game alone. Zero calls it off.
    Measure {
        seat: String,
        seconds: u32,
    },
    PlayForget {
        id: i64,
    },
    /// Somebody gets less of the processor while a game runs, or no longer.
    Quiet {
        who: String,
        on: bool,
    },
    /// A game draws at most so many pictures a second. Zero: as many as the device gets.
    Limit {
        game: String,
        fps: u32,
    },
    Pair {
        seat: String,
        pin: String,
        name: String,
    },
    PairDiscard {
        seat: String,
        id: String,
    },
    Unpair {
        seat: String,
        id: String,
    },
    DeviceSave {
        id: Option<String>,
        name: String,
        kind: String,
        clients: Vec<String>,
        by: String,
        #[serde(default)]
        addr: String,
        #[serde(default)]
        service: String,
    },
    DeviceRemove {
        id: String,
    },
    DeviceTest {
        id: String,
    },
    HomeServices,
    /// The device that asks wants notifications, or no longer.
    Subscribe {
        endpoint: String,
        p256dh: String,
        auth: String,
    },
    Unsubscribe,
    PushTest,
    /// A code for one more device.
    Invite,
    KeySave {
        id: String,
        name: String,
    },
    KeyRemove {
        id: String,
    },
    /// What to type on a Windows PC to get its helper.
    HelperLine {
        id: String,
    },
    /// Where an Android device gets its helper.
    HelperPage {
        id: String,
    },
    Settings {
        notify: Option<Notify>,
        fps: Option<bool>,
        /// Pictures of a game that stutters.
        shots: Option<bool>,
        /// Games come first when all cores have work.
        first: Option<bool>,
        home_url: Option<String>,
        /// Written, never read back.
        home_token: Option<String>,
    },
}

type Answer = Result<Value, No>;

pub fn act(app: &Arc<App>, who: &Who, body: &[u8]) -> Reply {
    let what: Do = match serde_json::from_slice(body) {
        Ok(d) => d,
        Err(e) => {
            crate::log!("a request the board does not know: {e}");
            return Reply::error(400, "Das kennt das Board nicht. Lade die Seite neu.");
        }
    };
    let result = run(app, who, what);
    app.hub.nudge();
    match result {
        Ok(v) => Reply::json(200, &v),
        Err(No::Because(t)) => Reply::error(409, &t),
        Err(No::Ask(t, ways)) => Reply::json(409, &json!({ "ask": t, "ways": ways })),
    }
}

fn job(id: Result<u64, No>) -> Answer {
    id.map(|id| json!({ "job": id }))
}

fn ok() -> Answer {
    Ok(json!({ "ok": true }))
}

fn run(app: &Arc<App>, who: &Who, what: Do) -> Answer {
    match what {
        Do::PlayStart => job(jobs::start(app)),
        Do::PlayStop => job(jobs::stop(app)),
        Do::PlayRecover => job(jobs::repair(app)),
        Do::PlayExtend { minutes } => {
            if !(1..=720).contains(&minutes) {
                return Err("Höchstens zwölf Stunden auf einmal".into());
            }
            let (until, last) = app.play.extend(minutes)?;
            Ok(json!({ "until": until, "last": last }))
        }
        Do::Sleep { minutes } => sleep(app, minutes),
        Do::Mode { to } => job(jobs::mode(app, &to)),
        Do::Go {
            device,
            seat,
            app: entry,
            force,
            other,
            grace,
        } => job(screens::go(
            app,
            Go {
                device,
                seat,
                app: entry,
                force,
                other,
                grace,
            },
        )),
        Do::Resume {
            device,
            force,
            other,
            grace,
        } => {
            let (last, entry) =
                last::find(app).ok_or("Das Board hat noch nicht gesehen, was du spielst")?;
            job(screens::go(
                app,
                Go {
                    device: device.unwrap_or(last.device),
                    seat: last.seat,
                    app: Some(entry),
                    force,
                    other,
                    grace,
                },
            ))
        }
        Do::Leave { seat, device } => job(screens::leave(app, &seat, device)),
        Do::Cancel => {
            app.jobs.cancel();
            ok()
        }
        Do::Dismiss => {
            app.jobs.dismiss(app);
            ok()
        }
        Do::SeatStart { seat } => seat_call(app, &seat, "start"),
        Do::SeatStop { seat } => seat_call(app, &seat, "stop"),
        Do::SeatRestart { seat } => job(jobs::restart(app, &seat)),
        Do::SeatUpdate { seat } => job(jobs::update(app, &seat)),
        Do::SteamRefresh { seat } => {
            if app.seats.view(&seat).is_some_and(|v| v.game.is_some()) {
                return Err("Nicht, solange ein Spiel läuft".into());
            }
            exec(app, &seat, "setsid /usr/local/bin/polyseat-steam refresh")
        }
        Do::Focus { seat, id } => {
            app.seats
                .open(&seat)?
                .focus(id)
                .map_err(|e| e.to_string())?;
            watch::seats(app);
            ok()
        }
        Do::CloseWindow { seat, id } => {
            app.seats
                .open(&seat)?
                .close(id)
                .map_err(|e| e.to_string())?;
            ok()
        }
        Do::Launch {
            seat,
            app: entry,
            force,
        } => {
            jobs::free(app)?;
            let shelf = app.seats.shelf(&seat).ok_or("Diesen Seat gibt es nicht")?;
            let game = shelf
                .games
                .iter()
                .find(|g| g.id == entry)
                .ok_or("Diesen Eintrag gibt es nicht mehr")?;
            let running = app.seats.view(&seat).and_then(|v| v.game);
            if let Some(old) = running.filter(|_| !force) {
                let text = format!(
                    "„{}“ läuft noch. „{}“ trotzdem dazu starten?",
                    old.n, game.n
                );
                return Err(No::yes(text, "Dazu starten"));
            }
            screens::launch(app, &seat, game)?;
            ok()
        }
        Do::KillGame { seat } => {
            let name = app.seats.view(&seat).and_then(|v| v.game).map(|g| g.n);
            crate::log!(
                "ending the game in {seat}: {}",
                name.as_deref().unwrap_or("?")
            );
            app.seats
                .open(&seat)?
                .end_game()
                .map_err(|e| e.to_string())?;
            ok()
        }
        Do::Fit { seat, device } => {
            jobs::free(app)?;
            screens::fit(app, &seat, device)?;
            ok()
        }
        Do::Measure { seat, seconds } => {
            if seconds != 0 && !(10..=600).contains(&seconds) {
                return Err("Zwischen zehn Sekunden und zehn Minuten".into());
            }
            let v = app.seats.view(&seat).ok_or("Diesen Seat gibt es nicht")?;
            if v.streams.is_empty() && seconds != 0 {
                return Err("Gerade schaut niemand zu".into());
            }
            app.plays.measure(&seat, seconds);
            ok()
        }
        Do::PlayForget { id } => {
            app.album.forget(id);
            if !app.plays.forget(id) {
                return Err("Diese Auswertung gibt es nicht mehr".into());
            }
            app.plays.show(&app.hub);
            ok()
        }
        Do::Quiet { who, on } => {
            if on && !calm::can(&who) {
                return Err("Das lässt sich nicht bremsen".into());
            }
            app.store.edit(|c| {
                c.quiet.retain(|w| *w != who);
                if on {
                    if c.quiet.len() >= calm::MOST {
                        return Err("Mehr lassen sich nicht bremsen".into());
                    }
                    c.quiet.push(who);
                }
                Ok(())
            })?;
            app.show_settings();
            ok()
        }
        Do::Limit { game, fps } => {
            if fps != 0 && !(SLOWEST..=500).contains(&fps) {
                return Err("Zwischen 30 und 500 Bildern in der Sekunde".into());
            }
            app.store.edit(|c| {
                if fps == 0 {
                    c.limits.remove(&game);
                    return Ok(());
                }
                let fine = !game.is_empty() && game.len() <= 300;
                if !fine || c.limits.len() >= LIMITS && !c.limits.contains_key(&game) {
                    return Err("Diese Grenze kann das Board sich nicht merken".into());
                }
                c.limits.insert(game, fps);
                Ok(())
            })?;
            app.show_settings();
            ok()
        }
        Do::Pair { seat, pin, name } => pair(app, &seat, &pin, &name),
        Do::PairDiscard { seat, id } => {
            known(app, &seat)?;
            app.daemon.post(
                &format!("/api/seats/{seat}/pending/discard"),
                Some(&json!({ "id": id })),
                15,
            )?;
            ok()
        }
        Do::Unpair { seat, id } => {
            known(app, &seat)?;
            app.daemon.post(
                &format!("/api/seats/{seat}/unpair"),
                Some(&json!({ "uuid": id })),
                15,
            )?;
            ok()
        }
        Do::DeviceSave {
            id,
            name,
            kind,
            clients,
            by,
            addr,
            service,
        } => save_device(
            app,
            id,
            Draft {
                name,
                kind,
                clients,
                by,
                addr,
                service,
            },
        ),
        Do::DeviceRemove { id } => {
            app.store.edit(|c| {
                let i = c
                    .devices
                    .iter()
                    .position(|d| d.id == id)
                    .ok_or("Dieses Gerät gibt es nicht")?;
                // Its pairings stay; without this it would be back in two seconds.
                let gone = c.devices.remove(i).clients;
                c.hidden.extend(gone);
                Ok(())
            })?;
            app.show_devices();
            ok()
        }
        Do::DeviceTest { id } => test_device(app, &id),
        Do::HomeServices => {
            Ok(json!({ "services": devices::home_services(&app.store.get(|c| c.home.clone()))? }))
        }
        Do::Subscribe {
            endpoint,
            p256dh,
            auth,
        } => {
            let to = Push {
                endpoint,
                p256dh,
                auth,
            };
            subscribe(app, own(who)?, to)
        }
        Do::Unsubscribe => edit_key(app, own(who)?, |k| k.push = None),
        Do::PushTest => {
            let note = Note {
                k: "test",
                t: "Das Board meldet sich".into(),
                b: "So sehen Meldungen aus.".into(),
                u: "start",
                a: vec![],
                ttl: 60,
                urgent: true,
            };
            if !app.page_one(own(who)?, note) {
                return Err("Dieses Gerät ist nicht für Meldungen angemeldet".into());
            }
            ok()
        }
        Do::Invite => Ok(access::invite(app, &open_door(app)?)?),
        Do::KeySave { id, name } => {
            let name = access::plain(&name);
            if name.is_empty() {
                return Err("Gib dem Gerät einen Namen".into());
            }
            edit_key(app, &id, |k| k.name = name)
        }
        Do::KeyRemove { id } => {
            if !access::disconnect(app, &id)? {
                return Err(NO_KEY.into());
            }
            ok()
        }
        Do::HelperLine { id } => {
            let door = helper_door(app, &id)?;
            Ok(access::helper_line(app, &door.base, &id)?)
        }
        Do::HelperPage { id } => {
            let door = helper_door(app, &id)?;
            if !web::has_android() {
                return Err(web::NO_ANDROID.into());
            }
            Ok(access::helper_page(app, &door, &id)?)
        }
        Do::Settings {
            notify,
            fps,
            shots,
            first,
            home_url,
            home_token,
        } => {
            if let Some(u) = home_url.as_deref().filter(|u| !u.is_empty()) {
                devices::check_home_url(u)?;
            }
            if home_token
                .as_deref()
                .is_some_and(|t| t.len() > 512 || !t.bytes().all(|b| b.is_ascii_graphic()))
            {
                return Err("Das ist kein Token von Home Assistant".into());
            }
            app.store.edit(|c| {
                if let Some(n) = notify {
                    c.notify = Notify {
                        ram_gb: n.ram_gb.clamp(FLOOR.0 + 0.5, 40.0),
                        ..n
                    };
                }
                if let Some(on) = fps {
                    c.unmeasured = !on;
                }
                if let Some(on) = shots {
                    c.unseen = !on;
                }
                if let Some(on) = first {
                    c.equal = !on;
                }
                if let Some(u) = home_url {
                    // The token goes to that address in clear text. Whoever names a new one has to know the token, or
                    // any connected device could have it sent to itself.
                    let same = devices::home_target(&u) == devices::home_target(&c.home.url);
                    if !same && !c.home.token.is_empty() && home_token.is_none() {
                        return Err(
                            "Für eine andere Adresse braucht das Board auch das Token noch einmal"
                                .into(),
                        );
                    }
                    c.home.url = u;
                }
                if let Some(t) = home_token {
                    c.home.token = t;
                }
                Ok(())
            })?;
            app.show_settings();
            app.show_devices();
            ok()
        }
    }
}

const NO_KEY: &str = "Dieses Gerät ist nicht mehr verbunden";
/// Nobody has more games with a limit of their own.
const LIMITS: usize = 200;

/// The device that asks. This server itself has nothing to show a notification on.
fn own(who: &Who) -> Result<&str, No> {
    match who {
        Who::App(id) => Ok(id),
        _ => Err("Das geht nur auf dem Gerät selbst".into()),
    }
}

fn open_door(app: &App) -> Result<Sign, No> {
    let door = lock(&app.sign).clone();
    if door.base.is_empty() {
        return Err("Das Board ist gerade nicht aus dem Heimnetz erreichbar".into());
    }
    Ok(door)
}

/// The way a helper for this device can take. It has no person who could wave a bad certificate through.
fn helper_door(app: &App, id: &str) -> Result<Sign, No> {
    let d = app.device(id).ok_or("Dieses Gerät gibt es nicht")?;
    if d.open != Open::Helper {
        return Err("Speichere erst, dass dieses Gerät einen Helfer bekommt".into());
    }
    let door = open_door(app)?;
    if !door.trusted {
        return Err("Der Helfer kommt nur zu einem Server mit gültigem Zertifikat. Unraid holt eins unter Settings, Management Access.".into());
    }
    Ok(door)
}

fn edit_key(app: &App, id: &str, change: impl FnOnce(&mut Key)) -> Answer {
    app.store.edit(|c| {
        change(c.keys.iter_mut().find(|k| k.id == id).ok_or(NO_KEY)?);
        Ok(())
    })?;
    app.show_settings();
    ok()
}

fn known(app: &App, seat: &str) -> Result<(), No> {
    app.seats
        .view(seat)
        .map(drop)
        .ok_or_else(|| "Diesen Seat gibt es nicht".into())
}

fn seat_call(app: &App, seat: &str, verb: &str) -> Answer {
    known(app, seat)?;
    jobs::free(app)?;
    app.daemon
        .post(&format!("/api/seats/{seat}/{verb}"), None, 30)?;
    watch::seats(app);
    ok()
}

fn exec(app: &App, seat: &str, command: &str) -> Answer {
    app.seats
        .open(seat)?
        .exec(command)
        .map_err(|e| e.to_string())?;
    ok()
}

fn sleep(app: &App, minutes: u32) -> Answer {
    if minutes == 0 {
        app.alerts.set_sleep(None);
        return Ok(json!({ "sleep": null }));
    }
    if minutes > 720 {
        return Err("Höchstens zwölf Stunden".into());
    }
    if !matches!(app.play.look().state, State::Running | State::Starting) {
        return Err("Polyseat läuft nicht".into());
    }
    let at = util::now() + i64::from(minutes) * 60;
    app.alerts.set_sleep(Some(at));
    Ok(json!({ "sleep": at }))
}

fn pair(app: &App, seat: &str, pin: &str, name: &str) -> Answer {
    known(app, seat)?;
    if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Die PIN hat vier Ziffern".into());
    }
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    if name.is_empty() {
        return Err("Gib dem Gerät einen Namen".into());
    }
    // Sunshine answers when the device has proven that it knows the PIN, or gives up after ten seconds.
    app.daemon.post(
        &format!("/api/seats/{seat}/pair"),
        Some(&json!({ "pin": pin, "name": name })),
        50,
    )?;
    // A device the owner once took off the board and pairs again is wanted again.
    if app.store.get(|c| c.hidden.contains(&name)) {
        app.store.edit(|c| {
            c.hidden.retain(|h| *h != name);
            Ok(())
        })?;
    }
    lock(&app.pairs).retain(|p| p.seat != seat);
    ok()
}

struct Draft {
    name: String,
    kind: String,
    clients: Vec<String>,
    by: String,
    addr: String,
    service: String,
}

fn save_device(app: &App, id: Option<String>, d: Draft) -> Answer {
    let name: String = d
        .name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(30)
        .collect();
    if name.is_empty() {
        return Err("Gib dem Gerät einen Namen".into());
    }
    if !["tv", "laptop", "tablet", "pc"].contains(&d.kind.as_str()) {
        return Err("Diese Art von Gerät gibt es nicht".into());
    }
    let old = id.as_deref().and_then(|id| app.device(id));
    if id.is_some() && old.is_none() {
        return Err("Dieses Gerät gibt es nicht mehr".into());
    }
    let offers = app.seats.offers();
    // Paired with a seat, or a name some device here has already: two of them can become one.
    let known: Vec<String> = app.store.get(|c| {
        let all = c.devices.iter().flat_map(|x| &x.clients);
        all.cloned().collect()
    });
    let paired = |n: &String| {
        known.contains(n) || offers.values().any(|o| o.clients.iter().any(|c| c.n == *n))
    };
    if !d.clients.iter().all(paired) {
        return Err("Dieser Name ist an keinem Seat gekoppelt".into());
    }
    let open = match d.by.as_str() {
        "hand" => Open::Hand,
        "adb" => {
            let addr = devices::private_addr(&d.addr)?;
            // The test finds out which Moonlight is installed there.
            let package = match old.as_ref().map(|o| &o.open) {
                Some(Open::Adb { package, .. }) => package.clone(),
                _ => MOONLIGHT.into(),
            };
            Open::Adb { addr, package }
        }
        "helper" => Open::Helper,
        "home" if devices::service_ok(&d.service) => Open::Home {
            service: d.service,
            package: MOONLIGHT.into(),
        },
        "home" => return Err("Wähle das Gerät aus der Liste von Home Assistant".into()),
        _ => return Err("So kann das Board kein Gerät öffnen".into()),
    };
    let saved = app.store.edit(|c| {
        // One paired name belongs to one device.
        for x in &mut c.devices {
            if Some(&x.id) != id.as_ref() {
                x.clients.retain(|n| !d.clients.contains(n));
            }
        }
        c.hidden.retain(|h| !d.clients.contains(h));
        let id = id.unwrap_or_else(|| slug(&name, |s| c.devices.iter().any(|x| x.id == s)));
        match c.devices.iter_mut().find(|x| x.id == id) {
            Some(x) => {
                x.proven &= x.open == open;
                (x.name, x.kind, x.clients, x.open) = (name, d.kind, d.clients, open);
            }
            None => c.devices.push(Device {
                id: id.clone(),
                name,
                kind: d.kind,
                clients: d.clients,
                open,
                ..Device::default()
            }),
        }
        // A device that lost its only name to another one was that one.
        c.devices.retain(|x| !x.clients.is_empty() || x.id == id);
        Ok(id)
    })?;
    app.show_devices();
    Ok(json!({ "id": saved }))
}

fn test_device(app: &App, id: &str) -> Answer {
    let d = app.device(id).ok_or("Dieses Gerät gibt es nicht")?;
    let home = app.store.get(|c| c.home.clone());
    let seats: Vec<Known> = app
        .seats
        .views()
        .into_iter()
        .filter_map(|v| {
            let uuid = app.seats.shelf(&v.n)?.uuid.clone();
            Some(Known {
                label: v.label,
                uuid,
            })
        })
        .collect();
    let found = app.devices.test(&d, &home, &seats)?;
    if let Some(package) = found.package {
        app.store.edit(|c| {
            for x in c.devices.iter_mut().filter(|x| x.id == id) {
                if let Open::Adb { package: p, .. } = &mut x.open {
                    p.clone_from(&package);
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "text": found.text }))
}

fn subscribe(app: &App, id: &str, to: Push) -> Answer {
    if app.store.get(|c| c.vapid.is_empty()) {
        return Err("Das Board hat noch keinen Schlüssel für Meldungen".into());
    }
    to.address().check().map_err(|e| {
        crate::log!("a device could not be registered for notifications: {e}");
        "Für die Meldungen dieses Browsers gibt es hier keinen Weg".to_owned()
    })?;
    app.store.edit(|c| {
        // The same browser under an older key: it would get everything twice.
        for k in &mut c.keys {
            k.push.take_if(|p| p.endpoint == to.endpoint);
        }
        Ok(())
    })?;
    edit_key(app, id, |k| k.push = Some(to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_the_list() {
        let know = |t: &str| serde_json::from_str::<Do>(t).is_ok();
        assert!(
            know(r#"{"do":"play_start"}"#) && know(r#"{"do":"go","device":"tv","seat":"seat1"}"#)
        );
        assert!(know(r#"{"do":"settings","home_token":"x"}"#) && know(r#"{"do":"invite"}"#));
        assert!(know(
            r#"{"do":"go","device":"tv","seat":"seat1","app":1,"force":true,"other":"stay","grace":5}"#
        ));
        assert!(
            know(r#"{"do":"resume"}"#)
                && know(r#"{"do":"resume","device":"tv","force":true,"other":"leave"}"#)
        );
        assert!(
            know(r#"{"do":"measure","seat":"seat1","seconds":60}"#)
                && know(r#"{"do":"play_forget","id":1766600000}"#)
        );
        for bad in [
            r#"{"do":"exec","command":"id"}"#,
            r#"{"do":"play_forget","id":"../board"}"#,
            r#"{"do":"measure","seat":"seat1","seconds":-1}"#,
            r#"{"do":"focus","seat":"seat1","id":1,"command":"x"}"#,
            r#"{"do":"focus","seat":"seat1","id":"1"}"#,
            "{}",
            "[]",
            r#"{"do":"play_extend","minutes":-5}"#,
            r#"{"do":"go","device":"tv","seat":"seat1","other":"both"}"#,
        ] {
            assert!(!know(bad), "{bad}");
        }
    }
}
