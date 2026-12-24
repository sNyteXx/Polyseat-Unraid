//! Who may use the board. The network is no login: a device is connected once with a code, and is known by its key from
//! then on. No cookies, because a browser sends those to every port of this server. What it does not send by itself no
//! foreign page can make it send either.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::config::Key;
use crate::door::Sign;
use crate::http::Request;
use crate::util::{self, lock};

/// For a person to type: no letter looks like another one or like a digit.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LENGTH: usize = 8;
const LIFE: Duration = Duration::from_secs(600);
/// So many wrong codes, and none is good any more.
const WRONG: u32 = 10;
/// The page an Android device gets its helper from.
pub const TABLET: &str = "/tablet";
/// Open codes, and connected devices. More than a household needs of either.
const CODES: usize = 8;
const KEYS: usize = 24;

#[derive(Clone, PartialEq, Debug)]
pub enum Who {
    /// This server itself, through the Unix socket.
    Root,
    /// The app on a connected device, by the id of its key.
    App(String),
    /// The helper on a PC or a tablet, and the device it opens Moonlight on.
    Helper {
        key: String,
        device: String,
    },
    Nobody,
}

#[derive(Default)]
pub struct Access {
    codes: Mutex<Codes>,
    seen: Mutex<HashMap<String, i64>>,
}

#[derive(Default)]
struct Codes {
    open: Vec<Code>,
    wrong: u32,
}

struct Code {
    text: String,
    until: Instant,
    /// Empty for the app, otherwise the device whose helper it is for.
    device: String,
}

impl Codes {
    /// Uses a code up. Returns the device it was made for.
    fn redeem(&mut self, text: &str, helper: bool) -> Option<String> {
        let text: String = text
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .take(LENGTH + 1)
            .collect();
        self.open.retain(|x| x.until > Instant::now());
        let at = self
            .open
            .iter()
            .position(|x| x.text == text && x.device.is_empty() != helper);
        if let Some(i) = at {
            return Some(self.open.remove(i).device);
        }
        self.wrong += 1;
        if self.wrong >= WRONG && !self.open.is_empty() {
            crate::log!("{WRONG} wrong codes: the open ones are no longer good");
            self.open.clear();
        }
        None
    }
}

/// What a client may know about a connected device.
#[derive(Serialize)]
pub struct KeyView {
    pub id: String,
    pub name: String,
    pub added: i64,
    pub seen: i64,
    pub helper: bool,
    pub notify: bool,
}

fn hash(key: &str) -> String {
    util::hex(ring::digest::digest(&ring::digest::SHA256, key.as_bytes()).as_ref())
}

impl Access {
    /// A new code: good once and for ten minutes.
    fn code(&self, device: &str) -> Result<String, String> {
        let text: String = util::random::<LENGTH>()
            .map_err(|e| e.to_string())?
            .iter()
            .map(|b| char::from(LETTERS[usize::from(b % 32)]))
            .collect();
        let mut c = lock(&self.codes);
        c.wrong = 0;
        c.open.retain(|x| x.until > Instant::now());
        if c.open.len() >= CODES {
            c.open.remove(0);
        }
        c.open.push(Code {
            text: text.clone(),
            until: Instant::now() + LIFE,
            device: device.into(),
        });
        Ok(text)
    }

    #[cfg(test)]
    fn redeem(&self, text: &str, helper: bool) -> Option<String> {
        lock(&self.codes).redeem(text, helper)
    }

    /// Notes that a device is there. True if it was not for the last ten minutes.
    fn saw(&self, id: &str, now: i64) -> bool {
        let mut seen = lock(&self.seen);
        let new = seen.get(id).is_none_or(|t| (now - t).abs() >= 600);
        if new {
            seen.insert(id.into(), now);
        }
        new
    }
}

pub fn who(app: &App, r: &Request) -> Who {
    let Some(hash) = r.key().map(hash) else {
        return Who::Nobody;
    };
    let found = app.store.get(|c| {
        let k = c.keys.iter().find(|k| k.hash == hash)?;
        Some((k.id.clone(), k.device.clone(), k.seen))
    });
    let Some((id, device, written)) = found else {
        return Who::Nobody;
    };
    let now = util::now();
    if app.access.saw(&id, now) {
        if (now - written).abs() >= 86_400 {
            let done = app.store.edit(|c| {
                for k in c.keys.iter_mut().filter(|k| k.id == id) {
                    k.seen = now;
                }
                Ok(())
            });
            if let Err(e) = done {
                crate::log!("{e}");
            }
        }
        app.show_settings();
    }
    if device.is_empty() {
        Who::App(id)
    } else {
        Who::Helper { key: id, device }
    }
}

/// Whether its key is still good. Whoever keeps a connection open asks this again and again.
pub fn still(app: &App, who: &Who) -> bool {
    match who {
        Who::Root => true,
        Who::App(id) | Who::Helper { key: id, .. } => {
            app.store.get(|c| c.keys.iter().any(|k| k.id == *id))
        }
        Who::Nobody => false,
    }
}

pub fn list(app: &App) -> Vec<KeyView> {
    let seen = lock(&app.access.seen);
    app.store.get(|c| {
        let view = |k: &Key| KeyView {
            id: k.id.clone(),
            name: k.name.clone(),
            added: k.added,
            seen: seen.get(&k.id).copied().unwrap_or(0).max(k.seen),
            helper: !k.device.is_empty(),
            notify: k.push.is_some(),
        };
        c.keys.iter().map(view).collect()
    })
}

/// A name somebody else has chosen, as something to show in one line.
pub fn plain(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    name.trim().chars().take(40).collect()
}

/// Everything a new device needs: where to go and what to say there.
pub fn invite(app: &App, door: &Sign) -> Result<Value, String> {
    let code = app.access.code("")?;
    let url = format!("{}/#{code}", door.base);
    Ok(json!({
        "code": format!("{}-{}", &code[..4], &code[4..]),
        "until": util::now() + LIFE.as_secs() as i64,
        "qr": qr(&url),
        "url": url,
        "short": door.short(),
    }))
}

/// The line that installs the helper on the PC of this device.
pub fn helper_line(app: &App, base: &str, device: &str) -> Result<Value, String> {
    let code = app.access.code(device)?;
    Ok(json!({
        "line": format!("irm '{base}/helper/windows.ps1?code={code}' | iex"),
        "until": util::now() + LIFE.as_secs() as i64,
    }))
}

/// The way to the helper for an Android device: a page that hands it over together with the code.
pub fn helper_page(app: &App, door: &Sign, device: &str) -> Result<Value, String> {
    let code = app.access.code(device)?;
    let url = format!("{}{TABLET}#{code}", door.base);
    Ok(json!({
        "code": format!("{}-{}", &code[..4], &code[4..]),
        "until": util::now() + LIFE.as_secs() as i64,
        "qr": qr(&url),
        "url": url,
        "short": format!("{}{TABLET}", door.short()),
    }))
}

/// Somebody new. Nobody can look the key up later.
pub struct Joined {
    pub id: String,
    pub key: String,
    /// What it is called here, for a helper the device it is on.
    pub name: String,
}

/// Turns a code into a key.
pub fn join(app: &App, code: &str, name: &str, helper: bool) -> Result<Joined, String> {
    // Held until the new key is there: `disconnect` takes the codes and the keys as one.
    let mut codes = lock(&app.access.codes);
    let Some(device) = codes.redeem(code, helper) else {
        return Err("Dieser Code stimmt nicht oder ist abgelaufen".into());
    };
    let key = util::b64url(&util::random::<32>().map_err(|e| e.to_string())?);
    let id = util::hex(&util::random::<6>().map_err(|e| e.to_string())?);
    let name = match app.device(&device) {
        Some(d) if helper => d.name,
        _ => Some(plain(name))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Gerät".into()),
    };
    let title = if helper {
        format!("Helfer am {name}")
    } else {
        name.clone()
    };
    let now = util::now();
    app.store.edit(|c| {
        // A device has one helper. Installed again, the old key is no longer needed.
        c.keys.retain(|k| !helper || k.device != device);
        if c.keys.len() >= KEYS {
            return Err("Es sind schon so viele Geräte verbunden. Trenn erst eins, das du nicht mehr brauchst.".into());
        }
        c.keys.push(Key {
            id: id.clone(),
            name: title.clone(),
            hash: hash(&key),
            added: now,
            seen: now,
            device: device.clone(),
            push: None,
        });
        Ok(())
    })?;
    drop(codes);
    crate::log!("connected: \"{title}\" ({id})");
    if helper {
        app.devices.helpers().forget(&device);
        app.show_devices();
    }
    app.show_settings();
    Ok(Joined { id, key, name })
}

/// Takes a device its key, and with it its notifications. What it has open ends by itself. Codes that nobody has used yet
/// are no longer good: it may have asked for one, and would be back with that.
pub fn disconnect(app: &App, id: &str) -> Result<bool, String> {
    let mut codes = lock(&app.access.codes);
    let gone = app.store.edit(|c| {
        let at = c.keys.iter().position(|k| k.id == id);
        Ok(at.map(|i| c.keys.remove(i).name))
    })?;
    if let Some(name) = &gone {
        codes.open.clear();
        drop(codes);
        crate::log!("no longer connected: \"{name}\" ({id})");
        app.show_settings();
    }
    Ok(gone.is_some())
}

/// A QR code as one SVG path, in units of a module and without the white around it.
fn qr(text: &str) -> Value {
    use std::fmt::Write;
    let Ok(q) = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium) else {
        return Value::Null;
    };
    let mut path = String::new();
    for y in 0..q.size() {
        let mut x = 0;
        while x < q.size() {
            let from = x;
            while q.get_module(x, y) {
                x += 1;
            }
            if x > from {
                let n = x - from;
                let _ = write!(path, "M{from} {y}h{n}v1h-{n}z");
            }
            x += 1;
        }
    }
    json!({ "size": q.size(), "path": path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_good_once() {
        let a = Access::default();
        let code = a.code("").unwrap();
        assert_eq!(code.len(), LENGTH);
        assert!(code.bytes().all(|b| LETTERS.contains(&b)), "{code}");
        // As a person types it.
        let typed = format!(" {}-{} ", code[..4].to_lowercase(), &code[4..]);
        assert_eq!(a.redeem(&typed, true), None, "not for a helper");
        assert_eq!(a.redeem(&typed, false).as_deref(), Some(""));
        assert_eq!(a.redeem(&typed, false), None);
        let helper = a.code("surface").unwrap();
        assert_eq!(a.redeem(&helper, false), None, "not for the app");
        assert_eq!(a.redeem(&helper, true).as_deref(), Some("surface"));
    }

    #[test]
    fn guessing_ends() {
        let a = Access::default();
        let code = a.code("").unwrap();
        for bad in ["", "ABCDEFGH", "ABCDEFGHJ"] {
            assert_eq!(a.redeem(bad, false), None);
        }
        for _ in 3..WRONG {
            assert_eq!(a.redeem("ABCDEFGH", false), None);
        }
        assert_eq!(a.redeem(&code, false), None, "it was guessed at too often");
        let code = a.code("").unwrap();
        assert!(a.redeem(&code, false).is_some(), "a new one is good again");
        // Forgotten ones make room.
        let first = a.code("").unwrap();
        for _ in 0..CODES {
            a.code("").unwrap();
        }
        assert_eq!(a.redeem(&first, false), None);
        // And they do not live for ever.
        let old = a.code("").unwrap();
        lock(&a.codes).open.iter_mut().for_each(|c| {
            c.until = Instant::now();
        });
        assert_eq!(a.redeem(&old, false), None);
    }

    #[test]
    fn names_and_visits() {
        assert_eq!(plain("  Pixel\u{7}\n 9 "), "Pixel 9");
        assert_eq!(plain(&"ä".repeat(99)).chars().count(), 40);
        assert_eq!(plain("\u{1b}"), "");
        let a = Access::default();
        assert!(a.saw("x", 1000) && !a.saw("x", 1599) && a.saw("x", 1600) && a.saw("y", 1600));
        // The clock was set back.
        assert!(a.saw("x", 100));
    }

    #[test]
    fn a_picture_of_a_code() {
        let v = qr(
            "https://192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net:8443/#ABCDEFGH",
        );
        assert_eq!(v["size"], 41);
        let path = v["path"].as_str().unwrap();
        // The corner every QR code begins with: seven dark modules in a row, then one on each side.
        assert!(path.starts_with("M0 0h7v1h-7z"), "{path}");
        assert!(path.contains("M0 1h1v1h-1zM6 1h1v1h-1z"), "{path}");
        assert!(
            path.bytes()
                .all(|b| b"Mhvz -".contains(&b) || b.is_ascii_digit())
        );
    }
}
