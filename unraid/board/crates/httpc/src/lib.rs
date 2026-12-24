//! A small HTTP/1.1 client: one request per connection, over TCP, TLS or a Unix socket.
//!
//! It is made for the handful of servers the board talks to and leaves out what none of them needs:
//! redirects, compression, cookies, proxies, connections that are kept. What it does not leave out
//! is the distrust. Every answer is bounded in time and in size, and one that breaks the rules of
//! HTTP is an error, never half a result.

mod answer;
mod net;
mod request;
mod tls;

#[cfg(test)]
mod tests;

use std::fmt::Display;
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use answer::Body;
use net::Connection;
// The board's own server keeps its connections to a deadline in the same way.
pub use net::{Socket, Timed};

/// How a TLS server proves who it is.
#[derive(Clone, Debug)]
pub enum Trust {
    /// By the certificate authorities of this machine, for the host name it was asked for. The list
    /// is read for this one connection and dropped with it.
    System,
    /// By showing exactly this certificate (DER) and holding its key. Neither the name nor the dates
    /// in it are looked at: the pin says more than they do.
    Pinned(Vec<u8>),
}

impl Trust {
    /// The first certificate of a PEM file, which is the form most servers keep theirs in.
    pub fn pinned_pem(pem: &[u8]) -> io::Result<Trust> {
        tls::first_certificate(pem).map(Trust::Pinned)
    }
}

/// Where a request goes.
#[derive(Clone, Debug)]
pub enum Target {
    /// Plain HTTP. `host` is a name or an address, an IPv6 one without brackets.
    Tcp {
        host: String,
        port: u16,
    },
    Tls {
        host: String,
        port: u16,
        trust: Trust,
    },
    Unix(PathBuf),
}

/// One request. `Host`, `Connection` and `Content-Length` are set for the caller, who may only
/// replace the first.
pub struct Request<'a> {
    pub method: &'a str,
    /// The path with its query, already percent-encoded.
    pub path: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    /// [`send`]: for everything, from the name lookup to the last byte. [`stream`]: up to the head,
    /// and then for each read.
    pub timeout: Duration,
    /// [`send`] only: a longer body is an error, not a cut body.
    pub max_body: usize,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// The first header of that name, in whatever case the server wrote it.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Sends the request and reads the whole answer. Any status is an answer; an error means that there
/// is none, or none that can be trusted to be complete.
pub fn send(target: &Target, req: &Request) -> io::Result<Response> {
    let whole = || {
        let (mut response, body) = exchange(target, req)?;
        response.body = body.collect(req.max_body)?;
        Ok(response)
    };
    whole().map_err(at(request::authority(target)))
}

/// Sends the request and returns as soon as the head is there, with a reader that yields the body as
/// it arrives (server-sent events). `max_body` does not apply, because a stream has no size.
///
/// A read that waits longer than the timeout fails with [`ErrorKind::TimedOut`]. Nothing is lost by
/// that: the next read goes on where this one stopped.
pub fn stream(target: &Target, req: &Request) -> io::Result<(Response, Box<dyn Read + Send>)> {
    let name = request::authority(target);
    let (response, body) = exchange(target, req).map_err(at(&name))?;
    let stream = Stream {
        body,
        timeout: req.timeout,
        name,
    };
    Ok((response, Box::new(stream)))
}

struct Stream {
    body: Body<BufReader<Connection>>,
    timeout: Duration,
    name: String,
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let deadline = after(self.timeout);
        self.body.inner.get_mut().set_deadline(deadline);
        self.body.read(buf).map_err(at(&self.name))
    }
}

fn exchange(target: &Target, req: &Request) -> io::Result<(Response, Body<BufReader<Connection>>)> {
    let deadline = after(req.timeout);
    // First, so that a request that must not go out does not even open a connection.
    let request = request::render(target, req)?;
    let mut connection = Connection::open(target, deadline)?;
    connection.write_all(&request)?;
    connection.flush()?;
    answer::read(BufReader::new(connection), req.method)
}

/// The moment a wait that starts now is over. More than a day would only be a way to overflow it.
fn after(timeout: Duration) -> Instant {
    Instant::now() + timeout.min(Duration::from_secs(86_400))
}

/// Says in front of an error where it happened, and keeps its kind for the caller to act on.
fn at(place: impl Display) -> impl FnOnce(io::Error) -> io::Error {
    move |e| io::Error::new(e.kind(), format!("{place}: {e}"))
}

fn timed_out() -> io::Error {
    io::Error::new(ErrorKind::TimedOut, "no answer in time")
}

fn refused(why: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, why.into())
}

fn broken(why: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, why.into())
}
