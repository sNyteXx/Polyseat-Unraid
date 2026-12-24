//! Real servers on real sockets wherever time matters, and bytes from memory where only they do.
#![allow(clippy::unwrap_used)]

mod answers;
mod requests;
mod sockets;
mod streams;
mod trust;

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use crate::{Request, Target};

/// A request that every test changes where it has to.
fn get() -> Request<'static> {
    Request {
        method: "GET",
        path: "/",
        headers: &[],
        body: b"",
        timeout: Duration::from_secs(10),
        max_body: 1 << 20,
    }
}

/// A server for one connection. It reads the request and leaves the rest to `answer`.
fn server(answer: impl FnOnce(&mut TcpStream) + Send + 'static) -> (Target, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = local(&listener);
    let (seen, requests) = mpsc::channel();
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        // Most tests do not look at the request.
        let _ = seen.send(read_request(&mut socket));
        answer(&mut socket);
    });
    (target, requests)
}

fn local(listener: &TcpListener) -> Target {
    Target::Tcp {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
    }
}

fn read_request(socket: &mut impl Read) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    let head = String::from_utf8(request.clone()).unwrap();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    socket.read_exact(&mut body).unwrap();
    request.extend(body);
    String::from_utf8(request).unwrap()
}
