//! A connection to one device: getting in, and running commands there.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::wire::{self, AUTH, CLSE, CNXN, OKAY, OPEN, STLS, WRTE, Wire};
use crate::{Error, Key, broken};

/// Where "network debugging" listens.
const PORT: u16 = 5555;

/// The version of the protocol. Everything since 5.0 also speaks this one, with sums in the packets.
const VERSION: u32 = 0x0100_0000;

/// The kinds of AUTH.
const TOKEN: u32 = 1;
const SIGNATURE: u32 = 2;
const PUBLIC_KEY: u32 = 3;

const TOKEN_LEN: usize = 20;

/// For the TCP connection, for each address the name has.
const CONNECT: Duration = Duration::from_secs(5);

/// For the greeting, as long as no human is involved.
const GREETING: Duration = Duration::from_secs(10);

/// The least a device of any age accepts in one packet.
const LEAST_DATA: usize = 4096;

/// More than a command here ever has to say. It guards the memory against one that never stops.
const OUTPUT: usize = 256 * 1024;

pub struct Adb {
    wire: Wire,
    /// The most data the device accepts in one packet.
    max: usize,
    /// The number of the last command. Every command gets its own, so that what is still on its way
    /// from one that was given up is not taken for an answer to the next.
    last: u32,
}

/// How far the key has got with this device.
enum Shown {
    Nothing,
    Signature,
    PublicKey,
}

impl Adb {
    /// Connects to `addr`, which is a name or an address, with a port if it is not 5555.
    ///
    /// A device that does not know the key asks its user, and this waits for the answer up to
    /// `wait_for_user`. Without any patience (zero) the device is not even asked, so that a look at
    /// it cannot put a question on somebody's screen. The answer of the user counts for good only if
    /// they tick "always allow".
    pub fn connect(addr: &str, key: &Key, wait_for_user: Duration) -> Result<Adb, Error> {
        let unreachable =
            |why: &dyn std::fmt::Display| Error::Unreachable(format!("{addr}: {why}"));

        let socket = dial(addr).map_err(|e| unreachable(&e))?;
        let mut wire = Wire::new(socket)?;
        let hello = wire.send(CNXN, VERSION, wire::MAX_DATA, b"host::\0");
        hello.map_err(|e| unreachable(&e))?;

        let mut deadline = after(GREETING);
        let mut shown = Shown::Nothing;
        loop {
            let packet = match wire.receive(deadline) {
                Ok(packet) => packet,
                Err(e) if e.kind() == ErrorKind::TimedOut && matches!(shown, Shown::PublicKey) => {
                    return Err(Error::Unconfirmed);
                }
                Err(e) => return Err(unreachable(&e)),
            };
            match (packet.command, &shown) {
                (CNXN, _) => {
                    return Ok(Adb {
                        wire,
                        max: (packet.arg1 as usize).max(LEAST_DATA),
                        last: 0,
                    });
                }
                (STLS, _) => {
                    return Err(Error::Refused(format!(
                        "{addr}: this is the port of wireless debugging, which wants to be paired \
                         with a code. Switch on network debugging (port {PORT}) and use that"
                    )));
                }
                (AUTH, Shown::Nothing) if packet.arg0 == TOKEN => {
                    // Anything else would have to be signed blindly, for whoever sent it.
                    if packet.data.len() != TOKEN_LEN {
                        return Err(unreachable(&broken("this is not ADB")));
                    }
                    let signature = key.sign(&packet.data)?;
                    let proof = wire.send(AUTH, SIGNATURE, 0, &signature);
                    proof.map_err(|e| unreachable(&e))?;
                    shown = Shown::Signature;
                }
                // A second token is the answer to a signature by a key the device does not know.
                (AUTH, Shown::Signature) if packet.arg0 == TOKEN => {
                    if wait_for_user.is_zero() {
                        return Err(Error::Unconfirmed);
                    }
                    let public = format!("{}\0", key.public());
                    let request = wire.send(AUTH, PUBLIC_KEY, 0, public.as_bytes());
                    request.map_err(|e| unreachable(&e))?;
                    shown = Shown::PublicKey;
                    // If the user says no, the device keeps that to itself.
                    deadline = after(wait_for_user);
                }
                _ => {}
            }
        }
    }

    /// Runs `command` in the shell of the device and returns what it prints, its errors included.
    /// Whether it succeeded is something this protocol does not tell.
    ///
    /// After [`ErrorKind::TimedOut`] and after too much output the command is given up, and the
    /// connection is good for the next one.
    pub fn shell(&mut self, command: &str, timeout: Duration) -> Result<String, Error> {
        let service = format!("shell:{command}\0");
        if command.contains('\0') || service.len() > self.max {
            let why = "a command for the device is too long or contains a zero byte";
            return Err(io::Error::new(ErrorKind::InvalidInput, why).into());
        }
        // Zero means "no stream" to the device.
        self.last = self.last.checked_add(1).unwrap_or(1);
        let ours = self.last;
        // The number the device gives the stream. Zero until it has accepted.
        let mut theirs = 0;
        let mut output = Vec::new();
        let deadline = after(timeout);

        self.wire.send(OPEN, ours, 0, service.as_bytes())?;
        loop {
            let packet = match self.wire.receive(deadline) {
                Ok(packet) => packet,
                Err(e) if e.kind() == ErrorKind::TimedOut => {
                    self.give_up(ours, theirs)?;
                    let why = format!("no answer within {} s to: {command}", timeout.as_secs());
                    return Err(io::Error::new(e.kind(), why).into());
                }
                Err(e) => return Err(e.into()),
            };
            match packet.command {
                OKAY if packet.arg1 == ours => theirs = packet.arg0,
                WRTE if packet.arg1 == ours => {
                    output.extend_from_slice(&packet.data);
                    if output.len() > OUTPUT {
                        self.give_up(ours, packet.arg0)?;
                        return Err(broken(format!("too much output from: {command}")).into());
                    }
                    self.wire.send(OKAY, ours, packet.arg0, b"")?;
                }
                CLSE if packet.arg1 == ours && theirs == 0 => {
                    return Err(Error::Refused("the device does not run commands".into()));
                }
                // The protocol forbids an answer to this.
                CLSE if packet.arg1 == ours => {
                    return Ok(String::from_utf8_lossy(&output).into_owned());
                }
                // From a command that was given up before the device had accepted it. Only now is it
                // known what to close.
                OKAY | WRTE => self.give_up(packet.arg1, packet.arg0)?,
                _ => {}
            }
        }
    }

    fn give_up(&mut self, ours: u32, theirs: u32) -> io::Result<()> {
        if theirs == 0 {
            return Ok(());
        }
        self.wire.send(CLSE, ours, theirs, b"")
    }
}

/// The moment a wait that starts now is over. More than a day would only be a way to overflow it.
fn after(timeout: Duration) -> Instant {
    Instant::now() + timeout.min(Duration::from_secs(86_400))
}

fn dial(addr: &str) -> io::Result<TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, "this name has no address");
    for candidate in addresses(addr)? {
        match TcpStream::connect_timeout(&candidate, CONNECT) {
            Ok(socket) => return Ok(socket),
            Err(e) => last = e,
        }
    }
    let hint = match last.kind() {
        ErrorKind::ConnectionRefused => "it is there, but its network debugging is off",
        ErrorKind::TimedOut | ErrorKind::HostUnreachable => {
            "it does not answer, so it is off or asleep"
        }
        _ => return Err(last),
    };
    Err(io::Error::new(last.kind(), hint))
}

/// `shield`, `shield:5555`, `192.0.2.7`, `fd00::7` and `[fd00::7]:5555` all say where to go.
fn addresses(addr: &str) -> io::Result<Vec<SocketAddr>> {
    let bare = addr.strip_prefix('[').and_then(|a| a.strip_suffix(']'));
    if let Ok(ip) = bare.unwrap_or(addr).parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, PORT)]);
    }
    let found = if addr.contains(':') {
        addr.to_socket_addrs()?
    } else {
        (addr, PORT).to_socket_addrs()?
    };
    Ok(found.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_may_leave_out_the_port() {
        let read = |addr: &str| addresses(addr).map(|all| all.first().map(ToString::to_string));
        for (addr, meant) in [
            ("192.0.2.7", "192.0.2.7:5555"),
            ("192.0.2.7:40123", "192.0.2.7:40123"),
            ("fd00::7", "[fd00::7]:5555"),
            ("[fd00::7]", "[fd00::7]:5555"),
            ("[fd00::7]:40123", "[fd00::7]:40123"),
        ] {
            let found = read(addr).expect("an address");
            assert_eq!(found.as_deref(), Some(meant), "{addr}");
        }
        for nonsense in ["192.0.2.7:", "192.0.2.7:adb", "192.0.2.7:70000", "[fd00::7"] {
            assert!(read(nonsense).is_err(), "{nonsense}");
        }
    }
}
