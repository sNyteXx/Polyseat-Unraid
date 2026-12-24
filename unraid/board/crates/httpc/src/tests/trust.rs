//! Who is believed. The certificates come from openssl, which had no part in writing the code.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use rustls::crypto::ring;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::{CertifiedKey, SigningKey};
use rustls::time_provider::TimeProvider;
use rustls::version::{TLS12, TLS13};
use rustls::{ServerConfig, ServerConnection, StreamOwned, SupportedProtocolVersion};

use super::{get, read_request};
use crate::net::{Socket, Timed, server_name};
use crate::{Target, Trust, after, send, tls};

const VERSIONS: [&SupportedProtocolVersion; 2] = [&TLS12, &TLS13];

type Tls = StreamOwned<ServerConnection, TcpStream>;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("httpc-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Without this openssl adds what the configuration of the machine says.
        fs::write(dir.join("cnf"), "[req]\ndistinguished_name=dn\n[dn]\n").unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Identity {
    pub certificate: CertificateDer<'static>,
    key: Arc<dyn SigningKey>,
    dir: Dir,
}

impl Identity {
    fn new(args: &[&str]) -> Identity {
        let dir = Dir::new();
        let made = Command::new("openssl")
            .args("req -x509 -config cnf -nodes -days 3650 -out cert.pem".split(' '))
            .args("-newkey ec -pkeyopt ec_paramgen_curve:P-256 -keyout key.pem".split(' '))
            .args(args)
            .current_dir(&dir.0)
            .output()
            .expect("these tests need openssl");
        let complaint = String::from_utf8_lossy(&made.stderr);
        assert!(made.status.success(), "{complaint}");
        let key = PrivateKeyDer::from_pem_file(dir.0.join("key.pem")).unwrap();
        Identity {
            certificate: CertificateDer::from_pem_file(dir.0.join("cert.pem")).unwrap(),
            key: ring::sign::any_supported_type(&key).unwrap(),
            dir,
        }
    }

    /// What polyseatd makes for itself, for a name nobody here asks for.
    pub fn polyseatd() -> Identity {
        Identity::new(&[
            "-subj=/O=Polyseat/CN=Polyseat",
            "-addext=keyUsage=critical,digitalSignature",
            "-addext=extendedKeyUsage=serverAuth",
            "-addext=basicConstraints=critical,CA:FALSE",
            "-addext=subjectAltName=DNS:somewhere.else",
        ])
    }

    /// What it made before: an authority as well.
    fn older_polyseatd() -> Identity {
        Identity::new(&[
            "-subj=/O=Polyseat/CN=Polyseat",
            "-addext=keyUsage=critical,digitalSignature,keyEncipherment,keyCertSign",
            "-addext=extendedKeyUsage=serverAuth",
            "-addext=basicConstraints=critical,CA:TRUE",
            "-addext=subjectKeyIdentifier=hash",
            "-addext=subjectAltName=DNS:somewhere.else",
        ])
    }

    fn authority() -> Identity {
        Identity::new(&[
            "-subj=/CN=Test authority",
            "-addext=basicConstraints=critical,CA:TRUE",
        ])
    }

    fn issued_by(authority: &Identity, name: &str) -> Identity {
        let path = |file| authority.dir.0.join(file).to_str().unwrap().to_owned();
        Identity::new(&[
            "-subj=/CN=leaf",
            &format!("-addext=subjectAltName={name}"),
            "-addext=basicConstraints=critical,CA:FALSE",
            "-CA",
            &path("cert.pem"),
            "-CAkey",
            &path("key.pem"),
        ])
    }

    fn pin(&self) -> Trust {
        Trust::Pinned(self.certificate.to_vec())
    }
}

/// Shows whatever it was given, also a certificate that does not belong to the key.
#[derive(Debug)]
struct Shows(Arc<CertifiedKey>);

impl ResolvesServerCert for Shows {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

fn server_config(
    certificate: &CertificateDer<'static>,
    key: &Arc<dyn SigningKey>,
    version: &'static SupportedProtocolVersion,
) -> Arc<ServerConfig> {
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let shown = CertifiedKey::new(vec![certificate.clone()], key.clone());
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[version])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Shows(Arc::new(shown))));
    Arc::new(config)
}

/// A server for one connection. A client that does not trust it leaves before there is a request.
pub fn tls_server(
    identity: &Identity,
    version: &'static SupportedProtocolVersion,
    trust: Trust,
    answer: impl FnOnce(&mut Tls) + Send + 'static,
) -> Target {
    let config = server_config(&identity.certificate, &identity.key, version);
    serve(config, trust, answer)
}

fn serve(
    config: Arc<ServerConfig>,
    trust: Trust,
    answer: impl FnOnce(&mut Tls) + Send + 'static,
) -> Target {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut session = ServerConnection::new(config).unwrap();
        if session.complete_io(&mut socket).is_ok() {
            let mut session = StreamOwned::new(session, socket);
            read_request(&mut session);
            answer(&mut session);
        }
    });
    Target::Tls {
        host: "127.0.0.1".into(),
        port,
        trust,
    }
}

fn hello(s: &mut Tls) {
    s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
        .unwrap();
    s.flush().unwrap();
}

#[test]
fn the_pinned_certificate_is_enough() {
    for identity in [Identity::polyseatd(), Identity::older_polyseatd()] {
        for version in VERSIONS {
            let target = tls_server(&identity, version, identity.pin(), hello);
            assert_eq!(send(&target, &get()).unwrap().body, b"hello");
        }
    }
}

#[test]
fn another_certificate_is_not() {
    let pinned = Identity::polyseatd();
    let key = pinned.dir.0.join("key.pem");
    let reissued = Identity::new(&["-subj=/CN=Polyseat", "-key", key.to_str().unwrap()]);
    for other in [Identity::polyseatd(), reissued] {
        for version in VERSIONS {
            let target = tls_server(&other, version, pinned.pin(), hello);
            let e = send(&target, &get()).unwrap_err();
            assert!(e.to_string().contains("another certificate"), "{e}");
            assert_eq!(e.kind(), ErrorKind::InvalidData);
        }
    }
    // Nor is one that differs in a single byte, half of the right one, or none.
    let mut changed = pinned.certificate.to_vec();
    changed[100] ^= 1;
    let half = pinned.certificate[..pinned.certificate.len() / 2].to_vec();
    for pin in [changed, half, Vec::new()] {
        let target = tls_server(&pinned, &TLS13, Trust::Pinned(pin), hello);
        send(&target, &get()).unwrap_err();
    }
}

/// A certificate is public. Whoever shows a copy of it must still fail, because the key is not.
#[test]
fn a_copy_without_the_key_is_refused() {
    let (real, thief) = (Identity::polyseatd(), Identity::polyseatd());
    for version in VERSIONS {
        let copied = server_config(&real.certificate, &thief.key, version);
        let target = serve(copied, real.pin(), hello);
        let e = send(&target, &get()).unwrap_err();
        assert!(e.to_string().contains("BadSignature"), "{version:?}: {e}");
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }
}

#[derive(Debug)]
struct InTwentyYears;

impl TimeProvider for InTwentyYears {
    fn current_time(&self) -> Option<UnixTime> {
        let now = UnixTime::now().as_secs();
        let then = now + 20 * 365 * 86_400;
        Some(UnixTime::since_unix_epoch(Duration::from_secs(then)))
    }
}

/// Shakes hands with a server and says what came of it.
fn handshake(
    server: &Identity,
    trust: &Trust,
    authorities: Option<&Identity>,
    host: &str,
    later: bool,
) -> Result<(), String> {
    let bundle = authorities.map_or(PathBuf::from("/nonexistent"), |a| a.dir.0.join("cert.pem"));
    let mut config = tls::config(trust, &bundle).map_err(|e| e.to_string())?;
    if later {
        config.time_provider = Arc::new(InTwentyYears);
    }
    let target = tls_server(server, &TLS13, trust.clone(), hello);
    let Target::Tls { port, .. } = target else {
        unreachable!()
    };
    let socket = Socket::Tcp(TcpStream::connect(("127.0.0.1", port)).unwrap());
    let deadline = after(Duration::from_secs(10));
    let name = server_name(host).unwrap();
    tls::connect(config, name, Timed { socket, deadline })
        .map(drop)
        .map_err(|e| e.to_string())
}

#[test]
fn a_pin_looks_at_neither_dates_nor_names() {
    let server = Identity::polyseatd();
    for host in ["192.0.2.1", "2001:db8::1", "tower", "tower.example"] {
        handshake(&server, &server.pin(), None, host, true).unwrap();
    }
}

#[test]
fn authorities_vouch_for_names_and_dates() {
    let authority = Identity::authority();
    let leaf = Identity::issued_by(&authority, "DNS:push.example,DNS:*.many.example");
    let with = |host, later| handshake(&leaf, &Trust::System, Some(&authority), host, later);
    with("push.example", false).unwrap();
    with("wns2.many.example", false).unwrap();
    for host in [
        "evil.example",
        "many.example",
        "a.b.many.example",
        "127.0.0.1",
    ] {
        let e = with(host, false).unwrap_err();
        assert!(e.contains("not valid for name"), "{host}: {e}");
    }
    let e = with("push.example", true).unwrap_err();
    assert!(e.contains("expired"), "{e}");
}

/// Both authorities have the same name, so it is the signature that tells them apart.
#[test]
fn a_stranger_is_not_trusted() {
    let (authority, stranger) = (Identity::authority(), Identity::authority());
    let leaf = Identity::issued_by(&stranger, "DNS:push.example");
    let own = Identity::polyseatd();
    for (server, host, why) in [
        (&leaf, "push.example", "BadSignature"),
        (&own, "somewhere.else", "UnknownIssuer"),
    ] {
        let e = handshake(server, &Trust::System, Some(&authority), host, false).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn authorities_that_cannot_be_read_are_named() {
    let dir = Dir::new();
    let bundle = dir.0.join("bundle.pem");
    let read = || tls::config(&Trust::System, &bundle).map(drop);
    let e = read().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");
    assert!(e.to_string().contains("bundle.pem"), "{e}");
    fs::write(&bundle, "nothing\n").unwrap();
    let e = read().unwrap_err().to_string();
    assert!(e.contains("no certificate authority"), "{e}");

    // A damaged entry does not take the others with it.
    let authority = Identity::authority();
    let good = fs::read_to_string(authority.dir.0.join("cert.pem")).unwrap();
    let bad = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    let worse = "-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n";
    fs::write(&bundle, format!("{bad}{worse}{good}")).unwrap();
    read().unwrap();
}

/// polyseatd keeps its certificate as PEM, with a line of its own before it if somebody put one in.
#[test]
fn a_pin_can_come_from_a_pem_file() {
    let identity = Identity::polyseatd();
    let mut pem = fs::read(identity.dir.0.join("cert.pem")).unwrap();
    pem.splice(..0, *b"# Polyseat\n");
    let Trust::Pinned(der) = Trust::pinned_pem(&pem).unwrap() else {
        unreachable!()
    };
    assert_eq!(der, identity.certificate.as_ref());
    let key = fs::read(identity.dir.0.join("key.pem")).unwrap();
    for wrong in [&b""[..], b"Polyseat", &key, &pem[..pem.len() / 2]] {
        let e = Trust::pinned_pem(wrong).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }
}

/// Without a length only the end of the TLS session says that the body is complete. The end of the
/// connection does not, because anybody on the way can cause that.
#[test]
fn a_tls_body_without_an_end_is_an_error() {
    let identity = Identity::polyseatd();
    for version in VERSIONS {
        for honest in [true, false] {
            let target = tls_server(&identity, version, identity.pin(), move |s| {
                s.write_all(b"HTTP/1.1 200 OK\r\n\r\npart").unwrap();
                if honest {
                    s.conn.send_close_notify();
                }
                s.flush().unwrap();
            });
            match send(&target, &get()) {
                Ok(response) if honest => assert_eq!(response.body, b"part"),
                Err(e) if !honest => assert_eq!(e.kind(), ErrorKind::UnexpectedEof, "{e}"),
                other => panic!("honest: {honest}, {other:?}"),
            }
        }
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The tests above have rustls on both ends. This one has not.
#[test]
fn openssl_is_understood() {
    let (identity, other) = (Identity::polyseatd(), Identity::polyseatd());
    for version in ["-tls1_2", "-tls1_3"] {
        let mut server = Command::new("openssl")
            .args("s_server -www -accept 127.0.0.1:0 -cert cert.pem -key key.pem".split(' '))
            .arg(version)
            .current_dir(&identity.dir.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map(Running)
            .unwrap();
        let mut said = BufReader::new(server.0.stdout.take().unwrap());
        let mut line = String::new();
        while !line.starts_with("ACCEPT ") {
            line.clear();
            assert_ne!(said.read_line(&mut line).unwrap(), 0, "it did not start");
        }
        let port = line.trim().rsplit(':').next().unwrap().parse().unwrap();
        // It stops when nobody takes what it says.
        thread::spawn(move || said.read_to_end(&mut Vec::new()));
        let target = |trust| Target::Tls {
            host: "127.0.0.1".into(),
            port,
            trust,
        };
        let page = send(&target(identity.pin()), &get()).unwrap();
        let text = String::from_utf8_lossy(&page.body);
        assert_eq!(page.status, 200);
        assert!(text.contains("s_server"), "{text}");
        let e = send(&target(other.pin()), &get()).unwrap_err();
        assert!(e.to_string().contains("another certificate"), "{e}");
        let e = send(&target(Trust::System), &get()).unwrap_err();
        assert!(e.to_string().contains("invalid peer certificate"), "{e}");
    }
}
