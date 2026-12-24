//! Getting Moonlight to open and to leave on another device.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{Device, Home, Open};
use crate::util;

pub const MOONLIGHT: &str = "com.limelight";

/// So many addresses can have an ADB key.
const KEYS: usize = 32;

/// What Moonlight needs to know.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    /// Sunshine's id of the seat.
    pub uuid: String,
    /// The seat's address, for a Moonlight that is told by name.
    pub host: String,
    pub app: u32,
    pub name: String,
}

/// What a test of a device showed.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub text: String,
    /// The Moonlight there that knows the seats, or the one that is there.
    pub package: Option<String>,
}

/// A seat, as its owner calls it and as Moonlight knows it.
pub struct Known {
    pub label: String,
    pub uuid: String,
}

pub struct Devices {
    /// The board's own ADB keys live here, each made when its device needs it.
    keys: PathBuf,
    helpers: Helpers,
}

impl Devices {
    pub fn new(keys: PathBuf) -> Devices {
        Devices {
            keys,
            helpers: Helpers::default(),
        }
    }

    pub fn helpers(&self) -> &Helpers {
        &self.helpers
    }

    fn adb(&self, addr: &str, wait: Duration) -> Result<adb::Adb, String> {
        let key = self
            .key(&private_addr(addr)?)
            .map_err(|e| format!("Der ADB-Schlüssel lässt sich nicht anlegen: {e}"))?;
        adb::Adb::connect(addr, &key, wait).map_err(|e| reason(&e))
    }

    /// Every address has a key of its own. A device proves nothing about itself, and the board signs what it is sent: with
    /// one key for all, somebody could have it connect to a machine of theirs and use the signature at the television.
    fn key(&self, addr: &str) -> std::io::Result<adb::Key> {
        let ip = addr.split(':').next().unwrap_or_default();
        let file = self.keys.join(format!("{ip}.pem"));
        if !file.exists() {
            std::fs::create_dir_all(&self.keys)?;
            if std::fs::read_dir(&self.keys)?.count() >= KEYS {
                return Err(std::io::Error::other(format!(
                    "in {} liegen schon {KEYS}, lösche die alten",
                    self.keys.display()
                )));
            }
        }
        adb::Key::open(&file)
    }

    /// Opens the stream there. Returns when the device has been told, not when the picture is there.
    pub fn open(&self, d: &Device, home: &Home, goal: &Goal) -> Result<(), String> {
        match &d.open {
            Open::Hand => Ok(()),
            Open::Adb { addr, package } => {
                let stream = adb::Stream {
                    package,
                    uuid: &goal.uuid,
                    app_id: Some(goal.app),
                    app_name: &goal.name,
                };
                let mut a = self.adb(addr, Duration::from_secs(40))?;
                adb::open_moonlight(&mut a, &stream).map_err(|e| reason(&e))
            }
            // By address, not by id: it was read a moment ago, and Moonlight goes straight there instead of waiting
            // until it has found the seat by itself.
            Open::Helper => self.helpers.ask(&d.id, "open", &goal.host, &goal.name),
            Open::Home { service, package } => {
                // NAME:VALUE:TYPE. Without a type a number becomes an integer, and Moonlight reads its extras as text.
                let extras = format!(
                    "UUID:{}:String.urlencoded,AppId:{}:String.urlencoded",
                    percent(&goal.uuid),
                    goal.app
                );
                notify(
                    home,
                    service,
                    "command_activity",
                    &json!({
                        "intent_action": "android.intent.action.VIEW",
                        "intent_package_name": package,
                        "intent_class_name": "com.limelight.ShortcutTrampoline",
                        "intent_extras": extras,
                    }),
                )
            }
        }
    }

    /// Ends the picture there and leaves the game running.
    pub fn leave(&self, d: &Device, home: &Home) -> Result<(), String> {
        match &d.open {
            Open::Hand => Err(format!("Beende den Stream am {} selbst", d.name)),
            Open::Adb { addr, package } => {
                let mut a = self.adb(addr, Duration::from_secs(10))?;
                adb::leave_moonlight(&mut a, package).map_err(|e| reason(&e))
            }
            Open::Helper => self.helpers.ask(&d.id, "leave", "", ""),
            // Moonlight ends its stream when something else comes to the front.
            Open::Home { service, .. } => notify(
                home,
                service,
                "command_launch_app",
                &json!({ "package_name": "io.homeassistant.companion.android" }),
            ),
        }
    }

    /// Asks the device who it is, and whether it knows the seats. For the setup page.
    pub fn test(&self, d: &Device, home: &Home, seats: &[Known]) -> Result<Found, String> {
        let say = |text: &str| {
            Ok(Found {
                text: text.into(),
                package: None,
            })
        };
        match &d.open {
            Open::Hand => say("Moonlight öffnest du dort selbst"),
            Open::Adb { addr, .. } => {
                let mut a = self.adb(addr, Duration::from_secs(60))?;
                met(&adb::describe(&mut a).map_err(|e| reason(&e))?, seats)
            }
            Open::Helper if self.helpers.online(&d.id) => say("Der Helfer meldet sich"),
            Open::Helper => Err("Der Helfer hat sich noch nicht gemeldet".into()),
            Open::Home { service, .. } => {
                if home_services(home)?.contains(service) {
                    say("Home Assistant kennt das Gerät")
                } else {
                    Err("Home Assistant kennt dieses Gerät nicht".into())
                }
            }
        }
    }

    /// Whether the board can open Moonlight there right now, as far as it knows without asking the device.
    pub fn ready(&self, d: &Device, home: &Home) -> bool {
        match &d.open {
            Open::Hand => false,
            Open::Adb { .. } => true,
            Open::Helper => self.helpers.online(&d.id),
            Open::Home { .. } => !home.token.is_empty(),
        }
    }
}

/// What a test over ADB comes to. A television can have Moonlight and Artemis next to each other, and only one of them may be
/// paired with the seats.
fn met(device: &adb::Device, seats: &[Known]) -> Result<Found, String> {
    // "com.limelight 12.1"
    let all = device.moonlight.iter();
    let all: Vec<&str> = all.filter_map(|m| m.split_whitespace().next()).collect();
    let first = all.first().ok_or_else(|| {
        let model = &device.model;
        format!("{model}: Moonlight ist dort nicht installiert")
    })?;
    let knows = |package: &str| -> Vec<&str> {
        let there = |s: &&Known| {
            let mut hosts = device.hosts.iter();
            hosts.any(|h| h.package == package && h.uuid == s.uuid)
        };
        let those = seats.iter().filter(there);
        those.map(|s| s.label.as_str()).collect()
    };
    let mut best = (0, *first);
    let mut said = vec![];
    for package in &all {
        let known = knows(package);
        if known.len() > best.0 {
            best = (known.len(), package);
        }
        if !known.is_empty() {
            said.push(format!("{} kennt {}", title(package), known.join(" und ")));
        }
    }
    let who = format!("{} mit Android {}", device.model, device.android);
    let text = if said.is_empty() {
        let there: Vec<&str> = all.iter().map(|p| title(p)).collect();
        let (are, know) = match there.len() {
            1 => ("ist", "kennt"),
            _ => ("sind", "kennen"),
        };
        let there = there.join(" und ");
        format!("{who}. {there} {are} da, {know} aber noch keinen Seat. {PAIR}")
    } else {
        format!("{who}. {}", said.join(", "))
    };
    Ok(Found {
        text,
        package: Some(best.1.into()),
    })
}

/// What to do about a Moonlight that does not know a seat.
const PAIR: &str =
    "Öffne Moonlight am Gerät, wähle den Seat aus und gib die PIN hier unter »Geräte« ein.";

/// What a Moonlight is called on the screen of its device.
fn title(package: &str) -> &str {
    match package {
        MOONLIGHT => "Moonlight",
        "com.limelight.noir" => "Artemis",
        other => other,
    }
}

fn reason(e: &adb::Error) -> String {
    match e {
        adb::Error::Unreachable(_) => {
            "Das Gerät antwortet nicht. Ist es an, und ist Netzwerk-Debugging eingeschaltet?".into()
        }
        adb::Error::Unconfirmed => "Bestätige am Gerät einmal die Frage nach dem Debugging".into(),
        adb::Error::Refused(t) => refusal(t),
        adb::Error::Stranger(t) => format!(
            "{}. Wahrscheinlich ist dieser Seat dort noch nicht gekoppelt. {PAIR}",
            refusal(t).trim_end_matches('.')
        ),
        adb::Error::Io(e) => format!("Die Verbindung zum Gerät brach ab: {e}"),
    }
}

/// What the adb crate says in English, for what is likely to happen in a living room.
fn refusal(t: &str) -> String {
    let known = [
        ("does not wake up", "Das Gerät wacht nicht auf"),
        (
            "was told to stop",
            "Moonlight lässt sich dort nicht beenden",
        ),
        (
            "is not installed",
            "Moonlight ist dort nicht installiert oder zu alt",
        ),
        (
            "does not allow",
            "Das Gerät lässt nicht zu, dass das Board Moonlight öffnet",
        ),
        ("closed again", "Moonlight ging dort gleich wieder zu"),
        (
            "has not got to the stream",
            "Moonlight kam dort nicht bis zum Bild. Warum, steht auf dem Bildschirm",
        ),
        (
            "wireless debugging",
            "Das ist der Port von »Debugging über WLAN«. Gebraucht wird »Netzwerk-Debugging« mit Port 5555",
        ),
    ];
    match t.split_once("on the screen: ") {
        Some((_, said)) => format!("Moonlight fragt oder meldet dort: {said}"),
        None => known
            .iter()
            .find(|(e, _)| t.contains(e))
            .map_or_else(|| format!("Das Gerät lehnt ab: {t}"), |(_, g)| (*g).into()),
    }
}

/// An address the owner typed: a private one, with a port. The board connects to nothing else for them.
pub fn private_addr(text: &str) -> Result<String, String> {
    let text = text.trim();
    let addr = text.parse::<SocketAddrV4>().or_else(|_| {
        text.parse::<Ipv4Addr>()
            .map(|ip| SocketAddrV4::new(ip, 5555))
    });
    match addr {
        Ok(a) if a.ip().is_private() && a.port() >= 1024 => Ok(a.to_string()),
        _ => Err("Das ist keine Adresse aus dem Heimnetz, etwa 192.168.1.20".into()),
    }
}

// ----------------------------------------------------------- Home Assistant

fn home_call(home: &Home, method: &str, path: &str, body: &str) -> Result<Value, String> {
    if home.token.is_empty() {
        return Err("Für Home Assistant fehlt noch das Token".into());
    }
    let (host, port) =
        home_target(&home.url).ok_or("Die Adresse von Home Assistant ist nicht lesbar")?;
    let bearer = format!("Bearer {}", home.token);
    let req = httpc::Request {
        method,
        path,
        headers: &[
            ("Authorization", &bearer),
            ("Content-Type", "application/json"),
        ],
        body: body.as_bytes(),
        timeout: Duration::from_secs(8),
        max_body: 4 << 20,
    };
    let r = httpc::send(&httpc::Target::Tcp { host, port }, &req)
        .map_err(|e| format!("Home Assistant antwortet nicht: {e}"))?;
    match r.status {
        200..=299 => Ok(serde_json::from_slice(&r.body).unwrap_or(Value::Null)),
        401 | 403 => Err("Home Assistant lehnt das Token ab".into()),
        s => Err(format!("Home Assistant sagt {s}")),
    }
}

/// Home Assistant on this server or in the home network, never anywhere else: the token goes there in clear text.
pub fn home_target(url: &str) -> Option<(String, u16)> {
    let url = if url.is_empty() {
        "http://127.0.0.1:8123"
    } else {
        url
    };
    let rest = url.strip_prefix("http://")?.trim_end_matches('/');
    let addr: SocketAddrV4 = rest.parse().ok()?;
    (addr.ip().is_loopback() || addr.ip().is_private())
        .then(|| (addr.ip().to_string(), addr.port()))
}

/// Percent encoding of everything but letters and digits.
fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn check_home_url(url: &str) -> Result<(), String> {
    home_target(url)
        .map(drop)
        .ok_or_else(|| "Bitte als http://Adresse:Port aus dem Heimnetz".into())
}

fn notify(home: &Home, service: &str, message: &str, data: &Value) -> Result<(), String> {
    let mut data = data.clone();
    // A sleeping tablet hears it at once.
    data["ttl"] = 0.into();
    data["priority"] = "high".into();
    let body = json!({ "message": message, "data": data }).to_string();
    home_call(
        home,
        "POST",
        &format!("/api/services/notify/{service}"),
        &body,
    )
    .map(drop)
}

/// The phones and tablets Home Assistant can talk to.
pub fn home_services(home: &Home) -> Result<Vec<String>, String> {
    let all = home_call(home, "GET", "/api/services", "")?;
    let notify = all
        .as_array()
        .and_then(|a| a.iter().find(|d| d["domain"] == "notify"))
        .map(|d| &d["services"]);
    let names = notify
        .and_then(Value::as_object)
        .map(|o| o.keys().filter(|k| service_ok(k)).cloned().collect());
    Ok(names.unwrap_or_default())
}

pub fn service_ok(name: &str) -> bool {
    name.strip_prefix("mobile_app_").is_some_and(|n| {
        !n.is_empty() && n.len() < 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

// ----------------------------------------------------------- Windows helper

/// Work for the helpers. A helper asks and waits, so the board needs no way to reach a laptop.
#[derive(Default)]
pub struct Helpers {
    all: Mutex<HashMap<String, Helper>>,
    news: Condvar,
}

#[derive(Default)]
struct Helper {
    seen: Option<Instant>,
    waiting: VecDeque<Order>,
    done: HashMap<String, Result<(), String>>,
    next: u64,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Order {
    pub id: String,
    pub cmd: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
}

const POLL: Duration = Duration::from_secs(25);

impl Helpers {
    pub fn online(&self, id: &str) -> bool {
        util::lock(&self.all)
            .get(id)
            .and_then(|h| h.seen)
            .is_some_and(|t| t.elapsed() < POLL + Duration::from_secs(15))
    }

    /// The helper's question: is there work? Waits a while before it says no.
    pub fn next(&self, id: &str, stop: impl Fn() -> bool) -> Option<Order> {
        let end = Instant::now() + POLL;
        let mut all = util::lock(&self.all);
        loop {
            let h = all.entry(id.to_owned()).or_default();
            h.seen = Some(Instant::now());
            if let Some(o) = h.waiting.pop_front() {
                return Some(o);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || stop() {
                return None;
            }
            all = self
                .news
                .wait_timeout(all, left.min(Duration::from_secs(1)))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    pub fn done(&self, id: &str, order: &str, result: Result<(), String>) {
        if let Some(h) = util::lock(&self.all).get_mut(id) {
            // Nobody waits for a number that was never given out.
            if order.parse::<u64>().is_ok_and(|n| n > 0 && n <= h.next) {
                h.done.insert(order.to_owned(), result);
            }
        }
        self.news.notify_all();
    }

    fn ask(&self, id: &str, cmd: &'static str, host: &str, app: &str) -> Result<(), String> {
        if !self.online(id) {
            return Err("Der Helfer dort meldet sich nicht. Ist das Gerät an?".into());
        }
        let end = Instant::now() + Duration::from_secs(20);
        let mut all = util::lock(&self.all);
        let h = all.entry(id.to_owned()).or_default();
        h.next += 1;
        let number = h.next.to_string();
        h.done.clear();
        h.waiting.clear();
        h.waiting.push_back(Order {
            id: number.clone(),
            cmd,
            host: host.into(),
            app: app.into(),
        });
        self.news.notify_all();
        loop {
            if let Some(r) = all.get_mut(id).and_then(|h| h.done.remove(&number)) {
                return r;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if let Some(h) = all.get_mut(id) {
                    // Too late is worse than never: Moonlight would open when nobody expects it.
                    h.waiting.retain(|o| o.id != number);
                }
                return Err("Der Helfer dort hat nicht geantwortet".into());
            }
            all = self
                .news
                .wait_timeout(all, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn addresses() {
        assert_eq!(
            private_addr(" 192.168.1.20 ").as_deref(),
            Ok("192.168.1.20:5555")
        );
        assert_eq!(
            private_addr("10.0.0.3:5556").as_deref(),
            Ok("10.0.0.3:5556")
        );
        for bad in [
            "8.8.8.8",
            "127.0.0.1",
            "shield.local",
            "192.168.1.20:22",
            "192.168.1.20:5555 -s x",
            "",
            "169.254.1.1",
        ] {
            assert!(private_addr(bad).is_err(), "{bad}");
        }
        assert_eq!(home_target(""), Some(("127.0.0.1".into(), 8123)));
        assert_eq!(
            home_target("http://192.168.1.2:8123/"),
            Some(("192.168.1.2".into(), 8123))
        );
        assert_eq!(home_target("http://evil.example:80"), None);
        assert_eq!(home_target("http://1.2.3.4:80"), None);
        assert_eq!(percent("AB-12:,"), "AB%2D12%3A%2C");
        assert!(
            service_ok("mobile_app_tab_s9")
                && !service_ok("notify")
                && !service_ok("mobile_app_../x")
        );
    }

    #[test]
    fn a_test_says_which_moonlight_knows_the_seats() {
        let seat = |label: &str, uuid: &str| Known {
            label: label.into(),
            uuid: uuid.into(),
        };
        let seats = [seat("Seat 1", "A1"), seat("Seat 2", "B2"), seat("Neu", "")];
        let met = |moonlight: &[&str], hosts: &[(&str, &str)]| {
            let host = |(package, uuid): &(&str, &str)| adb::Host {
                package: (*package).into(),
                uuid: (*uuid).into(),
            };
            let device = adb::Device {
                model: "SHIELD".into(),
                android: "11".into(),
                moonlight: moonlight.iter().map(|m| (*m).to_owned()).collect(),
                hosts: hosts.iter().map(host).collect(),
            };
            met(&device, &seats).map(|f| (f.text, f.package.unwrap()))
        };
        let (moonlight, artemis) = ("com.limelight", "com.limelight.noir");
        let both = ["com.limelight 12.2", "com.limelight.noir 12.1.250118"];
        for (there, hosts, text, package) in [
            // As on the owner's Shield: the first one knows only an old computer.
            (
                &both[..],
                &[(moonlight, "C3"), (artemis, "A1"), (artemis, "B2")][..],
                "Artemis kennt Seat 1 und Seat 2",
                artemis,
            ),
            (
                &both,
                &[(moonlight, "A1")],
                "Moonlight kennt Seat 1",
                moonlight,
            ),
            (
                &both,
                &[(moonlight, "B2"), (artemis, "A1"), (artemis, "B2")],
                "Moonlight kennt Seat 2, Artemis kennt Seat 1 und Seat 2",
                artemis,
            ),
            (
                &both,
                &[(moonlight, "A1"), (artemis, "A1")],
                "Moonlight kennt Seat 1, Artemis kennt Seat 1",
                moonlight,
            ),
            // Gone, but its shortcuts are still there.
            (
                &both[..1],
                &[(artemis, "A1")],
                "Moonlight ist da, kennt aber noch keinen Seat. Öffne Moonlight am Gerät, wähle den Seat aus und gib die PIN hier unter »Geräte« ein.",
                moonlight,
            ),
            (
                &both,
                &[],
                "Moonlight und Artemis sind da, kennen aber noch keinen Seat. Öffne Moonlight am Gerät, wähle den Seat aus und gib die PIN hier unter »Geräte« ein.",
                moonlight,
            ),
        ] {
            let text = format!("SHIELD mit Android 11. {text}");
            assert_eq!(met(there, hosts), Ok((text, package.to_owned())));
        }
        assert_eq!(
            met(&[], &[]),
            Err("SHIELD: Moonlight ist dort nicht installiert".into())
        );
    }

    #[test]
    fn a_moonlight_that_does_not_know_the_seat_says_what_to_do() {
        let said = "Moonlight says on the screen: Verbindungsfehler: Host nicht gefunden.";
        let known = reason(&adb::Error::Refused(said.into()));
        assert_eq!(
            known,
            "Moonlight fragt oder meldet dort: Verbindungsfehler: Host nicht gefunden."
        );
        assert_eq!(
            reason(&adb::Error::Stranger(said.into())),
            format!(
                "{known} Wahrscheinlich ist dieser Seat dort noch nicht gekoppelt. Öffne Moonlight am Gerät, wähle den Seat aus und gib die PIN hier unter »Geräte« ein."
            )
        );
    }

    #[test]
    fn every_address_has_a_key_of_its_own() {
        let dir = std::env::temp_dir().join(format!("board-adb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let d = Devices::new(dir.join("adb"));
        let of = |addr: &str| d.key(addr).map(|k| k.public().to_owned());
        let tv = of("192.168.1.20:5555").unwrap();
        assert_ne!(tv, of("192.168.1.21:5555").unwrap());
        // Neither another port nor the next time makes a new one: the television would ask again.
        assert_eq!(tv, of("192.168.1.20:5556").unwrap());
        assert!(dir.join("adb/192.168.1.20.pem").is_file());
        for i in 2..KEYS {
            std::fs::write(dir.join(format!("adb/10.0.0.{i}.pem")), "x").unwrap();
        }
        assert!(of("192.168.1.22:5555").is_err());
        assert_eq!(tv, of("192.168.1.20:5555").unwrap());
        // What is no address does not become a file, whoever wrote it into board.json.
        assert!(d.adb("../../x:5555", Duration::ZERO).is_err());
        assert_eq!(std::fs::read_dir(dir.join("adb")).unwrap().count(), KEYS);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_helper_gets_its_work() {
        let h = Arc::new(Helpers::default());
        assert!(h.ask("surface", "open", "h", "a").is_err(), "nobody there");
        let other = h.clone();
        let j = std::thread::spawn(move || {
            let o = other.next("surface", || false).unwrap();
            assert_eq!(
                serde_json::to_string(&o).unwrap(),
                r#"{"id":"1","cmd":"open","host":"h","app":"Steam"}"#
            );
            other.done("surface", "99", Err("fremd".into()));
            other.done("surface", &o.id, Ok(()));
            let o = other.next("surface", || false).unwrap();
            assert_eq!(
                serde_json::to_string(&o).unwrap(),
                r#"{"id":"2","cmd":"leave"}"#
            );
            other.done("surface", &o.id, Err("Moonlight fehlt".into()));
        });
        while !h.online("surface") {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(h.ask("surface", "open", "h", "Steam"), Ok(()));
        assert_eq!(
            h.ask("surface", "leave", "", ""),
            Err("Moonlight fehlt".into())
        );
        j.join().unwrap();
        assert!(h.next("surface", || true).is_none());
    }
}
