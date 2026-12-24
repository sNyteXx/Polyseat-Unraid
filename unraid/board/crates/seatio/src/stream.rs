//! Who streams from a seat, and how one of the streams ends.
//!
//! Sunshine tells nobody, so this is seen from outside. Its three UDP sockets for a stream exist
//! exactly as long as there is one. Who is at the other ends: for as long as it streams, every
//! Moonlight sends a few bytes to the port of the video twice a second, and a raw socket in the
//! seat's network gets a copy of them.
//!
//! Nor can it be asked to end one stream without ending the game with the last of them. But it lets
//! go of a device that has not answered for five seconds, and lets the game go on as it does for
//! everybody who leaves. So for these seconds nothing it sends gets there: a route in the seat's
//! network leads it back into the seat, where nobody wants it.
//!
//! The Moonlight at the other end notices some seconds later. What it sends until then would end the
//! stream of whoever comes next, because Sunshine takes it for theirs and cannot make sense of it. So
//! for these seconds the seat takes nothing from there.

use std::fs;
use std::io::{self, Error, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Command, Stdio};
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
/// A Moonlight that gets nothing any more goes on calling for ten seconds. Its stream was cut off, so
/// that does not count, however long it takes.
const DEAF: Duration = Duration::from_secs(60);
/// One of them costs nothing, but anybody in the network can send packets.
const MOST: usize = 32;

/// Sunshine sends sound two hundred times a second to everybody who streams. If there was nothing at
/// all for so long, it has let go.
const QUIET: Duration = Duration::from_millis(1500);
/// It never lets go before that.
const LEAST: Duration = Duration::from_secs(5);
/// But it grants a bad connection up to thirty seconds.
const LONGEST: Duration = Duration::from_secs(40);
/// Marks the routes made here, for [`Seat::pardon`]. No number that anything else uses.
const MARK: &str = "213";
/// How the network a thread is in treats what comes in.
const CONF: &str = "/proc/sys/net/ipv4/conf";

/// One stream, as far as it can be heard.
#[derive(Debug)]
struct Voice {
    who: IpAddr,
    /// Another one for every stream, also for the next one of the same device.
    port: u16,
    last: Instant,
    /// Sunshine does not send it anything any more, or soon will not.
    cut: bool,
}

/// Listens in the network of a seat while somebody streams from it.
#[derive(Debug, Default)]
pub(crate) struct Ear {
    /// A thread is at it.
    on: AtomicBool,
    /// Whoever was heard, in the order they came.
    heard: Mutex<Vec<Voice>>,
}

impl Ear {
    fn all(&self) -> MutexGuard<'_, Vec<Voice>> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, who: IpAddr, port: u16, now: Instant) {
        let mut all = self.all();
        if let Some(v) = all.iter_mut().find(|v| (v.who, v.port) == (who, port)) {
            v.last = now;
        } else if all.len() < MOST {
            all.push(Voice {
                who,
                port,
                last: now,
                cut: false,
            });
        }
    }

    fn there(&self, now: Instant) -> Vec<IpAddr> {
        let mut all = self.all();
        all.retain(|v| now.saturating_duration_since(v.last) < if v.cut { DEAF } else { SILENT });
        let mut there = Vec::new();
        for v in all.iter().filter(|v| !v.cut) {
            if !there.contains(&v.who) {
                there.push(v.who);
            }
        }
        there
    }

    /// The streams these have now do not count any more, or do so again.
    fn cut(&self, who: &[IpAddr], cut: bool) {
        for v in self.all().iter_mut().filter(|v| who.contains(&v.who)) {
            v.cut = cut;
        }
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
                while let Some((who, port)) = sender(ear) {
                    self.ear.note(who, port, now);
                }
            }
        }
        drop(ears);
        self.ear.all().retain(|v| v.cut);
        self.ear.on.store(false, Ordering::SeqCst);
    }

    /// Moves this thread into the seat's network. It stays there, so it must have nothing else to do.
    fn enter(&self) -> io::Result<()> {
        let net = self.namespace("net")?;
        // SAFETY: the descriptor is that of a namespace, and only this thread changes into it.
        match unsafe { libc::setns(net.as_raw_fd(), libc::CLONE_NEWNET) } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }

    /// Does something in the seat's network, in a thread of its own.
    fn within<T: Send>(
        &self,
        name: &str,
        f: impl FnOnce() -> io::Result<T> + Send,
    ) -> io::Result<T> {
        thread::scope(|scope| {
            thread::Builder::new()
                .name(name.into())
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    self.enter()?;
                    f()
                })?
                .join()
                .unwrap_or_else(|_| Err(Error::other("a thread has ended too early")))
        })
    }

    /// Ends the streams to these addresses, and returns once Sunshine has let go of them. The game
    /// goes on, whether anybody is left to see it or not, and others may come at once.
    ///
    /// Takes about six seconds. [`Seat::streams`] leaves them out from the beginning, but for as long
    /// as there is nobody else it still says that somebody is there. The Moonlight at the other end
    /// notices after ten seconds, and says that the connection is gone. From this device the seat can
    /// be reached again some seconds after that, or after its Moonlight was closed.
    ///
    /// Where the seat cannot help hearing them, this returns only when they have fallen silent. That
    /// is so with IPv6, and in a seat that takes packets from anywhere.
    pub fn cut(&self, who: &[IpAddr]) -> io::Result<()> {
        // What goes to an address of this kind asks for the interface and not for a route.
        if let Some(ip) = who
            .iter()
            .find(|ip| matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local()))
        {
            let text = format!("a stream to {ip} cannot be cut off");
            return Err(Error::new(ErrorKind::Unsupported, text));
        }
        let done = self.within("cut", || self.starve(who));
        if done.is_err() {
            self.ear.cut(who, false);
        }
        done
    }

    fn starve(&self, who: &[IpAddr]) -> io::Result<()> {
        let start = Instant::now();
        self.ear.cut(who, true);
        // Their routes are gone again before this thread is, whatever happens in between.
        let mut all: Vec<_> = who.iter().map(Outcast::new).collect::<io::Result<_>>()?;
        loop {
            thread::sleep(ROUND);
            if !self.media()? {
                break;
            }
            // Whoever is heard at last cannot have come after the route.
            self.ear.cut(who, true);
            all.iter_mut().for_each(Outcast::look);
            if all.iter().all(Outcast::is_let_go) {
                if all.iter().any(Outcast::is_missed) {
                    let text = "what the seat sends there takes another way";
                    return Err(Error::new(ErrorKind::Unsupported, text));
                }
                break;
            }
            if start.elapsed() > LONGEST {
                let text = "Sunshine does not let go of the stream";
                return Err(Error::new(ErrorKind::TimedOut, text));
            }
        }
        let deaf = is_strict();
        let (shut, open) = all.into_iter().partition(|o| deaf && o.shut().is_ok());
        let seat = self.clone();
        // It stays in the seat's network, like the thread that starts it.
        thread::Builder::new()
            .name("hush".into())
            .stack_size(128 * 1024)
            .spawn(move || seat.hush(shut, start))?;
        self.hush(open, start);
        Ok(())
    }

    /// Keeps the routes until these have fallen silent, or the seat is gone: it needs its network
    /// for the next run.
    fn hush(&self, mut all: Vec<Outcast>, start: Instant) {
        while !all.is_empty() && self.alive() && start.elapsed() < LONGEST {
            thread::sleep(ROUND);
            all.iter_mut().for_each(Outcast::look);
            all.retain(|o| o.called.elapsed() < SILENT);
        }
    }

    /// Takes back what an earlier run of this service may have left behind when it ended in the
    /// middle of [`Seat::cut`]: the device would never see a picture of this seat again. For a seat
    /// that was just found.
    pub fn pardon(&self) -> io::Result<()> {
        self.within("pardon", || {
            // There may be a seat without IPv6.
            let _ = ip(&["-6", "route", "flush", "proto", MARK]);
            ip(&["route", "flush", "proto", MARK])
        })
    }

    /// Sockets that get a copy of every ping. The thread that asks for them moves into the seat's
    /// network.
    fn ears(&self) -> io::Result<Vec<OwnedFd>> {
        self.enter()?;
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

/// A device that is being cut off, seen from the network this thread is in.
struct Outcast {
    way: Detour,
    /// Gets a copy of what the seat sends there. With IPv6 a detour is a dead end, and nobody sees
    /// what does not get there.
    astray: Option<OwnedFd>,
    /// Gets a copy of the calls of its Moonlight, also of those the seat does not take.
    calls: OwnedFd,
    /// When there was something in each of them, at first the beginning.
    sent: Instant,
    called: Instant,
    start: Instant,
}

impl Outcast {
    fn new(who: &IpAddr) -> io::Result<Outcast> {
        let (astray, calls) = match who {
            IpAddr::V4(v4) => (Some(astray(v4)?), calls_of_v4(v4)?),
            IpAddr::V6(v6) => (None, calls_of_v6(v6)?),
        };
        let start = Instant::now();
        Ok(Outcast {
            way: Detour::new(who)?,
            astray,
            calls,
            sent: start,
            called: start,
            start,
        })
    }

    /// Picks up what has come in.
    fn look(&mut self) {
        let now = Instant::now();
        while self.astray.as_ref().and_then(take).is_some() {
            self.sent = now;
        }
        while take(&self.calls).is_some() {
            self.called = now;
        }
    }

    /// Whether Sunshine sends it nothing any more. Where that cannot be seen, its Moonlight has to
    /// give up, which it does some time after Sunshine.
    fn is_let_go(&self) -> bool {
        match self.astray {
            Some(_) => self.sent.elapsed() >= QUIET,
            None => self.start.elapsed() >= LEAST && self.called.elapsed() >= SILENT,
        }
    }

    /// Whether nothing came back although somebody is there.
    fn is_missed(&self) -> bool {
        let calls = self.called > self.start && self.called.elapsed() < 3 * ROUND;
        self.astray.is_some() && self.sent == self.start && calls
    }

    /// From now on there is no way to this address, so that a strict seat takes nothing from there.
    /// The kernel is never strict about IPv6.
    fn shut(&self) -> io::Result<()> {
        match self.astray {
            Some(_) => self.way.shut(),
            None => Err(ErrorKind::Unsupported.into()),
        }
    }
}

/// Whether the seat takes nothing from an address that it knows no way to. Systemd sets that.
fn is_strict() -> bool {
    let is = |name: &str| {
        fs::read(Path::new(CONF).join(name).join("rp_filter")).is_ok_and(|v| v.trim_ascii() != b"0")
    };
    let Ok(all) = fs::read_dir(CONF) else {
        return false;
    };
    let mut names = all.flatten().map(|e| e.file_name());
    is("all")
        || names.all(|name| {
            let name = name.to_string_lossy();
            matches!(&*name, "all" | "default" | "lo") || is(&name)
        })
}

/// A route of the network this thread is in that leads everything for an address back into the seat,
/// or nowhere if it is one of IPv6.
struct Detour(String);

impl Detour {
    fn new(who: &IpAddr) -> io::Result<Detour> {
        let (family, whole) = match who {
            IpAddr::V4(_) => ("-4", 32),
            IpAddr::V6(_) => ("-6", 128),
        };
        let to = format!("{who}/{whole}");
        ip(&[family, "route", "replace", &to, "dev", "lo", "proto", MARK])?;
        Ok(Detour(to))
    }

    /// Makes it a dead end. For IPv4.
    fn shut(&self) -> io::Result<()> {
        let to = &self.0;
        ip(&["route", "replace", "blackhole", to, "proto", MARK])
    }
}

impl Drop for Detour {
    fn drop(&mut self) {
        // If the network is gone, so is the route. Else the next look at it is that of pardon.
        let _ = ip(&["route", "del", &self.0, "proto", MARK]);
    }
}

/// Runs the host's `ip`, in the network this thread is in.
fn ip(words: &[&str]) -> io::Result<()> {
    let done = Command::new("/sbin/ip")
        .args(words)
        .stdin(Stdio::null())
        .output()?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(Error::other(format!(
        "ip {}: {}",
        words.join(" "),
        said.trim()
    )))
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
    filter.push(step(
        libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
        1,
        VIDEO.into(),
    ));
    listen(family, libc::SOCK_RAW, libc::IPPROTO_UDP, filter)
}

/// A socket that gets a copy of what the seat sends to an address of IPv4, once a [`Detour`] brings
/// it back.
fn astray(who: &Ipv4Addr) -> io::Result<OwnedFd> {
    let filter = vec![
        // Where in the head of a packet the address stands that it goes to.
        step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 16),
        step(
            libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
            1,
            who.to_bits(),
        ),
    ];
    wire(libc::ETH_P_IP, filter)
}

/// A socket that gets a copy of the pings of an address, whether the seat takes them or not.
fn calls_of_v4(who: &Ipv4Addr) -> io::Result<OwnedFd> {
    let is = |no, k| step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, no, k);
    let filter = vec![
        step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 12),
        is(6, who.to_bits()),
        step(libc::BPF_LD | libc::BPF_B | libc::BPF_ABS, 0, 9),
        is(4, libc::IPPROTO_UDP as u32),
        // The length of the head is in its first byte.
        step(libc::BPF_LDX | libc::BPF_B | libc::BPF_MSH, 0, 0),
        step(libc::BPF_LD | libc::BPF_H | libc::BPF_IND, 0, 2),
        is(1, VIDEO.into()),
    ];
    wire(libc::ETH_P_IP, filter)
}

fn calls_of_v6(who: &Ipv6Addr) -> io::Result<OwnedFd> {
    let is = |no, k| step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, no, k);
    let mut filter = vec![
        step(libc::BPF_LD | libc::BPF_B | libc::BPF_ABS, 0, 6),
        is(11, libc::IPPROTO_UDP as u32),
    ];
    for (n, part) in (0..4).zip(who.octets().chunks(4)) {
        let part = part.iter().fold(0, |k, b| k << 8 | u32::from(*b));
        filter.push(step(
            libc::BPF_LD | libc::BPF_W | libc::BPF_ABS,
            0,
            8 + 4 * n,
        ));
        filter.push(is(9 - 2 * n as u8, part));
    }
    filter.push(step(libc::BPF_LD | libc::BPF_H | libc::BPF_ABS, 0, 42));
    filter.push(is(1, VIDEO.into()));
    wire(libc::ETH_P_IPV6, filter)
}

/// A socket that sees the packets on their way in, before anything decides about them.
fn wire(kind: libc::c_int, filter: Vec<libc::sock_filter>) -> io::Result<OwnedFd> {
    // The kernel wants this number the way it stands in a packet.
    let protocol = (kind as u16).to_be();
    listen(libc::AF_PACKET, libc::SOCK_DGRAM, protocol.into(), filter)
}

/// A socket that gets the packets that come to the end of the filter.
fn listen(
    family: libc::c_int,
    kind: libc::c_int,
    protocol: libc::c_int,
    mut filter: Vec<libc::sock_filter>,
) -> io::Result<OwnedFd> {
    filter.extend([
        step(libc::BPF_RET | libc::BPF_K, 0, HEAD as u32),
        step(libc::BPF_RET | libc::BPF_K, 0, 0),
    ]);
    let program = libc::sock_fprog {
        len: filter.len() as libc::c_ushort,
        filter: filter.as_mut_ptr(),
    };
    let kind = kind | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: the descriptor is new and ours. The program is as long as said, and the kernel makes
    // a copy of it.
    let socket = unsafe {
        let socket = match libc::socket(family, kind, protocol) {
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
    while take(&socket).is_some() {}
    Ok(socket)
}

/// So much of a packet is kept: the longest head of IPv4, and the ports after it.
const HEAD: usize = 64;

/// The next packet that lies there, with the address the kernel has for it.
fn take(socket: &OwnedFd) -> Option<([u8; HEAD], libc::sockaddr_storage)> {
    let mut packet = [0; HEAD];
    // SAFETY: zeroes are a valid address, and the kernel is told how large the rooms are.
    unsafe {
        let mut from: libc::sockaddr_storage = std::mem::zeroed();
        let mut size = size_of_val(&from) as libc::socklen_t;
        let got = libc::recvfrom(
            socket.as_raw_fd(),
            packet.as_mut_ptr().cast(),
            packet.len(),
            0,
            (&raw mut from).cast(),
            &raw mut size,
        );
        (got >= 0).then_some((packet, from))
    }
}

/// Who has sent the next packet that lies there, and from which port.
fn sender(ear: &OwnedFd) -> Option<(IpAddr, u16)> {
    loop {
        let (packet, from) = take(ear)?;
        // SAFETY: the kernel wrote what the family says it is, and there is room for more.
        let (who, udp) = unsafe {
            match i32::from(from.ss_family) {
                libc::AF_INET => {
                    let v4 = (&raw const from).cast::<libc::sockaddr_in>().read();
                    let who = Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes());
                    (who.into(), 4 * usize::from(packet[0] & 15))
                }
                libc::AF_INET6 => {
                    let v6 = (&raw const from).cast::<libc::sockaddr_in6>().read();
                    (Ipv6Addr::from(v6.sin6_addr.s6_addr).to_canonical(), 0)
                }
                _ => continue,
            }
        };
        return Some((who, u16::from_be_bytes([packet[udp], packet[udp + 1]])));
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
        ear.note(ip(2), 1, at(0));
        ear.note(ip(1), 1, at(300));
        assert_eq!(ear.there(at(600)), [ip(2), ip(1)], "in the order they came");
        // Not at the end of the first pause, wireless as they are.
        ear.note(ip(1), 1, at(2100));
        assert_eq!(ear.there(at(2400)), [ip(2), ip(1)]);
        assert_eq!(ear.there(at(2600)), [ip(1)]);
        ear.note(ip(2), 1, at(2700));
        assert_eq!(ear.there(at(2800)), [ip(1), ip(2)], "it came back");
        for n in 0..100 {
            ear.note(ip(n), 1, at(2800));
        }
        assert_eq!(ear.there(at(2800)).len(), MOST);
    }

    #[test]
    fn whoever_was_cut_off_may_call_but_does_not_count() {
        let ear = Ear::default();
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for n in [1, 2] {
            ear.note(ip(n), 7, at(0));
        }
        ear.cut(&[ip(1)], true);
        assert_eq!(ear.there(at(100)), [ip(2)]);
        // It has not noticed yet, or its packets do not get through for a while.
        ear.note(ip(1), 7, at(9000));
        ear.note(ip(2), 7, at(9000));
        assert_eq!(ear.there(at(9100)), [ip(2)]);
        // A new stream comes from another port, and counts at once.
        ear.note(ip(1), 8, at(9200));
        ear.note(ip(1), 7, at(9200));
        assert_eq!(ear.there(at(9300)), [ip(2), ip(1)]);
        // It has not worked: there it is again.
        ear.cut(&[ip(2)], true);
        assert_eq!(ear.there(at(9400)), [ip(1)]);
        ear.cut(&[ip(2)], false);
        assert_eq!(ear.there(at(9400)), [ip(2), ip(1)]);
        ear.cut(&[ip(1), ip(2)], true);
        assert!(ear.there(at(9500)).is_empty());
        assert!(!ear.all().is_empty(), "they are still known");
        assert!(ear.there(at(70_000)).is_empty());
        assert!(ear.all().is_empty(), "but not for ever");
    }
}
