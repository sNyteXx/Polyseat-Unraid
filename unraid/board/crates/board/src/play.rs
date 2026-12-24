//! The play session: what the controller's files say, and the few controller commands the board may run.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::host::Paths;
use crate::util::{self, Done, read};
use crate::words;

#[derive(Serialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Nothing runs, a session can start.
    #[default]
    Idle,
    /// The controller is doing something that is not a session.
    Busy,
    Starting,
    Running,
    Stopping,
    /// The last session ended badly; only play-recover leads on.
    Recover,
}

#[derive(Serialize, Clone, PartialEq, Default)]
pub struct PlayView {
    pub state: State,
    /// nvidia or intel
    pub gpu: String,
    pub since: Option<i64>,
    pub until: Option<i64>,
    /// When the sleep timer ends the session.
    pub sleep: Option<i64>,
    /// Whether this controller can extend a session.
    pub extend: bool,
    /// Why there is something to tidy up, in a sentence.
    pub reason: String,
    pub last: Option<Last>,
}

#[derive(Serialize, Clone, PartialEq)]
pub struct Last {
    /// The controller's word for it.
    pub reason: String,
    /// The same in a sentence.
    pub t: String,
    pub clean: bool,
    pub at: i64,
}

pub struct Play {
    paths: Paths,
    ctl: PathBuf,
    memo: Mutex<Memo>,
}

#[derive(Default)]
struct Memo {
    state: State,
    /// What play-status said while nothing ran, and when it was asked.
    idle: Option<(Instant, State, String, Option<Last>)>,
    verbs: Option<(i64, bool)>,
}

const ASK_AGAIN: Duration = Duration::from_secs(300);

impl Play {
    pub fn new(paths: &Paths) -> Play {
        let ctl = paths.at("/usr/local/emhttp/plugins/polyseat-unraid/scripts/polyseatctl");
        Play {
            paths: paths.clone(),
            ctl,
            memo: Mutex::new(Memo::default()),
        }
    }

    /// Whether a session or another controller command holds the controller's lock.
    pub fn held(&self) -> bool {
        flocked(&self.paths, &self.paths.run.join("lock"))
    }

    fn json(&self, name: &str) -> Option<Value> {
        serde_json::from_str(&read(&self.paths.run.join(name), 1 << 20)?).ok()
    }

    pub fn look(&self) -> PlayView {
        let held = self.held();
        let mut memo = util::lock(&self.memo);
        let mut v = PlayView {
            extend: self.can_extend(&mut memo),
            ..PlayView::default()
        };
        if !held {
            let stale = memo.state != State::Idle && memo.state != State::Recover;
            if stale
                || memo
                    .idle
                    .as_ref()
                    .is_none_or(|(t, ..)| t.elapsed() > ASK_AGAIN)
            {
                drop(memo);
                let (state, reason, last) = self.ask();
                memo = util::lock(&self.memo);
                memo.idle = Some((Instant::now(), state, reason, last));
            }
            if let Some((_, state, reason, last)) = &memo.idle {
                (v.state, v.reason, v.last) = (*state, reason.clone(), last.clone());
            }
            memo.state = v.state;
            return v;
        }
        let status = self.json("polyseatd-status.json");
        let approval = self.json("owner-approval.json");
        let was = memo.state;
        v.state = if self.paths.run.join("polyseatd-stop").exists()
            || self.paths.run.join("play-end-reason").exists()
        {
            State::Stopping
        } else if status.is_some() {
            State::Running
        } else if matches!(was, State::Running | State::Stopping) {
            // The status file goes first, the lock last.
            State::Stopping
        } else if approval.is_some() {
            State::Starting
        } else {
            State::Busy
        };
        let number = |k: &str, j: &Option<Value>| j.as_ref().and_then(|j| j[k].as_i64());
        v.since = number("issued_at", &approval);
        v.until = number("expires_at", &approval).or_else(|| number("expires_at", &status));
        v.gpu = [(&status, "gpu_mode"), (&approval, "play_gpu")]
            .iter()
            .find_map(|(j, k)| j.as_ref()?[*k].as_str())
            .unwrap_or("nvidia")
            .to_owned();
        memo.state = v.state;
        memo.idle = None;
        v
    }

    /// Whether polyseatd runs. A session that is asked to end before that counts as stopping, but it comes up first.
    pub fn is_up(&self) -> bool {
        self.paths.run.join("polyseatd-status.json").exists()
    }

    /// Forgets what play-status said: something was just done.
    pub fn forget(&self) {
        util::lock(&self.memo).idle = None;
    }

    fn ask(&self) -> (State, String, Option<Last>) {
        let text = match util::run(&self.ctl, &["play-status"], Duration::from_secs(20), false) {
            Ok(d) => d.out,
            Err(e) => {
                crate::log!("polyseatctl play-status: {e}");
                return (State::Busy, String::new(), None);
            }
        };
        let j: Value = text
            .lines()
            .find_map(|l| serde_json::from_str(l).ok())
            .unwrap_or(Value::Null);
        let word = |v: &Value| v["reason"].as_str().unwrap_or("").to_owned();
        let last = Last {
            reason: word(&j["last_end"]),
            t: words::ending(&word(&j["last_end"])),
            clean: j["last_end"]["clean"].as_bool().unwrap_or(false),
            at: j["last_end"]["ended_at"].as_i64().unwrap_or(0),
        };
        let state = match j["state"].as_str() {
            Some("idle") => State::Idle,
            Some("needs-recovery") => State::Recover,
            _ => State::Busy,
        };
        (
            state,
            words::ending(&word(&j)),
            (last.at > 0).then_some(last),
        )
    }

    /// An installed controller from before the board cannot extend a session; the button stays away then.
    fn can_extend(&self, memo: &mut Memo) -> bool {
        let at = fs::metadata(&self.ctl)
            .map(|m| m.mtime() ^ i64::try_from(m.ino()).unwrap_or(0))
            .unwrap_or(0);
        match memo.verbs {
            Some((t, yes)) if t == at => yes,
            _ => {
                let yes = read(&self.ctl, 4 << 20).is_some_and(|t| t.contains("play-extend"));
                memo.verbs = Some((at, yes));
                yes
            }
        }
    }

    /// Runs one of the controller's commands. The words are all constants of this program, except whole numbers.
    fn call(&self, args: &[&str], limit: u64) -> Result<Done, String> {
        crate::log!("polyseatctl {}", args.join(" "));
        let done = util::run(&self.ctl, args, Duration::from_secs(limit), true)
            .map_err(|e| e.to_string())?;
        self.forget();
        if done.ok() {
            return Ok(done);
        }
        let reason = done.reason();
        crate::log!("polyseatctl {} failed: {reason}", args[0]);
        Err(words::cause(done.err.lines()).map_or(reason, str::to_owned))
    }

    /// Returns when the session is launched; it is up when `look` says Running.
    pub fn start(&self, intel: bool) -> Result<(), String> {
        self.call(
            if intel {
                &["play-start", "--intel"]
            } else {
                &["play-start"]
            },
            600,
        )
        .map(drop)
    }

    /// `early`: it may not be up yet. A plain stop is refused then, so the controller is told to stay with it until it is
    /// gone.
    pub fn stop(&self, early: bool) -> Result<(), String> {
        if early {
            self.call(&["play-stop", "--wait", "400"], 420)
        } else {
            self.call(&["play-stop"], 60)
        }
        .map(drop)
    }

    pub fn recover(&self) -> Result<(), String> {
        self.call(&["play-recover"], 300).map(drop)
    }

    /// The new end, and whether that is the latest there can be.
    pub fn extend(&self, minutes: u32) -> Result<(i64, bool), String> {
        let done = self.call(&["play-extend", &minutes.to_string()], 60)?;
        let j: Value = done
            .out
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str(l).ok())
            .unwrap_or(Value::Null);
        let end = j["expires_at"]
            .as_i64()
            .ok_or("Der Controller nannte kein neues Ende")?;
        Ok((end, j["capped"] == true))
    }
}

/// Whether somebody holds the lock on this file. Read from the kernel's list, never tried: taking it even for a moment
/// could make the start of a session fail.
pub fn flocked(paths: &Paths, file: &Path) -> bool {
    let Ok(m) = fs::metadata(file) else {
        return false;
    };
    let want = format!(
        "{:02x}:{:02x}:{}",
        libc::major(m.dev()),
        libc::minor(m.dev()),
        m.ino()
    );
    let locks = read(&paths.at("/proc/locks"), 4 << 20).unwrap_or_default();
    // "12: FLOCK  ADVISORY  WRITE 4711 00:19:1234 0 EOF"; a waiting one has "->" behind the number.
    locks.lines().any(|l| {
        let f: Vec<&str> = l.split_ascii_whitespace().collect();
        f.get(1) == Some(&"FLOCK") && f.get(5) == Some(&want.as_str())
    })
}

/// Reads what the controller writes to its log from now on. It says there how far a start or a stop is.
pub struct Tail {
    path: PathBuf,
    at: u64,
    rest: String,
}

impl Tail {
    pub fn new(paths: &Paths) -> Tail {
        let path = paths.at("/var/log/polyseat-unraid/polyseat-unraid.log");
        let at = fs::metadata(&path).map_or(0, |m| m.len());
        Tail {
            path,
            at,
            rest: String::new(),
        }
    }

    pub fn lines(&mut self) -> Vec<String> {
        let mut text = String::new();
        let read = |at: u64, text: &mut String| -> std::io::Result<u64> {
            let mut f = File::open(&self.path)?;
            // Shorter than before: a new log was started.
            let at = if f.metadata()?.len() < at { 0 } else { at };
            f.seek(SeekFrom::Start(at))?;
            let mut b = Vec::new();
            f.take(1 << 20).read_to_end(&mut b)?;
            text.push_str(&String::from_utf8_lossy(&b));
            Ok(at + b.len() as u64)
        };
        match read(self.at, &mut text) {
            Ok(at) => self.at = at,
            Err(_) => return Vec::new(),
        }
        let all = std::mem::take(&mut self.rest) + &text;
        let (whole, rest) = all.rsplit_once('\n').unwrap_or(("", &all));
        self.rest = rest.to_owned();
        whole.lines().map(str::to_owned).collect()
    }
}

/// How far a start is, from the controller's log. The number is the step that has just been finished.
pub fn start_mark(line: &str) -> Option<usize> {
    const MARKS: [(&str, usize); 6] = [
        ("gpu: stopping the containers", 1),
        ("play-start: daemon bundle already staged", 1),
        ("play-start: session launched", 2),
        ("service started and healthy", 3),
        ("service already running", 3),
        ("polyseatd: up at", 4),
    ];
    MARKS
        .iter()
        .find(|(m, _)| line.contains(m))
        .map(|(_, n)| *n)
}

pub fn stop_mark(line: &str) -> Option<usize> {
    const MARKS: [(&str, usize); 3] = [
        ("play phase: clean stop", 1),
        ("play: LXC state of the session removed", 2),
        ("play: host restored", 3),
    ];
    MARKS
        .iter()
        .find(|(m, _)| line.contains(m))
        .map(|(_, n)| *n)
}

/// Whether the owner's script for the virtual machine is there and only root can change it.
pub fn trusted_script(path: &Path) -> bool {
    path.is_absolute()
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fake(Paths);
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }
    impl Fake {
        fn new(name: &str) -> Fake {
            let root =
                std::env::temp_dir().join(format!("board-play-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for d in [
                "run",
                "proc",
                "usr/local/emhttp/plugins/polyseat-unraid/scripts",
                "var/log/polyseat-unraid",
            ] {
                fs::create_dir_all(root.join(d)).unwrap();
            }
            fs::write(root.join("run/lock"), "").unwrap();
            fs::write(root.join("proc/locks"), "").unwrap();
            Fake(Paths {
                run: root.join("run"),
                state: root.join("state"),
                root,
            })
        }
        fn put(&self, name: &str, text: &str) {
            fs::write(self.0.run.join(name), text).unwrap();
        }
        fn lock(&self, on: bool) {
            let m = fs::metadata(self.0.run.join("lock")).unwrap();
            let id = format!(
                "{:02x}:{:02x}:{}",
                libc::major(m.dev()),
                libc::minor(m.dev()),
                m.ino()
            );
            let line = format!(
                "1: POSIX  ADVISORY  WRITE 1 {id} 0 EOF\n2: FLOCK  ADVISORY  WRITE 1 {id}9 0 EOF\n"
            );
            fs::write(
                self.0.at("/proc/locks"),
                if on {
                    format!("{line}3: FLOCK  ADVISORY  WRITE 1 {id} 0 EOF\n")
                } else {
                    line
                },
            )
            .unwrap();
        }
        fn ctl(&self, text: &str) -> Play {
            let p = Play::new(&self.0);
            fs::write(&p.ctl, format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(&p.ctl, fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
    }

    #[test]
    fn follows_a_session() {
        let f = Fake::new("follow");
        let p = f.ctl(r#"echo "$1" >> "$(dirname "$0")/calls"; echo '{"state":"idle","last_end":{"reason":"expired","clean":true,"recovered":false,"ended_at":5}}'; exit 2"#);
        f.lock(false);
        let v = p.look();
        assert_eq!(
            (v.state, v.last.as_ref().map(|l| l.at), v.extend),
            (State::Idle, Some(5), false)
        );
        p.look();
        let calls = fs::read_to_string(p.ctl.with_file_name("calls")).unwrap();
        assert_eq!(calls, "play-status\n", "an idle controller is asked once");
        f.lock(true);
        assert_eq!(p.look().state, State::Busy);
        f.put(
            "owner-approval.json",
            r#"{"issued_at":100,"expires_at":200,"play_gpu":"intel"}"#,
        );
        let v = p.look();
        assert_eq!(
            (v.state, v.gpu.as_str(), v.since, v.until),
            (State::Starting, "intel", Some(100), Some(200))
        );
        f.put(
            "polyseatd-status.json",
            r#"{"alive":true,"gpu_mode":"nvidia","expires_at":190}"#,
        );
        let v = p.look();
        assert_eq!(
            (v.state, v.gpu.as_str(), v.until),
            (State::Running, "nvidia", Some(200))
        );
        f.put("polyseatd-stop", "");
        assert_eq!(p.look().state, State::Stopping);
        for n in ["polyseatd-stop", "polyseatd-status.json"] {
            fs::remove_file(f.0.run.join(n)).unwrap();
        }
        assert_eq!(p.look().state, State::Stopping, "the lock goes last");
        f.lock(false);
        assert_eq!(p.look().state, State::Idle);
    }

    #[test]
    fn commands_say_why_they_failed() {
        let f = Fake::new("calls");
        let p = f.ctl(
            r#"case "$*" in
              play-start) echo "2026-12-23T13:54:42Z [info] fine" >&2; echo "2026-12-23T13:54:42Z [error] GPU is not available for seats now; nothing was started" >&2; exit 6;;
              "play-stop --wait 400") ;;
              "play-extend 60") echo '{"ok":true,"expires_at":777}';;
              "play-extend 90") echo '{"ok":true,"expires_at":888,"capped":true,"note":"24 h"}';;
              *) exit 1;; esac"#,
        );
        assert_eq!(p.start(false), Err("Die GPU ist gerade nicht frei".into()));
        assert_eq!(p.extend(60), Ok((777, false)));
        assert_eq!(p.extend(90), Ok((888, true)));
        assert!(p.look().extend);
        assert!(p.stop(false).is_err());
        assert_eq!(p.stop(true), Ok(()));
    }

    #[test]
    fn reads_only_new_log_lines() {
        let f = Fake::new("tail");
        let log = f.0.at("/var/log/polyseat-unraid/polyseat-unraid.log");
        fs::write(&log, "old: polyseatd: up at\n").unwrap();
        let mut t = Tail::new(&f.0);
        assert!(t.lines().is_empty());
        let add = |s: &str| {
            use std::io::Write;
            File::options()
                .append(true)
                .open(&log)
                .unwrap()
                .write_all(s.as_bytes())
                .unwrap();
        };
        add("a [info] play-start: session launched (det");
        assert!(t.lines().is_empty());
        add("ached)\nb [info] service started and healthy\n");
        assert_eq!(
            t.lines()
                .iter()
                .filter_map(|l| start_mark(l))
                .collect::<Vec<_>>(),
            [2, 3]
        );
        fs::write(&log, "new\n").unwrap();
        assert_eq!(t.lines(), ["new"]);
    }
}
