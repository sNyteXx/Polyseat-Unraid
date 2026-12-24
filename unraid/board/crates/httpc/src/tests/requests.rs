//! What goes out, and what must never go out.

use std::io::{ErrorKind, Write};
use std::net::TcpListener;
use std::path::PathBuf;

use super::{get, local, server};
use crate::request::render;
use crate::{Request, Target, Trust, send};

fn tcp(host: &str, port: u16) -> Target {
    let host = host.into();
    Target::Tcp { host, port }
}

fn tls(host: &str, port: u16) -> Target {
    let (host, trust) = (host.into(), Trust::System);
    Target::Tls { host, port, trust }
}

fn text(target: &Target, req: &Request) -> String {
    String::from_utf8(render(target, req).unwrap()).unwrap()
}

#[test]
fn a_request_arrives_as_it_was_meant() {
    let (target, requests) = server(|s| {
        s.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nX-Seat:  one \r\n\r\nok")
            .unwrap();
    });
    let Target::Tcp { port, .. } = target else {
        unreachable!()
    };
    let request = Request {
        method: "POST",
        path: "/api/seats?name=seat1",
        headers: &[("Content-Type", "application/json"), ("X-Test", "1")],
        body: b"{\"a\":1}",
        ..get()
    };
    let response = send(&target, &request).unwrap();
    assert_eq!(response.status, 201);
    assert_eq!(response.header("x-seat"), Some("one"));
    assert_eq!(response.header("missing"), None);
    assert_eq!(response.body, b"ok");
    assert_eq!(
        requests.recv().unwrap(),
        format!(
            "POST /api/seats?name=seat1 HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Accept-Encoding: identity\r\n\
             Connection: close\r\n\
             Content-Length: 7\r\n\
             Content-Type: application/json\r\n\
             X-Test: 1\r\n\
             \r\n\
             {{\"a\":1}}"
        )
    );
}

#[test]
fn the_host_header_names_the_server() {
    let host = |target| {
        let request = text(&target, &get());
        let line = request.lines().find(|l| l.starts_with("Host: ")).unwrap();
        line["Host: ".len()..].to_owned()
    };
    assert_eq!(host(tcp("example.com", 80)), "example.com");
    assert_eq!(host(tcp("example.com", 443)), "example.com:443");
    assert_eq!(host(tls("example.com", 443)), "example.com");
    assert_eq!(host(tls("192.0.2.7", 8443)), "192.0.2.7:8443");
    assert_eq!(host(tcp("2001:db8::1", 80)), "[2001:db8::1]");
    assert_eq!(host(tcp("2001:db8::1", 8123)), "[2001:db8::1]:8123");
    assert_eq!(host(Target::Unix("/run/docker.sock".into())), "localhost");
}

#[test]
fn a_caller_may_name_another_host() {
    let request = Request {
        headers: &[("host", "docker"), ("ACCEPT-encoding", "br")],
        ..get()
    };
    let sent = text(&tcp("127.0.0.1", 80), &request).to_ascii_lowercase();
    assert_eq!(sent.matches("host:").count(), 1);
    assert_eq!(sent.matches("accept-encoding:").count(), 1);
    assert!(sent.contains("\r\nhost: docker\r\n"), "{sent}");
}

#[test]
fn a_length_is_sent_where_a_server_waits_for_one() {
    let length = |method, body| {
        let request = Request {
            method,
            body,
            ..get()
        };
        text(&tcp("127.0.0.1", 80), &request).contains("\r\nContent-Length: ")
    };
    assert!(length("POST", b""));
    assert!(length("PUT", b""));
    assert!(length("DELETE", b"x"));
    assert!(!length("DELETE", b""));
    assert!(!length("GET", b""));
}

/// The server must not even see a connection, so the listener is asked afterwards.
#[test]
fn nothing_a_caller_gives_can_start_a_new_line() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let target = local(&listener);
    let refused = |what: &str, target: &Target, request: Request| {
        let e = send(target, &request).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{what}: {e}");
        assert!(!e.to_string().contains("secret"), "{what}: {e}");
        // Nor in the log, where the message ends up.
        assert!(!e.to_string().contains(char::is_control), "{what}: {e:?}");
    };

    for method in ["", "GET /", "GET\r\nX: y", "G\u{c9}T", "GET\0"] {
        let request = Request { method, ..get() };
        refused(method, &target, request);
    }
    for path in [
        "",
        "secret",
        "http://other/secret",
        "/secret HTTP/1.1\r\nX: y",
        "/secret\nX: y",
        "/secret with a space",
        "/secret\0",
        "/secret\t",
        "/secret\u{e4}",
        "/secret\u{7f}",
    ] {
        refused(path, &target, Request { path, ..get() });
    }
    for name in ["", "X Y", "X:", "X\r\nY", "X\n", " X", "X\u{e4}", "X\0"] {
        let headers = &[(name, "1")];
        refused(name, &target, Request { headers, ..get() });
    }
    for value in [
        "secret\r\nX: y",
        "secret\nX: y",
        "secret\rX: y",
        "secret\0",
        "secret\u{7f}",
        "secret\u{e4}",
        "secret\u{2028}",
    ] {
        let headers = &[("Authorization", value)];
        refused(value, &target, Request { headers, ..get() });
    }
    for name in ["Connection", "content-length", "TRANSFER-ENCODING"] {
        let headers = &[(name, "1")];
        refused(name, &target, Request { headers, ..get() });
    }
    let Target::Tcp { port, .. } = target else {
        unreachable!()
    };
    for host in ["", "a b", "127.0.0.1\r\nX: y", "a/b", "a@b", "[::1]", "a:1"] {
        refused(host, &tcp(host, port), get());
        refused(host, &tls(host, port), get());
    }
    let e = listener.accept().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::WouldBlock, "a connection was opened");

    // What must still pass: a tab, and everything else that can be printed.
    let headers = &[("X", "a\tb ~!\"{}"), ("x-1_2.3~", "")];
    text(&tcp("127.0.0.1", 80), &Request { headers, ..get() });
}

#[test]
fn a_socket_path_that_cannot_be_one_is_refused() {
    for path in ["", &"x".repeat(108), "a\0b"] {
        let e = send(&Target::Unix(PathBuf::from(path)), &get()).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{path:?}: {e}");
        assert!(!e.to_string().contains(char::is_control), "{path:?}: {e:?}");
    }
}
