//! polyseatd, Polyseat's own service. It runs only during a session, on the LAN address, with its own certificate.
//!
//! The board signs a short-lived session for itself with polyseatd's key, which root on this host can read anyway. It
//! never uses the login: failed logins would lock the address out that Unraid's own pages use.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::host::Paths;
use crate::util::{self, read};

/// Where the controller keeps what outlives a session.
pub const DATA: &str = "/mnt/cache/polyseat";

pub struct Daemon {
    paths: Paths,
    /// The signing key and where it came from. Read again when polyseatd refuses it.
    key: Mutex<Option<Vec<u8>>>,
}

struct Conn {
    target: httpc::Target,
    cookie: String,
}

const HEADERS: &[&str] = &["Cookie", "Accept", "Content-Type"];

impl Daemon {
    pub fn new(paths: &Paths) -> Daemon {
        Daemon {
            paths: paths.clone(),
            key: Mutex::new(None),
        }
    }

    fn config(&self) -> Option<Value> {
        serde_json::from_str(&read(&self.paths.run.join("polyseatd.json"), 1 << 16)?).ok()
    }

    /// polyseatd's own directory. After a reboot there is no configuration until the first session.
    pub fn state_dir(&self) -> PathBuf {
        let dir = self
            .config()
            .and_then(|c| c["state_dir"].as_str().map(str::to_owned));
        self.paths.at(dir
            .filter(|d| d.starts_with('/'))
            .as_deref()
            .unwrap_or(&format!("{DATA}/polyseatd")))
    }

    /// After how many seconds without a picture polyseatd switches a seat off. 0: never.
    pub fn standby(&self) -> i64 {
        self.config()
            .and_then(|c| c["idle_stop_minutes"].as_i64())
            .map_or(0, |m| m.clamp(0, 1440) * 60)
    }

    fn connect(&self) -> Result<Conn, String> {
        let listen = self
            .config()
            .and_then(|c| c["listen"].as_str().map(str::to_owned))
            .ok_or("Polyseat läuft nicht")?;
        let addr: std::net::SocketAddr = listen
            .parse()
            .map_err(|_| "Polyseats Adresse ist nicht lesbar")?;
        let dir = self.state_dir();
        let pem = read(&dir.join("tls/cert.pem"), 1 << 16).ok_or("Polyseats Zertifikat fehlt")?;
        let trust = httpc::Trust::pinned_pem(pem.as_bytes()).map_err(|e| e.to_string())?;
        let mut key = util::lock(&self.key);
        if key.is_none() {
            let text =
                read(&dir.join("credentials.json"), 1 << 16).ok_or("Polyseats Schlüssel fehlt")?;
            let json: Value =
                serde_json::from_str(&text).map_err(|_| "Polyseats Schlüssel ist nicht lesbar")?;
            *key = json["session_key"]
                .as_str()
                .and_then(util::b64_decode)
                .filter(|k| k.len() >= 16);
        }
        let key = key
            .as_deref()
            .ok_or("Polyseats Schlüssel ist nicht lesbar")?;
        let cookie = cookie(key, util::now() + 600).map_err(|e| e.to_string())?;
        Ok(Conn {
            target: httpc::Target::Tls {
                host: addr.ip().to_string(),
                port: addr.port(),
                trust,
            },
            cookie,
        })
    }

    fn call(&self, method: &str, path: &str, body: &[u8], limit: u64) -> Result<Value, String> {
        for again in [false, true] {
            let c = self.connect()?;
            let req = httpc::Request {
                method,
                path,
                headers: &[
                    (HEADERS[0], &c.cookie),
                    (HEADERS[1], "application/json"),
                    (HEADERS[2], "application/json"),
                ],
                body,
                timeout: Duration::from_secs(limit),
                max_body: 4 << 20,
            };
            let r = httpc::send(&c.target, &req)
                .map_err(|e| format!("Polyseat antwortet nicht ({e})"))?;
            let json: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            match r.status {
                200..=299 => return Ok(json),
                // The password was changed, or polyseatd made a new key.
                401 if !again => *util::lock(&self.key) = None,
                s => {
                    let text = json["error"]
                        .as_str()
                        .map_or_else(|| format!("Polyseat sagt {s}"), str::to_owned);
                    crate::log!("polyseatd {method} {path}: {s} {text}");
                    return Err(text);
                }
            }
        }
        Err("Polyseat lässt das Board nicht hinein".into())
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, b"", 10)
    }

    pub fn post(&self, path: &str, body: Option<&Value>, limit: u64) -> Result<Value, String> {
        self.call(
            "POST",
            path,
            body.map_or(String::new(), Value::to_string).as_bytes(),
            limit,
        )
    }
}

/// The cookie polyseatd's own login page would set: payload "." base64url(HMAC-SHA256(key, payload)).
fn cookie(key: &[u8], until: i64) -> io::Result<String> {
    let payload = format!("{until}:{}", util::b64url(&util::random::<12>()?));
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    Ok(format!(
        "polyseat_session={payload}.{}",
        util::b64url(ring::hmac::sign(&key, payload.as_bytes()).as_ref())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cookie_is_what_polyseatd_checks() {
        // internal/web: payload "." base64url(HMAC-SHA256(key, payload)), payload = expiry ":" nonce
        let c = cookie(b"0123456789abcdef0123456789abcdef", 1_800_000_000).unwrap();
        let (payload, sig) = c
            .strip_prefix("polyseat_session=")
            .unwrap()
            .split_once('.')
            .unwrap();
        let (until, nonce) = payload.split_once(':').unwrap();
        assert_eq!((until, nonce.len(), sig.len()), ("1800000000", 16, 43));
        assert_ne!(
            c,
            cookie(b"0123456789abcdef0123456789abcdef", 1_800_000_000).unwrap()
        );
        // A fixed one, made with openssl: printf '1800000000:AAAAAAAAAAAAAAAA' | openssl dgst -sha256 -hmac KEY
        let key =
            ring::hmac::Key::new(ring::hmac::HMAC_SHA256, b"0123456789abcdef0123456789abcdef");
        let tag = ring::hmac::sign(&key, b"1800000000:AAAAAAAAAAAAAAAA");
        assert_eq!(
            util::hex(tag.as_ref()),
            "16a80a1020ee611f00eb3f3dffb2b933cbc1dce3f2733dd64747dfc0c196ff78"
        );
    }
}
