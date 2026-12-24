//! The packets of the ADB protocol, and a connection that never loses count of them.

use std::array;
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::broken;

pub const CNXN: u32 = u32::from_le_bytes(*b"CNXN");
pub const AUTH: u32 = u32::from_le_bytes(*b"AUTH");
pub const STLS: u32 = u32::from_le_bytes(*b"STLS");
pub const OPEN: u32 = u32::from_le_bytes(*b"OPEN");
pub const OKAY: u32 = u32::from_le_bytes(*b"OKAY");
pub const WRTE: u32 = u32::from_le_bytes(*b"WRTE");
pub const CLSE: u32 = u32::from_le_bytes(*b"CLSE");

/// The most data one packet to us may carry. The device is told so when it is greeted.
pub const MAX_DATA: u32 = 64 * 1024;

/// Six words: the command, its two arguments, the length and the sum of the data, and the command
/// once more with every bit turned over.
const HEADER: usize = 24;

/// How long the device may take to accept bytes. What is sent here fits into the buffers of the
/// kernel, so only a device that has stopped reading ever gets there.
const ACCEPT: Duration = Duration::from_secs(10);

pub struct Packet {
    pub command: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub data: Vec<u8>,
}

pub struct Wire {
    socket: TcpStream,
    /// What has arrived of the next packet. It stays here when a wait ends in the middle of one, so
    /// that the next wait goes on from there instead of taking the rest for a new packet.
    pending: Vec<u8>,
}

impl Wire {
    pub fn new(socket: TcpStream) -> io::Result<Wire> {
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(ACCEPT))?;
        Ok(Wire {
            socket,
            pending: Vec::new(),
        })
    }

    pub fn send(&mut self, command: u32, arg0: u32, arg1: u32, data: &[u8]) -> io::Result<()> {
        let mut packet = Vec::with_capacity(HEADER + data.len());
        for word in [command, arg0, arg1, data.len() as u32, sum(data), !command] {
            packet.extend_from_slice(&word.to_le_bytes());
        }
        packet.extend_from_slice(data);
        self.socket.write_all(&packet).map_err(readable)
    }

    /// The next packet. [`ErrorKind::TimedOut`] if it is not complete by `deadline`; everything else
    /// that goes wrong here is the end of the connection.
    pub fn receive(&mut self, deadline: Instant) -> io::Result<Packet> {
        let mut chunk = [0; 4096];
        loop {
            if let Some(packet) = self.take()? {
                return Ok(packet);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(silent());
            }
            self.socket.set_read_timeout(Some(left))?;
            match self.socket.read(&mut chunk) {
                Ok(0) => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "the device closed the connection",
                    ));
                }
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                // The clock decides at the top of the loop, not the kernel's idea of the limit.
                Err(e) if is_wait(&e) || e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Takes one packet off the bytes that are here, if they hold a whole one.
    fn take(&mut self) -> io::Result<Option<Packet>> {
        let Some((header, rest)) = self.pending.split_first_chunk::<HEADER>() else {
            return Ok(None);
        };
        let [command, arg0, arg1, length, check, magic] = array::from_fn(|i| {
            let word = &header[4 * i..];
            u32::from_le_bytes([word[0], word[1], word[2], word[3]])
        });
        if magic != !command {
            return Err(broken("this is not ADB"));
        }
        if length > MAX_DATA {
            return Err(broken("a packet is longer than was agreed"));
        }
        let Some(data) = rest.get(..length as usize) else {
            return Ok(None);
        };
        // Newer devices leave the sum out towards those who can do without. We cannot, but there is
        // no reason to fall out over it.
        if check != 0 && check != sum(data) {
            return Err(broken("a packet arrived damaged"));
        }
        let data = data.to_vec();
        self.pending.drain(..HEADER + data.len());
        Ok(Some(Packet {
            command,
            arg0,
            arg1,
            data,
        }))
    }
}

/// The protocol calls it a CRC. It is the sum of the bytes.
fn sum(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |sum: u32, byte| sum.wrapping_add(u32::from(*byte)))
}

/// A socket with a limit reports the end of its patience as either of these.
fn is_wait(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn readable(e: io::Error) -> io::Error {
    if is_wait(&e) { silent() } else { e }
}

fn silent() -> io::Error {
    io::Error::new(ErrorKind::TimedOut, "the device does not answer")
}
