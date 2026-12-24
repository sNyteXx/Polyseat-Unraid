//! Servers that are slow, silent or not there.

use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use super::{get, local, read_request, server};
use crate::net::{bounded, first_alive};
use crate::{Request, Target, after, send, stream};

const SHORT: Duration = Duration::from_millis(300);

/// How long a server here stays as bad as it is. A client without a deadline fails then, instead of
/// hanging for ever.
const BAD: Duration = Duration::from_secs(5);

/// Fails with a timeout, and not much later than it should. The machine may be busy.
fn on_time<T>(what: &str, call: impl FnOnce() -> io::Result<T>) {
    let start = Instant::now();
    let Err(e) = call() else {
        panic!("{what}: no error");
    };
    let took = start.elapsed();
    assert_eq!(e.kind(), ErrorKind::TimedOut, "{what}: {e}");
    assert!(took >= SHORT / 2, "{what}: gave up after {took:?}");
    assert!(took < SHORT * 7, "{what}: took {took:?}");
}

fn short() -> Request<'static> {
    Request {
        timeout: SHORT,
        ..get()
    }
}

fn keep_open<T: Send + 'static>(listener: T) {
    thread::spawn(move || {
        thread::sleep(BAD);
        drop(listener);
    });
}

/// Makes the kernel keep only one connection that nobody has accepted. The next one waits.
fn never_accepts(listener: &impl AsRawFd) {
    // SAFETY: a descriptor that is open, and no pointers.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
}

#[test]
fn a_silent_server_meets_the_deadline() {
    let (target, _requests) = server(|_| thread::sleep(BAD));
    on_time("silent", || send(&target, &short()));
}

/// Every single read is quick here, so only a limit for all of them together ends this.
#[test]
fn a_dripping_server_meets_the_deadline() {
    for head in [
        "",
        "HTTP/1.1 200 OK\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n",
    ] {
        let (target, _requests) = server(move |s| {
            let start = Instant::now();
            let mut sent = s.write_all(head.as_bytes());
            while sent.is_ok() && start.elapsed() < BAD {
                thread::sleep(Duration::from_millis(20));
                sent = s.write_all(b"x");
            }
        });
        on_time(head, || send(&target, &short()));
    }
}

#[test]
fn a_server_that_does_not_read_meets_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = local(&listener);
    keep_open(listener);
    let body = vec![b'x'; 64 << 20];
    let request = Request {
        method: "POST",
        body: &body,
        ..short()
    };
    on_time("no reader", || send(&target, &request));
}

#[test]
fn a_server_that_does_not_shake_hands_meets_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = Target::Tls {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
        trust: crate::Trust::Pinned(Vec::new()),
    };
    keep_open(listener);
    on_time("no handshake", || send(&target, &short()));
}

#[test]
fn no_time_at_all_is_a_timeout_too() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let request = Request {
        timeout: Duration::ZERO,
        ..get()
    };
    let e = send(&local(&listener), &request).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}");
}

#[test]
fn the_longest_timeout_is_not_an_overflow() {
    let (target, _requests) = server(|s| {
        s.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();
    });
    let request = Request {
        timeout: Duration::MAX,
        ..get()
    };
    assert_eq!(send(&target, &request).unwrap().status, 204);
}

/// The server keeps the connection open here, as some do whatever they were asked.
#[test]
fn nobody_waits_behind_the_end_of_an_answer() {
    for (method, answer) in [
        ("GET", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
        (
            "GET",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n",
        ),
        ("HEAD", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n"),
        ("GET", "HTTP/1.1 304 Not Modified\r\n\r\n"),
        ("DELETE", "HTTP/1.1 204 No Content\r\n\r\n"),
    ] {
        let (target, _requests) = server(move |s| {
            s.write_all(answer.as_bytes()).unwrap();
            // Until the client is gone.
            let _ = s.read(&mut [0]);
        });
        let start = Instant::now();
        send(&target, &Request { method, ..get() }).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "{answer:?}");
    }
}

#[test]
fn a_closed_port_is_named() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = local(&listener);
    let address = listener.local_addr().unwrap();
    drop(listener);
    for e in [
        send(&target, &get()).unwrap_err(),
        stream(&target, &get()).err().unwrap(),
    ] {
        assert_eq!(e.kind(), ErrorKind::ConnectionRefused);
        assert!(e.to_string().contains(&address.to_string()), "{e}");
    }
}

#[test]
fn a_server_that_hangs_up_is_an_error() {
    let (target, _requests) = server(|s| s.shutdown(Shutdown::Both).unwrap());
    let e = send(&target, &get()).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::UnexpectedEof, "{e}");
}

#[test]
fn a_name_is_looked_up() {
    let (target, requests) = server(|s| {
        s.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();
    });
    let Target::Tcp { port, .. } = target else {
        unreachable!()
    };
    let host = "localhost".into();
    let response = send(&Target::Tcp { host, port }, &get()).unwrap();
    assert_eq!(response.status, 204);
    let request = requests.recv().unwrap();
    assert!(request.contains(&format!("\r\nHost: localhost:{port}\r\n")));
}

#[test]
fn a_lookup_that_hangs_meets_the_deadline() {
    on_time("lookup", || {
        bounded(after(SHORT), || {
            thread::sleep(BAD);
            Ok(())
        })
    });
    let e = bounded(after(SHORT), || Err::<(), _>(ErrorKind::NotFound.into())).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[test]
fn a_dead_address_does_not_hide_a_living_one() {
    let refusing = TcpListener::bind("127.0.0.1:0").unwrap();
    let refused = refusing.local_addr().unwrap();
    drop(refusing);
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    never_accepts(&silent);
    let silent_address = silent.local_addr().unwrap();
    let _fills_the_queue = TcpStream::connect(silent_address).unwrap();
    let alive = TcpListener::bind("127.0.0.1:0").unwrap();
    let alive_address = alive.local_addr().unwrap();

    let all = [refused, silent_address, alive_address];
    let found = first_alive(&all, after(Duration::from_secs(3))).unwrap();
    assert_eq!(found.peer_addr().unwrap(), alive_address);

    let e = first_alive(&[refused, silent_address], after(SHORT)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::ConnectionRefused, "{e}");
    assert!(e.to_string().contains(&refused.to_string()), "{e}");
    on_time("queue is full", || {
        first_alive(&[silent_address], after(SHORT))
    });
    let none: [SocketAddr; 0] = [];
    let e = first_alive(&none, after(SHORT)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");
}

#[test]
fn a_unix_socket_is_a_server_like_any_other() {
    // The path of a socket has room for 107 bytes. This one is short wherever the directory is.
    let dir = std::env::temp_dir().join(format!("httpc-{}-socket", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let open = fs::File::open(&dir).unwrap();
    let path = PathBuf::from(format!("/proc/self/fd/{}/docker.sock", open.as_raw_fd()));
    let target = Target::Unix(path.clone());
    let e = send(&target, &get()).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
    assert!(e.to_string().contains(path.to_str().unwrap()), "{e}");

    let listener = UnixListener::bind(&path).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n[]\r\n0\r\n\r\n")
            .unwrap();
        drop(socket);
        // From here on it is a server that hangs.
        never_accepts(&listener);
        (request, listener)
    });
    let request = Request {
        path: "/containers/json",
        ..get()
    };
    assert_eq!(send(&target, &request).unwrap().body, b"[]");
    let (request, listener) = server.join().unwrap();
    assert!(request.starts_with("GET /containers/json HTTP/1.1\r\nHost: localhost\r\n"));

    let _fills_the_queue = UnixStream::connect(&path).unwrap();
    keep_open(listener);
    on_time("queue is full", || send(&target, &short()));
    fs::remove_dir_all(&dir).unwrap();
}
