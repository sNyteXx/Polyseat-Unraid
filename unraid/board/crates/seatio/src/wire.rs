//! The Wayland wire format, as much of it as a pointer, a keyboard and a picture need.
//!
//! A message is the number of an object, a number for what is meant, a length, and arguments in
//! words of four bytes in the byte order of the machine. File descriptors travel beside the bytes
//! and belong to the messages in their order. That is all, and a library for it would bring its own
//! code generator, a dozen crates and callbacks where a plain loop is enough.

use std::collections::VecDeque;
use std::io::{self, Error, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::Instant;

use crate::seat::{Seat, late, wait};

/// The largest message there can be: the length has sixteen bits.
const MESSAGE: usize = 0xffff;

/// More descriptors than this never come at once. What we ask for sends one at a time.
const DESCRIPTORS: usize = 28;

/// The most sway may say between two things it is asked. Some hundred bytes are usual. Without an
/// end, a program that only calls itself sway could keep this process busy and fill its memory.
const ANSWER: usize = 1 << 20;

/// The most things sway may offer at a time. It has about sixty.
const GLOBALS: usize = 256;

/// sway numbers its sockets from 0 and takes the first free one.
const SOCKETS: u32 = 33;

/// What an object is. Needed to know which messages carry a descriptor and to name it in errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Display,
    Registry,
    Callback,
    Seat,
    Keyboard,
    Shm,
    Pool,
    Buffer,
    Output,
    Screencopy,
    Frame,
    PointerManager,
    Pointer,
    KeyboardManager,
    VirtualKeyboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Alive,
    /// Destroyed by us, but sway may still have sent something before it heard of that.
    Dying,
    /// The number may be used again.
    Free,
}

/// Something sway offers.
#[derive(Clone, Debug)]
pub(crate) struct Global {
    pub name: u32,
    pub interface: String,
    pub version: u32,
}

/// One message from sway.
#[derive(Debug)]
pub(crate) struct Event {
    pub object: u32,
    pub kind: Kind,
    pub opcode: u16,
    /// The file that came with it, for the messages that bring one.
    pub file: Option<OwnedFd>,
    body: Vec<u8>,
    at: usize,
}

impl Event {
    pub fn uint(&mut self) -> io::Result<u32> {
        let word = self
            .body
            .get(self.at..self.at + 4)
            .and_then(|w| w.try_into().ok())
            .ok_or_else(short)?;
        self.at += 4;
        Ok(u32::from_ne_bytes(word))
    }

    pub fn text(&mut self) -> io::Result<String> {
        let size = self.uint()? as usize;
        let bytes = self
            .body
            .get(self.at..self.at.saturating_add(size))
            .ok_or_else(short)?;
        self.at += size.next_multiple_of(4);
        // The length counts the zero byte at the end.
        Ok(String::from_utf8_lossy(bytes.strip_suffix(b"\0").unwrap_or(bytes)).into_owned())
    }
}

fn short() -> Error {
    Error::new(
        ErrorKind::ConnectionAborted,
        "a message from sway is shorter than it should be",
    )
}

/// An argument of a request.
pub(crate) enum Arg<'a> {
    Uint(u32),
    Int(i32),
    /// A number with eight binary digits after the point.
    Fixed(f64),
    Text(&'a str),
}

/// One connection to sway.
pub(crate) struct Wire {
    stream: UnixStream,
    out: Vec<u8>,
    out_files: Vec<OwnedFd>,
    /// Received bytes. Everything before `done` is dealt with.
    input: Vec<u8>,
    done: usize,
    files: VecDeque<OwnedFd>,
    /// The object with the number n is at n - 1.
    objects: Vec<(Kind, State)>,
    pub globals: Vec<Global>,
    registry: u32,
    /// How much of [`ANSWER`] is left.
    left: usize,
    /// Why the connection is over. Every later call says the same.
    broken: Option<(ErrorKind, String)>,
}

impl Wire {
    /// Finds the socket sway listens on and asks what it offers.
    pub fn connect(seat: &Seat, deadline: Instant) -> io::Result<Wire> {
        let mut reason = None;
        for n in 0..SOCKETS {
            match seat.connect(&format!("{}/wayland-{n}", seat.runtime_dir()), deadline) {
                Ok(stream) => return Wire::over(stream, deadline),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                // One left by an earlier sway, or another compositor's. The next may be the one.
                Err(e) => reason = Some(e),
            }
        }
        if !seat.alive() {
            return Err(seat.gone());
        }
        Err(match reason {
            Some(e) => Error::new(
                e.kind(),
                format!("cannot reach the display of seat {}: {e}", seat.name),
            ),
            None => Error::new(
                ErrorKind::NotFound,
                format!("seat {} has no Wayland display", seat.name),
            ),
        })
    }

    pub fn over(stream: UnixStream, deadline: Instant) -> io::Result<Wire> {
        let mut wire = Wire {
            stream,
            out: Vec::new(),
            out_files: Vec::new(),
            input: Vec::new(),
            done: 0,
            files: VecDeque::new(),
            objects: vec![(Kind::Display, State::Alive)],
            globals: Vec::new(),
            registry: 0,
            left: ANSWER,
            broken: None,
        };
        wire.registry = wire.create(Kind::Registry);
        wire.request(1, 1, &[Arg::Uint(wire.registry)]);
        wire.roundtrip(deadline)?;
        Ok(wire)
    }

    /// A number for a new object. sway accepts no gaps, so the lowest free one is taken.
    pub fn create(&mut self, kind: Kind) -> u32 {
        let index = match self
            .objects
            .iter()
            .position(|(_, state)| *state == State::Free)
        {
            Some(index) => index,
            None => {
                self.objects.push((kind, State::Free));
                self.objects.len() - 1
            }
        };
        self.objects[index] = (kind, State::Alive);
        index as u32 + 1
    }

    /// To be called with the request that destroys an object.
    pub fn forget(&mut self, object: u32) {
        if let Some(entry) = self.objects.get_mut((object as usize).wrapping_sub(1)) {
            entry.1 = State::Dying;
        }
    }

    /// Whether sway offers this, in this version or a later one.
    pub fn offer(&self, interface: &str) -> Option<&Global> {
        self.globals.iter().find(|g| g.interface == interface)
    }

    /// Takes something sway offers, at most in the version this code was written for.
    pub fn bind(&mut self, interface: &str, version: u32, kind: Kind) -> io::Result<u32> {
        let Some(global) = self.offer(interface).cloned() else {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!("the seat's sway does not offer {interface}"),
            ));
        };
        let object = self.create(kind);
        let version = version.min(global.version);
        self.request(
            self.registry,
            0,
            &[
                Arg::Uint(global.name),
                Arg::Text(interface),
                Arg::Uint(version),
                Arg::Uint(object),
            ],
        );
        Ok(object)
    }

    /// Writes a request down. It leaves with the next [`flush`](Self::flush), together with all
    /// others written until then.
    pub fn request(&mut self, object: u32, opcode: u16, args: &[Arg<'_>]) {
        let start = self.out.len();
        self.out.extend(object.to_ne_bytes());
        self.out.extend([0; 4]);
        for arg in args {
            match arg {
                Arg::Uint(n) => self.out.extend(n.to_ne_bytes()),
                Arg::Int(n) => self.out.extend(n.to_ne_bytes()),
                // The conversion stops at the ends of the range and makes a zero of what is no
                // number.
                Arg::Fixed(n) => self.out.extend(((n * 256.0).round() as i32).to_ne_bytes()),
                Arg::Text(text) => {
                    self.out.extend((text.len() as u32 + 1).to_ne_bytes());
                    self.out.extend(text.as_bytes());
                    self.out.resize(self.out.len() + 4 - text.len() % 4, 0);
                }
            }
        }
        let size = (self.out.len() - start) as u32;
        self.out[start + 4..start + 8]
            .copy_from_slice(&(size << 16 | u32::from(opcode)).to_ne_bytes());
    }

    /// Adds a file to the request that is written down next.
    pub fn attach(&mut self, file: OwnedFd) {
        self.out_files.push(file);
    }

    /// Sends everything written down, in one piece as long as sway keeps up.
    pub fn flush(&mut self, deadline: Instant) -> io::Result<()> {
        self.check()?;
        self.left = ANSWER;
        let mut sent = 0;
        while sent < self.out.len() {
            match send(&self.stream, &self.out[sent..], &self.out_files) {
                Ok(n) => {
                    sent += n;
                    self.out_files.clear();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if let Err(e) = wait(&self.stream, libc::POLLOUT, deadline) {
                        // Half a message may be out, and nothing can follow that.
                        return Err(self.fail(e.kind(), e.to_string()));
                    }
                }
                Err(e) => {
                    // sway says why it hung up before it does. That is worth more than "broken
                    // pipe".
                    while let Ok(Some(_)) = self.next(None) {}
                    self.check()?;
                    return Err(self.fail(e.kind(), format!("the connection to sway broke: {e}")));
                }
            }
        }
        self.out.clear();
        Ok(())
    }

    /// The next message, or None when there is none yet and no time was given to wait for it.
    ///
    /// The deadline also holds when there always is a next one: a sway that never stops talking must
    /// not keep anybody here.
    pub fn next(&mut self, deadline: Option<Instant>) -> io::Result<Option<Event>> {
        self.check()?;
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(late());
        }
        loop {
            // Nothing can be made of a connection after any of these errors, except for one that
            // only took too long.
            match self.received() {
                Ok(Some(event)) => return Ok(Some(event)),
                Ok(None) => {}
                Err(e) => return Err(self.fail(e.kind(), e.to_string())),
            }
            match self.receive() {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => match deadline {
                    None => return Ok(None),
                    Some(deadline) => wait(&self.stream, libc::POLLIN, deadline)?,
                },
                Err(e) => return Err(self.fail(e.kind(), e.to_string())),
            }
        }
    }

    /// The next message for the caller among those that are here already.
    fn received(&mut self) -> io::Result<Option<Event>> {
        while let Some(event) = self.parse()? {
            if let Some(event) = self.handle(event)? {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    /// Waits until sway has dealt with everything asked so far, and returns what it said meanwhile.
    pub fn roundtrip(&mut self, deadline: Instant) -> io::Result<Vec<Event>> {
        let callback = self.create(Kind::Callback);
        self.request(1, 0, &[Arg::Uint(callback)]);
        self.flush(deadline)?;
        let mut events = Vec::new();
        while let Some(event) = self.next(Some(deadline))? {
            if event.object == callback {
                break;
            }
            events.push(event);
        }
        Ok(events)
    }

    fn check(&self) -> io::Result<()> {
        match &self.broken {
            Some((kind, text)) => Err(Error::new(*kind, text.clone())),
            None => Ok(()),
        }
    }

    fn fail(&mut self, kind: ErrorKind, text: String) -> Error {
        // Nonsense from sway ends the connection. No caller may take it for a mistake of their own.
        let kind = match kind {
            ErrorKind::InvalidData => ErrorKind::ConnectionAborted,
            kind => kind,
        };
        self.broken = Some((kind, text.clone()));
        Error::new(kind, text)
    }

    /// Cuts the next whole message for an object that is still there out of what was received.
    fn parse(&mut self) -> io::Result<Option<Event>> {
        loop {
            let rest = &self.input[self.done..];
            let word = |at: usize| {
                rest.get(at..at + 4)
                    .and_then(|w| w.try_into().ok())
                    .map(u32::from_ne_bytes)
            };
            let (Some(object), Some(head)) = (word(0), word(4)) else {
                return Ok(None);
            };
            let size = (head >> 16) as usize;
            if size < 8 || !size.is_multiple_of(4) {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    format!("sway sent a message of {size} bytes"),
                ));
            }
            let Some(message) = rest.get(..size) else {
                return Ok(None);
            };
            let body = message[8..].to_vec();
            self.done += size;
            // What sway says to a number nobody has is for nobody.
            let known = self.objects.get((object as usize).wrapping_sub(1));
            let (kind, state) = known.copied().unwrap_or((Kind::Callback, State::Free));
            let opcode = head as u16;
            // The only message with a file that can come, also to a keyboard given back already.
            let mut file = None;
            if kind == Kind::Keyboard && opcode == 0 && state != State::Free {
                file = self.files.pop_front();
                if file.is_none() {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "sway sent a keymap without its file",
                    ));
                }
            }
            if state == State::Alive {
                return Ok(Some(Event {
                    object,
                    kind,
                    opcode,
                    file,
                    body,
                    at: 0,
                }));
            }
        }
    }

    /// Deals with what is about the connection itself. The rest is for the caller.
    fn handle(&mut self, mut event: Event) -> io::Result<Option<Event>> {
        match (event.kind, event.opcode) {
            (Kind::Display, 0) => {
                let (object, code, text) = (event.uint()?, event.uint()?, event.text()?);
                let kind = self
                    .objects
                    .get((object as usize).wrapping_sub(1))
                    .map(|o| format!("{:?}", o.0));
                let kind = kind.unwrap_or_else(|| format!("object {object}"));
                let text = format!(
                    "sway ended the connection: {} ({kind}, error {code})",
                    crate::sway::tidy(&text)
                );
                return Err(Error::new(ErrorKind::ConnectionAborted, text));
            }
            (Kind::Display, 1) => {
                let object = event.uint()? as usize;
                if let Some(entry) = self.objects.get_mut(object.wrapping_sub(1)) {
                    entry.1 = State::Free;
                }
            }
            (Kind::Registry, 0) => {
                if self.globals.len() >= GLOBALS {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "sway offers far more than any sway has",
                    ));
                }
                let global = Global {
                    name: event.uint()?,
                    interface: event.text()?,
                    version: event.uint()?,
                };
                self.globals.push(global);
            }
            (Kind::Registry, 1) => {
                let name = event.uint()?;
                self.globals.retain(|g| g.name != name);
            }
            (Kind::Callback, _) => {
                self.forget(event.object);
                return Ok(Some(event));
            }
            _ => return Ok(Some(event)),
        }
        Ok(None)
    }

    fn receive(&mut self) -> io::Result<()> {
        self.input.drain(..self.done);
        self.done = 0;
        if self.input.len() > MESSAGE {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "sway sent more than a message can hold",
            ));
        }
        let old = self.input.len();
        self.input.resize(old + 4096, 0);
        let received = receive(&self.stream, &mut self.input[old..], &mut self.files);
        self.input.truncate(old + *received.as_ref().unwrap_or(&0));
        let received = received?;
        match received {
            0 => Err(Error::new(
                ErrorKind::ConnectionReset,
                "sway closed the connection",
            )),
            n if n > self.left => Err(Error::new(
                ErrorKind::InvalidData,
                "sway says far more than it was asked",
            )),
            _ if self.files.len() > DESCRIPTORS => Err(Error::new(
                ErrorKind::InvalidData,
                "sway sent files nobody asked for",
            )),
            n => {
                self.left -= n;
                Ok(())
            }
        }
    }
}

/// Room for a control message with as many descriptors as can come at once, aligned as it has to
/// be.
type Control = [u64; (DESCRIPTORS * size_of::<RawFd>()).div_ceil(8) + 4];

fn send(stream: &UnixStream, bytes: &[u8], files: &[OwnedFd]) -> io::Result<usize> {
    let mut control: Control = [0; _];
    let files = files.get(..DESCRIPTORS).unwrap_or(files);
    let mut part = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: the header points at one part and at a control buffer that is large enough for the
    // descriptors: there are at most DESCRIPTORS of them. sendmsg only reads all of it.
    let sent = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut part;
        message.msg_iovlen = 1;
        if !files.is_empty() {
            let size = size_of_val(files) as u32;
            message.msg_control = control.as_mut_ptr().cast();
            message.msg_controllen = libc::CMSG_SPACE(size) as _;
            let head = libc::CMSG_FIRSTHDR(&raw const message);
            (*head).cmsg_level = libc::SOL_SOCKET;
            (*head).cmsg_type = libc::SCM_RIGHTS;
            (*head).cmsg_len = libc::CMSG_LEN(size) as _;
            let data = libc::CMSG_DATA(head).cast::<RawFd>();
            for (i, file) in files.iter().enumerate() {
                data.add(i).write_unaligned(file.as_raw_fd());
            }
        }
        libc::sendmsg(
            stream.as_raw_fd(),
            &raw const message,
            libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
        )
    };
    usize::try_from(sent).map_err(|_| Error::last_os_error())
}

pub(crate) fn receive(
    stream: &UnixStream,
    bytes: &mut [u8],
    files: &mut VecDeque<OwnedFd>,
) -> io::Result<usize> {
    let mut control: Control = [0; _];
    let mut part = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: the header points at `bytes` and `control` with their true sizes. The descriptors
    // read from the answer were made for us by the kernel, each exactly once.
    unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = size_of_val(&control) as _;
        let flags = libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT;
        let received = libc::recvmsg(stream.as_raw_fd(), &raw mut message, flags);
        let received = usize::try_from(received).map_err(|_| Error::last_os_error())?;
        let mut head = libc::CMSG_FIRSTHDR(&raw const message);
        while !head.is_null() {
            if (*head).cmsg_level == libc::SOL_SOCKET && (*head).cmsg_type == libc::SCM_RIGHTS {
                let size = (*head).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let data = libc::CMSG_DATA(head).cast::<RawFd>();
                for i in 0..size / size_of::<RawFd>() {
                    files.push_back(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                }
            }
            head = libc::CMSG_NXTHDR(&raw const message, head);
        }
        if message.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "sway sent more files at once than fit",
            ));
        }
        Ok(received)
    }
}

/// A file in memory with this content, for sway to map. Sealed, so it can rely on the size.
pub(crate) fn memory_file(content: &[u8], size: u64) -> io::Result<OwnedFd> {
    use std::io::Write;
    // SAFETY: the name is a constant, and the descriptor is new and ours.
    let fd = unsafe {
        match libc::memfd_create(
            c"polyseat-board".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        ) {
            -1 => return Err(Error::last_os_error()),
            fd => OwnedFd::from_raw_fd(fd),
        }
    };
    let mut file = std::fs::File::from(fd);
    file.set_len(size)?;
    file.write_all(content)?;
    let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
    // SAFETY: fcntl with a number as its argument.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err(Error::last_os_error());
    }
    Ok(file.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{message, words};
    use std::io::{Read, Write};
    use std::time::Duration;

    /// A connection to a sway that is played by the test.
    struct Bed {
        sway: UnixStream,
        wire: Wire,
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(200)
    }

    impl Bed {
        fn new() -> Bed {
            let (mut sway, ours) = UnixStream::pair().unwrap();
            ours.set_nonblocking(true).unwrap();
            let mut global = vec![7];
            global.extend(words("wl_seat"));
            global.push(9);
            // The answers to the first roundtrip are there before it asks.
            sway.write_all(&message(2, 0, &global)).unwrap();
            sway.write_all(&message(3, 0, &[1])).unwrap();
            sway.write_all(&message(1, 1, &[3])).unwrap();
            let wire = Wire::over(ours, soon()).unwrap();
            let mut asked = [0; 24];
            sway.read_exact(&mut asked).unwrap();
            assert_eq!(
                asked.to_vec(),
                [message(1, 1, &[2]), message(1, 0, &[3])].concat()
            );
            Bed { sway, wire }
        }
    }

    #[test]
    fn requests_look_as_the_protocol_says() {
        let mut bed = Bed::new();
        assert_eq!(bed.wire.globals.len(), 1);
        assert!(bed.wire.next(None).unwrap().is_none());
        let seat = bed.wire.bind("wl_seat", 5, Kind::Seat).unwrap();
        // The number of the callback is free again.
        assert_eq!(seat, 3);
        bed.wire.request(
            seat,
            9,
            &[
                Arg::Int(-2),
                Arg::Fixed(1.5),
                Arg::Fixed(-0.25),
                Arg::Fixed(f64::NAN),
            ],
        );
        bed.wire.flush(soon()).unwrap();
        let mut bind = vec![7];
        bind.extend(words("wl_seat"));
        bind.extend([5, 3]);
        let expected = [
            message(2, 0, &bind),
            message(3, 9, &[-2i32 as u32, 384, -64i32 as u32, 0]),
        ]
        .concat();
        let mut asked = vec![0; expected.len()];
        bed.sway.read_exact(&mut asked).unwrap();
        assert_eq!(asked, expected);
        assert_eq!(
            bed.wire
                .bind("wl_nothing", 1, Kind::Seat)
                .unwrap_err()
                .kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn texts_are_padded_to_whole_words() {
        let mut bed = Bed::new();
        for text in ["", "a", "ab", "abc", "abcd"] {
            bed.wire
                .request(1, 5, &[Arg::Text(text), Arg::Uint(0x1234)]);
            bed.wire.flush(soon()).unwrap();
            let mut expected = words(text);
            expected.push(0x1234);
            let expected = message(1, 5, &expected);
            let mut asked = vec![0; expected.len()];
            bed.sway.read_exact(&mut asked).unwrap();
            assert_eq!(asked, expected, "{text:?}");
        }
    }

    #[test]
    fn a_message_may_come_in_crumbs() {
        let mut bed = Bed::new();
        let seat = bed.wire.create(Kind::Seat);
        let mut name = message(seat, 1, &words("seat0"));
        name.extend(message(seat, 0, &[3]));
        for byte in name {
            assert!(bed.wire.next(None).unwrap().is_none());
            bed.sway.write_all(&[byte]).unwrap();
            if let Some(mut event) = bed.wire.next(None).unwrap() {
                match event.opcode {
                    1 => assert_eq!(event.text().unwrap(), "seat0"),
                    _ => {
                        assert_eq!(event.uint().unwrap(), 3);
                        assert!(event.uint().is_err());
                        return;
                    }
                }
            }
        }
        panic!("the last message did not come out");
    }

    #[test]
    fn an_error_is_told_and_stays() {
        let mut bed = Bed::new();
        let pointer = bed.wire.create(Kind::Pointer);
        let mut error = vec![pointer, 2];
        error.extend(words("no\nmemory"));
        bed.sway.write_all(&message(1, 0, &error)).unwrap();
        drop(bed.sway);
        // Also when it is noticed while writing.
        bed.wire.request(pointer, 0, &[]);
        std::thread::sleep(Duration::from_millis(20));
        for _ in 0..2 {
            let e = bed.wire.flush(soon()).unwrap_err();
            assert_eq!(
                e.to_string(),
                "sway ended the connection: no memory (Pointer, error 2)"
            );
            assert_eq!(bed.wire.next(None).unwrap_err().to_string(), e.to_string());
        }
    }

    #[test]
    fn a_closed_connection_is_an_error_at_once() {
        let mut bed = Bed::new();
        drop(bed.sway);
        let start = Instant::now();
        assert!(bed.wire.next(Some(start + Duration::from_secs(5))).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn silence_ends_with_the_time() {
        let mut bed = Bed::new();
        let start = Instant::now();
        assert_eq!(
            bed.wire.roundtrip(soon()).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert!(
            start.elapsed() >= Duration::from_millis(200)
                && start.elapsed() < Duration::from_secs(2)
        );
    }

    #[test]
    fn talk_without_end_ends_with_the_time_too() {
        let mut bed = Bed::new();
        let seat = bed.wire.create(Kind::Seat);
        for _ in 0..3 {
            bed.sway.write_all(&message(seat, 0, &[3])).unwrap();
        }
        assert!(bed.wire.next(Some(soon())).unwrap().is_some());
        // There is more to hear, but no time left for it.
        let e = bed.wire.next(Some(Instant::now())).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::TimedOut);
        // That is no fault of the connection.
        assert!(bed.wire.next(Some(soon())).unwrap().is_some());
        assert!(bed.wire.next(None).unwrap().is_some());
        assert!(bed.wire.next(None).unwrap().is_none());
    }

    #[test]
    fn a_sway_offers_no_end_of_things() {
        let mut bed = Bed::new();
        let mut offer = |name: u32| {
            let global = [&[name][..], &words("wl_output"), &[4]].concat();
            bed.sway.write_all(&message(2, 0, &global)).unwrap();
            bed.wire.next(None).map(|e| assert!(e.is_none()))
        };
        // One was there already.
        for name in 1..GLOBALS as u32 {
            offer(name).unwrap();
        }
        assert_eq!(
            offer(9999).unwrap_err().kind(),
            ErrorKind::ConnectionAborted
        );
        assert_eq!(bed.wire.globals.len(), GLOBALS);
    }

    #[test]
    fn nonsense_ends_the_connection() {
        for bytes in [
            message(1, 0, &[])[..4].repeat(2),
            vec![0xff; 8],
            [&1u32.to_ne_bytes()[..], &(10u32 << 16).to_ne_bytes()].concat(),
        ] {
            let mut bed = Bed::new();
            bed.sway.write_all(&bytes).unwrap();
            assert_eq!(
                bed.wire.next(None).unwrap_err().kind(),
                ErrorKind::ConnectionAborted,
                "{bytes:?}"
            );
            assert_eq!(
                bed.wire.next(None).unwrap_err().kind(),
                ErrorKind::ConnectionAborted
            );
        }
        // A text that claims to be longer than its message.
        let mut bed = Bed::new();
        bed.sway
            .write_all(&message(2, 0, &[1, u32::MAX, 0]))
            .unwrap();
        assert_eq!(
            bed.wire.next(None).unwrap_err().kind(),
            ErrorKind::ConnectionAborted
        );
        // An object nobody made, and a message too short for what it says it is.
        let mut bed = Bed::new();
        bed.sway.write_all(&message(77, 3, &[1, 2, 3])).unwrap();
        bed.sway.write_all(&message(0, 3, &[1, 2, 3])).unwrap();
        assert!(bed.wire.next(None).unwrap().is_none());
        bed.sway.write_all(&message(1, 1, &[])).unwrap();
        assert_eq!(
            bed.wire.next(None).unwrap_err().kind(),
            ErrorKind::ConnectionAborted
        );
    }

    #[test]
    fn a_file_goes_to_the_message_it_came_with() {
        let mut bed = Bed::new();
        let first = bed.wire.create(Kind::Keyboard);
        let second = bed.wire.create(Kind::Keyboard);
        // The first keyboard is given back while its keymap is on the way.
        bed.wire.forget(first);
        for (object, content) in [(first, "one"), (second, "two")] {
            let file = memory_file(content.as_bytes(), 16).unwrap();
            let bytes = message(object, 0, &[1, 16]);
            assert_eq!(send(&bed.sway, &bytes, &[file]).unwrap(), bytes.len());
        }
        let event = bed.wire.next(Some(soon())).unwrap().unwrap();
        assert_eq!(event.object, second);
        let mut content = [0; 3];
        use std::os::unix::fs::FileExt;
        std::fs::File::from(event.file.unwrap())
            .read_exact_at(&mut content, 0)
            .unwrap();
        assert_eq!(&content, b"two");
        // Without a file it is an error, not a wait.
        bed.sway.write_all(&message(second, 0, &[1, 16])).unwrap();
        assert_eq!(
            bed.wire.next(Some(soon())).unwrap_err().kind(),
            ErrorKind::ConnectionAborted
        );
    }

    #[test]
    fn a_memory_file_keeps_its_size() {
        let file = std::fs::File::from(memory_file(b"abc", 8192).unwrap());
        assert_eq!(file.metadata().unwrap().len(), 8192);
        assert!(file.set_len(10).is_err());
        assert!(file.set_len(10000).is_err());
    }
}
