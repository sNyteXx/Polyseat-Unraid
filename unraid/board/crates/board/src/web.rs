//! The app itself. Its files are part of this program, so an update cannot leave an old half behind.

use std::borrow::Cow;
use std::sync::OnceLock;

use crate::http::{Reply, Request};
use crate::util;

struct File {
    path: &'static str,
    kind: &'static str,
    body: &'static [u8],
}

macro_rules! files {
    ($($path:literal $file:literal $kind:literal),* $(,)?) => {
        &[$(File { path: $path, kind: $kind, body: include_bytes!(concat!("../../../web/", $file)) }),*]
    };
}

const FILES: &[File] = files! {
    "/" "index.html" "text/html; charset=utf-8",
    "/board.css" "board.css" "text/css; charset=utf-8",
    "/app.js" "app.js" "text/javascript; charset=utf-8",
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
};

const HELPER: &str = include_str!("../../../helper/windows.ps1");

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

/// The Windows helper, with this board's address and its own key in it.
pub fn helper(base: &str, key: &str) -> Reply {
    let text = HELPER.replace("@BOARD@", base).replace("@KEY@", key);
    Reply::new(200, "text/plain; charset=utf-8", text.into_bytes())
        .with("Cache-Control", "no-store")
}
