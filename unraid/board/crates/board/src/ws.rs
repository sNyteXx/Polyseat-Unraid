//! The server half of RFC 6455, for the touchpad and the keyboard: small text messages, one direction mostly.

use std::io;
use std::time::{Duration, Instant};

use crate::conn::Conn;
use crate::http::{self, Request};
use crate::util;

const MAX: usize = 8 * 1024;

pub struct Socket {
    c: Conn,
    buf: Vec<u8>,
}

pub enum Next {
    Text(String),
    /// Nothing came within the time asked for.
    Quiet,
    Closed,
}

/// The answer to the browser's key, or None if this is no WebSocket request of version 13.
pub fn accept_key(r: &Request) -> Option<String> {
    let has = |name: &str, want: &str| {
        r.header(name)
            .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(want)))
    };
    if r.method != "GET"
        || !has("Connection", "upgrade")
        || !has("Upgrade", "websocket")
        || r.header("Sec-WebSocket-Version") != Some("13")
    {
        return None;
    }
    let key = r.header("Sec-WebSocket-Key")?;
    if util::b64_decode(key)?.len() != 16 {
        return None;
    }
    let text = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    Some(util::b64(
        ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, text.as_bytes()).as_ref(),
    ))
}

impl Socket {
    pub fn open(mut c: Conn, accept: &str) -> io::Result<Socket> {
        http::switch(&mut c, accept)?;
        Ok(Socket { c, buf: Vec::new() })
    }

    pub fn send(&mut self, text: &str) -> io::Result<()> {
        self.frame(1, text.as_bytes())
    }

    fn frame(&mut self, op: u8, data: &[u8]) -> io::Result<()> {
        let mut f = vec![0x80 | op];
        match data.len() {
            n if n < 126 => f.push(n as u8),
            n if n < 65536 => {
                f.push(126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
        f.extend_from_slice(data);
        self.c.say(&f)
    }

    /// The next message, or Quiet after `limit`. Pings are answered on the way.
    pub fn next(&mut self, limit: Duration) -> Next {
        let end = Instant::now() + limit;
        let mut text: Option<Vec<u8>> = None;
        loop {
            match parse(&self.buf) {
                Ok(Some((fin, op, data, used))) => {
                    self.buf.drain(..used);
                    match (op, text.take()) {
                        (9, t) => {
                            text = t;
                            if self.frame(10, &data).is_err() {
                                return Next::Closed;
                            }
                        }
                        (10, t) => text = t,
                        (1, None) if fin => return self.text(data),
                        (1, None) => text = Some(data),
                        (0, Some(mut t)) if t.len() + data.len() <= MAX => {
                            t.extend_from_slice(&data);
                            if fin {
                                return self.text(t);
                            }
                            text = Some(t);
                        }
                        (8, _) => {
                            let _ = self.frame(8, data.get(..2).unwrap_or(&[]));
                            return Next::Closed;
                        }
                        _ => return self.fail(1002),
                    }
                }
                Err(()) => return self.fail(1002),
                Ok(None) => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        // Half a message is no message: whoever sends that slowly is gone.
                        return if text.is_some() {
                            self.fail(1002)
                        } else {
                            Next::Quiet
                        };
                    }
                    let mut b = [0u8; 2048];
                    self.c.limit(left);
                    match self.c.read(&mut b) {
                        Ok(n @ 1..) => self.buf.extend_from_slice(&b[..n]),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                        _ => return Next::Closed,
                    }
                }
            }
        }
    }

    fn text(&mut self, data: Vec<u8>) -> Next {
        String::from_utf8(data).map_or_else(|_| self.fail(1007), Next::Text)
    }

    fn fail(&mut self, code: u16) -> Next {
        let _ = self.frame(8, &code.to_be_bytes());
        Next::Closed
    }
}

type Frame = (bool, u8, Vec<u8>, usize);

/// One frame from the front of the buffer: final, opcode, unmasked data, bytes used. None: more is needed.
fn parse(b: &[u8]) -> Result<Option<Frame>, ()> {
    let [a, l, rest @ ..] = b else {
        return Ok(None);
    };
    let (fin, op) = (a & 0x80 != 0, a & 0x0f);
    // No extensions were agreed on, a client always masks, control frames are short and whole.
    if a & 0x70 != 0 || l & 0x80 == 0 || (op >= 8 && (!fin || l & 0x7f > 125)) {
        return Err(());
    }
    let (len, rest, head) = match l & 0x7f {
        126 => match rest {
            [h, l, r @ ..] => (usize::from(u16::from_be_bytes([*h, *l])), r, 4),
            _ => return Ok(None),
        },
        127 => return Err(()),
        n => (usize::from(n), rest, 2),
    };
    if len > MAX {
        return Err(());
    }
    let Some((mask, data)) = rest.split_at_checked(4) else {
        return Ok(None);
    };
    let Some(data) = data.get(..len) else {
        return Ok(None);
    };
    let data = data
        .iter()
        .zip(mask.iter().cycle())
        .map(|(d, m)| d ^ m)
        .collect();
    Ok(Some((fin, op, data, head + 4 + len)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    fn frame(first: u8, data: &[u8]) -> Vec<u8> {
        let mask = [1u8, 2, 3, 4];
        let mut f = vec![first];
        if data.len() < 126 {
            f.push(0x80 | data.len() as u8);
        } else {
            f.push(0x80 | 126);
            f.extend_from_slice(&(data.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(&mask);
        f.extend(data.iter().zip(mask.iter().cycle()).map(|(d, m)| d ^ m));
        f
    }

    fn pair() -> (UnixStream, Socket) {
        let (a, b) = UnixStream::pair().unwrap();
        (
            a,
            Socket {
                c: Conn::local(b),
                buf: Vec::new(),
            },
        )
    }

    #[test]
    fn messages() {
        let (mut a, mut s) = pair();
        let long = "ä".repeat(200);
        a.write_all(&frame(0x81, b"[\"m\",1,2]")).unwrap();
        a.write_all(&frame(0x89, b"hi")).unwrap();
        a.write_all(&frame(0x81, long.as_bytes())).unwrap();
        a.write_all(&frame(0x01, b"ab")).unwrap();
        a.write_all(&frame(0x89, b"")).unwrap();
        a.write_all(&frame(0x80, b"cd")).unwrap();
        let second = Duration::from_secs(1);
        assert!(matches!(s.next(second), Next::Text(t) if t == "[\"m\",1,2]"));
        assert!(matches!(s.next(second), Next::Text(t) if t == long));
        assert!(matches!(s.next(second), Next::Text(t) if t == "abcd"));
        assert!(matches!(s.next(Duration::from_millis(10)), Next::Quiet));
        let mut pong = [0u8; 6];
        a.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"\x8a\x02hi\x8a\x00");
        drop(a);
        assert!(matches!(s.next(second), Next::Closed));
    }

    #[test]
    fn refuses_what_a_browser_never_sends() {
        for bad in [
            vec![0x81, 1, b'a'],
            frame(0xc1, b"a"),
            frame(0x82, b"a"),
            frame(0x80, b"a"),
            vec![0x81, 0xff],
            frame(0x81, &[0xff, 0xfe]),
            frame(0x81, &vec![b'a'; MAX + 1]),
        ] {
            let (mut a, mut s) = pair();
            a.write_all(&bad).unwrap();
            assert!(
                matches!(s.next(Duration::from_secs(1)), Next::Closed),
                "{:?}",
                &bad[..2]
            );
        }
    }

    #[test]
    fn the_key_from_the_rfc() {
        let raw = b"GET /x HTTP/1.1\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
        let (mut a, b) = UnixStream::pair().unwrap();
        a.write_all(raw).unwrap();
        let r = http::read(&mut Conn::local(b)).unwrap_or_else(|_| panic!());
        assert_eq!(
            accept_key(&r).as_deref(),
            Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
        );
    }
}
