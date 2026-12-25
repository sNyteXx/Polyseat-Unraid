//! This crate against a real sway. Made to be run by tests/seatio/run.sh, in its container, where
//! this program is root on the host and the seat has its own users, processes, files and network.
//!
//! What arrives in the seat is told by programs that share no code with this crate: the witness of
//! tests/seatio, foot, xterm and djpeg.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use seatio::{
    Button, Camera, Drawn, Ended, Kind, Node, Output, Paths, Recorder, Remote, Seat, Timing,
    Window, holders, key_code,
};

const CGROUP: &str = "/cg/polyseat";
const PAYLOAD: &str = "/cg/polyseat/daemon/lxc.payload.seat1";
const SETTINGS: &str = "/home/player/.config/MangoHud/MangoHud.conf";
const SOON: Duration = Duration::from_secs(5);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Asks again until there is an answer.
fn until<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(answer) = ask() {
            return answer;
        }
        assert!(start.elapsed() < SOON, "waited in vain for {what}");
        sleep(ms(10));
    }
}

fn paths() -> Paths {
    Paths {
        root: "/".into(),
        cgroup: CGROUP.into(),
    }
}

/// The seat. Every test has one to itself, just started.
fn seat() -> Seat {
    until("the seat", || Seat::find(&paths(), "seat1").unwrap())
}

fn read(seat: &Seat, path: &str) -> String {
    let mut bytes = Vec::new();
    if let Ok(mut file) = seat.open(path) {
        file.read_to_end(&mut bytes).unwrap();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// One word for a shell, whatever is in it. The service quotes the names of games the same way.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Writes a file as the player would. This side cannot: root of the host is nobody in the seat.
fn write(seat: &Seat, path: &str, text: &str) {
    let text_quoted = quoted(text);
    seat.exec(&format!(
        "mkdir -p $(dirname {path}); printf %s {text_quoted} > {path}"
    ))
    .unwrap();
    until(path, || (read(seat, path) == text).then_some(()));
}

/// A program in the seat that writes down what it sees.
struct Log<'a> {
    seat: &'a Seat,
    path: String,
    /// How much of it earlier questions were about.
    seen: usize,
}

impl<'a> Log<'a> {
    fn of(seat: &'a Seat, name: &str, command: &str) -> Log<'a> {
        let path = format!("/tmp/{name}.log");
        seat.exec(&format!("exec {command} > {path} 2>&1")).unwrap();
        let mut log = Log {
            seat,
            path,
            seen: 0,
        };
        log.wait("ready");
        log
    }

    fn all(&self) -> String {
        read(self.seat, &self.path)
    }

    /// Everything since the last question.
    fn news(&mut self) -> Vec<String> {
        let all = self.all();
        let news = all.get(self.seen..).unwrap_or_default();
        let whole = news.rfind('\n').map_or(0, |n| n + 1);
        self.seen += whole;
        news[..whole].lines().map(str::to_string).collect()
    }

    /// Waits for a line that begins like this, and returns all up to it.
    fn wait(&mut self, line: &str) -> Vec<String> {
        let start = Instant::now();
        let mut lines: Vec<String> = Vec::new();
        while !lines.iter().any(|l| l.starts_with(line)) {
            assert!(
                start.elapsed() < SOON,
                "waited in vain for {line:?} in {}, which says {:?}",
                self.path,
                self.all()
            );
            sleep(ms(10));
            lines.extend(self.news());
        }
        lines
    }

    /// Everything until nothing new comes any more, also on a machine that is busy.
    fn rest(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        loop {
            sleep(ms(250));
            let news = self.news();
            if news.is_empty() {
                return lines;
            }
            lines.extend(news);
        }
    }
}

fn window(seat: &Seat, app: &str) -> Window {
    until(app, || {
        seat.windows().unwrap().into_iter().find(|w| w.app == app)
    })
}

/// Has a witness show a window and waits until it fills the screen.
fn show<'a>(seat: &'a Seat, app: &str) -> (Log<'a>, Window) {
    let mut log = Log::of(seat, app, &format!("witness window {app}"));
    let window = until("the focus", || {
        Some(window(seat, app)).filter(|w| w.focused)
    });
    log.rest();
    (log, window)
}

fn only(lines: &[String], what: &str) -> Vec<String> {
    lines
        .iter()
        .filter(|l| l.starts_with(what))
        .cloned()
        .collect()
}

// ---- windows

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_seat_is_found_by_its_cgroup() {
    let seat = seat();
    assert_eq!((seat.name.as_str(), seat.uid), ("seat1", 1000));
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{}/comm", seat.pid)).unwrap(),
        "sway\n"
    );
    assert!(seat.alive());
    // Another seat, in which something calls itself sway without being one.
    let fake = "/tmp/sway";
    std::fs::copy("/usr/bin/sleep", fake).unwrap();
    let mut child = Command::new(fake).arg("60").spawn().unwrap();
    std::fs::write(
        format!("{CGROUP}/daemon/lxc.payload.seat2/cgroup.procs"),
        child.id().to_string(),
    )
    .unwrap();
    assert!(Seat::find(&paths(), "seat2").unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(Seat::find(&paths(), "seat3").unwrap().is_none());
    // The same seat below some other cgroup is not looked for.
    let elsewhere = Paths {
        cgroup: "/cg/other".into(),
        ..paths()
    };
    assert!(Seat::find(&elsewhere, "seat1").unwrap().is_none());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn windows_come_to_the_front_and_go() {
    let seat = seat();
    let (_, red) = show(&seat, "red");
    assert_eq!(
        (red.workspace, red.title.as_str(), red.visible),
        (1, "red", true)
    );
    // Its place is the second workspace, as in a real seat, and nobody sees it there yet.
    let mut scope = Log::of(&seat, "gamescope", "witness window gamescope");
    let game = window(&seat, "gamescope");
    assert_eq!(
        (game.workspace, game.visible, game.focused),
        (2, false, false)
    );
    seat.focus(game.id).unwrap();
    let game = window(&seat, "gamescope");
    assert_eq!(
        (game.workspace, game.visible, game.focused),
        (2, true, true)
    );
    let red_now = window(&seat, "red");
    assert_eq!(
        red_now,
        Window {
            focused: false,
            visible: false,
            ..red.clone()
        }
    );

    seat.focus(red.id).unwrap();
    assert_eq!(window(&seat, "red"), red);
    let game_now = window(&seat, "gamescope");
    assert_eq!((game_now.visible, game_now.focused), (false, false));
    seat.focus(game.id).unwrap();
    assert!(window(&seat, "gamescope").focused);

    // An X11 window has a class instead of an app_id.
    seat.exec("exec xterm -T 'an old one' -e sleep 60").unwrap();
    let xterm = window(&seat, "XTerm");
    assert_eq!(xterm.title, "an old one");
    seat.close(xterm.id).unwrap();

    seat.close(game.id).unwrap();
    scope.wait("close");
    until("the end of the window", || {
        (seat.windows().unwrap().len() == 1).then_some(())
    });
    for gone in [seat.close(game.id), seat.focus(game.id), seat.focus(-1)] {
        assert_eq!(gone.unwrap_err().kind(), ErrorKind::NotFound);
    }
    assert_eq!(window(&seat, "red").pid, red.pid);
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn windows_go_behind_each_other() {
    let seat = seat();
    let see = || {
        let mut all = seat.windows().unwrap();
        all.sort_by_key(|w| w.id);
        let short = all.into_iter().map(|w| (w.app, w.visible, w.beside));
        short.collect::<Vec<_>>()
    };
    let is = |app: &str, visible, beside| (app.to_string(), visible, beside);
    let (_red, red) = show(&seat, "red");
    let (_blue, blue) = show(&seat, "blue");
    assert_eq!(see(), [is("red", true, true), is("blue", true, true)]);
    seat.tabs(red.id).unwrap();
    assert_eq!(see(), [is("red", false, false), is("blue", true, false)]);
    // The next one becomes a tab by itself, and they all still come to the front.
    let (_green, green) = show(&seat, "green");
    let last = is("green", true, false);
    assert_eq!(see()[1..], [is("blue", false, false), last]);
    seat.focus(red.id).unwrap();
    assert!(window(&seat, "red").visible && !window(&seat, "green").visible);
    // With the last of them the workspace forgets it.
    for old in [red.id, blue.id, green.id] {
        seat.close(old).unwrap();
    }
    until("an empty workspace", || {
        seat.windows().unwrap().is_empty().then_some(())
    });
    let (_new, new) = show(&seat, "new");
    assert!(new.beside);
    assert_eq!(seat.tabs(red.id).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn commands_arrive_as_they_are() {
    let seat = seat();
    let all: String = (1..0x180).filter_map(char::from_u32).collect();
    let say_all = format!("printf %s {}", quoted(&all));
    for (n, (command, output)) in [
        // What means something to sway: separators, criteria, comments, its own variables, quotes.
        ("echo one; echo two, three", "one\ntwo, three\n"),
        ("echo [con_id=1] '#x' $((1 + 2))", "[con_id=1] #x 3\n"),
        (
            r#"echo "a  b" 'c "d"' "it's" $HOME '$term' \$term $term"#,
            "a  b c \"d\" it's /home/player $term $term\n",
        ),
        ("echo one \\\n two\necho three", "one two\nthree\n"),
        (&say_all, &all),
        ("id -u", "1000\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let log = format!("/tmp/{n}.log");
        seat.exec(&format!("{{ {command}\n}} > {log}; echo done >> {log}"))
            .unwrap();
        let text = until(command, || {
            Some(read(&seat, &log)).filter(|t| t.ends_with("done\n"))
        });
        assert_eq!(text, format!("{output}done\n"), "{command}");
    }
}

/// The line the service starts a game with, and a stand-in that writes down what it was given.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_game_is_started_under_its_name() {
    let seat = seat();
    let game = "/usr/local/bin/polyseat-game";
    let script = r#"#!/bin/sh
printf '%s|' "$SUNSHINE_APP_NAME" "$SUNSHINE_CLIENT_FPS" "$@" > /tmp/part.log
mv /tmp/part.log /tmp/game.log
"#;
    std::fs::write(game, script).unwrap();
    std::fs::set_permissions(game, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    for (line, given) in [
        (
            r"SUNSHINE_APP_NAME='It'\''s (a) game' SUNSHINE_CLIENT_FPS='120' setsid /usr/local/bin/polyseat-game run foo".to_string(),
            "It's (a) game|120|run|foo|",
        ),
        (
            format!(
                "SUNSHINE_APP_NAME={} SUNSHINE_CLIENT_FPS='60' setsid {game} run 'a b'",
                quoted(r#"Tom; "Jerry", $HOME & `co` \ 100% ä"#)
            ),
            r#"Tom; "Jerry", $HOME & `co` \ 100% ä|60|run|a b|"#,
        ),
    ] {
        seat.exec(&line).unwrap();
        until(&line, || (read(&seat, "/tmp/game.log") == given).then_some(()));
    }
}

// ---- pointer

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_pointer_moves_clicks_and_scrolls() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut remote = Remote::connect(&seat).unwrap();
    // Into the corner first: then it is known where it is.
    remote.motion(-9999.0, -9999.0).unwrap();
    log.rest();
    remote.motion(100.5, 50.25).unwrap();
    remote.motion(-10.0, 0.0).unwrap();
    let lines = log.rest();
    assert_eq!(
        only(&lines, "relative"),
        [
            "relative 100.50 50.25 100.50 50.25",
            "relative -10.00 0.00 -10.00 0.00"
        ]
    );
    assert_eq!(
        only(&lines, "pointer motion"),
        ["pointer motion 100.50 50.25", "pointer motion 90.50 50.25"]
    );
    remote.motion(f64::NAN, f64::INFINITY).unwrap();
    log.rest();

    for (button, code) in [
        (Button::Left, 272),
        (Button::Right, 273),
        (Button::Middle, 274),
    ] {
        remote.button(button, true).unwrap();
        remote.button(button, true).unwrap();
        remote.button(button, false).unwrap();
        remote.button(button, false).unwrap();
        let expected = [
            format!("pointer button {code} 1"),
            format!("pointer button {code} 0"),
        ];
        assert_eq!(only(&log.rest(), "pointer button"), expected);
    }

    remote.scroll(0.0, 7.0).unwrap();
    assert!(log.rest().is_empty());
    remote.scroll(0.0, 8.0).unwrap();
    let notch = [
        "pointer source 0",
        "pointer value120 0 120",
        "pointer axis 0 15.00",
        "pointer frame",
    ];
    // The empty frame before it is sway letting the pointer in.
    assert_eq!(
        log.rest().strip_prefix(&["pointer frame".into()]).unwrap(),
        notch
    );
    remote.scroll(-30.0, 0.0).unwrap();
    assert_eq!(
        log.rest().strip_prefix(&["pointer frame".into()]).unwrap(),
        [
            "pointer source 0",
            "pointer value120 1 -240",
            "pointer axis 1 -30.00",
            "pointer frame"
        ]
    );
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_game_that_holds_the_pointer_gets_the_movement_alone() {
    let seat = seat();
    let mut log = Log::of(&seat, "gamescope", "witness window gamescope hold late");
    seat.focus(window(&seat, "gamescope").id).unwrap();
    log.wait("size 1280 720");
    // Without any keyboard in the seat, and then beside another one.
    let mut board = None;
    for _ in 0..2 {
        log.rest();
        let mut remote = Remote::connect(&seat).unwrap();
        remote.motion(30.0, -20.5).unwrap();
        // Much further than the screen is wide, always in the same direction.
        for _ in 0..3 {
            remote.motion(2000.0, 0.0).unwrap();
        }
        remote.button(Button::Left, true).unwrap();
        remote.button(Button::Left, false).unwrap();
        let lines = log.rest();
        assert_eq!(
            only(&lines, "moved"),
            [
                "moved 30.00 -20.50",
                "moved 2000.00 0.00",
                "moved 2000.00 0.00",
                "moved 2000.00 0.00"
            ],
            "{lines:?}"
        );
        assert!(only(&lines, "pointer motion").is_empty(), "{lines:?}");
        assert_eq!(only(&lines, "pointer button").len(), 2);
        drop(remote);
        board.get_or_insert_with(|| Board::new(&seat, "board"));
    }
}

/// sway waits only so long for a window to fill the screen, and shows it in the middle as it is.
/// Where the pointer stands there is none then, until something moves. A finger that taps does not.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_window_that_came_late_gets_the_first_click() {
    let seat = seat();
    let late = |name: &str| {
        for old in seat.windows().unwrap() {
            seat.close(old.id).unwrap();
        }
        until("an empty screen", || {
            seat.windows().unwrap().is_empty().then_some(())
        });
        let mut log = Log::of(&seat, name, "witness window gamescope late");
        seat.focus(window(&seat, "gamescope").id).unwrap();
        log.wait("size 1280 720");
        log.rest();
        log
    };
    let click = |remote: &mut Remote, log: &mut Log| {
        remote.button(Button::Left, true).unwrap();
        remote.button(Button::Left, false).unwrap();
        let lines = log.rest();
        assert_eq!(
            only(&lines, "pointer button"),
            ["pointer button 272 1", "pointer button 272 0"],
            "{lines:?}"
        );
    };
    let turn = |remote: &mut Remote, log: &mut Log| {
        remote.scroll(0.0, 15.0).unwrap();
        let lines = log.rest();
        assert_eq!(
            only(&lines, "pointer axis"),
            ["pointer axis 0 15.00"],
            "{lines:?}"
        );
    };
    // Before there was a remote, and while there is one.
    let mut log = late("first");
    let mut remote = Remote::connect(&seat).unwrap();
    click(&mut remote, &mut log);
    let mut log = late("second");
    click(&mut remote, &mut log);
    let mut log = late("third");
    turn(&mut remote, &mut log);
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn what_was_just_connected_loses_nothing() {
    let seat = seat();
    let mut log = Log::of(&seat, "red", "witness window red slow");
    window(&seat, "red");
    log.rest();
    for _ in 0..5 {
        let mut remote = Remote::connect(&seat).unwrap();
        remote.button(Button::Left, true).unwrap();
        remote.button(Button::Left, false).unwrap();
        remote.text("a").unwrap();
        drop(remote);
        let lines = log.rest();
        assert_eq!(
            only(&lines, "pointer button"),
            ["pointer button 272 1", "pointer button 272 0"]
        );
        assert_eq!(only(&lines, "key "), ["key 30 1", "key 30 0"]);
    }
}

// ---- keyboard

const GERMAN: &str = "Gr\u{fc}\u{df}e aus K\u{f6}ln: \u{e4}\u{f6}\u{fc}\u{c4}\u{d6}\u{dc}\u{df}\u{1e9e} \u{20ac}\n\
     {[()]}\\|~ ^`\u{b4} @ <> #' \"$%&/=? *+-_ .:,; !\u{a7}\u{b0}\n\
     \u{e9}\u{e8}\u{ea}\u{eb} \u{e0} \u{e7} \u{c9} \u{b2}\u{b3}\u{b5} \u{2026}\u{2013}\u{201e}\u{201c}\u{2019} zyZY 0123456789\n\
     C:\\Users\\x\tTab; echo $HOME && exit\n";

/// What a program in a terminal reads, byte for byte, until it has so many bytes.
fn read_in(
    seat: &Seat,
    (terminal, app): (&str, &str),
    mode: &str,
    size: usize,
    act: impl FnOnce(&mut Remote),
) -> String {
    let inner = format!(
        "stty {mode} -echo; echo ready > /tmp/state.log; head -c {size} > /tmp/typed.log; echo done > /tmp/state.log"
    );
    seat.exec(&format!("exec {terminal} sh -c '{inner}; sleep 60'"))
        .unwrap();
    until("the terminal", || {
        read(seat, "/tmp/state.log").contains("ready").then_some(())
    });
    let window = until("its focus", || {
        Some(window(seat, app)).filter(|w| w.focused)
    });
    act(&mut Remote::connect(seat).unwrap());
    until(&format!("{size} bytes in {app}"), || {
        read(seat, "/tmp/state.log").contains("done").then_some(())
    });
    seat.close(window.id).unwrap();
    read(seat, "/tmp/typed.log")
}

const FOOT: (&str, &str) = ("foot", "foot");
/// Through Xwayland, which has its own idea of the keyboard, as most games do.
const XTERM: (&str, &str) = (
    "xterm -u8 -fa DejaVuSansMono -xrm 'XTerm.vt100.metaSendsEscape: true' -e",
    "XTerm",
);

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn german_text_arrives_byte_for_byte() {
    let seat = seat();
    for terminal in [FOOT, XTERM] {
        let read = read_in(&seat, terminal, "-icanon", GERMAN.len(), |remote| {
            assert_eq!(remote.text(GERMAN).unwrap(), []);
        });
        assert_eq!(read, GERMAN);
    }
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn what_has_no_key_is_returned() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut remote = Remote::connect(&seat).unwrap();
    assert_eq!(
        remote
            .text("a\u{1f3ae}b\u{f1}\u{1f3ae}\u{1b}\r\nc\r")
            .unwrap(),
        ['\u{1f3ae}', '\u{f1}', '\u{1b}']
    );
    let presses: Vec<String> = only(&log.rest(), "key ")
        .into_iter()
        .filter(|l| l.ends_with(" 1"))
        .collect();
    assert_eq!(
        presses,
        ["key 30 1", "key 48 1", "key 28 1", "key 46 1", "key 28 1"]
    );
    assert_eq!(
        remote.text(&"a".repeat(2001)).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        remote.key(30, true).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    // The power key.
    assert_eq!(
        remote.key(116, true).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(log.rest().is_empty());
}

/// Ends sway, and returns the one that is started in its place.
fn restarted(old: &Seat) -> Seat {
    assert!(
        Command::new("kill")
            .args(["-KILL", &old.pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    until("another sway", || {
        Seat::find(&paths(), "seat1")
            .unwrap()
            .filter(|new| new.pid != old.pid)
    })
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn every_layout_has_its_letters_elsewhere() {
    let ascii: String = (' '..='~').collect();
    let mut seat = seat();
    for (layout, more, none) in [
        ("us", "", "\u{e4}\u{20ac}"),
        ("gb", "\u{a3}\u{20ac}\u{f1}", "\u{4e2d}"),
        (
            "fr",
            "\u{e9}\u{e8}\u{e0}\u{e7}\u{f9}\u{20ac}\u{ea}\u{ef}\u{a3}\u{a7}",
            "\u{4e2d}",
        ),
        (
            "ch",
            "\u{e4}\u{f6}\u{fc}\u{c4}\u{e9}\u{e8}\u{e0}\u{20ac}\u{f1}",
            "\u{4e2d}",
        ),
        // There is no such thing, so it is an American one.
        ("nonsense", "", "\u{e4}"),
    ] {
        write(&seat, "/tmp/layout", layout);
        seat = restarted(&seat);
        let text = format!("{ascii}{more}");
        let read = read_in(&seat, FOOT, "-icanon", text.len(), |remote| {
            let missing: String = remote
                .text(&format!("{text}{none}"))
                .unwrap()
                .iter()
                .collect();
            assert_eq!(missing, none, "{layout}");
        });
        assert_eq!(read, text, "{layout}");
    }
    // The keyboard somebody uses in the seat counts more than what sway was started with.
    let mut board = Board::with(&seat, "board", "fr");
    board.key(16);
    let read = read_in(&seat, FOOT, "-icanon", 4, |remote| {
        assert_eq!(remote.text("aq\u{e9}").unwrap(), []);
    });
    assert_eq!(read, "aq\u{e9}");
}

/// The modifiers in effect at every key that is no modifier itself.
fn chords(lines: &[String]) -> Vec<(u32, u32)> {
    let mut modifiers = 0;
    let mut chords = Vec::new();
    for line in lines {
        let number = |n| line.split(' ').nth(n).and_then(|w| w.parse().ok());
        if line.starts_with("modifiers ") {
            modifiers = number(1).unwrap();
        } else if line.starts_with("key ") && line.ends_with(" 1") {
            chords.push((number(1).unwrap(), modifiers));
        }
    }
    chords.retain(|(code, _)| ![29, 42, 56, 100, 125].contains(code));
    chords
}

fn hold(remote: &mut Remote, names: &[&str], down: bool) {
    for name in names {
        remote.key(key_code(name).unwrap(), down).unwrap();
    }
}

/// The phone has buttons that hold a modifier until the next letter.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_letter_with_a_modifier_held_is_a_shortcut() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut remote = Remote::connect(&seat).unwrap();
    let (c, q) = (46, 16);
    for (names, text, expected) in [
        (&["Ctrl"][..], "c", &[(c, 4)][..]),
        (&["Alt"], "c", &[(c, 8)]),
        (&["Super"], "c", &[(c, 64)]),
        (&["Shift"], "c", &[(c, 1)]),
        (&["AltGr"], "q", &[(q, 128)]),
        (&["Ctrl", "Shift"], "c", &[(c, 5)]),
        (&["Ctrl", "Alt", "Super"], "c", &[(c, 76)]),
        (&[], "c", &[(c, 0)]),
        // What a letter needs itself is added, and gone again after it.
        (&["Ctrl"], "cCc", &[(c, 4), (c, 5), (c, 4)]),
        (&["Ctrl"], "@", &[(q, 132)]),
        // An accent stays the one it is, and the letter under it becomes a capital.
        (&["Shift"], "\u{e9}", &[(13, 0), (18, 1)]),
    ] {
        hold(&mut remote, names, true);
        assert_eq!(remote.text(text).unwrap(), []);
        // Still held for whatever comes next.
        remote.key(1, true).unwrap();
        remote.key(1, false).unwrap();
        hold(&mut remote, names, false);
        let lines = log.rest();
        let held = names.iter().fold(0, |bits, name| {
            bits | match *name {
                "Shift" => 1,
                "Ctrl" => 4,
                "Alt" => 8,
                "Super" => 64,
                _ => 128,
            }
        });
        let expected = [expected, &[(1, held)]].concat();
        assert_eq!(chords(&lines), expected, "{names:?} {text:?}: {lines:?}");
        let last = only(&lines, "modifiers").pop();
        assert!(
            last.is_none_or(|l| l == "modifiers 0 0 0 0"),
            "{names:?} {text:?}: {lines:?}"
        );
    }
    // Keys that are down already and are in the text as well.
    remote.key(key_code("Space").unwrap(), true).unwrap();
    remote.text("a b").unwrap();
    let presses = only(&log.rest(), "key 57");
    assert_eq!(presses, ["key 57 1", "key 57 0", "key 57 1", "key 57 0"]);
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn programs_understand_shortcuts() {
    let seat = seat();
    let expected = "\u{3}\u{1b}c\u{1b}\u{3}C@c";
    for terminal in [FOOT, XTERM] {
        let read = read_in(&seat, terminal, "raw", expected.len(), |remote| {
            for (names, text) in [
                (&["Ctrl"][..], "c"),
                (&["Alt"], "c"),
                (&["Ctrl", "Alt"], "c"),
                (&["Shift"], "c"),
                (&["AltGr"], "q"),
                (&[], "c"),
            ] {
                hold(remote, names, true);
                remote.text(text).unwrap();
                hold(remote, names, false);
            }
        });
        assert_eq!(read, expected, "{}", terminal.1);
    }
    // And what everybody means by it: the program in front is interrupted.
    seat.exec(
        "exec foot sh -c 'trap \"echo stopped > /tmp/trap.log; exit\" INT; echo ready > /tmp/trap.log; while :; do sleep 0.05; done'",
    )
    .unwrap();
    until("the program", || {
        read(&seat, "/tmp/trap.log").contains("ready").then_some(())
    });
    until("its focus", || {
        Some(window(&seat, "foot")).filter(|w| w.focused)
    });
    let mut remote = Remote::connect(&seat).unwrap();
    hold(&mut remote, &["Ctrl"], true);
    remote.text("c").unwrap();
    until("the interruption", || {
        read(&seat, "/tmp/trap.log")
            .contains("stopped")
            .then_some(())
    });
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn shortcuts_of_the_session_work() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut remote = Remote::connect(&seat).unwrap();
    remote.key(key_code("Super").unwrap(), true).unwrap();
    remote.text("q").unwrap();
    remote.key(key_code("Super").unwrap(), false).unwrap();
    log.wait("close");
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn nothing_stays_pressed() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut remote = Remote::connect(&seat).unwrap();
    remote.motion(-9999.0, -9999.0).unwrap();
    remote.motion(20.0, 20.0).unwrap();
    let hold = |remote: &mut Remote| {
        for name in ["Shift", "Ctrl", "Up", "F5"] {
            remote.key(key_code(name).unwrap(), true).unwrap();
        }
        remote.button(Button::Left, true).unwrap();
        remote.button(Button::Right, true).unwrap();
    };
    let up = [
        "key 63 0",
        "key 103 0",
        "key 29 0",
        "key 42 0",
        "pointer button 272 0",
        "pointer button 273 0",
    ];
    let let_go = |lines: &[String]| {
        let mut released: Vec<String> = lines
            .iter()
            .filter(|l| l.ends_with(" 0") && (l.starts_with("key") || l.contains("button")))
            .cloned()
            .collect();
        released.sort();
        let mut up = up.to_vec();
        up.sort();
        assert_eq!(released, up, "{lines:?}");
    };
    hold(&mut remote);
    log.rest();
    remote.release().unwrap();
    let lines = log.rest();
    let_go(&lines);
    assert_eq!(
        only(&lines, "modifiers").last().unwrap(),
        "modifiers 0 0 0 0"
    );
    // Let go twice, nothing happens.
    remote.release().unwrap();
    assert!(log.rest().is_empty());

    hold(&mut remote);
    log.rest();
    drop(remote);
    let lines = log.rest();
    let_go(&lines);
    assert_eq!(
        only(&lines, "modifiers").last().unwrap(),
        "modifiers 0 0 0 0"
    );
}

// ---- the empty keymap

/// How many keymaps a witness was given, and how many of them were empty.
fn keymaps(log: &Log) -> (usize, usize) {
    let lines: Vec<String> = log
        .all()
        .lines()
        .filter(|l| l.starts_with("keymap"))
        .map(str::to_string)
        .collect();
    (
        lines.len(),
        lines.iter().filter(|l| l.ends_with("EMPTY")).count(),
    )
}

/// Another keyboard of the seat, as an on-screen one would make it. A line in its pipe is a key.
struct Board {
    pipe: Option<std::fs::File>,
}

impl Board {
    fn new(seat: &Seat, name: &str) -> Board {
        Board::with(seat, name, "de")
    }

    fn with(seat: &Seat, name: &str, layout: &str) -> Board {
        seat.exec(&format!("rm -f /tmp/{name}; mkfifo /tmp/{name}; exec witness keyboard {layout} < /tmp/{name} > /tmp/{name}.log")).unwrap();
        // Opened as the seat sees it. The end of this side is the end of the keyboard. Without
        // waiting, because this may still be the pipe of an earlier test, with nobody behind it.
        let path = format!("/proc/{}/root/tmp/{name}", seat.pid);
        let pipe = until("the pipe", || {
            let mut open = std::fs::OpenOptions::new();
            open.write(true).custom_flags(libc::O_NONBLOCK);
            open.open(&path).ok()
        });
        until("the keyboard", || {
            read(seat, &format!("/tmp/{name}.log"))
                .contains("ready")
                .then_some(())
        });
        Board { pipe: Some(pipe) }
    }

    fn key(&mut self, code: u32) {
        use std::io::Write;
        writeln!(self.pipe.as_mut().unwrap(), "{code}").unwrap();
        sleep(ms(50));
    }

    fn unplug(mut self) {
        self.pipe.take();
        sleep(ms(100));
    }
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn no_empty_keymap_in_a_seat_without_a_keyboard() {
    let seat = seat();
    let keeper = Log::of(&seat, "keeper", "witness keymaps");
    let (mut window, _) = show(&seat, "red");
    for _ in 0..5 {
        let mut remote = Remote::connect(&seat).unwrap();
        assert_eq!(remote.text("a").unwrap(), []);
        // Not lost, although the window had no keyboard until now.
        assert!(window.rest().contains(&"key 30 1".to_string()));
    }
    assert_eq!(keymaps(&window), (5, 0), "{}", window.all());
    // This one kept its first keyboard, which was dead after the first time.
    assert_eq!(keymaps(&keeper), (1, 0), "{}", keeper.all());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn no_empty_keymap_beside_another_keyboard() {
    let seat = seat();
    let mut board = Board::new(&seat, "board");
    let keeper = Log::of(&seat, "keeper", "witness keymaps");
    let (mut window, _) = show(&seat, "red");
    board.key(31);
    for _ in 0..3 {
        let mut remote = Remote::connect(&seat).unwrap();
        remote.text("a").unwrap();
        board.key(31);
        remote.text("b").unwrap();
        drop(remote);
        board.key(31);
    }
    let pressed: Vec<String> = only(&window.rest(), "key ")
        .into_iter()
        .filter(|l| l.ends_with(" 1"))
        .collect();
    let round = ["key 30 1", "key 31 1", "key 48 1", "key 31 1"];
    assert_eq!(
        pressed,
        [&["key 31 1"][..], &round, &round, &round].concat()
    );
    for log in [&keeper, &window] {
        let (given, empty) = keymaps(log);
        assert!(given > 3 && empty == 0, "{}", log.all());
    }
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn no_empty_keymap_after_a_keyboard_was_unplugged() {
    let seat = seat();
    let mut first = Board::new(&seat, "first");
    let second = Board::new(&seat, "second");
    let keeper = Log::of(&seat, "keeper", "witness keymaps");
    let (mut window, _) = show(&seat, "red");
    // The one in use goes, the other stays unused: now the next one made would be handed out empty.
    first.key(31);
    first.unplug();
    let mut remote = Remote::connect(&seat).unwrap();
    assert_eq!(remote.text("a").unwrap(), []);
    window.wait("key 30 1");
    drop(remote);
    // And this one leaves no such trap behind for somebody else's keyboard.
    let third = Board::new(&seat, "third");
    for log in [&keeper, &window] {
        let (given, empty) = keymaps(log);
        assert!(given > 1 && empty == 0, "{}", log.all());
    }
    drop((second, third));
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn no_keyboard_rather_than_an_empty_keymap() {
    let seat = seat();
    let mut good = Board::new(&seat, "good");
    good.key(31);
    // Made while a good one is in use, so nobody is told about it.
    let _bare = Log::of(&seat, "bare", "witness bare");
    let keeper = Log::of(&seat, "keeper", "witness keymaps");
    let (mut window, _) = show(&seat, "red");
    good.unplug();
    let mut remote = Remote::connect(&seat).unwrap();
    remote.motion(-9999.0, -9999.0).unwrap();
    for _ in 0..2 {
        assert_eq!(remote.text("a").unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(
            remote.key(1, true).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
    // The pointer has nothing to do with it.
    remote.motion(20.0, 20.0).unwrap();
    window.wait("relative 20.00 20.00 20.00 20.00");
    drop(remote);
    for log in [&keeper, &window] {
        assert_eq!(keymaps(log).1, 0, "{}", log.all());
    }
    // It does work again once somebody uses a proper keyboard.
    let mut other = Board::new(&seat, "other");
    other.key(31);
    let mut remote = Remote::connect(&seat).unwrap();
    assert_eq!(remote.text("a").unwrap(), []);
    window.wait("key 30 1");
}

/// The other way round: what this crate avoids does happen here, and the witness does notice it.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_witness_sees_an_empty_keymap() {
    let seat = seat();
    let mut first = Board::new(&seat, "first");
    let second = Board::new(&seat, "second");
    let keeper = Log::of(&seat, "keeper", "witness keymaps");
    first.key(31);
    first.unplug();
    assert_eq!(keymaps(&keeper).1, 0);
    // A keyboard that does everything right, after the one in use was unplugged.
    let third = Board::new(&seat, "third");
    assert_eq!(keymaps(&keeper).1, 1, "{}", keeper.all());
    drop((second, third));
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_witness_sees_a_keymap_that_comes_late() {
    let seat = seat();
    let mut keeper = Log::of(&seat, "keeper", "witness keymaps");
    Log::of(&seat, "late", "witness late de");
    assert_eq!(
        only(&keeper.rest(), "keymap")
            .first()
            .map(|l| l.ends_with("EMPTY")),
        Some(true),
        "{}",
        keeper.all()
    );
}

// ---- controllers that come while a game runs

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_game_in_a_sandbox_hears_of_a_new_controller() {
    let seat = seat();
    let sandbox = "unshare --user --map-current-user --mount --propagation slave";
    let mut pads = Log::of(&seat, "pads", &format!("{sandbox} witness pads /dev/input"));
    let mut raw = Log::of(&seat, "raw", &format!("{sandbox} witness pads /dev"));
    let mut plain = Log::of(&seat, "plain", "witness pads /dev/input");
    let known = |node: &Node| (node.path.clone(), node.major, node.minor);
    let nodes = || -> Vec<_> { seat.nodes().unwrap().iter().map(known).collect() };
    assert_eq!(nodes(), []);

    // What Incus does, only slower. Any device will do, as long as a program can open it.
    as_root(&seat, "umask 777; : >/dev/input/event7; : >/dev/hidraw3");
    for (log, name) in [
        (&mut pads, "event7"),
        (&mut plain, "event7"),
        (&mut raw, "hidraw3"),
    ] {
        assert_eq!(log.wait("refused"), [format!("refused {name}")]);
    }
    assert_eq!(nodes(), []);
    as_root(
        &seat,
        "mount --bind /dev/zero /dev/input/event7; mount --bind /dev/full /dev/hidraw3",
    );
    let there = [
        ("/dev/hidraw3".to_owned(), 1, 7),
        ("/dev/input/event7".to_owned(), 1, 5),
    ];
    assert_eq!(nodes(), there);
    // Now everybody could use them, and nobody knows.
    for log in [&mut pads, &mut plain, &mut raw] {
        assert_eq!(log.rest(), [""; 0]);
    }

    seat.announce("/dev/input/event7").unwrap();
    assert_eq!(pads.rest(), ["found event7"]);
    assert_eq!(plain.rest(), ["found event7"]);
    assert_eq!(raw.rest(), [""; 0]);
    seat.announce("/dev/hidraw3").unwrap();
    assert_eq!(raw.rest(), ["found hidraw3"]);
    assert_eq!(pads.rest(), [""; 0]);

    // One that has just gone is no trouble, and nothing else is ever touched.
    seat.announce("/dev/input/event8").unwrap();
    for path in [
        "/dev/input/event7/../event7",
        "/dev/input/../null",
        "/dev/null",
        "/etc/passwd",
        "event7",
        "",
    ] {
        let e = seat.announce(path).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{path}");
    }
    assert_eq!(pads.rest(), [""; 0]);
    assert_eq!(raw.rest(), [""; 0]);

    // Nothing of it is left: the device is still on top, and goes as it came.
    assert_eq!(nodes(), there);
    as_root(&seat, "umount /dev/input/event7; rm /dev/input/event7");
    assert_eq!(pads.wait("gone"), ["gone event7"]);
    assert_eq!(nodes(), there[..1]);
}

/// The seat sees a device before the kernel lets anybody there open it.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn when_a_new_device_can_be_used() {
    let seat = seat();
    as_root(
        &seat,
        ": >/dev/input/event7; mount --bind /dev/zero /dev/input/event7",
    );
    let nodes = seat.nodes().unwrap();
    let [node] = &nodes[..] else {
        panic!("{nodes:?}")
    };
    // Incus makes a file for each, so a seat that has lost one and got it back has another file.
    let file = format!("/proc/{}/root{}", seat.pid, node.path);
    let file = std::fs::metadata(file).unwrap();
    assert_eq!(node.file, file.ino());
    assert_eq!(node.since, (file.ctime(), file.ctime_nsec()));

    // What Polyseat writes down for the seat comes last. An older one is about another device.
    let db = "/run/udev/data";
    assert!(!seat.handed_over(node));
    as_root(&seat, &format!("mkdir -p {db}; echo I:1 >{db}/c1:7"));
    assert!(!seat.handed_over(node));
    as_root(&seat, &format!("echo I:1 >{db}/c1:5"));
    assert!(seat.handed_over(node));
    as_root(&seat, &format!("touch -d @1 {db}/c1:5"));
    assert!(!seat.handed_over(node));
    as_root(&seat, &format!("rm -r {db}; ln -s /nowhere {db}"));
    assert!(!seat.handed_over(node));
}

/// Whoever may do everything in the seat can put anything at these places.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_seat_cannot_lead_an_announcement_elsewhere() {
    let seat = seat();
    let time = |path: &str| {
        let about = std::fs::metadata(format!("/proc/{}/root{path}", seat.pid)).unwrap();
        about.modified().unwrap()
    };
    as_root(
        &seat,
        "mkdir /run/else; touch -d @1 /run/else/event1 /run/else/event2; rmdir /dev/input;
         ln -s /run/else /dev/input; ln -s /run/else/event2 /dev/hidraw2",
    );
    let old = UNIX_EPOCH + Duration::from_secs(1);
    assert!(seat.announce("/dev/input/event1").is_err());
    seat.announce("/dev/hidraw2").unwrap();
    let times = (time("/run/else/event1"), time("/run/else/event2"));
    assert_eq!(times, (old, old));
    assert_eq!(seat.nodes().unwrap(), []);

    // A place without devices is no trouble either.
    as_root(&seat, "rm /dev/input /dev/hidraw2");
    assert_eq!(seat.nodes().unwrap(), []);
    run(&format!("kill -KILL {}", seat.pid));
    until("the end", || (!seat.alive()).then_some(()));
    for e in [
        seat.nodes().unwrap_err(),
        seat.announce("/dev/input/event1").unwrap_err(),
    ] {
        assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");
    }
}

/// Here controllers are made through a device that nobody has another use for.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn who_has_a_device_open() {
    let seat = seat();
    // A program that is just changing its user cannot be looked into by this root, who may do less
    // than that of a real host.
    let held = || until("a look", || holders(&[&seat], (1, 7)).ok());
    assert_eq!(held(), (vec![0], 0));

    // In the seat, and in a sandbox there: twice each.
    let hold = "exec 7</dev/full 8<&7; echo $$ >>/tmp/held; exec sleep 1000";
    let sandbox = "unshare --user --map-current-user --mount";
    seat.exec(&format!("exec sh -c {}", quoted(hold))).unwrap();
    until("the first", || (held() == (vec![2], 0)).then_some(()));
    seat.exec(&format!("exec {sandbox} sh -c {}", quoted(hold)))
        .unwrap();
    until("the second", || (held() == (vec![4], 0)).then_some(()));

    // On the host, and in a seat that is not asked for.
    let own = File::open("/dev/full").unwrap();
    assert_eq!(held(), (vec![4], 1));
    let mut other = Command::new("sleep")
        .arg("1000")
        .stdin(own)
        .spawn()
        .unwrap();
    assert_eq!(held(), (vec![4], 1));
    let group = format!("{CGROUP}/daemon/lxc.payload.seat2/cgroup.procs");
    std::fs::write(group, other.id().to_string()).unwrap();
    assert_eq!(held(), (vec![4], 1));
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(held(), (vec![4], 0));

    as_root(&seat, "kill $(cat /tmp/held)");
    until("the end", || (held() == (vec![0], 0)).then_some(()));
}

// ---- frame times

/// What is drawn within a second, once something is.
fn second(seat: &Seat, recorder: &mut Recorder) -> Drawn {
    let mut all = until("a picture", || recorder.look(seat).unwrap().pop());
    let start = Instant::now();
    while start.elapsed() < ms(1000) {
        sleep(ms(50));
        for more in recorder.look(seat).unwrap() {
            assert_eq!((&more.program, &more.run), (&all.program, &all.run));
            all.times.extend(more.times);
        }
    }
    all
}

fn median(drawn: &Drawn) -> f32 {
    let mut times = drawn.times.clone();
    times.sort_by(f32::total_cmp);
    times[times.len() / 2]
}

/// How many colours there are where MangoHud would write.
fn colours(seat: &Seat) -> usize {
    let picture = decode(&Camera::connect(seat).unwrap().shot(1280, 95).unwrap());
    let mut all: Vec<_> = (0..120 * 60)
        .map(|n| picture.at(n % 120, n / 120))
        .collect();
    all.sort_unstable();
    all.dedup();
    all.len()
}

/// With the real MangoHud and the real polyseat-fps.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn every_picture_of_a_program_is_timed() {
    let seat = seat();
    let fps = |n: u32| {
        // As it is when a device connects.
        seat.exec(&format!("sh /usr/local/lib/polyseat-fps {n}"))
            .unwrap();
        until("the settings of Polyseat", || {
            let t = seat.timing().unwrap()?;
            (t.limit == n && !t.on).then_some(())
        });
    };
    let record = |on: bool, limit: Option<u32>| {
        seat.set_timing(on, limit).unwrap();
        until("the other settings", || {
            let there = |t: &Timing| t.on == on && t.limit == limit.unwrap_or(t.rate);
            seat.timing().unwrap().filter(there)
        })
    };
    assert_eq!(seat.timing().unwrap(), None);
    fps(60);
    seat.exec("MANGOHUD=1 exec vkcube --wsi wayland").unwrap();
    until("the cube", || {
        seat.windows().unwrap().into_iter().find(|w| w.focused)
    });
    let mut recorder = Recorder::default();
    sleep(ms(1500));
    assert_eq!(recorder.look(&seat).unwrap(), []);
    let quiet = colours(&seat);

    record(true, None);
    let first = second(&seat, &mut recorder);
    assert_eq!((first.program.as_str(), first.bound), ("vkcube", false));
    assert!((45..=75).contains(&first.times.len()), "{first:?}");
    assert!((median(&first) - 16.67).abs() < 1.0, "{first:?}");
    assert_eq!(colours(&seat), quiet);

    // The next device wants another frame rate and knows nothing of this.
    fps(30);
    until("silence", || {
        sleep(ms(300));
        recorder.look(&seat).unwrap().is_empty().then_some(())
    });
    record(true, None);
    let next = second(&seat, &mut recorder);
    assert!(next.run > first.run, "{} after {}", next.run, first.run);
    assert!((median(&next) - 33.33).abs() < 2.0, "{next:?}");

    // Somebody has a limit of their own, then another one, and then none. The program goes on all the while.
    for (limit, takes) in [(Some(15), 66.67), (Some(10), 100.0), (None, 33.33)] {
        assert_eq!(record(true, limit).rate, 30);
        // What was written before that.
        sleep(ms(300));
        recorder.look(&seat).unwrap();
        let held = second(&seat, &mut recorder);
        assert!((median(&held) - takes).abs() < 3.0, "{limit:?}: {held:?}");
    }

    record(false, None);
    until("silence", || {
        sleep(ms(300));
        recorder.look(&seat).unwrap().is_empty().then_some(())
    });
    sleep(ms(1000));
    assert_eq!(recorder.look(&seat).unwrap(), []);
    // Nothing of it is left in the memory of the seat.
    let left: Vec<_> = std::fs::read_dir(format!("/proc/{}/root/dev/shm", seat.pid))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().contains("vkcube"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // MangoHud can be seen in that corner, if one lets it.
    seat.exec(&format!("sed -i /no_display/d {SETTINGS}"))
        .unwrap();
    until("the overlay", || {
        (colours(&seat) > quiet + 50).then_some(())
    });
}

/// Start commands that have something to say to MangoHud themselves, as they are in the documentation.
#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_program_with_a_limit_of_its_own() {
    let seat = seat();
    seat.exec("sh /usr/local/lib/polyseat-fps 30").unwrap();
    until("the settings of Polyseat", || seat.timing().unwrap());
    // There is nothing else on the screen.
    let cubes = || seat.windows().unwrap().len();
    let cube = |variable: &str| {
        seat.exec(&format!(
            "MANGOHUD=1 MANGOHUD_CONFIG={variable} exec vkcube --wsi wayland --width 64 --height 64"
        ))
        .unwrap();
        until("the cube", || (cubes() == 1).then_some(()));
        sleep(ms(500));
    };
    let gone = || {
        as_root(&seat, "pkill vkcube");
        until("an empty screen", || (cubes() == 0).then_some(()));
    };
    let mut recorder = Recorder::default();
    seat.set_timing(true, None).unwrap();
    until("the other settings", || {
        seat.timing().unwrap().filter(|t| t.on)
    });

    // It wins over the file. So one that says "no overlay" is never timed, whether it reads the file or not.
    for variable in [
        "no_display=1,fps_limit=0",
        "read_cfg,no_display=1,fps_limit=0",
    ] {
        cube(variable);
        sleep(ms(1500));
        assert_eq!(recorder.look(&seat).unwrap(), [], "{variable}");
        gone();
    }

    // Without that it is, and without any limit it draws as much as it can.
    cube("read_cfg,fps_limit=0,vulkan_present_mode=mailbox");
    let free = second(&seat, &mut recorder);
    assert!(free.bound && median(&free) < 25.0, "{free:?}");
    gone();

    // Whatever it says nothing about is as it is in the file.
    cube("read_cfg,vulkan_present_mode=mailbox");
    until("another log", || {
        recorder
            .look(&seat)
            .unwrap()
            .pop()
            .filter(|d| d.run > free.run)
    });
    let held = second(&seat, &mut recorder);
    assert!(!held.bound, "{held:?}");
    assert!((median(&held) - 33.33).abs() < 2.0, "{held:?}");
}

// ---- pictures

struct Picture {
    width: usize,
    rgb: Vec<u8>,
}

impl Picture {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 3;
        [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]]
    }
}

/// Has libjpeg say what is in a file.
fn decode(shot: &seatio::Shot) -> Picture {
    std::fs::write("/tmp/shot.jpg", &shot.jpeg).unwrap();
    let output = Command::new("djpeg")
        .args(["-ppm", "/tmp/shot.jpg"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let head = format!("P6\n{} {}\n255\n", shot.width, shot.height);
    let rgb = output
        .stdout
        .strip_prefix(head.as_bytes())
        .expect("another size than the picture says");
    assert_eq!(rgb.len(), (shot.width * shot.height * 3) as usize);
    Picture {
        width: shot.width as usize,
        rgb: rgb.to_vec(),
    }
}

fn near(a: [u8; 3], b: [u8; 3], far: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= far)
}

/// Red and green above, blue and white below, and the borders where they belong.
fn check(shot: &seatio::Shot) {
    let picture = decode(shot);
    let (w, h) = (shot.width as usize, shot.height as usize);
    for y in 0..h {
        for x in 0..w {
            // A block of the JPEG that a border runs through is a mix of both sides.
            if x.abs_diff(w / 2) < 17 || y.abs_diff(h / 2) < 17 {
                continue;
            }
            let expected = match (x < w / 2, y < h / 2) {
                (true, true) => [255, 0, 0],
                (false, true) => [0, 255, 0],
                (true, false) => [0, 0, 255],
                (false, false) => [255, 255, 255],
            };
            assert!(
                near(picture.at(x, y), expected, 3),
                "{:?} at {x}, {y} of {w} by {h}",
                picture.at(x, y)
            );
        }
    }
}

fn resize(seat: &Seat, width: u32, height: u32) {
    seat.exec(&format!(
        "swaymsg output HEADLESS-1 resolution {width}x{height}"
    ))
    .unwrap();
    until("the new size", || {
        seat.output()
            .unwrap()
            .filter(|o| (o.width, o.height) == (width, height))
    });
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_picture_shows_what_is_there() {
    let seat = seat();
    assert_eq!(
        seat.output().unwrap().map(|o| (o.width, o.height)),
        Some((1280, 720))
    );
    let (_log, _) = show(&seat, "red");
    let mut camera = Camera::connect(&seat).unwrap();
    for (max, size) in [
        (4000, (1280, 720)),
        (1280, (1280, 720)),
        (640, (640, 360)),
        (333, (333, 187)),
        (1023, (1023, 575)),
        (50, (50, 28)),
    ] {
        let shot = camera.shot(max, 90).unwrap();
        assert_eq!((shot.width, shot.height), size);
        check(&shot);
    }
    // Less quality, less to send.
    assert!(camera.shot(640, 20).unwrap().jpeg.len() < camera.shot(640, 95).unwrap().jpeg.len());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_screen_may_change_its_size() {
    let seat = seat();
    let (mut log, _) = show(&seat, "red");
    let mut camera = Camera::connect(&seat).unwrap();
    check(&camera.shot(640, 90).unwrap());
    // The second is no multiple of four, and all are other sizes than the one before.
    for (width, height) in [
        (1920, 1080),
        (1366, 768),
        (801, 601),
        (3840, 2160),
        (1280, 720),
    ] {
        resize(&seat, width, height);
        log.wait(&format!("size {width} {height}"));
        sleep(ms(50));
        for max in [width, 600] {
            let shot = camera.shot(max, 90).unwrap();
            assert_eq!(shot.width, max);
            check(&shot);
        }
    }
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn pictures_while_the_size_keeps_changing() {
    let seat = seat();
    let mut camera = Camera::connect(&seat).unwrap();
    seat.exec(
        "while [ ! -e /tmp/enough ]; do for s in 1920x1080 1366x768 801x601 1280x720; do \
         swaymsg output HEADLESS-1 resolution $s; echo $s >> /tmp/sizes.log; done; done",
    )
    .unwrap();
    let changes = || read(&seat, "/tmp/sizes.log").lines().count();
    until("the first change", || (changes() > 0).then_some(()));
    let before = changes();
    for _ in 0..30 {
        let shot = camera.shot(320, 50).unwrap();
        // All of one size: 16 to 9, or 4 to 3 for the odd one.
        assert!([180, 240].contains(&shot.height), "{}", shot.height);
    }
    assert!(changes() - before > 30, "it hardly changed");
    seat.exec("touch /tmp/enough").unwrap();
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn the_pointer_is_in_the_picture() {
    let seat = seat();
    let mut camera = Camera::connect(&seat).unwrap();
    let mut remote = Remote::connect(&seat).unwrap();
    remote.motion(-9999.0, -9999.0).unwrap();
    for (x, y) in [(200, 300), (900, 500)] {
        remote.motion(-9999.0, -9999.0).unwrap();
        remote.motion(f64::from(x), f64::from(y)).unwrap();
        sleep(ms(50));
        let picture = decode(&camera.shot(4000, 95).unwrap());
        // The desktop is black, and an arrow is a dozen pixels wide.
        let bright: Vec<(usize, usize)> = (0..720)
            .flat_map(|y| (0..1280).map(move |x| (x, y)))
            .filter(|(x, y)| picture.at(*x, *y).iter().any(|c| *c > 100))
            .collect();
        assert!(bright.len() > 20, "no pointer at {x}, {y}");
        let near =
            |(u, v): &(usize, usize)| u.abs_diff(x as usize) < 40 && v.abs_diff(y as usize) < 40;
        assert!(
            bright.iter().all(near),
            "something else than a pointer at {x}, {y}: {:?}",
            &bright[..10]
        );
    }
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_sway_that_hangs_does_not_hang_us() {
    let seat = seat();
    let mut camera = Camera::connect(&seat).unwrap();
    let mut remote = Remote::connect(&seat).unwrap();
    camera.shot(320, 50).unwrap();
    let stop = |signal: &str| {
        assert!(
            Command::new("kill")
                .args([signal, &seat.pid.to_string()])
                .status()
                .unwrap()
                .success()
        )
    };
    stop("-STOP");
    let start = Instant::now();
    let late = [
        camera.shot(320, 50).map(drop).unwrap_err(),
        seat.windows().map(drop).unwrap_err(),
        remote.release().unwrap_err(),
        Camera::connect(&seat).map(drop).unwrap_err(),
    ];
    let took = start.elapsed();
    stop("-CONT");
    for e in late {
        assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}");
    }
    assert!(took > ms(11_500) && took < ms(14_000), "{took:?}");
    // The same camera goes on, whatever sway still had to say about the last picture.
    for _ in 0..3 {
        assert_eq!(camera.shot(320, 50).unwrap().width, 320);
    }
}

// ---- games

/// Runs a command in the seat as the player, in a cgroup of its own, as systemd does with a scope.
fn in_scope(seat: &Seat, unit: &str, command: &str) -> Child {
    let group = format!("{PAYLOAD}/user.slice/user@1000.service/app.slice/{unit}");
    std::fs::create_dir_all(&group).unwrap();
    let enter = format!(
        "echo $$ > {group}/cgroup.procs; exec nsenter --target {} --user --mount --pid --net --setuid 1000 --setgid 1000 {command}",
        seat.pid
    );
    Command::new("sh")
        .args(["-c", &enter])
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn names(pids: &[i32]) -> Vec<String> {
    let comm = |pid: &i32| {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let mut names: Vec<String> = pids.iter().map(comm).collect();
    names.sort();
    names
}

fn runs(seat: &Seat, name: &str) -> bool {
    let list = Command::new("pgrep").args(["-x", name]).output().unwrap();
    let pids = String::from_utf8(list.stdout).unwrap();
    pids.lines().any(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|g| g.contains(&seat.name))
    })
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_game_of_steam_ends_and_steam_does_not() {
    let seat = seat();
    assert_eq!(seat.game().unwrap(), None);
    assert_eq!(
        seat.end_game().unwrap(),
        Ended {
            name: None,
            killed: 0,
            left: 0
        }
    );
    // The game is in a library on another disk.
    let steam = "/home/player/.local/share/Steam/steamapps";
    write(
        &seat,
        &format!("{steam}/libraryfolders.vdf"),
        r#""libraryfolders" { "1" { "path" "/tmp/disk" } }"#,
    );
    write(
        &seat,
        "/tmp/disk/steamapps/appmanifest_413080.acf",
        r#""AppState" { "appid" "413080" "name" "Ein Spiel" }"#,
    );
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    seat.exec("exec steam reaper SteamLaunch AppId=413080 -- game plain stubborn orphan hydra")
        .unwrap();
    let game = until("all of the game", || {
        seat.game().unwrap().filter(|g| names(&g.pids).len() == 5)
    });
    assert_eq!(
        (game.kind.clone(), game.name.as_str()),
        (Kind::Steam { appid: 413080 }, "Ein Spiel")
    );
    assert_eq!(
        names(&game.pids),
        ["game", "hydra", "orphan", "plain", "stubborn"]
    );
    assert!(
        game.since.abs_diff(before) <= 2,
        "{} is not {before}",
        game.since
    );

    let start = Instant::now();
    let ended = seat.end_game().unwrap();
    // One did not listen. What the hydra left behind was asked to go as well, and went.
    assert_eq!(
        ended,
        Ended {
            name: Some("Ein Spiel".into()),
            killed: 1,
            left: 0
        }
    );
    assert!(
        start.elapsed() > ms(6000) && start.elapsed() < ms(8000),
        "{:?}",
        start.elapsed()
    );
    for gone in ["game", "plain", "stubborn", "orphan", "hydra", "hydra2"] {
        assert!(!runs(&seat, gone), "{gone} still runs");
    }
    for stays in ["steam", "steamwebhelper", "sway"] {
        assert!(runs(&seat, stays), "{stays} is gone");
    }
    // Steam's own process above the game left by itself.
    until("the end of the reaper", || {
        (!runs(&seat, "reaper")).then_some(())
    });
    assert_eq!(seat.game().unwrap(), None);
    // One that listens is gone at once.
    seat.exec("exec reaper SteamLaunch AppId=7 -- game plain plain")
        .unwrap();
    let game = until("another game", || {
        seat.game().unwrap().filter(|g| g.pids.len() == 3)
    });
    assert_eq!(game.name, "Steam app 7");
    let start = Instant::now();
    assert_eq!(
        seat.end_game().unwrap(),
        Ended {
            name: Some("Steam app 7".into()),
            killed: 0,
            left: 0
        }
    );
    assert!(start.elapsed() < ms(1500), "{:?}", start.elapsed());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_game_in_a_scope_ends_and_its_neighbours_do_not() {
    let seat = seat();
    let unit = "polyseat-game-1766444400123456789.scope";
    let transient = format!("/run/user/1000/systemd/transient/{unit}");
    write(
        &seat,
        &transient,
        "[Unit]\nDescription=polyseat: Schlong & S\u{f6}hne 100%%\n",
    );
    let mut other = in_scope(&seat, "app-something.scope", "game plain");
    let mut child = in_scope(&seat, unit, "game plain orphan");
    let game = until("the game", || {
        seat.game().unwrap().filter(|g| {
            names(&g.pids).iter().any(|n| n == "orphan")
                && names(&g.pids).iter().any(|n| n == "plain")
        })
    });
    assert_eq!(
        (game.kind, game.name.as_str()),
        (
            Kind::Scope { unit: unit.into() },
            "Schlong & S\u{f6}hne 100%"
        )
    );
    assert!(game.pids.iter().all(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .unwrap()
            .contains(unit)
    }));
    // A game of Steam's that was started later is the one that counts, and the other stays as it
    // is.
    sleep(ms(20));
    seat.exec("exec reaper SteamLaunch AppId=8 -- game plain")
        .unwrap();
    until("the game of Steam", || {
        seat.game()
            .unwrap()
            .filter(|g| g.kind == Kind::Steam { appid: 8 } && g.pids.len() == 2)
    });
    assert_eq!(
        seat.end_game().unwrap().name.as_deref(),
        Some("Steam app 8")
    );
    assert_eq!(
        seat.game().unwrap().unwrap().name,
        "Schlong & S\u{f6}hne 100%"
    );

    let ended = seat.end_game().unwrap();
    assert_eq!((ended.killed, ended.left), (0, 0));
    child.wait().unwrap();
    assert_eq!(seat.game().unwrap(), None);
    assert!(other.try_wait().unwrap().is_none());
    assert!(runs(&seat, "plain"));
    other.kill().unwrap();
    other.wait().unwrap();
}

// ---- who streams

/// Runs something in the seat's network, from a thread of the host.
fn in_network<T: Send + 'static>(seat: &Seat, run: impl FnOnce() -> T + Send + 'static) -> T {
    let space = std::fs::File::open(format!("/proc/{}/ns/net", seat.pid)).unwrap();
    let thread = std::thread::spawn(move || {
        // SAFETY: changes the network of this thread and of nothing else.
        assert_eq!(
            unsafe { libc::setns(space.as_raw_fd(), libc::CLONE_NEWNET) },
            0
        );
        run()
    });
    thread.join().unwrap()
}

/// What a command of the host says.
fn run(command: &str) -> String {
    let words: Vec<_> = command.split(' ').collect();
    let done = Command::new(words[0]).args(&words[1..]).output().unwrap();
    let said = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    assert!(done.status.success(), "{command}: {}", said(&done.stderr));
    said(&done.stdout)
}

/// The same for `ip` in the seat's network.
fn ip_inside(seat: &Seat, words: &str) -> String {
    run(&format!("nsenter --target {} --net ip {words}", seat.pid))
}

/// Something for the shell, with the rights of the host in the seat's network and files.
fn inside(seat: &Seat, command: &str) {
    let pid = seat.pid.to_string();
    let done = Command::new("nsenter")
        .args(["--target", &pid, "--net", "--mount", "sh", "-c", command])
        .status();
    assert!(done.unwrap().success(), "{command}");
}

/// The same as the seat's own root, whose files are the ones Incus makes there.
fn as_root(seat: &Seat, command: &str) {
    let pid = seat.pid.to_string();
    let done = Command::new("nsenter")
        .args([
            "--target", &pid, "--user", "--mount", "--pid", "sh", "-c", command,
        ])
        .status();
    assert!(done.unwrap().success(), "{command}");
}

/// Connects the seat, which is .2, to the host, which plays the devices with its other addresses.
fn wire(seat: &Seat) {
    run(&format!(
        "ip link add seat1 type veth peer name eth0 netns {}",
        seat.pid
    ));
    for n in [1, 3, 4] {
        run(&format!("ip address add 10.77.0.{n}/24 dev seat1"));
    }
    run("ip -6 address add fd77::3/64 dev seat1 nodad");
    run("ip link set seat1 up");
    ip_inside(seat, "address add 10.77.0.2/24 dev eth0");
    ip_inside(seat, "-6 address add fd77::2/64 dev eth0 nodad");
    ip_inside(seat, "link set eth0 up");
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn everybody_who_streams_is_heard() {
    let seat = seat();
    wire(&seat);
    let pid = seat.pid;
    assert_eq!(seat.streams().unwrap(), None);

    // Moonlight asks for the state of a seat as long as it shows its list. That is no stream.
    let info = in_network(&seat, || TcpListener::bind("0.0.0.0:47989").unwrap());
    let question = until("a way to the seat", || {
        TcpStream::connect("10.77.0.2:47989").ok()
    });
    let answer = info.accept().unwrap();
    assert_eq!(seat.streams().unwrap(), None);

    let bind = |port: u16| in_network(&seat, move || UdpSocket::bind(("::", port)).unwrap());
    let sunshine = [bind(47998), bind(47999), bind(48000)];
    // Somebody is there, but silent.
    assert_eq!(seat.streams().unwrap(), Some(vec![]));
    let ping = |from: &str, to: &str| {
        let socket = UdpSocket::bind(from).unwrap();
        socket.connect(to).unwrap();
        let (stop, stopped) = channel::<()>();
        std::thread::spawn(move || {
            while stopped.recv_timeout(ms(250)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let _ = socket.send(b"PING");
            }
        });
        stop
    };
    let (first, second): (IpAddr, IpAddr) = ([10, 77, 0, 1].into(), [10, 77, 0, 3].into());
    let one = ping("10.77.0.1:0", "10.77.0.2:47998");
    let hears = |who: &[IpAddr]| {
        until(&format!("{who:?}"), || {
            (seat.streams().unwrap().as_deref() == Some(who)).then_some(())
        });
    };
    hears(&[first]);
    // What goes to another port is not the business of this, whoever sends it.
    let noise = ping("10.77.0.3:0", "10.77.0.2:47999");
    sleep(ms(900));
    hears(&[first]);
    let two = ping("10.77.0.3:0", "10.77.0.2:47998");
    hears(&[first, second]);
    drop((one, noise));
    hears(&[second]);
    drop(two);
    hears(&[]);
    let six = ping("[fd77::3]:0", "[fd77::2]:47998");
    hears(&["fd77::3".parse().unwrap()]);
    drop(six);

    // Nothing holds on to the network of a seat once the stream is over.
    let ears = || {
        let raw = |table: &str| {
            let text = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")).unwrap();
            text.lines().count() - 1
        };
        raw("raw") + raw("raw6")
    };
    assert_eq!(ears(), 2);
    drop((question, answer, sunshine));
    until("the end of the stream", || {
        seat.streams().unwrap().is_none().then_some(())
    });
    until("the end of listening", || (ears() == 0).then_some(()));
    // And the next one is heard again.
    let _sunshine = bind(47998);
    let _one = ping("10.77.0.1:0", "10.77.0.2:47998");
    hears(&[first]);
}

/// A Moonlight, as far as this is about it: it calls, and gets packets for as long as Sunshine sends them.
struct Viewer {
    here: SocketAddr,
    /// When the last packet came, and the longest time without one.
    got: Arc<Mutex<(Instant, Duration)>>,
    _stop: Sender<()>,
}

impl Viewer {
    fn new(from: &str, to: &str) -> Viewer {
        let socket = UdpSocket::bind(from).unwrap();
        socket.connect(to).unwrap();
        socket.set_read_timeout(Some(ms(20))).unwrap();
        let here = socket.local_addr().unwrap();
        let got = Arc::new(Mutex::new((Instant::now(), Duration::ZERO)));
        let (stop, stopped) = channel();
        let last = got.clone();
        std::thread::spawn(move || {
            let mut called = None;
            while stopped.try_recv() == Err(TryRecvError::Empty) {
                if called.is_none_or(|t: Instant| t.elapsed() > ms(250)) {
                    let _ = socket.send(b"PING");
                    called = Some(Instant::now());
                }
                if socket.recv(&mut [0; 64]).is_ok() {
                    let mut last = last.lock().unwrap();
                    *last = (Instant::now(), last.1.max(last.0.elapsed()));
                }
            }
        });
        let viewer = Viewer {
            here,
            got,
            _stop: stop,
        };
        until("a picture", || viewer.sees().then_some(()));
        *viewer.got.lock().unwrap() = (Instant::now(), Duration::ZERO);
        viewer
    }

    fn sees(&self) -> bool {
        let (last, _) = *self.got.lock().unwrap();
        last.elapsed() < ms(200)
    }

    fn gap(&self) -> Duration {
        self.got.lock().unwrap().1
    }
}

/// Sunshine: whoever calls gets packets until it lets go of them.
struct Sunshine {
    dropped: Arc<Mutex<Vec<SocketAddr>>>,
    /// Whoever has called, and when they last did.
    heard: Arc<Mutex<HashMap<SocketAddr, Instant>>>,
    stop: Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

impl Sunshine {
    fn new(seat: &Seat) -> Sunshine {
        let socket = in_network(seat, || UdpSocket::bind("[::]:47998").unwrap());
        socket.set_read_timeout(Some(ms(5))).unwrap();
        let dropped: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
        let heard: Arc<Mutex<HashMap<SocketAddr, Instant>>> = Arc::default();
        let (stop, stopped) = channel();
        let (gone, calls) = (dropped.clone(), heard.clone());
        let thread = std::thread::spawn(move || {
            let mut all: Vec<SocketAddr> = Vec::new();
            let real = |a: &SocketAddr| SocketAddr::new(a.ip().to_canonical(), a.port());
            while stopped.try_recv() == Err(TryRecvError::Empty) {
                if let Ok((_, from)) = socket.recv_from(&mut [0; 64]) {
                    calls.lock().unwrap().insert(real(&from), Instant::now());
                    if !all.contains(&from) {
                        all.push(from);
                    }
                }
                for to in &all {
                    if !gone.lock().unwrap().contains(&real(to)) {
                        let _ = socket.send_to(&[7; 1000], to);
                    }
                }
            }
        });
        Sunshine {
            dropped,
            heard,
            stop,
            thread,
        }
    }

    fn hears(&self, viewer: &Viewer) -> bool {
        let last = self.heard.lock().unwrap().get(&viewer.here).copied();
        last.is_some_and(|t| t.elapsed() < ms(600))
    }

    fn lets_go_of(&self, viewer: &Viewer) {
        self.dropped.lock().unwrap().push(viewer.here);
    }

    /// The last stream is over.
    fn closes(self) {
        drop(self.stop);
        self.thread.join().unwrap();
    }
}

/// A seat with a Sunshine, and what the tests about ending a stream ask of it.
struct Stage {
    seat: Seat,
}

impl Stage {
    fn new() -> Stage {
        let seat = seat();
        wire(&seat);
        Stage { seat }
    }

    /// Those who are cut off, with IPv4 and with IPv6.
    fn routes(&self) -> [String; 2] {
        ["-4", "-6"].map(|f| ip_inside(&self.seat, &format!("{f} route show proto 213")))
    }

    fn no_routes(&self) {
        assert_eq!(self.routes(), ["", ""], "a route is left");
    }

    /// They go when the Moonlight falls silent, which takes two seconds and a half to be seen.
    fn no_routes_soon(&self) {
        until("the end of the routes", || {
            (self.routes() == ["", ""]).then_some(())
        });
    }

    fn streams(&self, who: &[IpAddr]) {
        assert_eq!(self.seat.streams().unwrap().as_deref(), Some(who));
    }

    /// The same for a whole second.
    fn streams_on(&self, who: &[IpAddr]) {
        for _ in 0..10 {
            self.streams(who);
            sleep(ms(100));
        }
    }

    fn streams_soon(&self, who: &[IpAddr]) {
        until(&format!("{who:?}"), || {
            (self.seat.streams().unwrap().as_deref() == Some(who)).then_some(())
        });
    }

    /// Cuts them off in a thread of its own, which has begun when this returns.
    fn cut(&self, who: &[IpAddr]) -> Cutting {
        let (seat, all, start) = (self.seat.clone(), who.to_vec(), Instant::now());
        let cutting = std::thread::spawn(move || (seat.cut(&all), start.elapsed()));
        until("the routes", || {
            let there = self.routes().concat();
            who.iter()
                .all(|ip| there.contains(&ip.to_string()))
                .then_some(())
        });
        cutting
    }
}

type Cutting = std::thread::JoinHandle<(std::io::Result<()>, Duration)>;

fn device(n: u8) -> (IpAddr, impl Fn() -> Viewer) {
    let from = format!("10.77.0.{n}:0");
    let viewer = move || Viewer::new(&from, "10.77.0.2:47998");
    ([10, 77, 0, n].into(), viewer)
}

/// The threads of this program that keep a route.
fn keepers() -> usize {
    let names = std::fs::read_dir("/proc/self/task").unwrap().flatten();
    let names = names.filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok());
    names.filter(|name| name == "hush\n").count()
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn a_stream_is_cut_off() {
    let stage = Stage::new();
    let ((first, tv), (second, tablet), (third, phone)) = (device(1), device(3), device(4));
    let sunshine = Sunshine::new(&stage.seat);
    let one = tv();
    stage.streams_soon(&[first]);
    let two = tablet();
    stage.streams_soon(&[first, second]);

    // One of two. The other one must not notice.
    let cutting = stage.cut(&[first]);
    until("the end of the picture", || (!one.sees()).then_some(()));
    stage.streams_on(&[second]);
    stage.streams_on(&[second]);
    assert!(!cutting.is_finished(), "Sunshine still sends");
    sunshine.lets_go_of(&one);
    let (done, took) = cutting.join().unwrap();
    done.unwrap();
    assert!(took < ms(5000), "{took:?}");
    // It goes on calling for a while. That is no picture, and Sunshine must not hear it: what comes from there would
    // hurt the next one.
    assert_eq!(stage.routes(), ["blackhole 10.77.0.1 \n", ""]);
    stage.streams_on(&[second]);
    assert!(!sunshine.hears(&one) && sunshine.hears(&two));
    stage.streams_on(&[second]);
    assert_eq!(stage.routes(), ["blackhole 10.77.0.1 \n", ""]);
    assert!(two.sees() && two.gap() < ms(100), "{:?}", two.gap());
    // When it has given up, it may come back, and is there at once.
    drop(one);
    stage.no_routes_soon();
    let one = tv();
    stage.streams_soon(&[second, first]);

    // Both at once, and so the last one. Then Sunshine closes its sockets.
    let cutting = stage.cut(&[first, second]);
    until("the end of the pictures", || {
        (!one.sees() && !two.sees()).then_some(())
    });
    // Somebody is there, but who?
    stage.streams(&[]);
    sunshine.closes();
    let (done, took) = cutting.join().unwrap();
    done.unwrap();
    assert!(took < ms(2000), "{took:?}");
    assert_eq!(stage.seat.streams().unwrap(), None);
    // The next one comes while these are still calling.
    let sunshine = Sunshine::new(&stage.seat);
    let next = phone();
    stage.streams_soon(&[third]);
    stage.streams_on(&[third]);
    assert!(sunshine.hears(&next));
    assert!(!sunshine.hears(&one) && !sunshine.hears(&two));
    drop((one, two));
    stage.no_routes_soon();
    until("the end of the thread", || (keepers() == 0).then_some(()));

    // Sunshine may already be through with it.
    sunshine.lets_go_of(&next);
    sleep(ms(200));
    drop(next);
    sleep(ms(1200));
    stage.seat.cut(&[third]).unwrap();
    stage.no_routes_soon();

    // Nothing holds on to the network of a seat that has ended.
    let last = tv();
    stage.streams_soon(&[first]);
    let cutting = stage.cut(&[first]);
    until("the end of the picture", || (!last.sees()).then_some(()));
    sunshine.lets_go_of(&last);
    cutting.join().unwrap().0.unwrap();
    // A thread gets its name only when it runs for the first time.
    until("the thread", || (keepers() == 1).then_some(()));
    let start = Instant::now();
    let next = restarted(&stage.seat);
    until("the end of the thread", || (keepers() == 0).then_some(()));
    assert!(start.elapsed() < ms(1500), "{:?}", start.elapsed());
    assert_eq!(ip_inside(&next, "route show proto 213"), "");
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn cutting_off_waits_where_the_seat_hears_everybody() {
    let stage = Stage::new();
    let ((first, tv), (second, tablet)) = (device(1), device(3));
    let sunshine = Sunshine::new(&stage.seat);
    let two = tablet();
    stage.streams_soon(&[second]);

    // That is so with the other kind of address.
    let third: IpAddr = "fd77::3".parse().unwrap();
    let six = Viewer::new("[fd77::3]:0", "[fd77::2]:47998");
    stage.streams_soon(&[second, third]);
    let cutting = stage.cut(&[third]);
    until("the end of the picture", || (!six.sees()).then_some(()));
    sunshine.lets_go_of(&six);
    sleep(ms(5500));
    assert!(sunshine.hears(&six));
    assert!(!cutting.is_finished(), "it still calls");
    stage.streams(&[second]);
    drop(six);
    let (done, took) = cutting.join().unwrap();
    done.unwrap();
    assert!(took < ms(9500), "{took:?}");
    stage.no_routes();
    stage.streams(&[second]);

    // And in a seat whose kernel is not told to be strict. This is the last one.
    inside(
        &stage.seat,
        "echo 0 >/proc/sys/net/ipv4/conf/eth0/rp_filter",
    );
    let cutting = stage.cut(&[second]);
    until("the end of the picture", || (!two.sees()).then_some(()));
    sunshine.closes();
    sleep(ms(1500));
    let sunshine = Sunshine::new(&stage.seat);
    // Somebody comes, and it is not the old one.
    stage.streams_on(&[]);
    assert!(sunshine.hears(&two));
    assert!(!cutting.is_finished(), "it still calls");
    drop(two);
    let (done, took) = cutting.join().unwrap();
    done.unwrap();
    assert!(took < ms(6500), "{took:?}");
    stage.no_routes();
    // Either of the two settings is enough.
    inside(&stage.seat, "echo 1 >/proc/sys/net/ipv4/conf/all/rp_filter");
    let one = tv();
    stage.streams_soon(&[first]);
    let cutting = stage.cut(&[first]);
    until("the end of the picture", || (!one.sees()).then_some(()));
    sunshine.lets_go_of(&one);
    let (done, took) = cutting.join().unwrap();
    done.unwrap();
    assert!(took < ms(3000), "{took:?}");
    assert_eq!(keepers(), 1);
    drop(one);
    stage.no_routes_soon();
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn cutting_off_fails_and_leaves_nothing() {
    let stage = Stage::new();
    let (first, tv) = device(1);
    let _sunshine = Sunshine::new(&stage.seat);

    // It has no effect if the seat sends its packets another way. Then the picture is still there.
    let one = tv();
    stage.streams_soon(&[first]);
    ip_inside(&stage.seat, "route add 10.77.0.0/24 dev eth0 table 100");
    ip_inside(&stage.seat, "rule add pref 100 table 100");
    let error = stage.seat.cut(&[first]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
    stage.no_routes();
    assert!(one.sees());
    stage.streams(&[first]);
    ip_inside(&stage.seat, "rule del pref 100 table 100");
    let local = "fe80::1".parse().unwrap();
    assert_eq!(
        stage.seat.cut(&[local]).unwrap_err().kind(),
        ErrorKind::Unsupported
    );

    // Whatever ends the service in the middle of it, the next one makes up for that.
    ip_inside(&stage.seat, "route add 10.77.0.1/32 dev lo proto 213");
    ip_inside(&stage.seat, "route add blackhole 10.77.0.9/32 proto 213");
    ip_inside(&stage.seat, "-6 route add fd77::9/128 dev lo proto 213");
    until("the end of the picture", || (!one.sees()).then_some(()));
    stage.seat.pardon().unwrap();
    stage.no_routes();
    until("the picture", || one.sees().then_some(()));
    stage.seat.pardon().unwrap();

    // And if the seat ends in the middle of it, nothing hangs.
    let cutting = stage.cut(&[first]);
    let start = Instant::now();
    let next = restarted(&stage.seat);
    let error = cutting.join().unwrap().0.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    assert!(start.elapsed() < ms(1500), "{:?}", start.elapsed());
    assert_eq!(ip_inside(&next, "route show proto 213"), "");
}

// ---- a seat that is not nice

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn planted_files_lead_nowhere() {
    let seat = seat();
    seat.exec("ln -sf /run/host-secret /tmp/a.log; ln -sf /proc/1/root/run/host-secret /tmp/b.log; mkfifo /tmp/c.log; echo 'of the seat' > /tmp/d.log; ln -sf d.log /tmp/e.log").unwrap();
    until("the last file", || {
        Some(read(&seat, "/tmp/e.log")).filter(|t| t == "of the seat\n")
    });
    assert_eq!(
        std::fs::read_to_string("/run/host-secret").unwrap(),
        "the host's own\n"
    );
    // Opened the plain way the first one does lead to the host.
    assert_eq!(
        std::fs::read_to_string(format!("/proc/{}/root/tmp/a.log", seat.pid)).unwrap(),
        "the host's own\n"
    );
    assert_eq!(
        seat.open("/tmp/a.log").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(seat.open("/tmp/b.log").is_err());
    assert_eq!(
        seat.open("/tmp/c.log").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(seat.open("/etc/shadow").is_ok());
    assert!(seat.open("/run/host-secret").is_err());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn planted_sockets_are_not_taken_for_sway() {
    let seat = seat();
    // One of the host that a link points to, one of somebody else in the seat, and a dead one.
    let host = std::os::unix::net::UnixListener::bind("/run/user/1000/host.sock").unwrap();
    host.set_nonblocking(true).unwrap();
    seat.exec("ln -s /run/user/1000/host.sock /run/user/1000/wayland-0")
        .unwrap();
    until("the link", || {
        std::fs::symlink_metadata(format!("/proc/{}/root/run/user/1000/wayland-0", seat.pid)).ok()
    });
    Camera::connect(&seat).unwrap().shot(100, 50).unwrap();
    assert!(host.accept().is_err());

    seat.exec("rm /run/user/1000/wayland-0").unwrap();
    until("the end of the link", || {
        std::fs::symlink_metadata(format!("/proc/{}/root/run/user/1000/wayland-0", seat.pid))
            .is_err()
            .then_some(())
    });
    let _foreign = Log::of(
        &seat,
        "foreign",
        "witness socket /run/user/1000/wayland-0 stay",
    );
    let _dead = Log::of(&seat, "dead", "witness socket /run/user/1000/wayland-2");
    Camera::connect(&seat).unwrap().shot(100, 50).unwrap();
    // The real one is gone, the others are all there is.
    seat.exec("mv /run/user/1000/wayland-1 /run/user/1000/kept")
        .unwrap();
    let error = until("an error", || Camera::connect(&seat).err());
    assert_eq!(error.kind(), ErrorKind::ConnectionRefused, "{error}");
    seat.exec("mv /run/user/1000/kept /run/user/1000/wayland-1; rm /run/user/1000/wayland-0 /run/user/1000/wayland-2").unwrap();
    until("the real one", || Camera::connect(&seat).ok());
}

#[test]
#[ignore = "needs the container of tests/seatio/run.sh"]
fn when_sway_ends_so_does_everything_made_from_it() {
    let old = seat();
    let mut camera = Camera::connect(&old).unwrap();
    let mut remote = Remote::connect(&old).unwrap();
    remote.key(1, true).unwrap();
    // Killed, so that its sockets stay behind.
    let new = restarted(&old);
    assert!(!old.alive());
    // Its last thread may close the connections a moment later.
    until("the end of the connections", || {
        remote.motion(1.0, 1.0).is_err().then_some(())
    });
    let start = Instant::now();
    assert!(camera.shot(100, 50).is_err());
    for gone in [
        old.windows().map(drop),
        old.focus(1),
        old.open("/etc/hostname").map(drop),
        Remote::connect(&old).map(drop),
    ] {
        let error = gone.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    }
    drop((camera, remote));
    assert!(start.elapsed() < ms(1000), "{:?}", start.elapsed());

    let left: Vec<PathBuf> = std::fs::read_dir(format!("/proc/{}/root/run/user/1000", new.pid))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(
        left.iter()
            .filter(|p| p.to_string_lossy().contains("sway-ipc"))
            .count()
            == 2,
        "{left:?}"
    );
    assert!(matches!(
        new.output().unwrap(),
        Some(Output { width: 1280, .. })
    ));
    let (mut log, _) = show(&new, "red");
    Remote::connect(&new).unwrap().text("a").unwrap();
    log.wait("key 30 1");
    Camera::connect(&new).unwrap().shot(100, 50).unwrap();
}
