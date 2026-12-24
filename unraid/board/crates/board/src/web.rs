//! The app itself. Its files are part of this program, so an update cannot leave an old half behind.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read};
use std::sync::OnceLock;

use crate::http::{Reply, Request};
use crate::util;

struct Page {
    path: &'static str,
    kind: &'static str,
    body: &'static [u8],
}

macro_rules! files {
    ($($path:literal $file:literal $kind:literal),* $(,)?) => {
        &[$(Page { path: $path, kind: $kind, body: include_bytes!(concat!("../../../web/", $file)) }),*]
    };
}

const FILES: &[Page] = files! {
    "/" "index.html" "text/html; charset=utf-8",
    "/board.css" "board.css" "text/css; charset=utf-8",
    "/app.js" "app.js" "text/javascript; charset=utf-8",
    "/fps.js" "fps.js" "text/javascript; charset=utf-8",
    "/chip.js" "chip.js" "text/javascript; charset=utf-8",
    "/remote.js" "remote.js" "text/javascript; charset=utf-8",
    "/sw.js" "sw.js" "text/javascript; charset=utf-8",
    "/manifest.webmanifest" "manifest.webmanifest" "application/manifest+json",
    "/icon.svg" "icon.svg" "image/svg+xml",
    "/icon-192.png" "icon-192.png" "image/png",
    "/icon-512.png" "icon-512.png" "image/png",
    "/icon-mask.png" "icon-mask.png" "image/png",
    "/badge.png" "badge.png" "image/png",
    "/saira.woff2" "saira.woff2" "font/woff2",
    "/tablet" "tablet.html" "text/html; charset=utf-8",
    "/tablet.js" "tablet.js" "text/javascript; charset=utf-8",
};

const HELPER: &str = include_str!("../../../helper/windows.ps1");
/// Where an Android device gets its helper, and the file next to this program that has it. It is signed with a key of its
/// own, which not everybody has who builds this program, so there may be none.
pub const ANDROID: &str = "/helper/android.apk";
const APK: &str = "polyseat-helper.apk";
pub const NO_ANDROID: &str = "Dieses Board bringt den Helfer für Android nicht mit";
const APK_MOST: u64 = 8 << 20;

/// Another one with every change of the app, whatever the number of this program says.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let mut all = ring::digest::Context::new(&ring::digest::SHA256);
        FILES.iter().for_each(|f| all.update(f.body));
        util::hex(all.finish().as_ref())[..12].to_owned()
    })
}

pub fn file(r: &Request) -> Option<Reply> {
    let f = FILES.iter().find(|f| f.path == r.path)?;
    // The page knows which one it is, so that a phone that shows a kept one notices.
    let body: Cow<'static, [u8]> = match f.path {
        "/" => String::from_utf8_lossy(f.body)
            .replace("@VERSION@", version())
            .into_bytes()
            .into(),
        _ => f.body.into(),
    };
    let tag = format!(
        "\"{}\"",
        &util::hex(ring::digest::digest(&ring::digest::SHA256, &body).as_ref())[..16]
    );
    if r.header("If-None-Match").is_some_and(|t| {
        t.split(',')
            .any(|t| t.trim().trim_start_matches("W/") == tag)
    }) {
        return Some(
            Reply::new(304, f.kind, &b""[..])
                .with("ETag", tag)
                .with("Cache-Control", "no-cache"),
        );
    }
    Some(
        Reply::new(200, f.kind, body)
            .with("ETag", tag)
            .with("Cache-Control", "no-cache"),
    )
}

fn apk() -> io::Result<File> {
    File::open(std::env::current_exe()?.with_file_name(APK))
}

pub fn has_android() -> bool {
    apk().is_ok()
}

/// The helper for Android, the same file for everybody: its key is something it asks for itself.
pub fn android() -> Reply {
    let mut b = Vec::new();
    match apk().and_then(|f| f.take(APK_MOST).read_to_end(&mut b)) {
        Ok(_) => Reply::new(200, "application/vnd.android.package-archive", b)
            .with(
                "Content-Disposition",
                format!("attachment; filename=\"{APK}\""),
            )
            .with("Cache-Control", "no-cache"),
        Err(_) => Reply::error(404, NO_ANDROID),
    }
}

/// The Windows helper, with this board's address and its own key in it.
pub fn helper(base: &str, key: &str) -> Reply {
    let text = HELPER.replace("@BOARD@", base).replace("@KEY@", key);
    Reply::new(200, "text/plain; charset=utf-8", text.into_bytes())
        .with("Cache-Control", "no-store")
}
