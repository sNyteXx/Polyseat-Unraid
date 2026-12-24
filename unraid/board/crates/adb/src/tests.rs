//! Over real sockets, against a device that is made up but runs its commands in a real shell.
#![allow(clippy::unwrap_used)]

mod connect;
mod device;
mod key;
mod moonlight;
mod shell;

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::{Adb, Key};
use device::Device;

/// A directory of its own for whoever needs one, for as long as that is.
struct Folder(PathBuf);

fn folder(name: &str) -> Folder {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("adb-{}-{n}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Folder(dir)
}

impl Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A connection to a device that lets everybody in.
fn enter(device: &Device) -> Adb {
    Adb::connect(&device.addr, &Key::none(), Duration::ZERO).unwrap()
}

fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}
