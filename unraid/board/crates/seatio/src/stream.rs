//! Whether somebody plays on a seat from somewhere else, and from where.
//!
//! Sunshine answers that nowhere, so its sockets do: the same ones as in streamCheck of
//! internal/seat/manager.go. The three for UDP exist exactly as long as a stream does. A connection
//! to one of the two for TCP is the other half, and the one that knows the address.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::seat::Seat;

/// Video, control and audio.
const MEDIA: [u16; 3] = [47998, 47999, 48000];
/// Moonlight's questions and commands, and the start of a stream.
const TALK: [u16; 2] = [47989, 48010];
const ESTABLISHED: u8 = 1;

impl Seat {
    /// None if nobody streams from this seat, else the address of who does, if it is known.
    ///
    /// What they play is in a file: `/home/player/.local/share/polyseat/session.json`.
    pub fn stream(&self) -> io::Result<Option<Option<IpAddr>>> {
        let sockets = |table| self.network(table).map(|text| parse(&text));
        let (mut udp, mut tcp) = (sockets("udp")?, sockets("tcp")?);
        // Empty on a host without IPv6.
        udp.extend(sockets("udp6").unwrap_or_default());
        tcp.extend(sockets("tcp6").unwrap_or_default());
        let here = own_addresses();
        Ok(stream(&udp, &tcp, &here))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Socket {
    port: u16,
    peer: IpAddr,
    state: u8,
}

fn stream(udp: &[Socket], tcp: &[Socket], here: &[IpAddr]) -> Option<Option<IpAddr>> {
    let media = udp.iter().any(|s| MEDIA.contains(&s.port));
    let mut talk = tcp.iter().filter(|s| {
        // polyseatd asks Sunshine things too, from this host. That is no stream.
        s.state == ESTABLISHED
            && TALK.contains(&s.port)
            && !s.peer.is_loopback()
            && !here.contains(&s.peer)
    });
    let peer = talk.next().map(|s| s.peer);
    (media || peer.is_some()).then_some(peer)
}

/// The sockets of one of the tables in /proc/PID/net. Lines that make no sense are left out.
fn parse(table: &[u8]) -> Vec<Socket> {
    let table = String::from_utf8_lossy(table);
    let line = |line: &str| {
        let mut words = line.split_ascii_whitespace().skip(1);
        let (_, port) = address(words.next()?)?;
        let (peer, _) = address(words.next()?)?;
        Some(Socket {
            port,
            peer,
            state: u8::from_str_radix(words.next()?, 16).ok()?,
        })
    };
    table.lines().skip(1).filter_map(line).collect()
}

/// An address as the kernel prints it: words of four bytes, each in the byte order of the machine.
fn address(text: &str) -> Option<(IpAddr, u16)> {
    let (address, port) = text.split_once(':')?;
    let word = |at: usize| {
        Some(
            u32::from_str_radix(address.get(at * 8..at * 8 + 8)?, 16)
                .ok()?
                .to_ne_bytes(),
        )
    };
    let ip = match address.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(0)?)),
        32 => {
            let mut bytes = [0; 16];
            for (at, part) in bytes.as_chunks_mut().0.iter_mut().enumerate() {
                *part = word(at)?;
            }
            // An IPv4 client of a socket for both looks like this.
            Ipv6Addr::from(bytes).to_canonical()
        }
        _ => return None,
    };
    Some((ip, u16::from_str_radix(port, 16).ok()?))
}

/// The addresses of the host. None if they cannot be had, which only makes this less sure.
fn own_addresses() -> Vec<IpAddr> {
    let mut found = Vec::new();
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs makes a linked list that is ours until it is freed. An address is read as
    // what its family says it is.
    unsafe {
        if libc::getifaddrs(&raw mut list) != 0 {
            return found;
        }
        let mut entry = list;
        while let Some(this) = entry.as_ref() {
            if let Some(address) = this.ifa_addr.as_ref() {
                match i32::from(address.sa_family) {
                    libc::AF_INET => {
                        let v4 = this.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                        found.push(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes()).into());
                    }
                    libc::AF_INET6 => {
                        let v6 = this.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                        found.push(Ipv6Addr::from(v6.sin6_addr.s6_addr).into());
                    }
                    _ => {}
                }
            }
            entry = this.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn table(lines: &[&str]) -> Vec<Socket> {
        let lines = lines.iter().map(|l| {
            format!("   0: {l} 00000000:00000000 00:00000000 00000000  1000        0 4711 1\n")
        });
        parse(format!("{HEAD}{}", lines.collect::<String>()).as_bytes())
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn addresses() {
        assert_eq!(
            address("0100007F:BB75"),
            Some(([127, 0, 0, 1].into(), 47989))
        );
        assert_eq!(
            address("0000000000000000FFFF00000A01A8C0:BB8A"),
            Some(([192, 168, 1, 10].into(), 48010))
        );
        assert_eq!(
            address("000080FE00000000000000000100000A:0001"),
            Some(("fe80::a00:1".parse().unwrap(), 1))
        );
        for bad in [
            "",
            ":",
            "0100007F",
            "0100007F:",
            "0100007:1",
            "0100007G:1",
            "0100007F:10000",
            "\u{e4}\u{e4}\u{e4}\u{e4}:1",
        ] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn who_streams() {
        let idle = table(&[
            "00000000:BB75 00000000:0000 0A",
            "00000000:BB8A 00000000:0000 0A",
        ]);
        assert_eq!(idle.len(), 2);
        let video = table(&["00000000:BB7E 00000000:0000 07"]);
        let client = table(&["0A01A8C0:BB8A 1401A8C0:D431 01"]);
        let gone = table(&["0A01A8C0:BB8A 1401A8C0:D431 06"]);
        let host = table(&["0A01A8C0:BB75 0201A8C0:D431 01"]);
        let other = table(&["0A01A8C0:0016 1401A8C0:D431 01"]);
        let here = [[192, 168, 1, 2].into()];
        let peer = Some(Some([192, 168, 1, 20].into()));
        assert_eq!(stream(&[], &idle, &here), None);
        assert_eq!(stream(&video, &idle, &here), Some(None));
        assert_eq!(stream(&video, &client, &here), peer);
        // The connection alone counts as well, but not one that is closing, nor one of the host.
        assert_eq!(stream(&[], &client, &here), peer);
        for tcp in [&gone, &host, &other] {
            assert_eq!(stream(&[], tcp, &here), None);
            assert_eq!(stream(&video, tcp, &here), Some(None));
        }
    }

    #[test]
    fn tables_that_make_no_sense() {
        assert!(parse(b"").is_empty());
        assert!(parse(HEAD.as_bytes()).is_empty());
        assert!(
            parse(
                &[
                    HEAD.as_bytes(),
                    b"\xff\xfe : \n\n 0: x\n 1: 0:0 0:0 0\n 2: 00000000:0000"
                ]
                .concat()
            )
            .is_empty()
        );
    }

    #[test]
    fn the_host_knows_itself() {
        assert!(own_addresses().iter().any(IpAddr::is_loopback));
    }
}
