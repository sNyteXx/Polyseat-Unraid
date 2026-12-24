//! The bytes of an answer, from memory.

use std::io::{self, BufRead, BufReader, ErrorKind, Read};

use crate::answer;
use crate::{Response, timed_out};

fn whole(method: &str, answer: impl BufRead, max: usize) -> io::Result<Response> {
    let (mut response, body) = answer::read(answer, method)?;
    response.body = body.collect(max)?;
    Ok(response)
}

fn body(answer: &str) -> io::Result<String> {
    let whole = whole("GET", answer.as_bytes(), 1000)?;
    Ok(String::from_utf8(whole.body).unwrap())
}

fn chunked(body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{body}")
}

#[test]
fn a_length_ends_the_body() {
    let answer = "HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello and more";
    assert_eq!(body(answer).unwrap(), "hello");
    let empty = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\nmore";
    assert_eq!(body(empty).unwrap(), "");
    let twice = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nok";
    assert_eq!(body(twice).unwrap(), "ok");
}

#[test]
fn without_a_length_the_end_of_the_connection_ends_it() {
    let answer = "HTTP/1.0 200 OK\nServer: old\n\nall of\r\nthis";
    assert_eq!(body(answer).unwrap(), "all of\r\nthis");
}

#[test]
fn chunks_are_put_together() {
    let answer =
        chunked("5\r\nhello\r\n00000A;ext=\"1\"\r\n, chunked \r\n5 \r\nworld\r\n0\r\n\r\n");
    assert_eq!(body(&answer).unwrap(), "hello, chunked world");
    let trailer = chunked("1\r\nx\r\n0\r\nExpires: never\r\nX: y\r\n\r\nnot this");
    assert_eq!(body(&trailer).unwrap(), "x");
    // A line break in the data is data.
    let inside = chunked("4\r\n\r\n\r\n\r\n0\r\n\r\n");
    assert_eq!(body(&inside).unwrap(), "\r\n\r\n");
}

#[test]
fn some_answers_have_no_body_whatever_they_say() {
    let lying = "Content-Length: 100\r\n\r\n";
    for (method, status) in [("HEAD", "200 OK"), ("GET", "204 No"), ("GET", "304 Same")] {
        let answer = format!("HTTP/1.1 {status}\r\n{lying}");
        let response = whole(method, answer.as_bytes(), 10).unwrap();
        assert_eq!(response.body, b"", "{method} {status}");
        assert_eq!(response.header("content-length"), Some("100"));
    }
}

#[test]
fn announcements_are_skipped() {
    let answer = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n\
                  HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\ngone";
    let response = whole("GET", answer.as_bytes(), 10).unwrap();
    assert_eq!(response.status, 404);
    assert_eq!(response.header("link"), None);
    assert_eq!(response.body, b"gone");

    // They cannot go on for ever either.
    let endless = "HTTP/1.1 100 Continue\r\n\r\n".repeat(10_000);
    let e = whole("GET", endless.as_bytes(), 10).unwrap_err();
    assert!(e.to_string().contains("longer than 32 KB"), "{e}");
}

#[test]
fn a_body_is_whole_or_an_error() {
    for (what, answer) in [
        (
            "length",
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nhello!",
        ),
        ("close", "HTTP/1.1 200 OK\r\n\r\nhello!"),
        ("chunks", &chunked("5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n")),
    ] {
        let exact = whole("GET", answer.as_bytes(), 6).unwrap();
        assert_eq!(exact.body, b"hello!", "{what}");
        let e = whole("GET", answer.as_bytes(), 5).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData, "{what}");
        assert!(e.to_string().contains("longer than the 5 bytes"), "{e}");
    }
    // Known from the head, so there is no need to wait for a single byte of it.
    let huge = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", u64::MAX);
    let e = body(&huge).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidData, "{e}");
}

#[test]
fn an_answer_that_was_cut_is_an_error() {
    for answer in [
        "",
        "HTTP/1.1 200",
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nhello",
        "HTTP/1.1 100 Continue\r\n\r\n",
        &chunked(""),
        &chunked("5"),
        &chunked("5\r\n"),
        &chunked("5\r\nhel"),
        &chunked("5\r\nhello"),
        &chunked("5\r\nhello\r\n"),
        &chunked("5\r\nhello\r\n0"),
        &chunked("5\r\nhello\r\n0\r\n"),
        &chunked("5\r\nhello\r\n0\r\nX: y\r\n"),
    ] {
        let e = body(answer).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::UnexpectedEof, "{answer:?}: {e}");
    }
}

#[test]
fn nonsense_is_refused() {
    let long = |n| "x".repeat(n);
    let head = |lines: &str| format!("HTTP/1.1 200 OK\r\n{lines}\r\n\r\nhello");
    for answer in [
        // Not HTTP, or not a kind of it that is spoken here.
        "SSH-2.0-OpenSSH_9.9\r\n\r\n".into(),
        "HTTP/2 200 OK\r\n\r\n".into(),
        "HTTP/1.1 20 OK\r\n\r\n".into(),
        "HTTP/1.1 099 Low\r\n\r\n".into(),
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: h2c\r\n\r\n".into(),
        "\r\n\r\n".into(),
        // Heads.
        head("no colon"),
        head("Space : before"),
        head("X: y\r\n folded"),
        head("X: nul\0"),
        head(&format!("X: {}", long(33_000))),
        long(40_000),
        head(&"X: y\r\n".repeat(200)),
        // Two opinions about the end.
        head("Content-Length: 5\r\nContent-Length: 4"),
        head("Content-Length: 5, 5"),
        head("Content-Length: +5"),
        head("Content-Length: -5"),
        head("Content-Length: 0x5"),
        head("Content-Length: 5 5"),
        head("Content-Length:"),
        head("Content-Length: 99999999999999999999"),
        head("Content-Length: 5\r\nTransfer-Encoding: chunked"),
        head("Transfer-Encoding: chunked\r\nContent-Length: 5"),
        head("Transfer-Encoding: gzip, chunked"),
        head("Transfer-Encoding: gzip"),
        head("Transfer-Encoding:"),
        head("Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked"),
        "HTTP/1.0 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".into(),
        // Chunks.
        chunked("\r\n\r\n"),
        chunked("+5\r\nhello\r\n0\r\n\r\n"),
        chunked("-5\r\nhello\r\n0\r\n\r\n"),
        chunked("0x5\r\nhello\r\n0\r\n\r\n"),
        chunked(" 5\r\nhello\r\n0\r\n\r\n"),
        chunked("5 5\r\nhello\r\n0\r\n\r\n"),
        chunked("five\r\nhello\r\n0\r\n\r\n"),
        chunked("5\nhello\r\n0\r\n\r\n"),
        chunked(";x\r\nhello\r\n0\r\n\r\n"),
        chunked("00000000000000005\r\nhello\r\n0\r\n\r\n"),
        chunked("5\r\nhello0\r\n\r\n"),
        chunked("5\r\nhello\n0\r\n\r\n"),
        chunked("5\r\nhello!\r\n0\r\n\r\n"),
        chunked("6\r\nhello\r\n0\r\n\r\n"),
        chunked(&format!("5;{}\r\nhello\r\n0\r\n\r\n", long(2000))),
        chunked(&long(2000)),
        chunked(&format!("0\r\n{}\r\n", "X: y\r\n".repeat(6000))),
    ] {
        let shown: String = answer.chars().take(90).collect();
        let e = body(&answer).expect_err(&shown);
        assert_eq!(e.kind(), ErrorKind::InvalidData, "{shown:?}: {e}");
    }
}

/// Once the framing is lost, what follows must not come out as data.
#[test]
fn a_broken_body_stays_broken() {
    let answer = chunked("2\r\nok\r\nnonsense\r\n2\r\nno\r\n0\r\n\r\n");
    let (_, mut body) = answer::read(answer.as_bytes(), "GET").unwrap();
    let mut buf = [0; 100];
    assert_eq!(body.read(&mut buf).unwrap(), 2);
    for _ in 0..5 {
        let e = body.read(&mut buf).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }
}

/// One byte at a time, and a timeout before each of them.
struct Stutter<'a> {
    bytes: &'a [u8],
    ready: bool,
}

impl Read for Stutter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ready = !self.ready;
        if self.ready {
            return Err(timed_out());
        }
        let one = buf.len().min(1);
        self.bytes.read(&mut buf[..one])
    }
}

#[test]
fn a_read_that_timed_out_can_be_repeated() {
    for (answer, expected) in [
        (
            chunked("5;x=y\r\nhello\r\nb\r\n, chunks!\r\n\r\n0\r\nX: y\r\n\r\n"),
            "hello, chunks!\r\n",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".into(),
            "hello",
        ),
        ("HTTP/1.1 200 OK\r\n\r\nto the end".into(), "to the end"),
    ] {
        let (head, rest) = answer.split_at(answer.find("\r\n\r\n").unwrap() + 4);
        let slow = Stutter {
            bytes: rest.as_bytes(),
            ready: false,
        };
        let slow = BufReader::with_capacity(1, slow);
        let (_, mut body) = answer::read(head.as_bytes().chain(slow), "GET").unwrap();
        let (mut got, mut timeouts) = (Vec::new(), 0);
        loop {
            let mut buf = [0; 4];
            match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::TimedOut => timeouts += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(String::from_utf8(got).unwrap(), expected);
        assert!(timeouts >= rest.len(), "{timeouts} timeouts");
    }
}

/// Whatever comes, the result is a body within the limit or an error, and never a panic.
#[test]
fn damaged_answers_do_no_harm() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    let good = [
        chunked("5\r\nhello\r\n1a;x=y\r\nabcdefghijklmnopqrstuvwxyz\r\n0\r\nX: y\r\n\r\n"),
        "HTTP/1.1 200 OK\r\nContent-Length: 40\r\nServer: x\r\n\r\n".to_owned() + &"b".repeat(40),
        "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.0 200 OK\r\n\r\nuntil the end".into(),
    ];
    let (mut fine, mut wrong) = (0, 0);
    for round in 0..60_000 {
        let mut answer = good[round % good.len()].clone().into_bytes();
        for _ in 0..random(4) {
            let i = random(answer.len().max(1));
            match random(4) {
                0 => answer.insert(i, random(256) as u8),
                1 => answer.insert(i, b"\r\n0aF;:+ "[random(9)]),
                2 => drop(answer.drain(i..answer.len().min(i + 1))),
                _ => answer.truncate(i),
            }
        }
        match whole("GET", answer.as_slice(), 32) {
            Ok(response) => {
                assert!(response.body.len() <= 32);
                fine += 1;
            }
            Err(_) => wrong += 1,
        }
    }
    assert!(fine > 1000 && wrong > 1000, "{fine} fine, {wrong} wrong");
}
