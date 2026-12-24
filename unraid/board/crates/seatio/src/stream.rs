//! Who streams from a seat.
//!
//! Sunshine tells nobody, so this is seen from outside. Its three UDP sockets for a stream exist
//! exactly as long as there is one. Who is at the other ends: for as long as it streams, every
//! Moonlight sends a few bytes to the port of the video twice a second, and a raw socket in the
//! seat's network gets a copy of them.

use std::io::{self, Error};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::seat::Seat;

/// Video, control and audio.
const MEDIA: [u16; 3] = [47998, 47999, 48000];
/// The one that is listened to. Every movement of a mouse arrives at the one for control.
const VIDEO: u16 = 47998;
/// How often the packets are picked up. They wait in the socket until then.
const ROUND: Duration = Duration::from_millis(300);
/// Whoever streams has been heard once by then.
const FIRST: Duration = Duration::from_millis(700);
/// Whoever was silent for so long is gone, whether Sunshine has noticed or not.
const SILENT: Duration = Duration::from_millis(2500);
/// An address costs nothing, but anybody in the network can send packets.
const MOST: usize = 32;

/// Listens in the network of a seat while somebody streams from it.
#[derive(Debug, Default)]
pub(crate) struct Ear {
    /// A thread is at it.
    on: AtomicBool,
    /// Whoever was heard, and when for the last time, in the order they came.
    heard: Mutex<Vec<(IpAddr, Instant)>>,
}

impl Ear {
    fn all(&self) -> MutexGuard<'_, Vec<(IpAddr, Instant)>> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, who: IpAddr, now: Instant) {
        let mut all = self.all();
        if let Some((_, last)) = all.iter_mut().find(|(ip, _)| *ip == who) {
            *last = now;
        } else if all.len() < MOST {
            all.push((who, now));
        }
    }

    fn there(&self, now: Instant) -> Vec<IpAddr> {
        let mut all = self.all();
        all.retain(|(_, last)| now.saturating_duration_since(*last) < SILENT);
        all.iter().map(|(ip, _)| *ip).collect()
    }
}

impl Seat {
    /// None if nobody streams from this seat, else the addresses of those who do, the first one
    /// first. The list is empty if they cannot be heard.
    ///
    /// The first look at a stream takes most of a second.
    pub fn streams(&self) -> io::Result<Option<Vec<IpAddr>>> {
        if !self.media()? {
            return Ok(None);
        }
        if !self.ear.on.swap(true, Ordering::SeqCst) {
            let seat = self.clone();
            let ear = thread::Builder::new()
                .name("ear".into())
                .stack_size(128 * 1024);
            if let Err(e) = ear.spawn(move || seat.listen()) {
                self.ear.on.store(false, Ordering::SeqCst);
                return Err(e);
            }
            thread::sleep(FIRST);
        }
        Ok(Some(self.ear.there(Instant::now())))
    }

    /// Whether Sunshine has the sockets for a stream.
    fn media(&self) -> io::Result<bool> {
        let open = |table| {
            self.network(table)
                .map(|t| ports(&t).any(|p| MEDIA.contains(&p)))
        };
        // Without IPv6 the second table is not there.
        Ok(open("udp")? || open("udp6").unwrap_or(false))
    }

    /// Ends with the stream. A socket keeps the network of a seat there, and with it the address,
    /// which the next run of the seat needs.
    fn listen(&self) {
        // Whoever cannot listen does not try again and again: there is a stream all the same.
        let ears = self.ears().unwrap_or_default();
        while self.media().unwrap_or(false) {
            thread::sleep(ROUND);
            let now = Instant::now();
            for ear in &ears {
                while let Some(who) = sender(ear) {
                    self.ear.note(who, now);
                }
            }
        }
        drop(ears);
        self.ear.all().clear();
        self.ear.on.store(false, Ordering::SeqCst);
    }

    /// Sockets that get a copy of every ping. The thread that asks for them moves into the seat's
    /// network and stays there, so it must have nothing else to do.
    fn ears(&self) -> io::Result<Vec<OwnedFd>> {
        let net = self.namespace("net")?;
        // SAFETY: the descriptor is that of a namespace, and only this thread changes into it.
        if unsafe { libc::setns(net.as_raw_fd(), libc::CLONE_NEWNET) } != 0 {
            return Err(Error::last_os_error());
        }
        // The kernel hands over the head of an IPv4 packet, whose length is in its first byte, and
        // leaves out that of an IPv6 packet. The port it goes to is the second number of the rest.
        let v4 = [
            step(libc::BPF_LDX | libc::BPF_B | libc::BPF_MSH, 0, 0),
            step(libc::BPF_LD | libc::BPF_H | libc::BPF_IND, 0, 2),
        ];
        let v6 = [step(libc::BPF_LD | libc::BPF_H | libc::BPF_ABS, 0, 2)];
        // There may be a seat without IPv6.
        let sockets = [ear(libc::AF_INET, &v4), ear(libc::AF_INET6, &v6)];
        Ok(sockets.into_iter().flatten().collect())
    }
}

/// The local ports in one of the tables in /proc/PID/net. Lines that make no sense are left out.
fn ports(table: &[u8]) -> impl Iterator<Item = u16> {
    table.split(|b| *b == b'\n').skip(1).filter_map(|line| {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty());
        let (_, port) = std::str::from_utf8(words.nth(1)?).ok()?.split_once(':')?;
        u16::from_str_radix(port, 16).ok()
    })
}

/// One instruction for the kernel's filter, which does not know more than 16 bits of `code`.
fn step(code: u32, no: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code: code as u16,
        jt: 0,
        jf: no,
        k,
    }
}

/// A raw socket that gets the pings and nothing else. `port` loads the port a packet goes to.
fn ear(family: libc::c_int, port: &[libc::sock_filter]) -> io::Result<OwnedFd> {
    let mut filter = port.to_vec();
    filter.extend([
        step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, 1, VIDEO.into()),
        // Enough of it for the socket to be told.
        step(libc::BPF_RET | libc::BPF_K, 0, 64),
        step(libc::BPF_RET | libc::BPF_K, 0, 0),
    ]);
    let program = libc::sock_fprog {
        len: filter.len() as libc::c_ushort,
        filter: filter.as_mut_ptr(),
    };
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: the descriptor is new and ours. The program is as long as said, and the kernel makes
    // a copy of it.
    let socket = unsafe {
        let socket = match libc::socket(family, kind, libc::IPPROTO_UDP) {
            -1 => return Err(Error::last_os_error()),
            fd => OwnedFd::from_raw_fd(fd),
        };
        let done = libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ATTACH_FILTER,
            (&raw const program).cast(),
            size_of_val(&program) as libc::socklen_t,
        );
        if done != 0 {
            return Err(Error::last_os_error());
        }
        socket
    };
    // What came in before the filter was there may be anything.
    while sender(&socket).is_some() {}
    Ok(socket)
}

/// Who has sent the next packet that lies there.
fn sender(ear: &OwnedFd) -> Option<IpAddr> {
    // SAFETY: zeroes are a valid address, the kernel is told how large the room for one is, and
    // what it wrote is read as what its family says it is.
    unsafe {
        let mut from: libc::sockaddr_storage = std::mem::zeroed();
        let mut size = size_of_val(&from) as libc::socklen_t;
        let mut byte = 0u8;
        let got = libc::recvfrom(
            ear.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            0,
            (&raw mut from).cast(),
            &raw mut size,
        );
        if got < 0 {
            return None;
        }
        match i32::from(from.ss_family) {
            libc::AF_INET => {
                let v4 = (&raw const from).cast::<libc::sockaddr_in>().read();
                Some(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes()).into())
            }
            libc::AF_INET6 => {
                let v6 = (&raw const from).cast::<libc::sockaddr_in6>().read();
                Some(Ipv6Addr::from(v6.sin6_addr.s6_addr).to_canonical())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    #[test]
    fn local_ports() {
        let line = |address: &str| {
            format!(
                "   0: {address} 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 4711 1\n"
            )
        };
        let v6 = "00000000000000000000000000000000:BB7F";
        let table = [HEAD, &line("00000000:BB7E"), &line(v6)].concat();
        let all: Vec<_> = ports(table.as_bytes()).collect();
        assert_eq!(all, [47998, 47999]);
        assert!(all.iter().all(|p| MEDIA.contains(p)));
        for bad in [
            "",
            HEAD,
            "\n\n 0:\n",
            "\n 0: x\n 1: 0:\n 2: 0:10000\n 3: :g\n",
        ] {
            assert_eq!(ports(bad.as_bytes()).count(), 0, "{bad:?}");
        }
        assert_eq!(ports(b"\n\xff\xfe \xff:1\n 0: 0:16").count(), 1);
    }

    #[test]
    fn whoever_is_silent_is_gone() {
        let ear = Ear::default();
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(ear.there(at(0)).is_empty());
        ear.note(ip(2), at(0));
        ear.note(ip(1), at(300));
        assert_eq!(ear.there(at(600)), [ip(2), ip(1)], "in the order they came");
        // Not at the end of the first pause, wireless as they are.
        ear.note(ip(1), at(2100));
        assert_eq!(ear.there(at(2400)), [ip(2), ip(1)]);
        assert_eq!(ear.there(at(2600)), [ip(1)]);
        ear.note(ip(2), at(2700));
        assert_eq!(ear.there(at(2800)), [ip(1), ip(2)], "it came back");
        for n in 0..100 {
            ear.note(ip(n), at(2800));
        }
        assert_eq!(ear.there(at(2800)).len(), MOST);
    }
}
