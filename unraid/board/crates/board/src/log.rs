//! The log: one line per event, bounded, with one older copy. Nothing secret is ever written to it.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::util;

const MAX: u64 = 256 * 1024;

static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What is written from now on goes there, the last words of a fault included.
pub fn start(path: &Path) {
    *util::lock(&LOG) = Some(path.to_owned());
    std::panic::set_hook(Box::new(|why| crate::log!("{why}")));
}

/// Opened for every line: supervisor and service share the file, and either may have moved it since.
fn append(path: &Path, line: &str) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.len() > MAX) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        fs::rename(path, old)?;
    }
    // Never through a symlink: the directory is ours, the habit is cheap.
    File::options()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?
        .write_all(line.as_bytes())
}

pub fn write(text: &str) {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(600)
        .collect();
    let line = format!("{} [board] {text}\n", util::stamp(util::now()));
    let path = util::lock(&LOG);
    if !path.as_ref().is_some_and(|p| append(p, &line).is_ok()) {
        eprint!("{line}");
    }
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::log::write(&format!($($a)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_small() {
        let dir = std::env::temp_dir().join(format!("board-log-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, old) = (dir.join("board.log"), dir.join("board.log.1"));
        append(&file, "first\n").unwrap();
        append(&file, &"x".repeat(MAX as usize)).unwrap();
        // The other process moves the file, and the next line of this one goes to the new one.
        append(&file, "second\n").unwrap();
        append(&file, "third\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "second\nthird\n");
        assert!(fs::read_to_string(&old).unwrap().starts_with("first\nx"));
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&old, &file).unwrap();
        assert!(append(&file, "no\n").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
