//! What answers which path, and who gets an answer. One thread per request.

use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::access::{self, Who};
use crate::app::App;
use crate::conn::Conn;
use crate::devices::{About, Told};
use crate::film::Shot;
use crate::http::{self, Bad, Reply, Request};
use crate::hub::Wake;
use crate::plays::Report;
use crate::util::lock;
use crate::ws::{self, Socket};
use crate::{act, calm, games, remote, util, web};

/// The Unix socket has places of its own, so that a full house at the door never locks the server itself out.
const MOST: usize = 16;
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn bind(path: &Path) -> Result<UnixListener, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err("another board already listens there".into());
            }
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        Ok(_) => return Err(format!("{} is in the way and not a socket", path.display())),
        Err(_) => {}
    }
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    Ok(l)
}

pub fn listen(app: &Arc<App>, l: &UnixListener) {
    loop {
        match l.accept() {
            Ok((s, _)) => {
                if OPEN.fetch_add(1, Ordering::SeqCst) >= MOST {
                    OPEN.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let app = app.clone();
                let started = util::spawn("request", move || {
                    one(&app, Conn::local(s));
                    OPEN.fetch_sub(1, Ordering::SeqCst);
                });
                if !started {
                    OPEN.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(e) => {
                crate::log!("accept: {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

pub fn one(app: &Arc<App>, mut c: Conn) {
    let r = match http::read(&mut c) {
        Ok(r) => r,
        Err(Bad::Gone) => return,
        Err(Bad::Refuse(status, text)) => {
            let _ = Reply::error(status, text).send(&mut c, false);
            return;
        }
    };
    let who = match c {
        Conn::Local(_) => Who::Root,
        Conn::Net(_) => access::who(app, &r),
    };
    let reply = match (r.method.as_str(), r.path.as_str(), &who) {
        // For everybody who gets as far as this: nothing of it says anything about the server.
        ("POST", "/api/join", _) => join(app, &r),
        ("GET", "/api/art", _) => art(app, &r),
        ("GET", "/helper/windows.ps1", _) => helper(app, &r, &who),
        ("GET", web::ANDROID, _) => web::android(),
        ("POST", "/api/helper/join", _) => join_helper(app, &r),
        ("POST", "/api/helper/hello", Who::Helper { device, .. }) => hello(app, &r, device),
        ("GET", "/api/helper/next", Who::Helper { device, .. }) => next(app, &r, &c, &who, device),
        ("POST", "/api/helper/done", Who::Helper { device, .. }) => done(app, &r, device),
        // And here it ends for whoever is not connected.
        (_, p, Who::Nobody) if p.starts_with("/api/") => {
            Reply::error(401, "Dieses Gerät ist noch nicht verbunden")
        }
        (_, p, Who::Helper { .. }) if p.starts_with("/api/") => {
            Reply::error(403, "Das darf der Helfer nicht")
        }
        ("GET", "/api/events", _) => return events(app, c, &who),
        ("GET", "/api/remote", _) => return socket(app, c, &r, &who),
        ("GET", "/api/state", _) => {
            app.hub.glance();
            Reply::raw_json(200, app.hub.since(0).1)
        }
        ("POST", "/api/do", _) => act::act(app, &who, &r.body),
        ("GET", "/api/shot", _) => shot(app, &r),
        ("GET", "/api/play", _) => play(app, &r),
        (_, p, Who::Root) if p.starts_with("/local/") => local(app, &r),
        ("GET" | "HEAD", _, _) => {
            web::file(&r).unwrap_or_else(|| Reply::error(404, "Hier ist nichts"))
        }
        _ => Reply::error(405, "So geht das hier nicht"),
    };
    let _ = reply.send(&mut c, r.method == "HEAD");
}

fn unreadable() -> Reply {
    Reply::error(400, "Nicht lesbar")
}

fn nothing() -> Reply {
    Reply::new(204, "application/json", &b""[..])
}

/// A page that hears nothing for nine seconds takes the way to the board for broken, so a quiet service says that it is
/// there.
const BEAT: Duration = Duration::from_secs(4);

/// Everything once, then what changes. Ends when the page goes, its key does, or the service.
fn events(app: &App, mut c: Conn, who: &Who) {
    let _looking = app.hub.view();
    let me = match who {
        Who::App(id) => Some(id),
        _ => None,
    };
    let hello = json!({ "now": util::now(), "version": web::version(), "me": me });
    let mut text = format!("event: hello\ndata: {hello}\n\n");
    let mut seen = 0;
    if http::events(&mut c).is_err() {
        return;
    }
    while access::still(app, who) {
        let (version, json) = app.hub.since(seen);
        seen = version;
        if json != "{}" {
            text.push_str(&format!("data: {json}\n\n"));
        }
        if !text.is_empty() && c.say(text.as_bytes()).is_err() {
            return;
        }
        text.clear();
        match app.hub.wait(seen, BEAT) {
            // What changes together travels together.
            Wake::Changed => std::thread::sleep(Duration::from_millis(40)),
            Wake::Idle => text.push_str("event: beat\ndata: 1\n\n"),
            Wake::Stop => break,
        }
    }
    c.end();
}

fn socket(app: &App, mut c: Conn, r: &Request, who: &Who) {
    let (Some(key), Some(seat)) = (ws::accept_key(r), r.param("seat")) else {
        let _ = Reply::error(400, "Das ist keine Fernbedienung").send(&mut c, false);
        return;
    };
    if let Ok(ws) = Socket::open(c, &key) {
        remote::serve(app, ws, &seat, who);
    }
}

fn shot(app: &App, r: &Request) -> Reply {
    let width = r
        .param("w")
        .and_then(|w| w.parse::<u32>().ok())
        .unwrap_or(960)
        .clamp(160, 1920);
    match app
        .cameras
        .shot(app, &r.param("seat").unwrap_or_default(), width)
    {
        Ok(jpeg) => Reply::new(200, "image/jpeg", jpeg).with("Cache-Control", "no-store"),
        Err(e) => Reply::error(503, &e),
    }
}

/// One report with what is not in the list.
#[derive(Serialize)]
struct Whole {
    #[serde(flatten)]
    report: Report,
    shots: Vec<Shot>,
    /// The limits that suit the device it was played on. None: they would have no effect.
    steps: Vec<u32>,
    /// Whoever it says has worked meanwhile can be slowed down.
    can: bool,
}

fn play(app: &App, r: &Request) -> Reply {
    let id = r.param("id").and_then(|i| i.parse().ok());
    match id.and_then(|i| app.plays.get(i)) {
        Some(report) => {
            let whole = Whole {
                shots: app.album.get(report.id),
                steps: report.steps(),
                can: report.why.as_ref().is_some_and(|w| calm::can(&w.n)),
                report,
            };
            Reply::json(200, &whole)
        }
        None => Reply::error(404, "Diese Auswertung gibt es nicht mehr"),
    }
}

/// A page's pictures come without its key. Their address has a part that only somebody can know who has seen the list or
/// the picture itself, so that is asked for instead.
fn art(app: &App, r: &Request) -> Reply {
    let seat = r.param("seat").unwrap_or_default();
    let shelf = app.seats.shelf(&seat);
    let id = r.param("id").and_then(|i| i.parse::<u32>().ok());
    let known = r.param("v").unwrap_or_default();
    let game = shelf.as_ref().and_then(|s| {
        s.games
            .iter()
            .find(|g| Some(g.id) == id && !g.art.is_empty() && g.art == known)
    });
    let picture = game.and_then(|g| {
        games::art(&app.paths, &seat, g).unwrap_or_else(|e| {
            crate::log!("cover of {}: {e}", g.n);
            None
        })
    });
    match picture {
        // The address changes with the picture.
        Some(jpeg) => Reply::new(200, "image/jpeg", jpeg)
            .with("Cache-Control", "private, max-age=31536000, immutable"),
        None => Reply::error(404, "Kein Bild"),
    }
}

// ------------------------------------------------------------- a new device

fn join(app: &App, r: &Request) -> Reply {
    #[derive(Deserialize)]
    struct Join {
        code: String,
        #[serde(default)]
        name: String,
    }
    let Ok(j) = serde_json::from_slice::<Join>(&r.body) else {
        return unreadable();
    };
    match access::join(app, &j.code, &j.name, false) {
        Ok(new) => Reply::json(200, &json!({ "id": new.id, "key": new.key })),
        Err(e) => Reply::error(403, &e),
    }
}

/// The Windows helper with a key of its own in it: a new one for a code, and the same one again for a helper that asks
/// with it.
fn helper(app: &App, r: &Request, who: &Who) -> Reply {
    let base = lock(&app.sign).base.clone();
    let key = match (who, r.key()) {
        (Who::Helper { .. }, Some(key)) => Ok(key.to_owned()),
        _ => access::join(app, &r.param("code").unwrap_or_default(), "", true).map(|new| new.key),
    };
    match key {
        Ok(key) => web::helper(&base, &key),
        Err(e) => Reply::error(403, &e),
    }
}

/// The helper on Android carries no key when it is installed. It gets one for the code that the page there gave it.
fn join_helper(app: &App, r: &Request) -> Reply {
    #[derive(Deserialize)]
    struct Join {
        code: String,
    }
    let Ok(j) = serde_json::from_slice::<Join>(&r.body) else {
        return unreadable();
    };
    match access::join(app, &j.code, "", true) {
        Ok(new) => Reply::json(200, &json!({ "key": new.key, "name": new.name })),
        Err(e) => Reply::error(403, &e),
    }
}

/// It says what it is on, when it starts and when that has changed.
fn hello(app: &App, r: &Request, device: &str) -> Reply {
    let Ok(about) = serde_json::from_slice::<About>(&r.body) else {
        return unreadable();
    };
    app.devices.helpers().hello(device, about);
    app.show_devices();
    nothing()
}

fn next(app: &App, r: &Request, c: &Conn, who: &Who, device: &str) -> Reply {
    // One that is woken for every answer it gets wants to wait for longer.
    let wait = r.param("wait").and_then(|w| w.parse().ok());
    let version = r.param("v").and_then(|v| v.parse().ok()).unwrap_or(1);
    // The key is asked for again and again, because this can take a quarter of an hour.
    let over = || !app.hub.pause(Duration::ZERO) || c.gone() || !access::still(app, who);
    // Moonlight there streams to the same address.
    if let Some(ip) = c.from() {
        app.seats.remember(ip, device);
    }
    let helpers = app.devices.helpers();
    match helpers.next(device, version, wait.map(Duration::from_secs), over) {
        Some(order) => Reply::json(200, &order),
        None => nothing(),
    }
}

fn done(app: &App, r: &Request, device: &str) -> Reply {
    #[derive(Deserialize)]
    struct Done {
        id: String,
        ok: bool,
        /// It was told, but nobody sees it before the screen there is unlocked.
        #[serde(default)]
        locked: bool,
        #[serde(default)]
        error: String,
    }
    let Ok(d) = serde_json::from_slice::<Done>(&r.body) else {
        return unreadable();
    };
    let error: String = d
        .error
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let result = match (d.ok, d.locked) {
        (true, true) => Ok(Told::Locked),
        (true, false) => Ok(Told::Done),
        _ => Err(error),
    };
    app.devices.helpers().done(device, &d.id, result);
    nothing()
}

// ---------------------------------------------------------- the server itself

/// What polyseatctl and the page in Unraid ask, in English like both of them. main.rs has the other end.
fn local(app: &App, r: &Request) -> Reply {
    let sign = lock(&app.sign).clone();
    match (r.method.as_str(), r.path.as_str()) {
        ("GET", "/local/status") => {
            let open = !sign.base.is_empty();
            let status = json!({
                "url": open.then(|| format!("{}/", sign.base)),
                "address": open.then_some(&sign.address),
                "trusted": sign.trusted,
                "why": sign.why,
                "devices": access::list(app),
            });
            Reply::json(200, &status)
        }
        ("POST", "/local/invite") if sign.base.is_empty() => Reply::error(503, &sign.why),
        ("POST", "/local/invite") => match access::invite(app, &sign) {
            Ok(v) => Reply::json(200, &v),
            Err(e) => Reply::error(500, &e),
        },
        ("POST", "/local/disconnect") => {
            let id = serde_json::from_slice::<serde_json::Value>(&r.body).unwrap_or_default();
            match access::disconnect(app, id["id"].as_str().unwrap_or_default()) {
                Ok(true) => nothing(),
                Ok(false) => Reply::error(404, "there is no such device"),
                Err(e) => {
                    crate::log!("{e}");
                    Reply::error(500, "the board cannot save its settings; its log says why")
                }
            }
        }
        _ => Reply::error(404, "the board does not know this"),
    }
}
