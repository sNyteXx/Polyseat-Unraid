//! A pointer and a keyboard in the seat, for somebody with a phone in their hand.
//!
//! The pointer is there from the start, and the keyboard too if the seat has none: gamescope passes
//! the movement of a pointer it holds on to a game only while it has the keyboard. Beside another
//! keyboard ours is made with the first key.
//!
//! It is made carefully. sway gives a seat that has lost its keyboard the next one that is made, at
//! once, whether that one has a keymap or not, and tells every program about it. MangoHud, which
//! runs inside games, reads the empty keymap it is told of and takes the game down with it
//! (docs/architecture.md, the zero length keymap). There are three cases, told apart by asking sway
//! for a keyboard as any other program would:
//!
//! 1. The seat has no keyboard at all. Then no program has one either, and none can ask for one
//!    between two requests that reach sway in one piece. So making ours and its keymap go out in
//!    one write.
//! 2. Some keyboard is in use. Ours stays in the background until its first key, and has its keymap
//!    long before.
//! 3. There are keyboards, but none is in use, because the last one that was is gone. Here ours
//!    would be handed out empty, whatever we do. sway is made to go back to one of the others
//!    first, which turns this into the second case. Without one to go back to there is no keyboard,
//!    and an error instead.
//!
//! What is left is a keyboard that is unplugged between that question and the request after it.

use std::io::{self, Error, ErrorKind};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use crate::keymap::{self, Keymap, Stroke};
use crate::seat::{PATIENCE, Seat};
use crate::wire::{Arg, Event, Kind, Wire, memory_file};

/// The keys that can be pressed by name, and their numbers in Linux's input-event-codes.h. A key
/// has this number wherever its letters are, and gamescope passes on nothing else.
const KEYS: [(&str, u32); 39] = [
    ("Escape", 1),
    ("Backspace", 14),
    ("Tab", 15),
    ("Enter", 28),
    ("Ctrl", CTRL),
    ("Shift", SHIFT),
    ("Alt", ALT),
    ("Space", 57),
    ("F1", 59),
    ("F2", 60),
    ("F3", 61),
    ("F4", 62),
    ("F5", 63),
    ("F6", 64),
    ("F7", 65),
    ("F8", 66),
    ("F9", 67),
    ("F10", 68),
    ("F11", 87),
    ("F12", 88),
    ("AltGr", ALT_GR),
    ("Home", 102),
    ("Up", 103),
    ("PageUp", 104),
    ("Left", 105),
    ("Right", 106),
    ("End", 107),
    ("Down", 108),
    ("PageDown", 109),
    ("Delete", 111),
    ("Super", SUPER),
    // What a browser calls some of them.
    ("Control", CTRL),
    ("AltGraph", ALT_GR),
    ("Meta", SUPER),
    ("ArrowUp", 103),
    ("ArrowDown", 108),
    ("ArrowLeft", 105),
    ("ArrowRight", 106),
    (" ", 57),
];

const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
const ALT_GR: u32 = 100;
const SUPER: u32 = 125;

/// What sway says a seat has.
const POINTER: u32 = 1;
const KEYBOARD: u32 = 2;

/// What one notch of a wheel is worth, here and in sway.
const NOTCH: f64 = 15.0;

/// Faster than anybody types and slow enough for a program that looks once per millisecond.
const PAUSE: Duration = Duration::from_millis(4);

/// Until every program has taken up the first pointer or keyboard the seat has. What comes earlier
/// is lost on it.
const SETTLE: Duration = Duration::from_millis(150);

/// Whoever uses the pointer again after such a pause has begun something new.
const REST: Duration = Duration::from_millis(250);

/// Some fifteen seconds of typing. Whoever has more to say can say it in parts.
const LONGEST: usize = 2000;

/// The number of a key by its name: Escape, Enter, Tab, Backspace, Delete, Up, Down, Left, Right,
/// Home, End, PageUp, PageDown, F1 to F12, Space, Shift, Ctrl, Alt, AltGr and Super. The names a
/// browser has for them work too. None for every other key: letters are typed with
/// [`Remote::text`], which knows where they are.
pub fn key_code(name: &str) -> Option<u32> {
    KEYS.iter().find(|(n, _)| *n == name).map(|(_, code)| *code)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    fn code(self) -> u32 {
        match self {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        }
    }
}

/// A pointer and a keyboard of our own in the seat.
///
/// Whatever is held is let go when this is dropped, so keep it for as long as somebody may hold a
/// key. Two kinds of errors leave it as it was: `InvalidInput` is about what was asked for, and
/// `Unsupported` means that there can be no keyboard for now, while the pointer works. After any
/// other one it is of no use any more: drop it and connect again.
pub struct Remote {
    seat: Seat,
    wire: Wire,
    /// sway's word for the one who sits there: what pointers and keyboards belong to.
    sitter: u32,
    pointer: u32,
    /// When it was last used.
    used: Option<Instant>,
    buttons: Vec<Button>,
    /// Scrolled, but not yet a whole notch. Down and right.
    wheel: [f64; 2],
    /// Whether the seat has a pointer and a keyboard, ours included.
    has: u32,
    keyboard: Option<Keyboard>,
}

struct Keyboard {
    object: u32,
    /// Without one keys work, but no text.
    keymap: Option<Keymap>,
    /// What [`Remote::key`] holds down, in that order.
    held: Vec<u32>,
    /// The modifiers sway was told of last.
    modifiers: u32,
}

/// What the seat has for a keyboard.
enum Found {
    None,
    /// There are some, but none is in use.
    Orphaned,
    /// The one in use has no keymap, or nothing that could be one.
    Bare,
    Keymap(String),
}

impl Remote {
    /// Takes 0.2 seconds if the seat has no other pointer or keyboard.
    pub fn connect(seat: &Seat) -> io::Result<Remote> {
        let mut remote = Remote::open(seat)?;
        let (pointer, keyboard) = (remote.has & POINTER != 0, remote.has & KEYBOARD != 0);
        remote.make_pointer()?;
        if !keyboard {
            match remote.make_keyboard() {
                Ok(keyboard) => remote.keyboard = Some(keyboard),
                // The pointer is of use without one, and the first key will tell why there is none.
                Err(e) if e.kind() == ErrorKind::Unsupported => {}
                Err(e) => return Err(e),
            }
        } else if !pointer {
            std::thread::sleep(SETTLE);
        }
        Ok(remote)
    }

    fn open(seat: &Seat) -> io::Result<Remote> {
        let deadline = Instant::now() + PATIENCE;
        let mut wire = Wire::connect(seat, deadline)?;
        let sitter = wire.bind("wl_seat", 5, Kind::Seat)?;
        let mut remote = Remote {
            seat: seat.clone(),
            wire,
            sitter,
            pointer: 0,
            used: None,
            buttons: Vec::new(),
            wheel: [0.0; 2],
            has: 0,
            keyboard: None,
        };
        remote.settle(deadline)?;
        Ok(remote)
    }

    fn make_pointer(&mut self) -> io::Result<()> {
        let manager = self
            .wire
            .bind("zwlr_virtual_pointer_manager_v1", 1, Kind::PointerManager)?;
        self.pointer = self.wire.create(Kind::Pointer);
        self.wire.request(
            manager,
            0,
            &[Arg::Uint(self.sitter), Arg::Uint(self.pointer)],
        );
        self.settle(Instant::now() + PATIENCE)
    }

    /// Has sway let the pointer into the window under it, whenever somebody begins to use it.
    ///
    /// sway does so when it lays out the windows, and does not wait long for one that is slow to fill
    /// the screen, as a game that starts. The pointer then stands beside it and stays outside when it
    /// has grown: a finger that taps without moving loses its click, and a game that holds the
    /// pointer gets no movement until somebody has clicked.
    fn begin(&mut self) {
        if self.used.is_none_or(|used| used.elapsed() > REST) {
            // Everywhere else the pointer works without this. If sway is gone, flushing will tell.
            let _ = self.seat.wake_pointer();
        }
        self.used = Some(Instant::now());
    }

    /// Moves the pointer by so many pixels. A game that holds the pointer gets the movement alone.
    pub fn motion(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        self.begin();
        let far = |d: f64| {
            if d.is_finite() {
                d.clamp(-10_000.0, 10_000.0)
            } else {
                0.0
            }
        };
        self.wire.request(
            self.pointer,
            0,
            &[Arg::Uint(now()), Arg::Fixed(far(dx)), Arg::Fixed(far(dy))],
        );
        self.frame();
        self.flush()
    }

    pub fn button(&mut self, button: Button, down: bool) -> io::Result<()> {
        if self.buttons.contains(&button) != down {
            if down {
                self.begin();
                self.buttons.push(button);
            } else {
                self.buttons.retain(|b| *b != button);
            }
            self.wire.request(
                self.pointer,
                2,
                &[
                    Arg::Uint(now()),
                    Arg::Uint(button.code()),
                    Arg::Uint(down.into()),
                ],
            );
            self.frame();
        }
        self.flush()
    }

    /// Turns the wheel: 15 is one notch, down and right are positive.
    ///
    /// Only whole notches leave here, and what is left over counts for the next call. gamescope and
    /// the X11 programs behind it know nothing smaller.
    pub fn scroll(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        for (axis, turn) in [dy, dx].into_iter().enumerate() {
            let notches = notches(&mut self.wheel[axis], turn);
            if notches != 0 {
                self.begin();
                // The source and the number of notches have to arrive in the same frame.
                self.wire.request(self.pointer, 5, &[Arg::Uint(0)]);
                let way = Arg::Fixed(f64::from(notches) * NOTCH);
                self.wire.request(
                    self.pointer,
                    7,
                    &[
                        Arg::Uint(now()),
                        Arg::Uint(axis as u32),
                        way,
                        Arg::Int(notches),
                    ],
                );
                self.frame();
            }
        }
        self.flush()
    }

    /// Presses or releases one of the keys [`key_code`] knows.
    ///
    /// Give a game some thirty milliseconds between the two: many look at their keys once per
    /// frame.
    pub fn key(&mut self, evdev: u32, down: bool) -> io::Result<()> {
        if !KEYS.iter().any(|(_, code)| *code == evdev) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("key {evdev} is none of those that can be pressed"),
            ));
        }
        if self.keyboard.is_none() {
            if !down {
                return self.flush();
            }
            self.keyboard = Some(self.make_keyboard()?);
        }
        self.press(evdev, down);
        self.flush()
    }

    /// Types a text into whatever has the focus, and returns the characters the seat's keyboard has
    /// no key for, each once. Those are left out.
    ///
    /// What [`Remote::key`] holds down stays down, as under somebody's other hand: "c" is Ctrl+C
    /// while Ctrl is held, and "C" while Shift is. "C" with Ctrl held is Ctrl+Shift+C.
    ///
    /// Takes about nine milliseconds for each character. At most 2000 at once.
    pub fn text(&mut self, text: &str) -> io::Result<Vec<char>> {
        if text.chars().count() > LONGEST {
            let why = format!("more than {LONGEST} characters are too many at once");
            return Err(Error::new(ErrorKind::InvalidInput, why));
        }
        if text.is_empty() {
            return Ok(Vec::new());
        }
        if self.keyboard.is_none() {
            self.keyboard = Some(self.make_keyboard()?);
        }
        let Some(keymap) = self.keyboard.as_mut().and_then(|k| k.keymap.take()) else {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "the seat's keyboard has no layout that text can be typed with",
            ));
        };
        let missing = self.type_out(&keymap, &text.replace("\r\n", "\n"));
        if let Some(keyboard) = &mut self.keyboard {
            keyboard.keymap = Some(keymap);
        }
        missing
    }

    fn type_out(&mut self, keymap: &Keymap, text: &str) -> io::Result<Vec<char>> {
        let level3 = keymap.level3.map(|(code, _)| code);
        let shift = self.holds(SHIFT);
        let third = level3.is_some_and(|code| self.holds(code));
        let mut missing = Vec::new();
        for c in text.chars() {
            let Some((first, second)) = keymap.strokes(if c == '\r' { '\n' } else { c }) else {
                if !missing.contains(&c) {
                    missing.push(c);
                }
                continue;
            };
            let letter = match second {
                Some(second) => {
                    // An accent is a key of its own, and with Shift another accent. What is held is
                    // meant for the letter.
                    self.stroke(first, level3)?;
                    second
                }
                None => first,
            };
            let letter = Stroke {
                shift: letter.shift || shift,
                level3: letter.level3 || third,
                ..letter
            };
            self.stroke(letter, level3)?;
        }
        self.press(SHIFT, shift);
        if let Some(level3) = level3 {
            self.press(level3, third);
        }
        self.settle(Instant::now() + PATIENCE)?;
        Ok(missing)
    }

    fn stroke(&mut self, stroke: Stroke, level3: Option<u32>) -> io::Result<()> {
        // Held over from the last character if that is right for this one too.
        self.press(SHIFT, stroke.shift);
        if let Some(level3) = level3 {
            self.press(level3, stroke.level3);
        }
        // Space, Enter and Tab may be down already, and could not be pressed then.
        self.press(stroke.code, false);
        for down in [true, false] {
            self.press(stroke.code, down);
            self.flush()?;
            std::thread::sleep(PAUSE);
        }
        Ok(())
    }

    fn holds(&self, code: u32) -> bool {
        self.keyboard
            .as_ref()
            .is_some_and(|k| k.held.contains(&code))
    }

    /// Lets go of everything that is held, and returns when sway has done so.
    pub fn release(&mut self) -> io::Result<()> {
        for button in std::mem::take(&mut self.buttons) {
            self.wire.request(
                self.pointer,
                2,
                &[Arg::Uint(now()), Arg::Uint(button.code()), Arg::Uint(0)],
            );
            self.frame();
        }
        let held = self
            .keyboard
            .as_ref()
            .map(|k| k.held.clone())
            .unwrap_or_default();
        for code in held.into_iter().rev() {
            self.press(code, false);
        }
        self.wheel = [0.0; 2];
        self.settle(Instant::now() + PATIENCE)
    }

    /// Writes down a key and what it does to the modifiers. No program could tell from the key
    /// alone that Shift is held: sway leaves that to whoever has the virtual keyboard.
    fn press(&mut self, code: u32, down: bool) {
        let Some(keyboard) = &mut self.keyboard else {
            return;
        };
        if keyboard.held.contains(&code) == down {
            return;
        }
        if down {
            keyboard.held.push(code);
        } else {
            keyboard.held.retain(|c| *c != code);
        }
        self.wire.request(
            keyboard.object,
            1,
            &[Arg::Uint(now()), Arg::Uint(code), Arg::Uint(down.into())],
        );
        let level3 = keyboard
            .keymap
            .as_ref()
            .map_or(Some((ALT_GR, keymap::LEVEL3)), |k| k.level3);
        let modifiers = keyboard
            .held
            .iter()
            .fold(0, |bits, code| bits | bit(*code, level3));
        if modifiers != keyboard.modifiers {
            keyboard.modifiers = modifiers;
            self.tell(modifiers);
        }
    }

    fn tell(&mut self, modifiers: u32) {
        if let Some(keyboard) = &self.keyboard {
            let args = [
                Arg::Uint(modifiers),
                Arg::Uint(0),
                Arg::Uint(0),
                Arg::Uint(0),
            ];
            self.wire.request(keyboard.object, 2, &args);
        }
    }

    fn frame(&mut self) {
        self.wire.request(self.pointer, 4, &[]);
    }

    fn flush(&mut self) -> io::Result<()> {
        self.wire.flush(Instant::now() + PATIENCE)?;
        while let Some(event) = self.wire.next(None)? {
            self.note(event)?;
        }
        Ok(())
    }

    fn settle(&mut self, deadline: Instant) -> io::Result<()> {
        for event in self.wire.roundtrip(deadline)? {
            self.note(event)?;
        }
        Ok(())
    }

    fn note(&mut self, mut event: Event) -> io::Result<()> {
        if event.kind == Kind::Seat && event.opcode == 0 {
            self.has = event.uint()?;
        }
        Ok(())
    }

    /// Asks for a keyboard as every program does, and gives it back at once.
    fn look(&mut self, deadline: Instant) -> io::Result<Found> {
        self.settle(deadline)?;
        if self.has & KEYBOARD == 0 {
            return Ok(Found::None);
        }
        let keyboard = self.wire.create(Kind::Keyboard);
        self.wire.request(self.sitter, 1, &[Arg::Uint(keyboard)]);
        // sway sends the keymap of the keyboard in use together with the new object.
        let mut found = Found::Orphaned;
        for mut event in self.wire.roundtrip(deadline)? {
            if event.object != keyboard {
                self.note(event)?;
            } else if event.opcode == 0 {
                let (format, size) = (event.uint()?, event.uint()?);
                let text = event
                    .file
                    .filter(|_| format == 1)
                    .and_then(|file| read_keymap(&file, size).ok());
                found = text.map_or(Found::Bare, Found::Keymap);
            }
        }
        self.wire.request(keyboard, 0, &[]);
        self.wire.forget(keyboard);
        Ok(found)
    }

    fn make_keyboard(&mut self) -> io::Result<Keyboard> {
        let deadline = Instant::now() + PATIENCE;
        let mut found = self.look(deadline)?;
        if matches!(found, Found::Orphaned) && self.seat.wake_keyboard()? {
            found = self.look(deadline)?;
        }
        if matches!(found, Found::Orphaned) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "the seat has lost its keyboard, and a new one now could crash a running game: \
                 press a key on the seat's own keyboard and try again",
            ));
        }
        if let Found::Keymap(text) = &found
            && let Some(keymap) = Keymap::parse(text)
        {
            // The same keymap as the keyboard in use: a program that hears from both in turn sees
            // no difference.
            let object = self.create_keyboard(text, deadline)?;
            return Ok(Keyboard {
                object,
                keymap: Some(keymap),
                held: Vec::new(),
                modifiers: 0,
            });
        }

        let variable = |name| self.seat.variable(name).unwrap_or_default();
        let text = keymap::for_layout(
            &variable("XKB_DEFAULT_LAYOUT"),
            &variable("XKB_DEFAULT_VARIANT"),
        );
        let object = match self.create_keyboard(&text, deadline) {
            Ok(object) => object,
            Err(e) if e.kind() == ErrorKind::ConnectionAborted => {
                // sway has no such layout, and says so by hanging up. Nobody else noticed anything,
                // but the pointer went with the connection.
                let mut new = Remote::open(&self.seat)?;
                std::mem::swap(&mut self.wire, &mut new.wire);
                self.sitter = new.sitter;
                self.make_pointer()?;
                std::thread::sleep(SETTLE);
                self.create_keyboard(&keymap::for_layout("us", ""), deadline)?
            }
            Err(e) => return Err(e),
        };
        let mut keyboard = Keyboard {
            object,
            keymap: None,
            held: Vec::new(),
            modifiers: 0,
        };
        if !matches!(found, Found::None) {
            // Shift and nothing with it, seen by nobody, makes ours the one in use, so that sway
            // can be asked what it made of the layout.
            for modifiers in [keymap::SHIFT, 0] {
                let args = [
                    Arg::Uint(modifiers),
                    Arg::Uint(0),
                    Arg::Uint(0),
                    Arg::Uint(0),
                ];
                self.wire.request(object, 2, &args);
            }
        }
        if let Found::Keymap(text) = self.look(deadline)? {
            keyboard.keymap = Keymap::parse(&text);
        }
        if matches!(found, Found::None) {
            std::thread::sleep(SETTLE);
        }
        Ok(keyboard)
    }

    fn create_keyboard(&mut self, keymap: &str, deadline: Instant) -> io::Result<u32> {
        let manager =
            self.wire
                .bind("zwp_virtual_keyboard_manager_v1", 1, Kind::KeyboardManager)?;
        let size = keymap.len() as u32 + 1;
        let file = memory_file(keymap.as_bytes(), size.into())?;
        // Nothing may be on its way to sway any more: what follows has to fit into one read there.
        self.settle(deadline)?;
        let keyboard = self.wire.create(Kind::VirtualKeyboard);
        self.wire
            .request(manager, 0, &[Arg::Uint(self.sitter), Arg::Uint(keyboard)]);
        self.wire.attach(file);
        self.wire
            .request(keyboard, 0, &[Arg::Uint(1), Arg::Uint(size)]);
        self.settle(deadline)?;
        Ok(keyboard)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        // sway forgets what it has not read yet when a connection ends, so the goodbye is waited
        // for.
        let _ = self.release();
        if let Some(keyboard) = self.keyboard.take() {
            self.wire.request(keyboard.object, 3, &[]);
            self.wire.forget(keyboard.object);
            // If ours was the last one in use, the seat is left without: the third case above, for
            // whoever comes next.
            if self.settle(Instant::now() + PATIENCE).is_ok() {
                let _ = self.seat.wake_keyboard();
            }
        }
    }
}

/// The modifier a held key stands for.
fn bit(code: u32, level3: Option<(u32, u32)>) -> u32 {
    match (code, level3) {
        (code, Some((key, bit))) if code == key => bit,
        (SHIFT, _) => keymap::SHIFT,
        (CTRL, _) => keymap::CONTROL,
        // On a keyboard without a third symbol the right Alt is just that.
        (ALT | ALT_GR, _) => keymap::ALT,
        (SUPER, _) => keymap::SUPER,
        _ => 0,
    }
}

/// Adds a turn of the wheel to what is left of the last one, and takes out the whole notches.
fn notches(wheel: &mut f64, turn: f64) -> i32 {
    if !turn.is_finite() {
        return 0;
    }
    // Turning back starts from the middle: nobody feels half a notch of resistance.
    if turn * *wheel < 0.0 {
        *wheel = 0.0;
    }
    *wheel += turn.clamp(-50.0 * NOTCH, 50.0 * NOTCH);
    let whole = (*wheel / NOTCH).trunc();
    *wheel -= whole * NOTCH;
    whole as i32
}

fn read_keymap(file: &OwnedFd, size: u32) -> io::Result<String> {
    // Only memory answers this. Anything else could make the read below wait.
    // SAFETY: fcntl without an argument.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) } == -1 {
        return Err(Error::last_os_error());
    }
    if size > 1 << 20 {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "a keymap of more than a megabyte",
        ));
    }
    let mut text = vec![0; size as usize];
    std::fs::File::from(file.try_clone()?).read_exact_at(&mut text, 0)?;
    text.truncate(text.iter().position(|b| *b == 0).unwrap_or(text.len()));
    String::from_utf8(text).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

/// Milliseconds since the host was started, the clock of every input event.
fn now() -> u32 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the structure is filled in; this clock always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut time) };
    (time.tv_sec as u64 * 1000 + time.tv_nsec as u64 / 1_000_000) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_by_name() {
        for (name, code) in [
            ("Escape", 1),
            ("Enter", 28),
            ("F10", 68),
            ("F11", 87),
            ("Up", 103),
            ("ArrowUp", 103),
            ("Super", 125),
            ("AltGr", 100),
        ] {
            assert_eq!(key_code(name), Some(code), "{name}");
        }
        for name in ["", "a", "escape", "Power", "F13", "SysRq", "28"] {
            assert_eq!(key_code(name), None, "{name}");
        }
    }

    #[test]
    fn only_whole_notches() {
        let mut wheel = 0.0;
        assert_eq!(
            [4.0, 4.0, 4.0, 4.0, 14.0].map(|turn| notches(&mut wheel, turn)),
            [0, 0, 0, 1, 1]
        );
        assert_eq!(wheel, 0.0);
        assert_eq!(
            [14.0, -14.0, -1.0].map(|turn| notches(&mut wheel, turn)),
            [0, 0, -1]
        );
        assert_eq!(
            [45.0, f64::NAN, f64::INFINITY, 1e300].map(|turn| notches(&mut wheel, turn)),
            [3, 0, 0, 50]
        );
    }

    #[test]
    fn modifiers_of_keys() {
        let german = Some((ALT_GR, 0x80));
        assert_eq!(
            [SHIFT, CTRL, ALT, ALT_GR, SUPER, 28].map(|code| bit(code, german)),
            [1, 4, 8, 0x80, 0x40, 0]
        );
        assert_eq!(bit(ALT_GR, None), 8);
        // A layout that puts the third symbol on another key.
        assert_eq!(
            [58, ALT_GR].map(|code| bit(code, Some((58, 0x20)))),
            [0x20, 8]
        );
    }

    #[test]
    fn a_keymap_is_read_from_memory_only() {
        let text = "xkb_keymap { }";
        let file = memory_file(text.as_bytes(), text.len() as u64 + 1).unwrap();
        assert_eq!(read_keymap(&file, text.len() as u32 + 1).unwrap(), text);
        // A size that is not true, a size nobody needs, and files that are something else.
        assert!(read_keymap(&file, 5000).is_err());
        assert!(read_keymap(&file, u32::MAX).is_err());
        assert!(read_keymap(&std::fs::File::open("/dev/null").unwrap().into(), 10).is_err());
        let (reader, _writer) = std::io::pipe().unwrap();
        assert!(read_keymap(&reader.into(), 10).is_err());
    }
}
