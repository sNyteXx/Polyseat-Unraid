//! Connections that keep to a deadline.

use std::io::{self, ErrorKind, Read, Write};
use std::mem;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;

use crate::{Target, at, refused, timed_out, tls};

/// The most one address may take. A dead one says nothing at all, and the next may be alive.
const CONNECT: Duration = Duration::from_secs(5);

/// Room for the resolver, which keeps whole DNS packets on its stack.
const LOOKUP_STACK: usize = 256 * 1024;

pub enum Connection {
    Plain(Timed),
    Tls(Box<tls::Session>),
}

impl Connection {
    pub fn open(target: &Target, deadline: Instant) -> io::Result<Connection> {
        match target {
            Target::Unix(path) => {
                let socket = Socket::Unix(unix(path, deadline).map_err(at("cannot connect"))?);
                Ok(Connection::Plain(Timed { socket, deadline }))
            }
            Target::Tcp { host, port } => {
                let socket = Socket::Tcp(tcp(&server_name(host)?, *port, deadline)?);
                Ok(Connection::Plain(Timed { socket, deadline }))
            }
            Target::Tls { host, port, trust } => {
                let name = server_name(host)?;
                // Before the network, so that a missing list of authorities is reported as that.
                let config = tls::config(trust, Path::new(tls::AUTHORITIES))?;
                let socket = Socket::Tcp(tcp(&name, *port, deadline)?);
                let session = tls::connect(config, name, Timed { socket, deadline })
                    .map_err(at("no TLS session"))?;
                Ok(Connection::Tls(Box::new(session)))
            }
        }
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        match self {
            Connection::Plain(timed) => timed.deadline = deadline,
            Connection::Tls(session) => session.sock.deadline = deadline,
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(timed) => timed.read(buf),
            Connection::Tls(session) => session.read(buf).map_err(|e| match e.kind() {
                // The text rustls has for this is a link into its manual.
                ErrorKind::UnexpectedEof => io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "the connection broke off without the end of the TLS session",
                ),
                _ => e,
            }),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(timed) => timed.write(buf),
            Connection::Tls(session) => session.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Connection::Plain(timed) => timed.flush(),
            Connection::Tls(session) => session.flush(),
        }
    }
}

pub enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
}

/// A socket that gives up at the deadline.
///
/// What std offers is a limit for one read. A server that sends a byte every second never reaches
/// that, so each call here gets only the time that is left.
pub struct Timed {
    pub socket: Socket,
    pub deadline: Instant,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        until(self.deadline, |left| match &mut self.socket {
            Socket::Tcp(s) => s.set_read_timeout(Some(left)).and_then(|()| s.read(buf)),
            Socket::Unix(s) => s.set_read_timeout(Some(left)).and_then(|()| s.read(buf)),
        })
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        until(self.deadline, |left| match &mut self.socket {
            Socket::Tcp(s) => s.set_write_timeout(Some(left)).and_then(|()| s.write(buf)),
            Socket::Unix(s) => s.set_write_timeout(Some(left)).and_then(|()| s.write(buf)),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Makes one system call with the time that is left for it.
fn until<T>(deadline: Instant, mut call: impl FnMut(Duration) -> io::Result<T>) -> io::Result<T> {
    loop {
        match call(left(deadline)?) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            // This is how the kernel says that the limit set for the call has passed.
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Err(timed_out()),
            done => return done,
        }
    }
}

fn left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(timed_out());
    }
    Ok(left)
}

/// The one check for host names. What passes is safe in a header line too.
pub fn server_name(host: &str) -> io::Result<ServerName<'static>> {
    ServerName::try_from(host.to_owned())
        .map_err(|_| refused(format!("{host:?} is not a host name or an IP address")))
}

fn tcp(name: &ServerName, port: u16, deadline: Instant) -> io::Result<TcpStream> {
    match name {
        ServerName::DnsName(name) => {
            let name = name.as_ref().to_owned();
            let addresses = bounded(deadline, move || {
                (name.as_str(), port).to_socket_addrs().map(Vec::from_iter)
            })
            .map_err(at("cannot look up the name"))?;
            first_alive(&addresses, deadline)
        }
        ServerName::IpAddress(ip) => first_alive(&[SocketAddr::new((*ip).into(), port)], deadline),
        _ => Err(refused("neither a host name nor an IP address")),
    }
}

/// Connects to the first address that answers.
pub fn first_alive(addresses: &[SocketAddr], deadline: Instant) -> io::Result<TcpStream> {
    let mut first = None;
    for (i, address) in addresses.iter().enumerate() {
        // A fair share each, or one dead address would use up the time of all behind it.
        let candidates = (addresses.len() - i) as u32;
        let share = (left(deadline)? / candidates).clamp(Duration::from_millis(1), CONNECT);
        match TcpStream::connect_timeout(address, share) {
            Ok(stream) => {
                // The request follows right behind the TLS handshake and must not wait for an
                // acknowledgement. Without this it only takes longer.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            // The resolver puts the best address first, so its error says the most.
            Err(e) => {
                first.get_or_insert(at(format!("cannot connect to {address}"))(e));
            }
        }
    }
    Err(first.unwrap_or_else(|| io::Error::new(ErrorKind::NotFound, "the name has no address")))
}

/// Runs something that cannot be told when to stop, and stops waiting for it at the deadline. The
/// resolver gives up by itself some seconds later, and its thread ends then.
pub fn bounded<T: Send + 'static>(
    deadline: Instant,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (answer, result) = mpsc::channel();
    thread::Builder::new()
        .name("lookup".into())
        .stack_size(LOOKUP_STACK)
        .spawn(move || answer.send(work()))?;
    let left = deadline.saturating_duration_since(Instant::now());
    result.recv_timeout(left).map_err(|_| timed_out())?
}

/// Connects to a Unix socket, for which std has no limit: a server that no longer accepts lets its
/// queue fill up, and from then on a plain connect waits for as long as that server lives.
fn unix(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: an address of zeros is a valid value of this plain C struct.
    let mut address: libc::sockaddr_un = unsafe { mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // One byte stays zero, because the kernel reads the path up to there.
    if bytes.is_empty() || bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(refused("this cannot be the path of a socket"));
    }
    for (to, from) in address.sun_path.iter_mut().zip(bytes) {
        *to = *from as libc::c_char;
    }

    // SAFETY: no pointers. The descriptor is new and has no other owner than the stream below.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    until(deadline, |left| {
        // For Linux the limit for sending is the one for connecting as well.
        stream.set_write_timeout(Some(left))?;
        let size = mem::size_of_val(&address) as libc::socklen_t;
        // SAFETY: the address lives across the call and the size is its own.
        match unsafe { libc::connect(stream.as_raw_fd(), (&raw const address).cast(), size) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    })?;
    Ok(stream)
}
