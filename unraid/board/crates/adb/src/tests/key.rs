//! The key as a file, and next to what the real tool makes of it.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use super::folder;
use crate::Key;

#[test]
fn it_is_made_once_and_only_for_its_owner() {
    let dir = folder("key");
    // What a crash in the middle leaves behind, readable for everybody.
    fs::write(dir.join("adbkey.new"), "half a key").unwrap();
    fs::set_permissions(dir.join("adbkey.new"), fs::Permissions::from_mode(0o644)).unwrap();

    let first = Key::open(&dir.join("adbkey.pem")).unwrap();
    let file = dir.join("adbkey.pem");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let content = fs::read(&file).unwrap();
    assert!(!dir.join("adbkey.new").exists());

    let second = Key::open(&dir.join("adbkey.pem")).unwrap();
    assert_eq!(first.public(), second.public());
    assert_eq!(content, fs::read(&file).unwrap());

    let other = folder("key");
    assert_ne!(
        first.public(),
        Key::open(&other.join("adbkey.pem")).unwrap().public()
    );
}

/// Otherwise the user would be asked about a key that is gone before they answer.
#[test]
fn two_that_need_the_first_key_at_once_get_the_same() {
    let dir = folder("key");
    let keys: Vec<String> = thread::scope(|scope| {
        let open = || {
            Key::open(&dir.join("adbkey.pem"))
                .unwrap()
                .public()
                .to_owned()
        };
        let all: Vec<_> = (0..4).map(|_| scope.spawn(open)).collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    assert!(keys.iter().all(|key| *key == keys[0]), "{keys:?}");
}

#[test]
fn a_damaged_key_is_an_error_and_stays() {
    let dir = folder("key");
    let file = dir.join("adbkey.pem");
    let short = Command::new("openssl").args(["genrsa", "1024"]).output();
    for (content, reason) in [
        (&b""[..], "openssl: "),
        (b"not a key", "openssl: "),
        (&short.unwrap().stdout, "2048 bits"),
    ] {
        fs::write(&file, content).unwrap();
        let error = Key::open(&dir.join("adbkey.pem"))
            .err()
            .expect("this is not a key");
        let message = error.to_string();
        assert!(message.contains(reason), "{message}");
        assert!(
            message.contains("adbkey.pem") && message.contains("deleted"),
            "{message}"
        );
        assert_eq!(fs::read(&file).unwrap(), content);
    }
}

/// openssl would ask for the password on the terminal, and a service would hang there for good.
#[test]
fn a_key_with_a_password_is_an_error_too() {
    let dir = folder("key");
    let made = Command::new("openssl")
        .args(["genrsa", "-aes128", "-passout", "pass:secret", "-out"])
        .arg(dir.join("adbkey.pem"))
        .arg("2048")
        .stderr(Stdio::null())
        .status();
    assert!(made.unwrap().success());
    assert!(Key::open(&dir.join("adbkey.pem")).is_err());
}

#[test]
fn a_place_that_does_not_exist_is_named() {
    let error = Key::open(Path::new("/nowhere/at/all")).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert!(error.to_string().contains("/nowhere/at/all"), "{error}");
}

/// `adb keygen` is the one command of the real tool that works without its daemon.
#[test]
fn it_is_the_same_key_for_the_real_tool() {
    let adb = Path::new("/usr/bin/adb");
    if !adb.exists() {
        eprintln!("skipped: there is no {}", adb.display());
        return;
    }
    let dir = folder("key");
    let file = dir.join("adbkey.pem");
    let made = Command::new(adb).arg("keygen").arg(&file).output().unwrap();
    assert!(made.status.success());

    let theirs = fs::read_to_string(dir.join("adbkey.pem.pub")).unwrap();
    let key = Key::open(&dir.join("adbkey.pem")).unwrap();
    let ours: Vec<&str> = key.public().split(' ').collect();
    assert_eq!(ours, [theirs.split(' ').next().unwrap(), "polyseat-board"]);
}

/// Android shows the MD5 sum of the decoded key, in capitals and with colons.
#[test]
fn the_fingerprint_is_the_one_on_the_screen() {
    let dir = folder("key");
    let key = Key::open(&dir.join("adbkey.pem")).unwrap();
    fs::write(dir.join("public"), key.public()).unwrap();
    let sum = Command::new("sh")
        .arg("-c")
        .arg("cut -d' ' -f1 public | base64 -d | md5sum | cut -c1-32")
        .current_dir(&*dir)
        .output()
        .unwrap();
    let print = key.fingerprint().unwrap();
    assert_eq!(print.len(), 47, "{print}");
    assert_eq!(print.matches(':').count(), 15, "{print}");
    let sum = String::from_utf8(sum.stdout).unwrap();
    assert_eq!(print.replace(':', ""), sum.trim().to_uppercase());
}
