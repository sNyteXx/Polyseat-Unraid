//! One connection to the board: with TLS from the home network, or from root on this server through the Unix socket.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use httpc::{Socket, Timed};
use rustls::{ServerConnection, StreamOwned};

/// How long one piece of an answer may take. A phone that is gone must not keep a thread.
const SAY: Duration = Duration::from_secs(20);
const LINGER: Duration = Duration::from_secs(1);

pub enum Conn {
    Local(Timed),
    Net(Box<StreamOwned<ServerConnection, Timed>>),
}

impl Conn {
    pub fn local(s: UnixStream) -> Conn {
        Conn::Local(Timed {
            socket: Socket::Unix(s),
            deadline: Instant::now(),
        })
    }

    fn line(&mut self) -> &mut Timed {
        match self {
            Conn::Local(t) => t,
            Conn::Net(t) => &mut t.sock,
        }
    }

    /// Where it comes from.
    pub fn from(&self) -> Option<IpAddr> {
        match self {
            Conn::Net(t) => match &t.sock.socket {
                Socket::Tcp(s) => Some(s.peer_addr().ok()?.ip().to_canonical()),
                Socket::Unix(_) => None,
            },
            Conn::Local(_) => None,
        }
    }

    /// What is read from now on has to come within this time, all of it.
    pub fn limit(&mut self, time: Duration) {
        self.line().deadline = Instant::now() + time;
    }

    /// Whether nobody waits for the answer any more. A client that has asked says nothing more until it has it, so
    /// whatever comes is its farewell.
    pub fn gone(&self) -> bool {
        let Conn::Net(t) = self else { return false };
        let Socket::Tcp(s) = &t.sock.socket else {
            return false;
        };
        let mut b = [0u8];
        // SAFETY: an open socket and one byte that lives across the call.
        let n = unsafe {
            let flags = libc::MSG_PEEK | libc::MSG_DONTWAIT;
            libc::recv(s.as_raw_fd(), b.as_mut_ptr().cast(), 1, flags)
        };
        n >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::WouldBlock
    }

    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Local(t) => t.read(buf),
            Conn::Net(t) => t.read(buf),
        }
    }

    pub fn say(&mut self, data: &[u8]) -> io::Result<()> {
        self.limit(SAY);
        match self {
            Conn::Local(t) => t.write_all(data),
            // Without the flush an error would only show at the next write.
            Conn::Net(t) => t.write_all(data).and_then(|()| t.flush()),
        }
    }

    /// Nothing follows. Closing while the other side still writes would take the answer away from it, so it gets a
    /// moment to finish.
    pub fn end(&mut self) {
        if let Conn::Net(t) = self {
            t.conn.send_close_notify();
            let _ = t.flush();
        }
        let _ = match &self.line().socket {
            Socket::Tcp(s) => s.shutdown(Shutdown::Write),
            Socket::Unix(s) => s.shutdown(Shutdown::Write),
        };
        self.limit(LINGER);
        let mut b = [0u8; 4096];
        while matches!(self.read(&mut b), Ok(1..)) {}
    }
}
