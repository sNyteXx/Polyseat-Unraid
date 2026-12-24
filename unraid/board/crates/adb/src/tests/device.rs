//! A device made up for the tests.
//!
//! It speaks ADB the way Android's daemon does. That is written from `protocol.txt` once more and
//! shares nothing with the crate, so that both would have to be wrong in the same way to get along.
//! Whatever the crate does against the protocol is noted, and fails the test when the device is
//! dropped. Commands are run by a real shell.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::folder;

/// What a device does with somebody who connects.
#[derive(Clone)]
pub enum Door {
    /// Lets everybody in.
    Open,
    /// Wants a key it knows, and asks its user about others.
    Locked(User),
    /// Wants TLS and pairing, as wireless debugging does.
    Pairing,
    /// Sends these bytes and nothing else.
    Says(Vec<u8>),
    /// Closes the connection when it gets the first packet of this name.
    HangsUpAt(&'static [u8; 4]),
    /// Sends a token of this length.
    Token(usize),
}

#[derive(Clone, Copy)]
pub enum User {
    Confirms(Duration),
    NeverLooks,
}

/// How the device cuts what it sends into pieces. TCP promises nothing about that.
#[derive(Clone, Copy, Debug)]
pub enum Cut {
    Packets,
    /// Every byte arrives alone.
    Bytes,
    /// Everything that is due is sent at once, even across packets.
    Joined,
}

#[derive(Clone)]
pub struct Nature {
    pub door: Door,
    pub cut: Cut,
    /// The most data it puts into one packet.
    pub piece: usize,
    /// How long it takes to accept a command.
    pub accept: Duration,
    pub runs_commands: bool,
    /// The other side may close a stream that has just ended, because it cannot know yet.
    pub may_cross: bool,
    /// Closes the connection instead of sending the output.
    pub breaks_off: bool,
    /// What the commands find first in their search path, and as `$STATE`.
    pub world: Option<PathBuf>,
}

impl Default for Nature {
    fn default() -> Nature {
        Nature {
            door: Door::Open,
            cut: Cut::Packets,
            piece: 4096,
            accept: Duration::ZERO,
            runs_commands: true,
            may_cross: false,
            breaks_off: false,
            world: None,
        }
    }
}

#[derive(Default)]
struct Notes {
    /// The commands, in the order they came.
    commands: Vec<String>,
    /// The keys the user has confirmed, in Android's form.
    known: Vec<String>,
    /// How often the user was asked.
    asked: usize,
    /// Streams that the other side closed.
    closed: Vec<u32>,
    /// What the other side did wrong.
    complaints: Vec<String>,
}

pub struct Device {
    pub addr: String,
    notes: Arc<Mutex<Notes>>,
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
}

impl Device {
    pub fn new(nature: Nature) -> Device {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let notes = Arc::new(Mutex::new(Notes::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let (notes, stop) = (notes.clone(), stop.clone());
            thread::spawn(move || {
                for socket in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(complaint) = serve(socket.unwrap(), &nature, &notes) {
                        notes.lock().unwrap().complaints.push(complaint);
                    }
                }
            })
        };
        Device {
            addr,
            notes,
            stop,
            server: Some(server),
        }
    }

    pub fn commands(&self) -> Vec<String> {
        self.notes.lock().unwrap().commands.clone()
    }

    pub fn asked(&self) -> usize {
        self.notes.lock().unwrap().asked
    }

    pub fn closed(&self) -> Vec<u32> {
        self.notes.lock().unwrap().closed.clone()
    }

    pub fn knows(&self, public: &str) {
        self.notes.lock().unwrap().known.push(public.to_owned());
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.addr);
        let ended = self.server.take().unwrap().join();
        if thread::panicking() {
            return;
        }
        ended.unwrap();
        let notes = self.notes.lock().unwrap();
        assert!(notes.complaints.is_empty(), "{:#?}", notes.complaints);
    }
}

struct Packet {
    name: [u8; 4],
    arg0: u32,
    arg1: u32,
    data: Vec<u8>,
}

enum Event {
    Packet(Packet),
    Broken(String),
    Gone,
    Accept(u32),
    Output(u32, Vec<u8>),
    Exit(u32),
}

/// A command that runs, by the number the device gave it.
struct Stream {
    /// The number the other side gave it.
    theirs: u32,
    accepted: bool,
    /// Whether the last piece of output was confirmed. Until then the next one has to wait.
    ready: bool,
    output: VecDeque<Vec<u8>>,
    exited: bool,
    /// Tells the one who reads the output that there is room for more. When the stream goes, so
    /// does this, and then the command writes to nobody, as on a real device.
    room: Sender<()>,
}

/// The size of a packet that every version of the protocol allows.
const SMALL: usize = 4096;

fn serve(socket: TcpStream, nature: &Nature, notes: &Mutex<Notes>) -> Result<(), String> {
    socket.set_nodelay(true).unwrap();
    let mut out = Out {
        socket: socket.try_clone().unwrap(),
        cut: nature.cut,
        due: Vec::new(),
    };
    let (events, inbox) = mpsc::channel();
    let reader = {
        let events = events.clone();
        let mut socket = socket.try_clone().unwrap();
        thread::spawn(move || {
            loop {
                let event = read(&mut socket);
                let last = !matches!(event, Event::Packet(_));
                if events.send(event).is_err() || last {
                    break;
                }
            }
        })
    };
    let result = match greet(&mut out, &inbox, nature, notes) {
        Ok(Some(max)) => talk(&mut out, &events, &inbox, max, nature, notes),
        Ok(None) => Ok(()),
        Err(complaint) => Err(complaint),
    };
    let _ = socket.shutdown(Shutdown::Both);
    reader.join().unwrap();
    result
}

/// Lets the other side in and returns the most data it accepts, or `None` if it does not get in.
fn greet(
    out: &mut Out,
    inbox: &Receiver<Event>,
    nature: &Nature,
    notes: &Mutex<Notes>,
) -> Result<Option<usize>, String> {
    if let Door::Says(bytes) = &nature.door {
        let _ = out.socket.write_all(bytes);
        // Stays until the other side has had enough.
        while !matches!(inbox.recv(), Ok(Event::Gone | Event::Broken(_)) | Err(_)) {}
        return Ok(None);
    }
    let Some(hello) = next(inbox)? else {
        return Ok(None);
    };
    if &hello.name != b"CNXN" || !hello.data.starts_with(b"host:") {
        return Err("the first packet is not a greeting".into());
    }
    if hello.arg0 != 0x0100_0000 || (hello.arg1 as usize) < SMALL {
        return Err("the greeting promises something odd".into());
    }
    let max = hello.arg1 as usize;

    let user = match &nature.door {
        Door::HangsUpAt(b"CNXN") => return Ok(None),
        Door::Pairing => {
            out.send(b"STLS", 0x0100_0000, 0, b"");
            return Ok(None);
        }
        Door::Token(length) => {
            out.send(b"AUTH", 1, 0, &vec![7; *length]);
            // Anything that is signed now is a mistake.
            return match next(inbox)? {
                Some(_) => Err("it signs what is not a token".into()),
                None => Ok(None),
            };
        }
        Door::Locked(user) => Some(*user),
        _ => None,
    };
    if user.is_some() || matches!(nature.door, Door::HangsUpAt(b"AUTH")) {
        loop {
            let token = random();
            out.send(b"AUTH", 1, 0, &token);
            let Some(packet) = next(inbox)? else {
                return Ok(None);
            };
            if matches!(nature.door, Door::HangsUpAt(_)) {
                return Ok(None);
            }
            if packet.data.len() > SMALL {
                return Err("a key or a signature is too long".into());
            }
            let known = notes.lock().unwrap().known.clone();
            match (&packet.name, packet.arg0) {
                (b"AUTH", 2) if known.iter().any(|key| signed(key, &token, &packet.data)) => break,
                (b"AUTH", 2) => {}
                (b"AUTH", 3) => {
                    let Some(key) = packet.data.strip_suffix(b"\0") else {
                        return Err("the public key does not end with a zero".into());
                    };
                    let key = String::from_utf8(key.to_vec()).map_err(|e| e.to_string())?;
                    notes.lock().unwrap().asked += 1;
                    match user {
                        Some(User::Confirms(after)) => thread::sleep(after),
                        _ => {
                            // The daemon hears nothing from a user who does nothing.
                            return match next(inbox)? {
                                Some(_) => Err("it does not wait for the user".into()),
                                None => Ok(None),
                            };
                        }
                    }
                    notes.lock().unwrap().known.push(key);
                    break;
                }
                _ => return Err("this is no answer to a token".into()),
            }
        }
    }
    let banner = b"device::ro.product.name=fake;ro.product.model=Fake;features=shell_v2,cmd";
    // A real device promises a megabyte. This one keeps the crate from relying on that.
    out.send(b"CNXN", 0x0100_0001, SMALL as u32, banner);
    Ok(Some(max))
}

fn talk(
    out: &mut Out,
    events: &Sender<Event>,
    inbox: &Receiver<Event>,
    max: usize,
    nature: &Nature,
    notes: &Mutex<Notes>,
) -> Result<(), String> {
    let mut streams: HashMap<u32, Stream> = HashMap::new();
    let mut used = Vec::new();
    // Closed by the other side. More packets may have crossed with that, and closing twice does no
    // harm: a real device overlooks it.
    let mut closed = Vec::new();
    let mut last = 100;
    while let Ok(event) = inbox.recv() {
        let id = match event {
            Event::Gone => return Ok(()),
            Event::Broken(why) => return Err(why),
            Event::Accept(id) => {
                if let Some(stream) = streams.get_mut(&id) {
                    out.send(b"OKAY", id, stream.theirs, b"");
                    stream.accepted = true;
                    stream.ready = true;
                }
                id
            }
            Event::Output(id, chunk) => {
                if let Some(stream) = streams.get_mut(&id) {
                    let pieces = chunk.chunks(nature.piece.min(max));
                    stream.output.extend(pieces.map(<[u8]>::to_vec));
                }
                id
            }
            Event::Exit(id) => {
                if let Some(stream) = streams.get_mut(&id) {
                    stream.exited = true;
                }
                id
            }
            Event::Packet(packet) => match &packet.name {
                b"OPEN" => {
                    let Some(command) = packet
                        .data
                        .strip_suffix(b"\0")
                        .and_then(|service| service.strip_prefix(b"shell:"))
                    else {
                        return Err("it opens something that is not a command".into());
                    };
                    if packet.data.len() > SMALL {
                        return Err("the command is longer than was agreed".into());
                    }
                    if packet.arg0 == 0 || packet.arg1 != 0 || used.contains(&packet.arg0) {
                        return Err(format!("{} is no number for a stream", packet.arg0));
                    }
                    used.push(packet.arg0);
                    let command = String::from_utf8(command.to_vec()).map_err(|e| e.to_string())?;
                    notes.lock().unwrap().commands.push(command.clone());
                    if !nature.runs_commands {
                        out.send(b"CLSE", 0, packet.arg0, b"");
                        out.flush();
                        continue;
                    }
                    last += 1;
                    let stream = Stream {
                        theirs: packet.arg0,
                        accepted: false,
                        ready: false,
                        output: VecDeque::new(),
                        exited: false,
                        room: run(&command, last, nature, events),
                    };
                    streams.insert(last, stream);
                    last
                }
                b"OKAY" => match streams.get_mut(&packet.arg1) {
                    Some(stream) if stream.theirs == packet.arg0 && !stream.ready => {
                        stream.ready = true;
                        packet.arg1
                    }
                    Some(_) => return Err("it confirms what was not sent".into()),
                    // Crossed with the end of the stream.
                    None if packet.arg1 > 100 && packet.arg1 <= last => continue,
                    None => return Err(format!("it confirms stream {}", packet.arg1)),
                },
                b"CLSE" => {
                    match streams.remove(&packet.arg1) {
                        Some(stream) if stream.theirs == packet.arg0 => {
                            notes.lock().unwrap().closed.push(stream.theirs);
                            closed.push(packet.arg1);
                        }
                        _ if closed.contains(&packet.arg1) || nature.may_cross => {}
                        // The protocol forbids an answer to CLSE, and there is nothing else that
                        // could be closed here.
                        _ => return Err(format!("it closes stream {}", packet.arg1)),
                    }
                    continue;
                }
                name => return Err(format!("{name:?} does not belong here")),
            },
        };
        let Some(stream) = streams.get_mut(&id) else {
            continue;
        };
        if !stream.accepted {
            continue;
        }
        if nature.breaks_off && !stream.output.is_empty() {
            return Ok(());
        }
        if stream.ready
            && let Some(piece) = stream.output.pop_front()
        {
            out.send(b"WRTE", id, stream.theirs, &piece);
            stream.ready = false;
            if stream.output.is_empty() {
                let _ = stream.room.send(());
            }
        }
        // The end may follow the last piece at once, without waiting for its confirmation.
        if stream.exited && stream.output.is_empty() {
            let theirs = stream.theirs;
            out.send(b"CLSE", id, theirs, b"");
            streams.remove(&id);
        }
        // A device that joins packets does so as long as there is something left to join.
        if streams
            .get(&id)
            .is_none_or(|stream| !stream.ready || stream.exited)
        {
            out.flush();
        }
    }
    Ok(())
}

/// Runs the command in the background and reports what comes of it.
fn run(command: &str, id: u32, nature: &Nature, events: &Sender<Event>) -> Sender<()> {
    // The same as on Android: errors go where the output goes.
    let mut shell = Command::new("sh");
    // This is where a device lets the shell put files.
    let world = nature
        .world
        .as_ref()
        .map(|world| world.display().to_string());
    let place = world.clone().unwrap_or_else(|| "/nowhere".into());
    shell
        .arg("-c")
        .arg(format!(
            "exec 2>&1; {}",
            command.replace("/data/local/tmp", &place)
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(world) = world {
        shell
            .env("PATH", format!("{world}/bin:/usr/bin:/bin"))
            .env("STATE", world);
    }
    let accept = nature.accept;
    let events = events.clone();
    let (room, more) = mpsc::channel();
    let mut child = shell.spawn().unwrap();
    thread::spawn(move || {
        thread::sleep(accept);
        let _ = events.send(Event::Accept(id));
        let mut stdout = child.stdout.take().unwrap();
        let mut chunk = [0; 16 * 1024];
        while let Ok(n @ 1..) = stdout.read(&mut chunk) {
            let _ = events.send(Event::Output(id, chunk[..n].to_vec()));
            if more.recv().is_err() {
                break;
            }
        }
        drop(stdout);
        let _ = child.wait();
        let _ = events.send(Event::Exit(id));
    });
    room
}

struct Out {
    socket: TcpStream,
    cut: Cut,
    due: Vec<u8>,
}

impl Out {
    fn send(&mut self, name: &[u8; 4], arg0: u32, arg1: u32, data: &[u8]) {
        let command = u32::from_le_bytes(*name);
        let sum = data.iter().map(|b| u32::from(*b)).sum();
        for word in [
            command,
            arg0,
            arg1,
            data.len() as u32,
            sum,
            command ^ u32::MAX,
        ] {
            self.due.extend(word.to_le_bytes());
        }
        self.due.extend(data);
        // During the greeting there is never a second packet to wait for.
        if !matches!(self.cut, Cut::Joined) || matches!(name, b"CNXN" | b"AUTH" | b"STLS") {
            self.flush();
        }
    }

    /// Errors do not matter: the other side may leave whenever it likes.
    fn flush(&mut self) {
        let due = std::mem::take(&mut self.due);
        if let Cut::Bytes = self.cut {
            for byte in due {
                let _ = self.socket.write_all(&[byte]);
                thread::sleep(Duration::from_micros(300));
            }
        } else {
            let _ = self.socket.write_all(&due);
        }
    }
}

/// The next packet, or `None` if the other side has left.
fn next(inbox: &Receiver<Event>) -> Result<Option<Packet>, String> {
    match inbox.recv() {
        Ok(Event::Packet(packet)) => Ok(Some(packet)),
        Ok(Event::Broken(why)) => Err(why),
        _ => Ok(None),
    }
}

fn read(socket: &mut TcpStream) -> Event {
    let mut header = [0; 24];
    if socket.read_exact(&mut header).is_err() {
        return Event::Gone;
    }
    let words: Vec<u32> = header
        .chunks(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    if words[0] ^ words[5] != u32::MAX {
        return Event::Broken("the two forms of the command do not match".into());
    }
    if words[3] > 1 << 20 {
        return Event::Broken("a packet has more data than anybody accepts".into());
    }
    let mut data = vec![0; words[3] as usize];
    if socket.read_exact(&mut data).is_err() {
        return Event::Broken("a packet ends too early".into());
    }
    // This version of the protocol has to have it.
    if words[4] != data.iter().map(|b| u32::from(*b)).sum() {
        return Event::Broken("the sum of a packet is wrong".into());
    }
    let mut name = [0; 4];
    name.copy_from_slice(&header[..4]);
    Event::Packet(Packet {
        name,
        arg0: words[1],
        arg1: words[2],
        data,
    })
}

fn random() -> [u8; 20] {
    let mut token = [0; 20];
    let mut source = std::fs::File::open("/dev/urandom").unwrap();
    source.read_exact(&mut token).unwrap();
    token
}

/// Whether the key, in the form Android keeps it, belongs to the one that signed the token. Only
/// the modulus is read here. The other numbers in it are checked against the real tool.
fn signed(key: &str, token: &[u8], signature: &[u8]) -> bool {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let key = engine.decode(key.split(' ').next().unwrap()).unwrap();
    assert_eq!(key.len(), 524);
    // The form that openssl reads: "an RSA key", and in it the two numbers.
    let mut der = vec![
        0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01,
        0x01, 0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00, 0x30, 0x82, 0x01, 0x0a, 0x02, 0x82,
        0x01, 0x01, 0x00,
    ];
    der.extend(key[8..264].iter().rev());
    der.extend([0x02, 0x03, 0x01, 0x00, 0x01]);

    let dir = folder("signature");
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let status = Command::new("openssl")
        .args(["pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-inkey"])
        .arg(write("key", &der))
        .arg("-in")
        .arg(write("token", token))
        .arg("-sigfile")
        .arg(write("signature", signature))
        .args(["-pkeyopt", "rsa_padding_mode:pkcs1"])
        .args(["-pkeyopt", "digest:sha1"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    status.success()
}
