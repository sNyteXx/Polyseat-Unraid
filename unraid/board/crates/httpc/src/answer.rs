//! The answer: its head, and the body as the head describes it.

use std::io::{self, BufRead, ErrorKind, Read};
use std::mem;

use crate::{Response, broken};

/// For all heads of one answer together. Real ones stay below 4 KB.
const MAX_HEAD: usize = 32 * 1024;

const MAX_HEADERS: usize = 128;

/// The size of a chunk in hexadecimal, and whatever extension stands behind it.
const MAX_SIZE_LINE: usize = 1024;

/// Reads up to the end of the final head.
pub fn read<R: BufRead>(mut inner: R, method: &str) -> io::Result<(Response, Body<R>)> {
    let mut room = MAX_HEAD;
    loop {
        let (minor, response) = parse(&read_head(&mut inner, &mut room)?)?;
        match response.status {
            ..100 => return Err(broken("the status of the answer is not a status")),
            101 => return Err(broken("the server switches to a protocol nobody asked for")),
            // Only announces the answer, which is still to come.
            102..200 | 100 => {}
            _ => {
                let next = framing(method, minor, &response)?;
                let line = Vec::new();
                return Ok((response, Body { inner, next, line }));
            }
        }
    }
}

/// Everything up to and with the empty line, taking from `room` what it is long.
fn read_head(inner: &mut impl BufRead, room: &mut usize) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    loop {
        let start = head.len();
        let limit = *room as u64;
        *room -= inner.take(limit).read_until(b'\n', &mut head)?;
        match &head[start..] {
            b"\r\n" | b"\n" => return Ok(head),
            line if line.ends_with(b"\n") => {}
            _ if *room == 0 => {
                let kb = MAX_HEAD / 1024;
                return Err(broken(format!("the head is longer than {kb} KB")));
            }
            _ if head.is_empty() => return Err(cut("the connection was closed without an answer")),
            _ => return Err(cut("the connection was closed within the head")),
        }
    }
}

/// The minor HTTP version, and the head without a body.
fn parse(head: &[u8]) -> io::Result<(u8, Response)> {
    let mut slots = vec![httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut answer = httparse::Response::new(&mut slots);
    let complete = answer
        .parse(head)
        .map_err(|e| broken(format!("this is not an HTTP answer: {e}")))?
        .is_complete();
    let (true, Some(minor), Some(status)) = (complete, answer.version, answer.code) else {
        return Err(broken("this is not an HTTP answer"));
    };
    let text = |value: &[u8]| String::from_utf8_lossy(value).into_owned();
    let response = Response {
        status,
        headers: answer
            .headers
            .iter()
            .map(|h| (h.name.to_owned(), text(h.value)))
            .collect(),
        body: Vec::new(),
    };
    Ok((minor, response))
}

/// How the end of the body can be told (RFC 9112, 6.3). A head that says two things about it is
/// refused, because one of them is wrong and nobody can say which.
fn framing(method: &str, minor: u8, response: &Response) -> io::Result<Next> {
    if method == "HEAD" || matches!(response.status, 204 | 304) {
        return Ok(Next::End);
    }
    let mut chunked = false;
    let mut length = None;
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            // There are no chunks in HTTP/1.0, and nothing else than chunks can be undone here.
            if chunked || minor == 0 || !value.eq_ignore_ascii_case("chunked") {
                return Err(broken("the body has a transfer encoding nobody asked for"));
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            // parse alone would take a plus sign too.
            let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
            let n = value.parse::<u64>().ok().filter(|_| digits);
            if n.is_none() || length.is_some_and(|known| Some(known) != n) {
                return Err(broken("the length of the body is not one number"));
            }
            length = n;
        }
    }
    match (chunked, length) {
        (true, Some(_)) => Err(broken("the body has a length and chunks at the same time")),
        (true, None) => Ok(Next::Size),
        (false, Some(0)) => Ok(Next::End),
        (false, Some(n)) => Ok(Next::Length(n)),
        (false, None) => Ok(Next::Close),
    }
}

/// The body, freed of its framing.
///
/// It keeps all it knows between two reads, also half a line, so that a read that timed out can be
/// repeated.
pub struct Body<R> {
    pub inner: R,
    next: Next,
    line: Vec<u8>,
}

/// What has to come next.
#[derive(Clone, Copy)]
enum Next {
    /// This many bytes, and then the end.
    Length(u64),
    /// Bytes until the server closes the connection.
    Close,
    /// The line with the size of a chunk.
    Size,
    /// This many bytes, and then the end of a chunk.
    Chunk(u64),
    /// The line break behind a chunk.
    ChunkEnd,
    /// Headers behind the last chunk, for which this many bytes of room are left.
    Trailer(usize),
    End,
    /// Nothing that can be made sense of.
    Broken,
}

impl<R: BufRead> Body<R> {
    /// The whole body, or an error when it is longer than `max`.
    pub fn collect(mut self, max: usize) -> io::Result<Vec<u8>> {
        let too_long = || broken(format!("the body is longer than the {max} bytes allowed"));
        let mut body = Vec::new();
        if let Next::Length(n) = self.next {
            let n = usize::try_from(n).ok().filter(|n| *n <= max);
            body.try_reserve_exact(n.ok_or_else(too_long)?)?;
        }
        // One byte more than allowed is how a body that is too long shows itself.
        let limit = (max as u64).saturating_add(1);
        self.by_ref().take(limit).read_to_end(&mut body)?;
        if body.len() > max {
            return Err(too_long());
        }
        Ok(body)
    }

    /// Up to `left` bytes, but never none.
    fn part(&mut self, buf: &mut [u8], left: u64) -> io::Result<u64> {
        let size = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        match self.inner.read(&mut buf[..size])? {
            0 => Err(cut("the connection was closed within the body")),
            n => Ok(n as u64),
        }
    }

    /// One line with its line break.
    fn line(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let room = max.saturating_sub(self.line.len());
        let mut limited = self.inner.by_ref().take(room as u64);
        limited.read_until(b'\n', &mut self.line)?;
        if self.line.ends_with(b"\n") {
            return Ok(mem::take(&mut self.line));
        }
        if self.line.len() >= max {
            return Err(self.give_up("a line between the chunks is too long"));
        }
        Err(cut("the connection was closed within the body"))
    }

    fn give_up(&mut self, why: &str) -> io::Error {
        self.next = Next::Broken;
        broken(why)
    }
}

impl<R: BufRead> Read for Body<R> {
    /// Hands out what is there and never waits for more than one byte of it: the events of a stream
    /// have to get through one by one.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            match self.next {
                Next::End => return Ok(0),
                Next::Close => return self.inner.read(buf),
                Next::Length(left) => {
                    let n = self.part(buf, left)?;
                    self.next = match left - n {
                        0 => Next::End,
                        left => Next::Length(left),
                    };
                    return Ok(n as usize);
                }
                Next::Chunk(left) => {
                    let n = self.part(buf, left)?;
                    self.next = match left - n {
                        0 => Next::ChunkEnd,
                        left => Next::Chunk(left),
                    };
                    return Ok(n as usize);
                }
                Next::ChunkEnd => {
                    if self.line(2)? != b"\r\n" {
                        return Err(self.give_up("a chunk does not end where it should"));
                    }
                    self.next = Next::Size;
                }
                Next::Size => {
                    let line = self.line(MAX_SIZE_LINE)?;
                    self.next = match chunk_size(&line) {
                        Some(0) => Next::Trailer(MAX_HEAD),
                        Some(n) => Next::Chunk(n),
                        None => return Err(self.give_up("the size of a chunk is not a number")),
                    };
                }
                Next::Trailer(room) => {
                    let line = self.line(room)?;
                    self.next = match line.as_slice() {
                        b"\r\n" => Next::End,
                        _ => Next::Trailer(room - line.len()),
                    };
                }
                Next::Broken => return Err(broken("the body is broken")),
            }
        }
    }
}

/// Strict on purpose. An empty line, a sign or a `0x` is not a size in another spelling, it is the
/// sign that both sides do not agree any more on where they are.
fn chunk_size(line: &[u8]) -> Option<u64> {
    let line = line.strip_suffix(b"\r\n")?;
    let digits = line.split(|b| *b == b';').next()?.trim_ascii_end();
    // Sixteen digits fill 64 bits.
    if digits.len() > 16 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u64::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()
}

fn cut(why: &str) -> io::Error {
    io::Error::new(ErrorKind::UnexpectedEof, why)
}
