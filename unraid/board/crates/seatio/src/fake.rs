//! A sway played by the tests, on the other end of a pair of sockets. For what a real one does only
//! with another graphics card, or never.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::seat::wait;
use crate::wire::receive;

pub(crate) fn message(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let size = 8 + 4 * words.len() as u32;
    let head = [object, size << 16 | u32::from(opcode)];
    head.iter()
        .chain(words)
        .flat_map(|w| w.to_ne_bytes())
        .collect()
}

/// A text as an argument: its length, and its bytes with a zero at the end, in whole words.
pub(crate) fn words(text: &str) -> Vec<u32> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    let size = bytes.len() as u32;
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let words = bytes
        .chunks(4)
        .map(|c| u32::from_ne_bytes(c.try_into().unwrap()));
    std::iter::once(size).chain(words).collect()
}

/// One picture that is asked for, and what comes of it.
#[derive(Clone, Debug)]
pub(crate) struct Scene {
    /// The four letters drm calls a pixel format by.
    pub format: &'static [u8; 4],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub upside_down: bool,
    pub end: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Ready,
    Failed,
    /// The screen goes and another one comes, so there is no picture.
    OtherScreen,
    NoScreen,
    Silence,
    /// Events without end that have nothing to do with it.
    Flood,
    /// Every buffer it gets makes it ask for one once more.
    Again,
    Error,
}

/// The colour of every point: another one than all its neighbours have.
pub(crate) fn colour(x: u32, y: u32) -> [u8; 3] {
    [x as u8, y as u8, (x * 7 + y * 13) as u8]
}

/// A pixel in memory, written after the comments in drm_fourcc.h and not after `scale.rs`.
fn pack(format: &[u8; 4], [r, g, b]: [u8; 3]) -> Vec<u8> {
    let [red, green, blue] = [r, g, b].map(u32::from);
    let ten = |c: u32| c << 2 | c >> 6;
    match format {
        // [31:0] x:R:G:B 8:8:8:8 little endian
        b"XR24" | b"AR24" => (0xff << 24 | red << 16 | green << 8 | blue)
            .to_le_bytes()
            .into(),
        // [31:0] x:B:G:R 8:8:8:8 little endian
        b"XB24" | b"AB24" => (0xff << 24 | blue << 16 | green << 8 | red)
            .to_le_bytes()
            .into(),
        // [23:0] R:G:B little endian
        b"RG24" => vec![b, g, r],
        // [23:0] B:G:R little endian
        b"BG24" => vec![r, g, b],
        // [31:0] x:R:G:B 2:10:10:10 little endian
        b"XR30" | b"AR30" => (3 << 30 | ten(red) << 20 | ten(green) << 10 | ten(blue))
            .to_le_bytes()
            .into(),
        // [31:0] x:B:G:R 2:10:10:10 little endian
        b"XB30" | b"AB30" => (3 << 30 | ten(blue) << 20 | ten(green) << 10 | ten(red))
            .to_le_bytes()
            .into(),
        _ => vec![0; 4],
    }
}

/// wl_shm has numbers of its own for the two formats everybody knows.
fn number(format: &[u8; 4]) -> u32 {
    match format {
        b"AR24" => 0,
        b"XR24" => 1,
        _ => u32::from_le_bytes(*format),
    }
}

enum Thing {
    Registry,
    Shm,
    Screencopy,
    Pool(File, u32),
    /// Where its pixels go, and its width, height, stride and format.
    Buffer(File, [u32; 4]),
    Frame(Scene),
    Other,
}

struct Fake {
    stream: UnixStream,
    input: Vec<u8>,
    files: VecDeque<OwnedFd>,
    things: HashMap<u32, Thing>,
    /// The version of the protocol for pictures.
    version: u32,
    screen: u32,
    scenes: VecDeque<Scene>,
    /// What it was asked that a test may want to know.
    seen: Vec<String>,
}

/// Plays these scenes one after the other. The thread returns what it saw when it is left alone.
pub(crate) fn sway(version: u32, scenes: Vec<Scene>) -> (UnixStream, JoinHandle<Vec<String>>) {
    let (stream, ours) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let fake = Fake {
        stream,
        input: Vec::new(),
        files: VecDeque::new(),
        things: HashMap::new(),
        version,
        screen: 3,
        scenes: scenes.into(),
        seen: Vec::new(),
    };
    (ours, std::thread::spawn(|| fake.play()))
}

impl Fake {
    fn play(mut self) -> Vec<String> {
        while let Some((object, opcode, body)) = self.request() {
            self.answer(object, opcode, &body);
        }
        self.seen
    }

    fn request(&mut self) -> Option<(u32, u16, Vec<u32>)> {
        loop {
            let words: Vec<u32> = self
                .input
                .as_chunks()
                .0
                .iter()
                .map(|word| u32::from_ne_bytes(*word))
                .collect();
            if let [object, head, rest @ ..] = &words[..] {
                let size = (head >> 16) as usize / 4 - 2;
                if let Some(body) = rest.get(..size) {
                    self.input.drain(..size * 4 + 8);
                    return Some((*object, *head as u16, body.to_vec()));
                }
            }
            wait(
                &self.stream,
                libc::POLLIN,
                Instant::now() + Duration::from_secs(20),
            )
            .unwrap();
            let mut bytes = [0; 4096];
            match receive(&self.stream, &mut bytes, &mut self.files) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.input.extend(&bytes[..n]),
            }
        }
    }

    fn say(&mut self, object: u32, opcode: u16, words: &[u32]) {
        // Whoever has enough hangs up.
        let _ = self.stream.write_all(&message(object, opcode, words));
    }

    fn global(&mut self, registry: u32, name: u32, interface: &str, version: u32) {
        let body = [&[name][..], &words(interface), &[version]].concat();
        self.say(registry, 0, &body);
    }

    fn registry(&self) -> u32 {
        let found = self
            .things
            .iter()
            .find(|(_, t)| matches!(t, Thing::Registry));
        *found.unwrap().0
    }

    fn gone(&mut self, object: u32) {
        self.things.remove(&object);
        self.say(1, 1, &[object]);
    }

    fn answer(&mut self, object: u32, opcode: u16, body: &[u32]) {
        if object == 1 {
            if opcode == 0 {
                self.say(body[0], 0, &[0]);
                self.say(1, 1, &[body[0]]);
            } else {
                self.things.insert(body[0], Thing::Registry);
                self.global(body[0], 1, "wl_shm", 1);
                self.global(body[0], 2, "zwlr_screencopy_manager_v1", self.version);
                self.global(body[0], 3, "wl_output", 4);
            }
            return;
        }
        match (
            self.things.get(&object).expect("an object nobody has"),
            opcode,
        ) {
            (Thing::Registry, 0) => {
                let thing = match body[0] {
                    1 => Thing::Shm,
                    2 => Thing::Screencopy,
                    screen => {
                        assert_eq!(screen, self.screen);
                        self.seen.push(format!("screen {screen}"));
                        Thing::Other
                    }
                };
                self.things.insert(body[body.len() - 1], thing);
            }
            (Thing::Shm, 0) => {
                let file = File::from(self.files.pop_front().expect("a pool without a file"));
                assert!(file.metadata().unwrap().len() >= body[1].into());
                self.things.insert(body[0], Thing::Pool(file, body[1]));
            }
            (Thing::Pool(file, size), 0) => {
                let [id, offset, width, height, stride, format] = body.try_into().unwrap();
                assert!(offset + height * stride <= *size);
                let file = file.try_clone().unwrap();
                self.seen.push(format!("buffer {width} {height} {stride}"));
                let shape = [width, height, stride, format];
                self.things.insert(id, Thing::Buffer(file, shape));
            }
            (Thing::Buffer(..), 0) => {
                self.seen.push("buffer gone".to_string());
                self.gone(object);
            }
            (Thing::Pool(..), 1) | (Thing::Frame(_), 1) => self.gone(object),
            (Thing::Screencopy, 0) => {
                assert_eq!(body[1], 1, "a picture without the pointer");
                let scene = self
                    .scenes
                    .pop_front()
                    .expect("more pictures than expected");
                self.offer(body[0], &scene);
                self.things.insert(body[0], Thing::Frame(scene));
            }
            (Thing::Frame(scene), 0) => {
                let scene = scene.clone();
                self.finish(object, body[0], &scene);
            }
            (_, opcode) => panic!("request {opcode} to an object that has none"),
        }
    }

    /// What a buffer for this picture has to be.
    fn offer(&mut self, frame: u32, scene: &Scene) {
        let shape = [
            number(scene.format),
            scene.width,
            scene.height,
            scene.stride,
        ];
        match scene.end {
            End::OtherScreen | End::NoScreen => {
                let registry = self.registry();
                self.say(registry, 1, &[self.screen]);
                self.screen += 1;
                if scene.end == End::OtherScreen {
                    self.global(registry, self.screen, "wl_output", 4);
                }
                self.say(frame, 3, &[]);
            }
            _ => {
                self.say(frame, 0, &shape);
                if self.version >= 3 {
                    self.say(frame, 5, &[u32::from_le_bytes(*b"XR24"), 1, 1]);
                    self.say(frame, 6, &[]);
                }
            }
        }
    }

    fn finish(&mut self, frame: u32, buffer: u32, scene: &Scene) {
        let Some(Thing::Buffer(file, shape)) = self.things.get(&buffer) else {
            panic!("a picture into something that is no buffer");
        };
        let asked = [
            scene.width,
            scene.height,
            scene.stride,
            number(scene.format),
        ];
        assert_eq!(*shape, asked, "sway ends the connection for this");
        match scene.end {
            End::Failed => self.say(frame, 3, &[]),
            End::Silence => {}
            End::Flood => {
                let one = message(frame, 4, &[0; 4]).repeat(1000);
                while self.stream.write_all(&one).is_ok() {}
            }
            End::Again => {
                self.seen.push("copy again".to_string());
                self.offer(frame, scene);
            }
            End::Error => {
                let body = [&[frame, 2][..], &words("invalid buffer")].concat();
                self.say(1, 0, &body);
            }
            _ => {
                for y in 0..scene.height {
                    let row: Vec<u8> = (0..scene.width)
                        .flat_map(|x| pack(scene.format, colour(x, y)))
                        .collect();
                    let place = if scene.upside_down {
                        scene.height - 1 - y
                    } else {
                        y
                    };
                    file.write_all_at(&row, u64::from(place) * u64::from(scene.stride))
                        .unwrap();
                }
                self.say(frame, 1, &[scene.upside_down.into()]);
                self.say(frame, 4, &[0, 0, scene.width, scene.height]);
                self.say(frame, 2, &[0, 1, 2]);
            }
        }
    }
}
