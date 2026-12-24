//! Bodies that have no end, such as polyseatd's events.

use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::trust::{Identity, tls_server};
use super::{get, server};
use crate::{Request, Target, Trust, stream};

const HEAD: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";

fn chunk(to: &mut impl Write, data: &str) {
    write!(to, "{:x}\r\n{data}\r\n", data.len()).unwrap();
    to.flush().unwrap();
}

/// The server sends half an event only when the half before has been read. A reader that waits for
/// more than there is would wait for ever.
#[test]
fn events_get_through_as_they_come() {
    let (next, wait) = mpsc::channel::<()>();
    let (target, _requests) = server(move |s| {
        s.write_all(HEAD).unwrap();
        while wait.recv().is_ok() {
            s.write_all(b"e\r\ndata: ha").unwrap();
            wait.recv().unwrap();
            s.write_all(b"lves\n\n\r\n").unwrap();
        }
        s.write_all(b"0\r\n\r\n").unwrap();
    });
    let (response, mut events) = stream(&target, &get()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("text/event-stream"));
    assert_eq!(response.body, b"");
    let mut buf = [0; 1000];
    for _ in 0..10 {
        for half in ["data: ha", "lves\n\n"] {
            next.send(()).unwrap();
            let n = events.read(&mut buf).unwrap();
            assert_eq!(&buf[..n], half.as_bytes());
        }
    }
    drop(next);
    assert_eq!(events.read(&mut buf).unwrap(), 0);
    assert_eq!(events.read(&mut buf).unwrap(), 0);
}

/// The whole takes much longer than the timeout, but no wait does.
fn keepalives(target: &Target) {
    let request = Request {
        timeout: Duration::from_millis(1500),
        max_body: 0,
        ..get()
    };
    let start = Instant::now();
    let (_, mut events) = stream(target, &request).unwrap();
    let mut text = String::new();
    events.read_to_string(&mut text).unwrap();
    assert_eq!(text, ": keepalive\n\n".repeat(6));
    assert!(start.elapsed() > request.timeout);
}

fn send_keepalives(s: &mut impl Write) {
    s.write_all(HEAD).unwrap();
    for _ in 0..6 {
        thread::sleep(Duration::from_millis(300));
        chunk(s, ": keepalive\n\n");
    }
    s.write_all(b"0\r\n\r\n").unwrap();
    s.flush().unwrap();
}

#[test]
fn keepalives_keep_a_stream_alive() {
    let (target, _requests) = server(send_keepalives);
    keepalives(&target);
}

#[test]
fn keepalives_keep_a_tls_stream_alive() {
    let identity = Identity::polyseatd();
    let trust = Trust::Pinned(identity.certificate.to_vec());
    let target = tls_server(&identity, &rustls::version::TLS13, trust, |s| {
        send_keepalives(s);
    });
    keepalives(&target);
}

/// A silence is reported on time, and nothing that comes later is lost by it.
fn silence(target: &Target, go_on: &mpsc::Sender<()>) {
    let request = Request {
        timeout: Duration::from_millis(300),
        ..get()
    };
    let (_, mut events) = stream(target, &request).unwrap();
    let mut buf = [0; 100];
    assert_eq!(events.read(&mut buf).unwrap(), 3);
    for _ in 0..2 {
        let start = Instant::now();
        let e = events.read(&mut buf).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}");
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    go_on.send(()).unwrap();
    let mut rest = Vec::new();
    while !rest.ends_with(b"six") {
        match events.read(&mut buf) {
            Ok(n) => rest.extend_from_slice(&buf[..n]),
            Err(e) => assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}"),
        }
    }
    assert_eq!(rest, b"four five six");
}

/// It falls silent in the middle of a line between two chunks.
fn fall_silent(s: &mut impl Write, wait: &mpsc::Receiver<()>) {
    s.write_all(HEAD).unwrap();
    s.write_all(b"3\r\none\r\n0000").unwrap();
    s.flush().unwrap();
    wait.recv().unwrap();
    s.write_all(b"D;x\r\nfour five six\r\n").unwrap();
    s.flush().unwrap();
    // Not before the client is done with it.
    let _ = wait.recv();
}

#[test]
fn a_silent_stream_can_be_read_on() {
    let (go_on, wait) = mpsc::channel();
    let (target, _requests) = server(move |s| fall_silent(s, &wait));
    silence(&target, &go_on);
}

#[test]
fn a_silent_tls_stream_can_be_read_on() {
    let identity = Identity::polyseatd();
    let trust = Trust::Pinned(identity.certificate.to_vec());
    let (go_on, wait) = mpsc::channel();
    let target = tls_server(&identity, &rustls::version::TLS12, trust, move |s| {
        fall_silent(s, &wait);
    });
    silence(&target, &go_on);
}

#[test]
fn a_stream_that_breaks_off_is_not_a_stream_that_ended() {
    let (target, _requests) = server(|s| {
        s.write_all(HEAD).unwrap();
        chunk(s, "data: 1\n\n");
    });
    let (_, mut events) = stream(&target, &get()).unwrap();
    let mut text = String::new();
    let e = events.read_to_string(&mut text).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::UnexpectedEof, "{e}");
}
