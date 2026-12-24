//! The way in from the home network: HTTPS on this server's own LAN address, with the certificate Unraid has for its
//! pages. No other address is opened, and nobody from the internet gets an answer.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use httpc::{Socket, Timed};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

use crate::access::TABLET;
use crate::app::App;
use crate::conn::Conn;
use crate::host::Paths;
use crate::serve;
use crate::util::{self, lock};

/// How often the address, the names and the certificate are looked at.
const LOOK: Duration = Duration::from_secs(5);
const HANDSHAKE: Duration = Duration::from_secs(10);
/// A phone that left the WLAN says no goodbye. After so long without a sign of it its connection is over.
const SILENCE: Duration = Duration::from_secs(15);
/// Connections at a time: more than a few phones and their pictures need, and no device can take them all.
const MOST: usize = 64;
const EACH: usize = 24;

/// What there is to say about the door.
#[derive(Clone, Default, PartialEq)]
pub struct Sign {
    /// `https://name:port`, without a slash at the end. Empty while the door is closed.
    pub base: String,
    pub address: String,
    /// The certificate is one that every browser accepts for that name.
    pub trusted: bool,
    /// Why it is closed, or what is not as it should be.
    pub why: String,
}

impl Sign {
    /// Something short enough to type: a browser starts there without TLS and is led on.
    pub fn short(&self) -> String {
        let port = self.base.rsplit(':').next().unwrap_or_default();
        format!("{}:{port}", self.address)
    }
}

/// What Unraid says about its own pages.
#[derive(Debug, PartialEq)]
struct Facts {
    ip: Ipv4Addr,
    host: String,
    trusted: bool,
    /// Certificate and key in one file.
    pem: PathBuf,
}

const SELF_SIGNED: &str = "Unraid has only a self-signed certificate, so browsers warn about this address and phones get no \
    notifications; Settings, Management Access has a button that gets a proper one";

fn facts(paths: &Paths) -> Result<Facts, String> {
    let text = util::read(&paths.at("/var/local/emhttp/nginx.ini"), 1 << 16).unwrap_or_default();
    let get = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .map_or("", |v| v.trim().trim_matches('"'))
    };
    let ip = get("NGINX_LANIP")
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|ip| !ip.is_unspecified())
        .ok_or("this server has no LAN address yet")?;
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() < 254
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    };
    // Unraid names a full host name only if its certificate is made out to it.
    let (name, pem) = (get("NGINX_LANFQDN"), paths.at(get("NGINX_CERTPATH")));
    if plain(name) && pem.is_file() {
        return Ok(Facts {
            ip,
            host: name.into(),
            trusted: true,
            pem,
        });
    }
    let own = get("NGINX_LANNAME");
    let pem = paths.at(&format!("/boot/config/ssl/certs/{own}_unraid_bundle.pem"));
    if plain(own) && pem.is_file() {
        // No browser likes this certificate, whatever name it is asked for. The address works on every phone.
        return Ok(Facts {
            ip,
            host: ip.to_string(),
            trusted: false,
            pem,
        });
    }
    Err(
        "Unraid has no certificate; Settings, Management Access makes one when SSL is turned on"
            .into(),
    )
}

fn tls(pem: &Path) -> Result<Arc<ServerConfig>, String> {
    let mut text = Vec::new();
    fs::File::open(pem)
        .and_then(|f| f.take(1 << 20).read_to_end(&mut text))
        .map_err(|e| e.to_string())?;
    let chain = CertificateDer::pem_slice_iter(&text)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_slice(&text).map_err(|e| e.to_string())?;
    // As in crates/httpc: all that is held against ring is that it has no post-quantum key exchange.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_no_client_auth().with_single_cert(chain, key))
        .map_err(|e| e.to_string())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// The certificate file as it was when it was read. Unraid renews it every few weeks.
type Stamp = (PathBuf, Option<SystemTime>, u64);

fn stamp(pem: &Path) -> Stamp {
    let m = fs::metadata(pem).ok();
    let len = m.as_ref().map_or(0, fs::Metadata::len);
    (pem.into(), m.and_then(|m| m.modified().ok()), len)
}

struct Open {
    listener: TcpListener,
    ip: Ipv4Addr,
    config: Arc<ServerConfig>,
    stamp: Stamp,
    host: String,
    trusted: bool,
}

/// Brings the door in line with what Unraid says now. As long as there is one that works it stays: these files are
/// written anew while the network or nginx starts again.
fn look(paths: &Paths, port: u16, old: Option<Open>) -> Result<Open, String> {
    let f = match facts(paths) {
        Ok(f) => f,
        Err(why) => return old.ok_or(why),
    };
    let new = stamp(&f.pem);
    let read = || tls(&f.pem).map_err(|e| format!("Unraid's certificate cannot be used: {e}"));
    match old {
        Some(old) if old.ip == f.ip => {
            if old.stamp == new {
                return Ok(old);
            }
            Ok(match read() {
                Ok(config) => Open {
                    config,
                    stamp: new,
                    host: f.host,
                    trusted: f.trusted,
                    ..old
                },
                // Half written, perhaps. The next look tells.
                Err(e) => {
                    crate::log!("{e}; the one from before stays in use");
                    old
                }
            })
        }
        old => {
            // Closed before the new one opens.
            drop(old);
            let config = read()?;
            let listener = TcpListener::bind((f.ip, port)).map_err(|e| match e.kind() {
                io::ErrorKind::AddrInUse => {
                    format!("port {port} is in use by another program")
                }
                io::ErrorKind::AddrNotAvailable => {
                    format!("the address {} is not there yet", f.ip)
                }
                _ => format!("port {port} cannot be opened: {e}"),
            })?;
            Ok(Open {
                listener,
                ip: f.ip,
                config,
                stamp: new,
                host: f.host,
                trusted: f.trusted,
            })
        }
    }
}

fn sign(open: &Open, port: u16) -> Sign {
    Sign {
        base: format!("https://{}:{port}", open.host),
        address: open.ip.to_string(),
        trusted: open.trusted,
        why: if open.trusted { "" } else { SELF_SIGNED }.into(),
    }
}

/// Keeps the door open for as long as the service lives.
pub fn keep(app: &Arc<App>, port: u16) {
    let mut open: Option<Open> = None;
    loop {
        let now = match look(&app.paths, port, open.take()) {
            Ok(o) => {
                let s = sign(&o, port);
                open = Some(o);
                s
            }
            Err(why) => Sign {
                why,
                ..Sign::default()
            },
        };
        {
            let mut shown = lock(&app.sign);
            if *shown != now {
                match now.base.as_str() {
                    "" => crate::log!("closed: {}", now.why),
                    base => crate::log!("open: {base}/"),
                }
                *shown = now;
            }
        }
        let Some(o) = &open else {
            if !app.hub.pause(LOOK) {
                return;
            }
            continue;
        };
        let end = Instant::now() + LOOK;
        while let Some(left) = end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        {
            if util::readable(o.listener.as_raw_fd(), left) {
                welcome(app, o, port);
            }
        }
    }
}

fn welcome(app: &Arc<App>, open: &Open, port: u16) {
    let (s, from) = match open.listener.accept() {
        Ok(x) => x,
        Err(e) => {
            // Mostly a client that has already changed its mind.
            crate::log!("accept: {e}");
            std::thread::sleep(Duration::from_millis(200));
            return;
        }
    };
    let ip = from.ip();
    let Some(place) = Place::take(ip).filter(|_| near(ip)) else {
        return;
    };
    let (app, config, base) = (
        app.clone(),
        open.config.clone(),
        format!("https://{}:{port}", open.host),
    );
    util::spawn("request", move || {
        let _place = place;
        if let Some(c) = shake(s, config, &base) {
            serve::one(&app, c);
        }
    });
}

/// Only the home network. An address of the internet can only come here through a router that was told to let it in.
fn near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(_) => false,
    }
}

/// One of the places there are. It is free again when this goes.
struct Place(IpAddr);

static TAKEN: Mutex<Vec<IpAddr>> = Mutex::new(Vec::new());

impl Place {
    fn take(ip: IpAddr) -> Option<Place> {
        let mut all = lock(&TAKEN);
        if all.len() >= MOST || all.iter().filter(|x| **x == ip).count() >= EACH {
            return None;
        }
        all.push(ip);
        Some(Place(ip))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut all = lock(&TAKEN);
        if let Some(i) = all.iter().position(|x| *x == self.0) {
            all.swap_remove(i);
        }
    }
}

fn shake(s: TcpStream, config: Arc<ServerConfig>, base: &str) -> Option<Conn> {
    let _ = s.set_nodelay(true);
    give_up_after(&s, SILENCE);
    s.set_read_timeout(Some(HANDSHAKE)).ok()?;
    let mut first = [0u8];
    if s.peek(&mut first).ok()? == 0 {
        return None;
    }
    if first[0] != 0x16 {
        point_to(s, base);
        return None;
    }
    let mut t = StreamOwned::new(
        ServerConnection::new(config).ok()?,
        Timed {
            socket: Socket::Tcp(s),
            deadline: Instant::now() + HANDSHAKE,
        },
    );
    // A browser that does not trust the certificate says so and leaves. That is nothing for the log.
    t.conn.complete_io(&mut t.sock).ok()?;
    (!t.conn.is_handshaking()).then(|| Conn::Net(Box::new(t)))
}

/// Somebody typed the address without https, that of the app or that of the page for a tablet. That is all there is to
/// hear without it.
fn point_to(mut s: TcpStream, base: &str) {
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let mut b = [0u8; 4096];
    let n = s.read(&mut b).unwrap_or(0);
    let tablet = b[..n].strip_prefix(b"GET ").is_some_and(|r| {
        r.strip_prefix(TABLET.as_bytes())
            .is_some_and(|r| r.starts_with(b" "))
    });
    let path = if tablet { TABLET } else { "/" };
    let _ = write!(
        s,
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}{path}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = s.shutdown(Shutdown::Write);
    let _ = s.read(&mut b);
}

/// The kernel ends a connection whose other end is silent: what was sent stays unanswered, or a question of its own does.
/// It asks only where nobody has said anything for a while, and that is a helper that waits for work, on a tablet perhaps
/// that sleeps.
fn give_up_after(s: &TcpStream, time: Duration) {
    let ms = libc::c_uint::try_from(time.as_millis()).unwrap_or(0);
    for (level, name, value) in [
        (libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, ms),
        (libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 90),
        (libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 20),
        (libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1),
    ] {
        // SAFETY: an open socket and one c_uint that lives across the call.
        unsafe {
            libc::setsockopt(
                s.as_raw_fd(),
                level,
                name,
                (&raw const value).cast(),
                size_of::<libc::c_uint>() as libc::socklen_t,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("board-door-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("var/local/emhttp")).unwrap();
        fs::create_dir_all(root.join("boot/config/ssl/certs")).unwrap();
        Paths {
            run: root.join("run"),
            state: root.join("state"),
            root,
        }
    }

    fn ini(p: &Paths, text: &str) {
        fs::write(p.at("/var/local/emhttp/nginx.ini"), text).unwrap();
    }

    #[test]
    fn what_unraid_says() {
        let p = paths("facts");
        assert_eq!(facts(&p).unwrap_err(), "this server has no LAN address yet");
        ini(
            &p,
            "NGINX_LANIP6=\"fe80::1\"\nNGINX_LANIP=\"\"\nNGINX_LANNAME=\"Tower\"\n",
        );
        assert!(facts(&p).is_err());
        let full = "NGINX_LANIP=\"192.168.1.10\"\nNGINX_LANIP6=\"\"\nNGINX_LANNAME=\"Tower\"\nNGINX_LANMDNS=\"Tower.local\"\n\
            NGINX_LANFQDN=\"192-168-1-10.abc.myunraid.net\"\nNGINX_CERTPATH=\"/boot/config/ssl/certs/certificate_bundle.pem\"\n";
        ini(&p, full);
        assert!(
            facts(&p)
                .unwrap_err()
                .starts_with("Unraid has no certificate")
        );
        let (own, real) = (
            p.at("/boot/config/ssl/certs/Tower_unraid_bundle.pem"),
            p.at("/boot/config/ssl/certs/certificate_bundle.pem"),
        );
        fs::write(&own, "x").unwrap();
        let f = facts(&p).unwrap();
        assert_eq!(
            (f.host.as_str(), f.trusted, &f.pem),
            ("192.168.1.10", false, &own)
        );
        fs::write(&real, "x").unwrap();
        let f = facts(&p).unwrap();
        assert_eq!(
            (f.host.as_str(), f.trusted, &f.pem),
            ("192-168-1-10.abc.myunraid.net", true, &real)
        );
        // Nothing that is not a name gets into an address or a path.
        ini(
            &p,
            &full
                .replace("192-168-1-10.abc", "a\\\"b/../")
                .replace("\"Tower\"", "\"../x\""),
        );
        assert!(facts(&p).is_err());
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn no_door_without_a_certificate() {
        let p = paths("cert");
        ini(&p, "NGINX_LANIP=\"127.0.0.1\"\nNGINX_LANNAME=\"Tower\"\n");
        fs::write(
            p.at("/boot/config/ssl/certs/Tower_unraid_bundle.pem"),
            "no certificate",
        )
        .unwrap();
        let why = look(&p, 0, None).err().unwrap();
        assert!(
            why.starts_with("Unraid's certificate cannot be used: "),
            "{why}"
        );
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn who_is_near() {
        for yes in [
            "192.168.1.7",
            "10.1.2.3",
            "172.20.0.4",
            "169.254.1.1",
            "127.0.0.1",
        ] {
            assert!(near(yes.parse().unwrap()), "{yes}");
        }
        for no in [
            "8.8.8.8",
            "100.100.1.1",
            "172.32.0.1",
            "192.169.0.1",
            "2001:db8::1",
        ] {
            assert!(!near(no.parse().unwrap()), "{no}");
        }
    }

    #[test]
    fn a_place_for_everybody() {
        let ip = |n: u8| IpAddr::from([10, 9, 9, n]);
        let mut held: Vec<Place> = (0..EACH).map(|_| Place::take(ip(1)).unwrap()).collect();
        assert!(Place::take(ip(1)).is_none());
        held.push(Place::take(ip(2)).unwrap());
        drop(held);
        assert!(Place::take(ip(1)).is_some());
    }
}
