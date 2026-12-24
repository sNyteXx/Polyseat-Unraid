//! Getting in: the greeting, the key, the user, and everybody who is not a device.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use super::device::{Cut, Device, Door, Nature, User};
use super::{Folder, folder, seconds};
use crate::{Adb, Error, Key};

fn device(door: Door) -> Device {
    Device::new(Nature {
        door,
        ..Nature::default()
    })
}

fn key() -> (Key, Folder) {
    let dir = folder("key");
    (Key::open(&dir.join("adbkey.pem")).unwrap(), dir)
}

/// What an attempt to get in is answered with, if not with a connection.
fn turned_away(device: &Device, key: &Key, wait: Duration) -> Error {
    match Adb::connect(&device.addr, key, wait) {
        Ok(_) => panic!("it let us in"),
        Err(e) => e,
    }
}

fn unreachable(door: Door) -> String {
    let (key, _dir) = key();
    match turned_away(&device(door), &key, seconds(5)) {
        Error::Unreachable(why) => why,
        e => panic!("{e:?}"),
    }
}

#[test]
fn a_device_that_knows_the_key_only_wants_a_signature() {
    let (key, _dir) = key();
    for cut in [Cut::Packets, Cut::Bytes, Cut::Joined] {
        let device = Device::new(Nature {
            door: Door::Locked(User::NeverLooks),
            cut,
            ..Nature::default()
        });
        device.knows(key.public());
        let mut adb = Adb::connect(&device.addr, &key, Duration::ZERO).unwrap();
        assert_eq!(adb.shell("echo in", seconds(5)).unwrap(), "in\n");
        assert_eq!(device.asked(), 0, "{cut:?}");
    }
}

#[test]
fn a_device_that_does_not_know_the_key_asks_its_user_once() {
    let (key, _dir) = key();
    let (other, _other_dir) = self::key();
    let device = device(Door::Locked(User::Confirms(Duration::from_millis(400))));
    // Somebody else's key opens nothing.
    device.knows(other.public());

    let start = Instant::now();
    let adb = Adb::connect(&device.addr, &key, seconds(20)).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(400));
    assert_eq!(device.asked(), 1);
    drop(adb);

    let adb = Adb::connect(&device.addr, &key, Duration::ZERO).unwrap();
    assert_eq!(device.asked(), 1);
    drop(adb);
}

#[test]
fn a_user_who_never_looks_is_waited_for_and_no_longer() {
    let (key, _dir) = key();
    let device = device(Door::Locked(User::NeverLooks));
    let start = Instant::now();
    let error = turned_away(&device, &key, Duration::from_millis(700));
    let waited = start.elapsed();
    assert!(matches!(error, Error::Unconfirmed), "{error:?}");
    assert!(waited >= Duration::from_millis(700), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    assert_eq!(device.asked(), 1);
}

#[test]
fn a_look_at_a_device_does_not_put_a_question_on_its_screen() {
    let (key, _dir) = key();
    // This user says yes to everything, so whoever asks once gets in the second time.
    let device = device(Door::Locked(User::Confirms(Duration::ZERO)));
    for _ in 0..2 {
        let error = turned_away(&device, &key, Duration::ZERO);
        assert!(matches!(error, Error::Unconfirmed), "{error:?}");
    }
    assert_eq!(device.asked(), 0);
}

#[test]
fn a_port_that_wants_pairing_is_the_wrong_one() {
    let (key, _dir) = key();
    match turned_away(&device(Door::Pairing), &key, seconds(5)) {
        Error::Refused(why) => assert!(why.contains("network debugging"), "{why}"),
        e => panic!("{e:?}"),
    }
}

#[test]
fn whoever_hangs_up_is_not_reached() {
    for at in [b"CNXN", b"AUTH"] {
        let why = unreachable(Door::HangsUpAt(at));
        assert!(why.contains("closed the connection"), "{why}");
    }
}

/// The greeting of a device, with the fields that can be wrong.
fn greeting(length: u32, sum: u32, magic: u32) -> Vec<u8> {
    let command = u32::from_le_bytes(*b"CNXN");
    let words = [command, 0x0100_0001, 4096, length, sum, magic];
    let mut packet: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    packet.extend(b"device::");
    packet
}

/// The sum of `device::`, and the other form of `CNXN`.
const SUM: u32 = 740;
const MAGIC: u32 = 0xb1a7_b1bc;

#[test]
fn whoever_speaks_something_else_is_not_reached() {
    let http = b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n";
    let why = unreachable(Door::Says(http.to_vec()));
    assert!(why.contains("not ADB"), "{why}");
    for (greeting, meaning) in [
        (greeting(8, SUM, MAGIC + 1), "not ADB"),
        (greeting(8, SUM + 1, MAGIC), "damaged"),
        // Whoever believed this would wait for it, or make room for it.
        (greeting(u32::MAX, SUM, MAGIC), "longer than was agreed"),
    ] {
        let start = Instant::now();
        let why = unreachable(Door::Says(greeting));
        assert!(why.contains(meaning), "{why}");
        assert!(start.elapsed() < seconds(5));
    }
}

#[test]
fn a_device_may_leave_out_the_sums() {
    for sum in [SUM, 0] {
        let device = device(Door::Says(greeting(8, sum, MAGIC)));
        Adb::connect(&device.addr, &Key::none(), Duration::ZERO).unwrap();
    }
}

#[test]
fn whoever_says_nothing_is_given_up() {
    let start = Instant::now();
    // The start of a packet that never goes on.
    let why = unreachable(Door::Says(greeting(8, SUM, MAGIC)[..30].to_vec()));
    assert!(why.contains("does not answer"), "{why}");
    assert!(start.elapsed() < seconds(15));
}

#[test]
fn nothing_is_signed_that_is_not_a_token() {
    for length in [0, 19, 21, 256] {
        let why = unreachable(Door::Token(length));
        assert!(why.contains("not ADB"), "{why}");
    }
}

#[test]
fn a_closed_port_says_what_to_switch_on() {
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    match Adb::connect(&addr.to_string(), &Key::none(), Duration::ZERO) {
        Err(Error::Unreachable(why)) => {
            assert!(why.starts_with(&addr.to_string()), "{why}");
            assert!(why.contains("network debugging is off"), "{why}");
        }
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("nobody is there"),
    }
}
