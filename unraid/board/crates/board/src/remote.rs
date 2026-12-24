//! The phone as a touchpad and keyboard, and the picture of a seat on the phone.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::access::{self, Who};
use crate::app::App;
use crate::util::lock;
use crate::ws::{Next, Socket};

/// The page says something at least every two seconds. After this long without a word its keys are let go: a phone that
/// lost its network must not leave a character running into a wall.
const SILENCE: Duration = Duration::from_secs(5);
/// And after this long it is gone.
const GONE: Duration = Duration::from_secs(60);

pub fn serve(app: &App, mut ws: Socket, name: &str, who: &Who) {
    let opened = app.seats.open(name).and_then(|s| {
        seatio::Remote::connect(&s)
            .map(|r| (s, r))
            .map_err(|e| e.to_string())
    });
    let (seat, mut remote) = match opened {
        Ok(x) => x,
        Err(e) => {
            crate::log!("remote for {name}: {e}");
            let _ = ws.send(&json!({ "error": e }).to_string());
            return;
        }
    };
    if ws.send(r#"{"ok":true}"#).is_err() {
        return;
    }
    let mut heard = Instant::now();
    let mut down = Down::default();
    let mut told = false;
    loop {
        let next = ws.next(SILENCE);
        if !access::still(app, who) {
            break;
        }
        match next {
            Next::Text(t) => {
                heard = Instant::now();
                let done = serde_json::from_str(&t)
                    .map_err(|_| std::io::ErrorKind::InvalidData.into())
                    .and_then(|v| one(&mut remote, &mut down, &v));
                match done {
                    Ok(Some(answer)) => {
                        if ws.send(&answer).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => match e.kind() {
                        ErrorKind::InvalidData | ErrorKind::InvalidInput => {}
                        // No keyboard is possible there right now, but the pointer goes on.
                        ErrorKind::Unsupported => {
                            if !told {
                                crate::log!("remote for {name}: {e}");
                                let _ = ws.send(r#"{"keys":false}"#);
                            }
                            told = true;
                        }
                        _ => {
                            crate::log!("remote for {name}: {e}");
                            let _ = ws.send(
                                &json!({ "error": "Der Seat nimmt gerade nichts an" }).to_string(),
                            );
                            break;
                        }
                    },
                }
            }
            Next::Quiet => {
                if !down.0.is_empty() {
                    let _ = remote.release();
                    down.0.clear();
                }
                if heard.elapsed() > GONE || !seat.alive() {
                    break;
                }
            }
            Next::Closed => break,
        }
    }
    let _ = remote.release();
}

/// What the page holds down, and since when.
#[derive(Default)]
struct Down(HashMap<u32, Instant>);

/// A game looks at its keys and buttons once per frame. A tap on the phone is shorter than that.
const TAP: Duration = Duration::from_millis(35);

impl Down {
    fn set(&mut self, code: u32, down: bool) {
        if down {
            self.0.insert(code, Instant::now());
        } else if let Some(t) = self.0.remove(&code) {
            std::thread::sleep(TAP.saturating_sub(t.elapsed()));
        }
    }

    /// Whether the next letter is part of a shortcut. A phone's keyboard likes to begin with a capital, and Ctrl+C is
    /// something else than Ctrl+Shift+C.
    fn shortcut(&self) -> bool {
        ["Ctrl", "Alt", "Super"]
            .iter()
            .filter_map(|k| seatio::key_code(k))
            .any(|k| self.0.contains_key(&k))
    }
}

/// One message of the page. Anything that is not exactly one of these is ignored.
fn one(r: &mut seatio::Remote, held: &mut Down, v: &Value) -> std::io::Result<Option<String>> {
    let bad = || std::io::Error::from(ErrorKind::InvalidData);
    let num = |i: usize| {
        v[i].as_f64()
            .filter(|x| x.is_finite())
            .map(|x| x.clamp(-4000.0, 4000.0))
            .ok_or_else(bad)
    };
    let down = |i: usize| v[i].as_bool().ok_or_else(bad);
    match v[0].as_str().ok_or_else(bad)? {
        "m" => r.motion(num(1)?, num(2)?)?,
        "s" => r.scroll(num(1)?, num(2)?)?,
        "b" => {
            // The numbers only have to differ from those of the keys.
            let (button, code) = match v[1].as_str() {
                Some("l") => (seatio::Button::Left, 0x110),
                Some("r") => (seatio::Button::Right, 0x111),
                Some("m") => (seatio::Button::Middle, 0x112),
                _ => return Err(bad()),
            };
            let down = down(2)?;
            held.set(code, down);
            r.button(button, down)?;
        }
        "k" => {
            let code = v[1].as_str().and_then(seatio::key_code).ok_or_else(bad)?;
            let down = down(2)?;
            held.set(code, down);
            r.key(code, down)?;
        }
        "t" => {
            let mut text: String = v[1].as_str().ok_or_else(bad)?.chars().take(500).collect();
            if held.shortcut() {
                text = text.to_lowercase();
            }
            let left: String = r.text(&text)?.into_iter().collect();
            if !left.is_empty() {
                return Ok(Some(json!({ "cannot": left }).to_string()));
            }
        }
        // Still here.
        "p" => return Ok(Some(r#"{"ok":true}"#.into())),
        _ => return Err(bad()),
    }
    Ok(None)
}

/// One connection to each seat that is being looked at. It goes a few seconds after the last look, with its big buffer.
#[derive(Default)]
pub struct Cameras {
    all: Mutex<HashMap<String, Arc<Mutex<Lens>>>>,
}

#[derive(Default)]
struct Lens {
    camera: Option<(i32, seatio::Camera)>,
    used: Option<Instant>,
}

const KEEP: Duration = Duration::from_secs(10);

impl Cameras {
    pub fn shot(&self, app: &App, name: &str, width: u32) -> Result<Vec<u8>, String> {
        let seat = app.seats.open(name)?;
        let lens = lock(&self.all).entry(name.to_owned()).or_default().clone();
        let mut lens = lock(&lens);
        lens.used = Some(Instant::now());
        // A connection from before the seat was restarted leads nowhere.
        if lens.camera.as_ref().is_none_or(|(pid, _)| *pid != seat.pid) {
            lens.camera = Some((
                seat.pid,
                seatio::Camera::connect(&seat).map_err(|e| e.to_string())?,
            ));
        }
        let Some((_, camera)) = lens.camera.as_mut() else {
            return Err("Kein Bild".into());
        };
        match camera.shot(width, 72) {
            Ok(s) => Ok(s.jpeg),
            Err(e) => {
                lens.camera = None;
                Err(e.to_string())
            }
        }
    }

    /// One picture for somebody who does not go on looking. Its big buffer goes at once, if nobody else needs it.
    pub fn glimpse(&self, app: &App, name: &str, width: u32) -> Result<Vec<u8>, String> {
        let jpeg = self.shot(app, name, width);
        if !app.hub.watched() {
            lock(&self.all).remove(name);
        }
        jpeg
    }

    /// Lets go of cameras nobody looks through.
    pub fn rest(&self) {
        lock(&self.all).retain(|_, lens| match lens.try_lock() {
            Ok(l) => l.used.is_some_and(|t| t.elapsed() < KEEP),
            // In use right now.
            Err(_) => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_lasts_a_frame_and_a_shortcut_is_known() {
        let mut d = Down::default();
        let t = Instant::now();
        d.set(28, true);
        d.set(28, false);
        assert!(t.elapsed() >= TAP);
        // Let go of long ago, or never pressed: nothing to wait for.
        let t = Instant::now();
        d.set(28, false);
        assert!(t.elapsed() < TAP && !d.shortcut());
        let ctrl = seatio::key_code("Ctrl").unwrap();
        d.set(ctrl, true);
        assert!(d.shortcut());
        d.set(ctrl, false);
        assert!(!d.shortcut());
    }
}
