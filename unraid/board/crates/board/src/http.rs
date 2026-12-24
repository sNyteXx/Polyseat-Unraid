//! The part of HTTP/1.1 the board's own app needs. One request per connection.

use std::borrow::Cow;
use std::io;
use std::time::Duration;

use serde::Serialize;

use crate::conn::Conn;
use crate::util;

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(10);

pub struct Request {
    pub method: String,
    pub path: String,
    query: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The value of a header. A header that must decide something and comes twice counts as missing.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut all = self
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name));
        let first = all.next()?;
        all.next().is_none().then_some(first.1.as_str())
    }

    /// The key of a connected device. A page cannot give a WebSocket a header, only the names of protocols, so there it
    /// is the second of these.
    pub fn key(&self) -> Option<&str> {
        if let Some(a) = self.header("Authorization") {
            return a.strip_prefix("Bearer ");
        }
        let (first, key) = self.header("Sec-WebSocket-Protocol")?.split_once(',')?;
        (first == PROTOCOL).then_some(key.trim())
    }

    pub fn param(&self, name: &str) -> Option<String> {
        self.query
            .split('&')
            .find_map(|p| p.split_once('=').filter(|(k, _)| *k == name))
            .map(|(_, v)| decode(v))
    }
}

/// Undoes percent encoding. Broken sequences stay as they are.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let digit = |at: usize| b.get(at).and_then(|c| (*c as char).to_digit(16));
        match (b[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(if c == b'+' { b' ' } else { c });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub enum Bad {
    /// Say this and close.
    Refuse(u16, &'static str),
    /// Nobody there anymore.
    Gone,
}

pub fn read(c: &mut Conn) -> Result<Request, Bad> {
    c.limit(READ_LIMIT);
    let mut buf = Vec::with_capacity(2048);
    let more = |c: &mut Conn, buf: &mut Vec<u8>| -> Result<(), Bad> {
        let mut b = [0u8; 4096];
        match c.read(&mut b) {
            Ok(n @ 1..) => {
                buf.extend_from_slice(&b[..n]);
                Ok(())
            }
            // Browsers like to open a connection in advance. One that says nothing is not worth an answer.
            Err(e) if e.kind() == io::ErrorKind::TimedOut && !buf.is_empty() => {
                Err(Bad::Refuse(408, "Zu langsam"))
            }
            _ => Err(Bad::Gone),
        }
    };
    let (mut req, head) = loop {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut r = httparse::Request::new(&mut headers);
        match r.parse(&buf) {
            Ok(httparse::Status::Complete(n)) => {
                let target = r.path.unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let headers = r
                    .headers
                    .iter()
                    .map(|h| {
                        (
                            h.name.to_owned(),
                            String::from_utf8_lossy(h.value).trim().to_owned(),
                        )
                    })
                    .collect();
                let (method, path, query) = (
                    r.method.unwrap_or("").to_owned(),
                    decode(path),
                    query.to_owned(),
                );
                break (
                    Request {
                        method,
                        path,
                        query,
                        headers,
                        body: Vec::new(),
                    },
                    n,
                );
            }
            Ok(httparse::Status::Partial) if buf.len() < MAX_HEAD => more(c, &mut buf)?,
            Ok(httparse::Status::Partial) => return Err(Bad::Refuse(431, "Zu viele Kopfzeilen")),
            Err(_) => return Err(Bad::Refuse(400, "Keine gültige Anfrage")),
        }
    };
    if req
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
    {
        return Err(Bad::Refuse(411, "Länge fehlt"));
    }
    let len = match req
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .collect::<Vec<_>>()[..]
    {
        [] => 0,
        [(_, v)] => v
            .parse::<usize>()
            .map_err(|_| Bad::Refuse(400, "Keine gültige Länge"))?,
        _ => return Err(Bad::Refuse(400, "Keine gültige Länge")),
    };
    if len > MAX_BODY {
        return Err(Bad::Refuse(413, "Zu groß"));
    }
    while buf.len() < head + len {
        more(c, &mut buf)?;
    }
    req.body = buf[head..head + len].to_vec();
    Ok(req)
}

pub struct Reply {
    status: u16,
    headers: Vec<(&'static str, Cow<'static, str>)>,
    body: Cow<'static, [u8]>,
}

impl Reply {
    pub fn new(status: u16, kind: &'static str, body: impl Into<Cow<'static, [u8]>>) -> Reply {
        Reply {
            status,
            headers: vec![("Content-Type", kind.into())],
            body: body.into(),
        }
    }

    pub fn json(status: u16, value: &impl Serialize) -> Reply {
        Reply::raw_json(
            status,
            serde_json::to_string(value).unwrap_or_else(|_| "{}".into()),
        )
    }

    pub fn raw_json(status: u16, text: String) -> Reply {
        Reply::new(status, "application/json", text.into_bytes()).with("Cache-Control", "no-store")
    }

    /// An error a person can read.
    pub fn error(status: u16, text: &str) -> Reply {
        Reply::json(status, &serde_json::json!({ "error": text }))
    }

    pub fn with(mut self, name: &'static str, value: impl Into<Cow<'static, str>>) -> Reply {
        self.headers.push((name, value.into()));
        self
    }

    pub fn send(&self, c: &mut Conn, head_only: bool) -> io::Result<()> {
        let mut out = head(self.status);
        for (k, v) in &self.headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        // 304 and 204 have no body and therefore no length.
        if self.status != 304 && self.status != 204 {
            out.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        out.push_str("\r\n");
        let mut out = out.into_bytes();
        if !head_only {
            out.extend_from_slice(&self.body);
        }
        c.say(&out)?;
        c.end();
        Ok(())
    }
}

/// The page may load its own files and talk to its own host, nothing else. No page may frame it or keep a handle to it.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self' blob: data:; \
    font-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn head(status: u16) -> String {
    let text = match status {
        101 => "Switching Protocols",
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let mut h = format!("HTTP/1.1 {status} {text}\r\n");
    if status != 101 {
        // The helper on a tablet tells by it that an order was on its way for too long.
        h.push_str(&format!("Date: {}\r\n", util::http_date(util::now())));
        h.push_str("Connection: close\r\n");
        h.push_str("X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Opener-Policy: same-origin\r\n");
        h.push_str("Cross-Origin-Resource-Policy: same-origin\r\nX-Frame-Options: DENY\r\n");
        h.push_str(&format!("Content-Security-Policy: {POLICY}\r\n"));
    }
    h
}

/// Starts an event stream; the caller writes the events until one side is gone.
pub fn events(c: &mut Conn) -> io::Result<()> {
    let mut h = head(200);
    h.push_str("Content-Type: text/event-stream\r\nCache-Control: no-store\r\n\r\n");
    c.say(h.as_bytes())
}

/// The name of what the page's WebSocket speaks. A browser gives up if the answer does not name it.
const PROTOCOL: &str = "board";

/// Answers a WebSocket handshake.
pub fn switch(c: &mut Conn, accept: &str) -> io::Result<()> {
    c.say(
        format!(
            "{}Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\
             Sec-WebSocket-Protocol: {PROTOCOL}\r\n\r\n",
            head(101)
        )
        .as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    fn ask(raw: &[u8]) -> Result<Request, u16> {
        let (mut a, b) = UnixStream::pair().unwrap();
        a.write_all(raw).unwrap();
        a.shutdown(std::net::Shutdown::Write).unwrap();
        read(&mut Conn::local(b)).map_err(|e| match e {
            Bad::Refuse(n, _) => n,
            Bad::Gone => 0,
        })
    }

    #[test]
    fn parses() {
        let r = ask(b"POST /api/do?seat=seat1&q=a%20b+c%2 HTTP/1.1\r\nHost: h\r\nX-Test: 1\r\nContent-Length: 2\r\n\r\n{}extra").unwrap_or_else(|_| panic!());
        assert_eq!(
            (r.method.as_str(), r.path.as_str(), r.body.as_slice()),
            ("POST", "/api/do", b"{}".as_slice())
        );
        assert_eq!(r.param("seat").as_deref(), Some("seat1"));
        assert_eq!(r.param("q").as_deref(), Some("a b c%2"));
        assert_eq!(r.param("nope"), None);
        assert_eq!(r.header("x-test"), Some("1"));
    }

    #[test]
    fn a_key_comes_in_two_ways_and_only_once() {
        let key = |head: &str| {
            let r = ask(format!("GET / HTTP/1.1\r\n{head}\r\n\r\n").as_bytes());
            r.unwrap_or_else(|_| panic!()).key().map(str::to_owned)
        };
        assert_eq!(key("Authorization: Bearer abc").as_deref(), Some("abc"));
        assert_eq!(
            key("Sec-WebSocket-Protocol: board, abc").as_deref(),
            Some("abc")
        );
        for none in [
            "Host: h",
            "Authorization: Basic abc",
            "Authorization: Bearer a\r\nauthorization: Bearer b",
            "Sec-WebSocket-Protocol: board",
            "Sec-WebSocket-Protocol: chat, abc",
        ] {
            assert_eq!(key(none), None, "{none}");
        }
    }

    #[test]
    fn refuses() {
        assert_eq!(ask(b"rubbish\r\n\r\n").err(), Some(400));
        assert_eq!(ask(b"GET / HTTP/1.1\r\n").err(), Some(0));
        assert_eq!(
            ask(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").err(),
            Some(411)
        );
        assert_eq!(
            ask(b"POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n").err(),
            Some(413)
        );
        assert_eq!(
            ask(b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n").err(),
            Some(400)
        );
        assert_eq!(
            ask(b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab").err(),
            Some(400)
        );
        assert_eq!(
            ask(b"POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nab").err(),
            Some(0)
        );
        let mut long = b"GET / HTTP/1.1\r\nA: ".to_vec();
        long.resize(MAX_HEAD + 100, b'a');
        assert_eq!(ask(&long).err(), Some(431));
    }

    #[test]
    fn replies() {
        let (a, mut b) = UnixStream::pair().unwrap();
        b.shutdown(std::net::Shutdown::Write).unwrap();
        Reply::error(404, "Gibt es nicht")
            .send(&mut Conn::local(a), false)
            .unwrap();
        let mut t = String::new();
        b.read_to_string(&mut t).unwrap();
        assert!(
            t.starts_with("HTTP/1.1 404 Not Found\r\nDate: ")
                && t.contains(" GMT\r\nConnection: close\r\n"),
            "{t}"
        );
        assert!(
            t.contains("Content-Length: 25\r\n")
                && t.ends_with("\r\n\r\n{\"error\":\"Gibt es nicht\"}"),
            "{t}"
        );
        assert!(t.contains("frame-ancestors 'none'"));
    }
}
