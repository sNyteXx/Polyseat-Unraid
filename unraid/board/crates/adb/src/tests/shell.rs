//! Commands, and what can happen to them on the way.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::device::{Cut, Device, Nature};
use super::{enter, seconds};
use crate::Error;

fn kind(error: &Error) -> ErrorKind {
    match error {
        Error::Io(e) => e.kind(),
        e => panic!("{e:?}"),
    }
}

#[test]
fn the_output_arrives_whole_however_it_is_cut() {
    for (cut, piece) in [
        (Cut::Packets, 4096),
        (Cut::Packets, 64 * 1024),
        (Cut::Bytes, 50),
        (Cut::Joined, 7),
        (Cut::Joined, 4096),
    ] {
        let device = Device::new(Nature {
            cut,
            piece,
            ..Nature::default()
        });
        let mut adb = enter(&device);
        let lines = if piece < 4096 { 200 } else { 30_000 };
        let expected: String = (1..=lines).map(|n| format!("{n}\n")).collect();
        for _ in 0..2 {
            let output = adb.shell(&format!("seq {lines}"), seconds(30)).unwrap();
            assert!(
                output == expected,
                "{cut:?}, {piece}: {} bytes",
                output.len()
            );
        }
        assert_eq!(adb.shell("true", seconds(5)).unwrap(), "");
    }
}

#[test]
fn errors_are_part_of_the_output() {
    let device = Device::new(Nature::default());
    let mut adb = enter(&device);
    let output = adb
        .shell("echo one; echo two >&2; no-such-command", seconds(5))
        .unwrap();
    assert!(output.starts_with("one\ntwo\n"), "{output}");
    assert!(output.contains("no-such-command"), "{output}");
}

#[test]
fn a_command_that_takes_too_long_does_not_answer_the_next_one() {
    let device = Device::new(Nature::default());
    let mut adb = enter(&device);
    let start = Instant::now();
    let error = adb.shell("echo early; sleep 1; echo late", Duration::from_millis(300));
    let error = error.unwrap_err();
    assert_eq!(kind(&error), ErrorKind::TimedOut);
    assert!(error.to_string().contains("sleep 1"), "{error}");
    assert!(start.elapsed() < Duration::from_millis(900));
    // Long enough for the first one to finish in the meantime.
    assert_eq!(
        adb.shell("sleep 1.2; echo next", seconds(5)).unwrap(),
        "next\n"
    );
    assert_eq!(device.closed(), [1]);
}

#[test]
fn a_command_that_is_accepted_too_late_is_closed_then() {
    let device = Device::new(Nature {
        accept: Duration::from_millis(500),
        ..Nature::default()
    });
    let mut adb = enter(&device);
    let error = adb
        .shell("echo late; sleep 5", Duration::from_millis(100))
        .unwrap_err();
    assert_eq!(kind(&error), ErrorKind::TimedOut);
    // At this moment there is nothing that could be closed yet.
    assert_eq!(device.closed(), []);
    assert_eq!(adb.shell("echo next", seconds(5)).unwrap(), "next\n");
    assert_eq!(device.closed(), [1]);
}

#[test]
fn the_end_of_a_command_that_was_given_up_is_not_that_of_the_next() {
    let device = Device::new(Nature {
        accept: Duration::from_millis(300),
        may_cross: true,
        ..Nature::default()
    });
    let mut adb = enter(&device);
    // Accepted and finished in one go, after nobody waits for it any more.
    let error = adb.shell("true", Duration::from_millis(50)).unwrap_err();
    assert_eq!(kind(&error), ErrorKind::TimedOut);
    assert_eq!(adb.shell("echo next", seconds(5)).unwrap(), "next\n");
}

#[test]
fn a_command_that_never_stops_talking_is_stopped() {
    let device = Device::new(Nature::default());
    let mut adb = enter(&device);
    let error = adb.shell("yes", seconds(20)).unwrap_err();
    assert_eq!(kind(&error), ErrorKind::InvalidData);
    assert!(error.to_string().contains("too much output"), "{error}");
    assert_eq!(adb.shell("echo next", seconds(5)).unwrap(), "next\n");
    assert_eq!(device.closed(), [1]);
}

#[test]
fn a_device_may_refuse_to_run_commands() {
    let device = Device::new(Nature {
        runs_commands: false,
        ..Nature::default()
    });
    let mut adb = enter(&device);
    for _ in 0..2 {
        let error = adb.shell("echo", seconds(5)).unwrap_err();
        assert!(matches!(error, Error::Refused(_)), "{error:?}");
    }
}

#[test]
fn a_broken_connection_is_an_error_and_stays_one() {
    let device = Device::new(Nature {
        breaks_off: true,
        ..Nature::default()
    });
    let mut adb = enter(&device);
    let error = adb.shell("echo half of it", seconds(5)).unwrap_err();
    assert_eq!(kind(&error), ErrorKind::UnexpectedEof);
    let start = Instant::now();
    assert!(adb.shell("echo", seconds(5)).is_err());
    assert!(start.elapsed() < seconds(1));
}

#[test]
fn what_cannot_be_sent_is_not_sent() {
    let device = Device::new(Nature::default());
    let mut adb = enter(&device);
    // The device accepts 4096 bytes, of which seven are not the command's.
    let long = format!("echo {:#>1$}", "", 4096 - 7 - 5);
    assert!(adb.shell(&long, seconds(5)).is_ok());
    for command in [format!("{long}#"), "echo \0".into()] {
        let error = adb.shell(&command, seconds(5)).unwrap_err();
        assert_eq!(kind(&error), ErrorKind::InvalidInput);
    }
    assert_eq!(device.commands(), [long]);
}
