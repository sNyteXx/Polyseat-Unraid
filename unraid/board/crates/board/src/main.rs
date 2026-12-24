//! The phone board for Polyseat on Unraid. See unraid/docs/board.md.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod access;
mod act;
mod alerts;
mod app;
mod calm;
mod config;
mod conn;
mod crowd;
mod daemon;
mod devices;
mod door;
mod film;
mod frames;
mod games;
mod gpu;
mod host;
mod http;
mod hub;
mod inputs;
mod jobs;
mod last;
mod locks;
mod log;
mod pads;
mod play;
mod plays;
mod remote;
mod screens;
mod seats;
mod serve;
mod shortcuts;
mod strays;
mod util;
mod watch;
mod web;
mod words;
mod ws;

use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, exit};
use std::sync::Arc;
use std::time::{Duration, Instant};

const USAGE: &str =
    "usage: polyseat-board supervise|serve --socket PATH --state DIR [--port PORT] [--log FILE] [--root DIR]
       polyseat-board status|invite --socket PATH
       polyseat-board disconnect --socket PATH --id ID
       polyseat-board probe [--state DIR] [--root DIR]
       polyseat-board version";

struct Args {
    socket: Option<PathBuf>,
    state: PathBuf,
    port: u16,
    log: Option<PathBuf>,
    root: PathBuf,
    id: Option<String>,
}

fn args(list: &[String]) -> Option<Args> {
    let mut a = Args {
        socket: None,
        state: "/boot/config/plugins/polyseat-unraid/board".into(),
        port: 8443,
        log: None,
        root: "/".into(),
        id: None,
    };
    for pair in list.chunks(2) {
        let [name, value] = pair else { return None };
        match name.as_str() {
            "--socket" => a.socket = Some(value.into()),
            "--state" => a.state = value.into(),
            "--port" => a.port = value.parse().ok().filter(|p| *p > 0)?,
            "--log" => a.log = Some(value.into()),
            "--root" => a.root = value.into(),
            "--id" => a.id = Some(value.into()),
            _ => return None,
        }
    }
    Some(a)
}

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    let (verb, rest) = all
        .split_first()
        .map_or(("", &[][..]), |(v, r)| (v.as_str(), r));
    // Everything this service writes is for root alone.
    // SAFETY: umask cannot fail and no other thread exists yet.
    unsafe { libc::umask(0o077) };
    match (verb, args(rest)) {
        ("version", _) => println!("{}", env!("CARGO_PKG_VERSION")),
        (
            "status",
            Some(Args {
                socket: Some(s), ..
            }),
        ) => ask(&s, "GET", "/local/status", ""),
        (
            "invite",
            Some(Args {
                socket: Some(s), ..
            }),
        ) => ask(&s, "POST", "/local/invite", ""),
        (
            "disconnect",
            Some(Args {
                socket: Some(s),
                id: Some(id),
                ..
            }),
        ) => {
            let body = serde_json::json!({ "id": id }).to_string();
            ask(&s, "POST", "/local/disconnect", &body);
        }
        ("probe", Some(a)) => {
            let app = app::App::new(host::Paths {
                run: a.root.join("var/run/polyseat-unraid"),
                root: a.root,
                state: a.state,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&watch::probe(&app)).unwrap_or_default()
            );
        }
        ("serve", Some(a)) if a.socket.is_some() => serve(a),
        ("supervise", Some(a)) if a.socket.is_some() => supervise(rest, a.log),
        _ => {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
}

/// Asks the service that is running. Its answer goes to the controller, or one sentence if there is none.
fn ask(socket: &Path, method: &str, path: &str, body: &str) {
    let request = httpc::Request {
        method,
        path,
        headers: &[],
        body: body.as_bytes(),
        timeout: Duration::from_secs(4),
        max_body: 1 << 20,
    };
    let why = match httpc::send(&httpc::Target::Unix(socket.into()), &request) {
        Ok(r) if r.status < 300 => {
            let _ = io::stdout().write_all(&r.body);
            return;
        }
        Ok(r) => serde_json::from_slice::<serde_json::Value>(&r.body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("the board says {}", r.status)),
        Err(_) => "the phone board does not answer at the moment; its log says why".into(),
    };
    eprintln!("{why}");
    exit(1);
}

// ------------------------------------------------------------------- signals

/// The signals that end the service, and with it the news that a child has ended.
fn signals() -> libc::sigset_t {
    // SAFETY: the set is initialised by sigemptyset before anything reads it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD] {
            libc::sigaddset(&raw mut set, s);
        }
        set
    }
}

fn mask(how: libc::c_int) {
    let set = signals();
    // SAFETY: a valid set; the old mask is not wanted.
    unsafe { libc::pthread_sigmask(how, &raw const set, std::ptr::null_mut()) };
}

/// Waits for one of the signals, at most this long.
fn signal(limit: Duration) -> Option<i32> {
    let set = signals();
    let t = libc::timespec {
        tv_sec: limit.as_secs() as _,
        tv_nsec: limit.subsec_nanos().into(),
    };
    // SAFETY: valid pointers for the whole call.
    let s = unsafe { libc::sigtimedwait(&raw const set, std::ptr::null_mut(), &raw const t) };
    (s > 0).then_some(s)
}

// --------------------------------------------------------------- the service

/// It needs a few megabytes. A picture, a page or a list is never more than some tens of them.
const MEMORY: u64 = 512 << 20;
/// Longer than any file takes to be written, even on a flash drive that is busy.
const STANDSTILL: Duration = Duration::from_secs(60);

fn serve(a: Args) {
    if let Some(l) = &a.log {
        log::start(l);
    }
    util::end_on_fault();
    util::limit_memory(MEMORY);
    // Before any thread starts, so that all of them leave the signals to this one.
    mask(libc::SIG_BLOCK);
    let Some(socket) = a.socket else { return };
    let run = socket.parent().map(PathBuf::from).unwrap_or_default();
    let app = Arc::new(app::App::new(host::Paths {
        root: a.root,
        run,
        state: a.state,
    }));
    let listener = match serve::bind(&socket) {
        Ok(l) => l,
        Err(e) => {
            log!("cannot listen: {e}");
            exit(1);
        }
    };
    log!("polyseat-board {} is up", env!("CARGO_PKG_VERSION"));
    app.ensure_push_key();
    app.show_settings();
    watch::start(&app);
    let (inside, outside) = (app.clone(), app.clone());
    util::spawn("socket", move || serve::listen(&inside, &listener));
    util::spawn("door", move || door::keep(&outside, a.port));
    // Children are collected where they were started. A service that has come to a standstill answers nobody ever again,
    // and its supervisor cannot see that. So it ends itself, and a clean one takes its place.
    let mut moved = Instant::now();
    while let None | Some(libc::SIGCHLD) = signal(Duration::from_secs(5)) {
        if app.moves() {
            moved = Instant::now();
        } else if moved.elapsed() > STANDSTILL {
            log!("nothing has moved here for a minute");
            std::process::abort();
        }
    }
    log!("polyseat-board ends");
    let _ = std::fs::remove_file(&socket);
    app.calm.end(&app.paths);
    // The phones' streams end by themselves, a remote lets go of its keys.
    app.hub.stop();
    std::thread::sleep(Duration::from_millis(300));
    app.plays.finish(Duration::from_millis(900));
    exit(0);
}

// ------------------------------------------------------------- the supervisor

/// Keeps the service up. A fault ends the service at once and as a whole, and this starts a clean one.
fn supervise(rest: &[String], log: Option<PathBuf>) {
    if let Some(l) = &log {
        log::start(l);
    }
    mask(libc::SIG_BLOCK);
    let mut pause = Duration::from_secs(1);
    loop {
        let start = Instant::now();
        match child(rest) {
            Ok(mut c) => {
                let status = loop {
                    match signal(Duration::from_secs(3600)) {
                        Some(libc::SIGCHLD) | None => {
                            if let Ok(Some(s)) = c.try_wait() {
                                break s;
                            }
                        }
                        Some(_) => {
                            end(&mut c);
                            exit(0);
                        }
                    }
                };
                log!(
                    "the service ended ({status}), starting it again in {} s",
                    pause.as_secs()
                );
            }
            Err(e) => log!("cannot start the service: {e}"),
        }
        if start.elapsed() > Duration::from_secs(60) {
            pause = Duration::from_secs(1);
        }
        let again = Instant::now() + pause;
        while let Some(left) = again
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        {
            if signal(left).is_some_and(|s| s != libc::SIGCHLD) {
                exit(0);
            }
        }
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

fn child(rest: &[String]) -> io::Result<Child> {
    let parent = std::process::id();
    let mut c = Command::new("/proc/self/exe");
    c.arg("serve").args(rest);
    // SAFETY: only system calls that are allowed between fork and exec.
    unsafe {
        c.pre_exec(move || {
            // The service does not outlive its supervisor, however that ends.
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if libc::getppid() as u32 != parent {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
    c.spawn()
}

fn end(c: &mut Child) {
    // SAFETY: our own child, not collected yet, so its number is still its own.
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    let limit = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < limit {
        if matches!(c.try_wait(), Ok(Some(_))) {
            return;
        }
        signal(Duration::from_millis(100));
    }
    let _ = c.kill();
    let _ = c.wait();
}
