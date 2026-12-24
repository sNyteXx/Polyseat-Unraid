"""play-extend: more time for a running play session (owner builds only).

The end of a session is written in one file, owner-approval.json, and three loops bound the session with copies of it: the
session itself, its supervisor (canary_watchdog_loop) and the witness inside the workload's group (canary_guardian_start).
The tests run these real loops, started by their real start functions, over ordinary directories in a /tmp sandbox: a "kill"
is a "1" in a fixture file. Incus, polyseatd and every change to the host are stubs.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

from unraid.tests import test_owner_mode as om
from unraid.tests.ctl_support import CTL, Sandbox
from unraid.tests.test_desktop_canary import source_ctl

ENV = {"PATH": "/usr/bin:/bin"}
DAY = 86400
GIB_KB = 1024 * 1024
# What the controller itself writes: one line, sorted keys, no spaces (write_json_atomic).
SHAPE = {"schema": 1, "mode": "owner", "play_gpu": "intel", "host_sha256": "c" * 64, "archive_sha256": "a" * 64,
         "seat_image_sha256": "b" * 64, "daemon_sha256": "d" * 64, "actions": om.ACTIONS}


def text_of(issued, expires, **changes):
    data = {**SHAPE, "issued_at": issued, "expires_at": expires, **changes}
    return json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n"


class Box:
    """A sandbox root with the files and the two fake cgroups a session has."""

    def __init__(self, case):
        self.dir = Path(tempfile.mkdtemp(prefix="polyseat-ctl-ext", dir="/tmp"))
        case.addCleanup(shutil.rmtree, self.dir, True)
        self.dir.chmod(0o700)
        self.run = self.dir / "var/run/polyseat-unraid"
        self.log = self.dir / "var/log/polyseat-unraid/polyseat-unraid.log"
        self.flash = self.dir / "boot/config/plugins/polyseat-unraid"
        for d in (self.run, self.log.parent, self.flash, self.dir / "proc", self.dir / "workload/daemon", self.dir / "supervisor"):
            d.mkdir(parents=True)
        self.run.chmod(0o700)
        (self.dir / "proc/meminfo").write_text(f"MemTotal: 83886080 kB\nMemAvailable: {16 * GIB_KB} kB\n")
        self.approval = self.run / "owner-approval.json"
        self.status = self.run / "polyseatd-status.json"
        self.record = self.run / "canary-session.json"
        self.reason = self.run / "canary-session.json.reason"
        self.kill = self.dir / "workload/cgroup.kill"
        self.lock = self.run / "lock"

    def put(self, path, text, mode=0o600):
        """Replaced by a rename, like every state file of the controller."""
        tmp = path.with_name(path.name + ".test")
        tmp.write_text(text)
        tmp.chmod(mode)
        tmp.rename(path)

    def approve(self, issued, expires, perm=0o600, **changes):
        self.put(self.approval, text_of(issued, expires, **changes), perm)

    def end(self, path=None):
        return json.loads((path or self.approval).read_text())["expires_at"]


def wait_until(check, timeout):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if check():
            return True
        time.sleep(0.05)
    return bool(check())


def start_time(pid):
    return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]


# --------------------------------------------------------------------------------------------------------------- the rule
class FollowTests(unittest.TestCase):
    """play_end_follow: the one rule by which a loop takes a later end."""

    def setUp(self):
        self.box = Box(self)
        self.now = int(time.time())

    def follow(self, current, cap=None, issued=None, path=None):
        issued = self.now if issued is None else issued
        res = source_ctl('PLAY_END=untouched; if play_end_follow "$@"; then echo "took $PLAY_END"; else echo "kept $PLAY_END"; fi',
                         str(self.box.approval if path is None else path), str(issued), str(issued + DAY if cap is None else cap), str(current))
        self.assertEqual((res.returncode, res.stderr), (0, ""))
        return res.stdout.strip()

    def test_only_a_later_end_up_to_the_cap_is_taken(self):
        end = self.now + 3600
        for label, wanted, answer in (("later", end + 60, f"took {end + 60}"), ("a second later", end + 1, f"took {end + 1}"),
                                      ("exactly the cap", self.now + DAY, f"took {self.now + DAY}"), ("the same", end, "kept untouched"),
                                      ("earlier", end - 60, "kept untouched"), ("beyond the cap", self.now + DAY + 1, "kept untouched"),
                                      ("far beyond", 9999999999, "kept untouched")):
            with self.subTest(label):
                self.box.approve(self.now, wanted)
                self.assertEqual(self.follow(end), answer)

    def test_what_is_not_this_sessions_approval_changes_nothing(self):
        end, later = self.now + 3600, self.now + 7200
        good = text_of(self.now, later)
        cases = {
            "another session's": text_of(self.now + 1, later),
            "a signed token": text_of(self.now, later, mode="signed"),
            "empty": "", "a blank line": "\n", "not JSON": "later please\n",
            "cut off": good[:-2], "cut off in the end": good[:good.index(str(later)) + 5],
            "pretty printed": json.dumps(json.loads(good), indent=2, sort_keys=True),
            "spaces": json.dumps(json.loads(good), sort_keys=True),
            "a string": good.replace(f'"expires_at":{later}', f'"expires_at":"{later}"'),
            "a fraction": good.replace(str(later), f"{later}.5"), "an exponent": good.replace(str(later), "2e9"),
            "negative": good.replace(str(later), f"-{later}"), "a leading zero": good.replace(str(later), "0" + str(later)),
            "too long": good.replace('"mode"', '"' + "x" * 5000 + '":1,"mode"'),
            "an expression": good.replace(str(later), "a[$(echo 1)]"),
        }
        self.box.put(self.box.approval, good)
        self.assertEqual(self.follow(end), f"took {later}", "the unchanged text is the control")
        for label, text in cases.items():
            with self.subTest(label):
                self.box.put(self.box.approval, text)
                self.assertEqual(self.follow(end), "kept untouched")

    def test_only_a_private_regular_file_counts_and_nothing_hangs(self):
        end, later = self.now + 3600, self.now + 7200
        for mode in (0o640, 0o604, 0o622, 0o660):
            with self.subTest(oct(mode)):
                self.box.approve(self.now, later, mode)
                self.assertEqual(self.follow(end), "kept untouched")
        self.box.approve(self.now, later)
        elsewhere = self.box.dir / "elsewhere"
        elsewhere.write_text(text_of(self.now, later))
        elsewhere.chmod(0o600)
        link = self.box.run / "link"
        link.symlink_to(elsewhere)
        pipe = self.box.run / "pipe"
        os.mkfifo(pipe, 0o600)
        for label, path in (("a link", link), ("a pipe nobody writes to", pipe), ("a directory", self.box.run),
                            ("missing", self.box.run / "absent"), ("no file at all: a signed build", "")):
            with self.subTest(label):
                self.assertEqual(self.follow(end, path=path), "kept untouched")
        self.assertEqual(self.follow(end), f"took {later}", "the plain private file is the control")

    def test_only_an_owners_play_session_has_a_file_to_follow(self):
        self.box.approve(self.now, self.now + 3600)
        script = r"""
          POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=$2; init_paths; CANARY_OPERATION=$3
          PLAY_END_SOURCE=(stale 1 2)
          play_end_source; echo "rc=$?"; printf '[%s]' "${PLAY_END_SOURCE[@]}"
        """
        run = lambda mode, op: source_ctl(script, str(self.box.dir), mode, str(op)).stdout
        self.assertEqual(run("owner", 8), f"rc=0\n[{self.box.approval}][{self.now}][{self.now + DAY}]")
        for mode, op in (("signed", 8), ("owner", 0), ("owner", 6), ("owner", 7), ("owner", 9), ("signed", 5)):
            with self.subTest(mode=mode, op=op):
                self.assertEqual(run(mode, op), "rc=0\n[][0][0]")
        for label, text in (("no issued_at", '{"schema":1}'), ("a string", '{"issued_at":"1"}'), ("missing", None)):
            with self.subTest(label):
                self.box.approval.unlink() if text is None else self.box.put(self.box.approval, text)
                self.assertEqual(run("owner", 8), "rc=1\n[][0][0]")

    def test_the_approval_play_start_writes_is_one_the_loops_can_follow(self):
        """The loops compare text. This ties them to what cmd_play_start and play-extend's own filter really write."""
        t = om.PlayStartTests("test_first_start_verifies_activates_stages_approves_and_launches")
        t.setUp()
        self.addCleanup(t.sb.cleanup)
        self.assertEqual(t.start().returncode, 0)
        path = t.sb.run_dir / "owner-approval.json"
        written = json.loads(path.read_text())
        issued, end = written["issued_at"], written["expires_at"]
        res = source_ctl(r"""
          play_end_follow "$1" "$2" "$3" "$4" && echo early
          write_json_atomic "$1" "$(jq -c --argjson end "$(( $4 + 1800 ))" '.expires_at = $end' "$1")"
          play_end_follow "$1" "$2" "$3" "$4" && echo "took $PLAY_END"
        """, str(path), str(issued), str(issued + DAY), str(end))
        self.assertEqual((res.stdout.strip(), res.stderr), (f"took {end + 1800}", ""))
        self.assertEqual({**written, "expires_at": end + 1800}, json.loads(path.read_text()), "nothing but the end has changed")


# ------------------------------------------------------------------------------------------------- supervisor and witness
START = r"""
  POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=$2; init_paths; CANARY_OPERATION=$3
  CANARY_CGROUP="$ROOT/workload" CANARY_WATCHDOG_CGROUP="$ROOT/supervisor" DATA_REAL="$ROOT"
  # The groups are plain directories here; everything below is about time.
  canary_cgroup_check() { return 0; }
  canary_budget_check() { return 0; }
  canary_host_pressure_check() { return 0; }
"""
SUPERVISOR = START + r"""
  canary_watchdog_check() { [[ -s $CANARY_SESSION ]]; }   # the real one also wants a real cgroup
  canary_watchdog_start
"""
WITNESS = START + r"""
  canary_watchdog_check() { return 0; }
  canary_guardian_check() { [[ -s $RUN_DIR/canary-guardian.pid ]]; }
  canary_guardian_start
"""


class LoopScenario:
    """One loop with an end of its own, a change to the approval while it runs, and the second at which it must kill."""

    def __init__(self, case, label, *, end=4, issued=-5, change=None, killed, mode="owner", operation=8):
        self.case, self.label, self.killed = case, label, killed
        self.box = Box(case)
        self.end, self.start, self.change = end, issued, change
        self.mode, self.operation = mode, operation

    def begin(self, script, prepare=lambda s: None):
        self.zero = int(time.time())
        self.issued, self.first = self.zero + self.start, self.zero + self.end
        self.box.approve(self.issued, self.first)
        if self.mode == "signed":  # a signed build reads its token; an owner approval that lies around must not matter
            self.box.put(self.box.flash / "canary-approval.json", text_of(self.issued, self.first))
        prepare(self)
        self.started = source_ctl(script, str(self.box.dir), self.mode, str(self.operation))

    def apply(self):
        time.sleep(max(0.0, self.zero + 1.5 - time.time()))
        if self.change:
            self.change(self)
            if self.mode == "signed":
                self.box.put(self.box.flash / "canary-approval.json", self.box.approval.read_text())

    def to(self, seconds, **kw):
        self.box.approve(self.issued, self.zero + seconds, **kw)

    def check(self):
        self.case.assertEqual(self.started.returncode, 0, f"{self.label}: {self.started.stdout}{self.started.stderr}")
        due = self.zero + self.killed
        self.case.assertTrue(wait_until(self.box.kill.exists, max(0.0, due + 5 - time.time())), f"{self.label}: no kill by {self.killed}+5 s")
        self.case.assertEqual(self.box.kill.read_text(), "1\n")
        killed = self.box.kill.stat().st_mtime
        # The witness writes once; the supervisor keeps writing, so its first word is the reason file.
        if self.box.reason.exists():
            killed = min(killed, self.box.reason.stat().st_mtime)
        # Whole seconds on two clocks: the monotonic deadline has always been up to one second early.
        self.case.assertGreater(killed, due - 1.1, f"{self.label}: killed {due - killed:.1f} s too early")
        self.case.assertLess(killed, due + 3.5, f"{self.label}: killed {killed - due:.1f} s late")


def twice(s):
    s.to(6)
    time.sleep(1.5)
    s.to(10)


SCENARIOS = {
    "nothing asked for": dict(killed=4),
    "a later end": dict(killed=9, change=lambda s: s.to(9)),
    "exactly 24 h after the start": dict(issued=9 - DAY, killed=9, change=lambda s: s.to(9)),
    "one second more than 24 h": dict(issued=9 - DAY, killed=4, change=lambda s: s.to(10)),
    "an earlier end": dict(end=7, killed=7, change=lambda s: s.to(3)),
    "another session's approval": dict(killed=4, change=lambda s: s.box.approve(s.issued + 1, s.zero + 60)),
    "readable by others": dict(killed=4, change=lambda s: s.to(60, perm=0o644)),
    "cut off": dict(killed=4, change=lambda s: s.box.put(s.box.approval, text_of(s.issued, s.zero + 60)[:-3])),
    "removed": dict(killed=4, change=lambda s: s.box.approval.unlink()),
    "a signed build": dict(killed=4, mode="signed", change=lambda s: s.to(60)),
    "another operation": dict(killed=4, operation=6, change=lambda s: s.to(60)),
}


class LoopTests(unittest.TestCase):
    def stop_supervisor(self, box):
        if box.record.exists():
            try:
                os.kill(json.loads(box.record.read_text())["pid"], signal.SIGKILL)
            except (ProcessLookupError, ValueError):
                pass

    def run_all(self, script, prepare=lambda s: None, extra=()):
        """All scenarios side by side: they mostly wait."""
        scenarios = [LoopScenario(self, label, **spec) for label, spec in [*SCENARIOS.items(), *extra]]
        threads = [threading.Thread(target=lambda s=s: (s.begin(script, prepare), s.apply())) for s in scenarios]
        [t.start() for t in threads]
        [t.join() for t in threads]
        for s in sorted(scenarios, key=lambda s: s.killed):
            with self.subTest(s.label):
                s.check()
        return {s.label: s for s in scenarios}

    def test_the_supervisor_moves_its_end_by_the_rule_and_kills_then(self):
        done = self.run_all(SUPERVISOR, prepare=lambda s: self.addCleanup(self.stop_supervisor, s.box),
                            extra=[("two extensions", dict(killed=10, change=twice))])
        for label, moved in (("nothing asked for", 0), ("a later end", 5), ("two extensions", 6), ("one second more than 24 h", 0)):
            with self.subTest(label):
                s = done[label]
                record = json.loads(s.box.record.read_text())
                self.assertEqual(record["expires_at"], s.first + moved, "the record names the end that is enforced")
                self.assertEqual(oct(s.box.record.stat().st_mode & 0o777), "0o600")
                self.assertEqual(s.box.reason.read_text(), "expired\n")
                # Both clocks moved by the same difference: what is left is the same on both (one second of rounding).
                left = record["expires_at"] - time.time()
                self.assertAlmostEqual(record["deadline_monotonic"] - time.clock_gettime(time.CLOCK_BOOTTIME), left, delta=1.6)

    def test_the_witness_moves_its_end_by_the_same_rule(self):
        supervisor = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (supervisor.kill(), supervisor.wait()))
        started = start_time(supervisor.pid)

        def prepare(s):
            up = int(time.clock_gettime(time.CLOCK_BOOTTIME))
            s.box.put(s.box.record, json.dumps({"schema": 1, "pid": supervisor.pid, "starttime": started, "expires_at": s.first,
                                                "deadline_monotonic": up + s.first - int(time.time())}))
        self.run_all(WITNESS, prepare=prepare, extra=[("two extensions", dict(killed=10, change=twice))])

    def test_a_later_end_does_not_keep_the_workload_when_the_supervisor_is_gone(self):
        supervisor = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (supervisor.kill(), supervisor.wait()))
        box, now = Box(self), int(time.time())
        box.approve(now - 5, now + 600)
        box.put(box.record, json.dumps({"schema": 1, "pid": supervisor.pid, "starttime": start_time(supervisor.pid), "expires_at": now + 600,
                                        "deadline_monotonic": int(time.clock_gettime(time.CLOCK_BOOTTIME)) + 600}))
        res = source_ctl(WITNESS, str(box.dir), "owner", "8")
        self.assertEqual(res.returncode, 0, res.stderr)
        box.approve(now - 5, now + 1200)
        time.sleep(2.5)
        self.assertFalse(box.kill.exists())
        supervisor.kill()
        supervisor.wait()
        self.assertTrue(wait_until(box.kill.exists, 4), "the witness must end the workload with its supervisor")

    def test_an_end_that_has_passed_is_final(self):
        s = LoopScenario(self, "late", end=2, killed=2)
        self.addCleanup(self.stop_supervisor, s.box)
        s.begin(SUPERVISOR)
        s.check()
        s.to(600)
        time.sleep(0.5)
        for _ in range(3):  # still reaping: a kill file that is taken away comes back at once
            s.box.kill.unlink(missing_ok=True)
            self.assertTrue(wait_until(s.box.kill.exists, 2), "a late approval called off a kill that was under way")
        self.assertEqual(s.box.reason.read_text(), "expired\n")
        self.assertEqual(s.box.end(s.box.record), s.first)

    def direct(self, box, script):
        proc = subprocess.Popen(["bash", "-c", "source <(sed '$d' \"$1\")\nshift\n" + START + script, "loop", str(CTL), str(box.dir), "owner", "8"],
                                env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(lambda: (proc.kill(), proc.communicate()))
        return proc

    def test_the_monotonic_deadline_moves_by_the_difference_and_not_to_the_new_end(self):
        """As if the wall clock had been set back by ten minutes after the start: only the monotonic deadline is close."""
        box, now = Box(self), int(time.time())
        box.approve(now - 5, now + 600)
        begin = time.monotonic()
        self.direct(box, 'play_end_source; canary_watchdog_loop "$(( $(date -u +%s) + 600 ))" "$(( $(canary_monotonic_seconds) + 3 ))" "${PLAY_END_SOURCE[@]}"')
        time.sleep(1)
        box.approve(now - 5, now + 603)
        self.assertTrue(wait_until(box.kill.exists, 12), "the monotonic bound was lost")
        self.assertGreaterEqual(time.monotonic() - begin, 4.5)
        self.assertLess(time.monotonic() - begin, 10)
        self.assertEqual(box.reason.read_text(), "expired\n")

    def test_without_a_new_record_the_supervisor_keeps_the_old_end(self):
        box, now = Box(self), int(time.time())
        box.approve(now - 5, now + 4)
        self.direct(box, r"""
          eval "real_$(declare -f write_json_atomic)"; write_json_atomic() { [[ ! -e $CANARY_SESSION ]] && real_write_json_atomic "$@"; }
          play_end_source; canary_watchdog_loop """ + f"{now + 4}" + r""" "$(( $(canary_monotonic_seconds) + 4 ))" "${PLAY_END_SOURCE[@]}"
        """)
        self.assertTrue(wait_until(box.record.exists, 3))
        box.approve(now - 5, now + 600)
        self.assertTrue(wait_until(box.kill.exists, 9), "an end that could not be recorded was taken all the same")
        self.assertEqual(box.end(box.record), now + 4)

    def test_the_clean_shells_get_what_the_rule_needs(self):
        text = CTL.read_text()
        for start, end in (("canary_watchdog_start() {", "canary_watchdog_check() {"), ("canary_guardian_start() {", "canary_guardian_check() {")):
            body = text[text.index("\n" + start):text.index("\n" + end)]
            for name in ("play_end_follow", "check_private_file", "fs_has_perms", "fs_type", '"${PLAY_END_SOURCE[@]}"'):
                self.assertIn(name, body, start)


# ------------------------------------------------------------------------------------------------------- a whole session
SESSION = r"""
  POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths
  LOG_ENABLED=1 APPROVED=1 POLYSEAT_DETACHED=1 POLYSEATD_MIN_SECONDS=0 POLYSEATD_TEARDOWN_SECONDS=$2
  CANARY_CGROUP="$ROOT/workload" CANARY_WATCHDOG_CGROUP="$ROOT/supervisor" DATA_REAL="$ROOT"
  require_no_journal() { :; }; read_pointer() { PTR_CURRENT=x; }; current_sha_from_link() { echo x; }
  verify_bundle_files() { :; }; verify_slot() { :; }; svc_pid() { return 1; }
  polyseatd_precheck() { :; }; play_limits() { :; }; play_pin_precheck() { :; }; canary_budget_select() { :; }
  play_gpu_prepare() { GPU_RES=("PASS	test"); }; play_gpu_release() { :; }
  play_host_on() { :; }; play_host_off() { :; }; play_seat_guard() { :; }; play_seat_priorities() { :; }; play_seat_pin() { :; }
  play_stop_seats() { :; }; play_lxc_state_remove() { :; }; polyseatd_run_state_remove() { :; }
  canary_cgroup_check() { :; }; canary_budget_check() { :; }
  run_incus() { echo '{"metadata":{"devices":{"eth0":{}}}}'; }; play_instances() { echo '[]'; }
  polyseatd_lan_ip() { echo 192.0.2.10; }; polyseatd_config() { echo '{}' > "$2"; }
  polyseatd_listeners() { polyseatd_hex_ip 192.0.2.10; }
  polyseatd_status() { jq -nc --arg l "$(polyseatd_listeners)" '{ok: true, alive: true, url: "https://192.0.2.10:47800", listeners: [$l], session: {setup: false}}'; }
  polyseatd_launch() { sleep 600 > /dev/null 2>&1 9>&- & echo $! > "$RUN_DIR/polyseatd.pid"; echo $!; }
  polyseatd_stop() { kill "$1"; rm -f "$RUN_DIR/polyseatd.pid"; }
  persist_clean_stop() { date +%s > "$ROOT/clean-stop"; }
  canary_guardian_check() { [[ -s $RUN_DIR/canary-guardian.pid ]]; }
  svc_start() {
    # An old plugin version's supervisor and witness, which know nothing of play-extend.
    if [[ -n ${OLD_WATCHERS:-} ]]; then eval "real_$(declare -f play_end_source)"; play_end_source() { PLAY_END_SOURCE=("" 0 0); }; fi
    canary_watchdog_start && canary_guardian_start && CANARY_RUN_OWNED=1 || return 1
    if [[ -n ${OLD_WATCHERS:-} ]]; then play_end_source() { real_play_end_source; }; fi
  }
  svc_stop() { rm -r "$CANARY_CGROUP" "$CANARY_WATCHDOG_CGROUP"; }
"""
# The two checks of a live session that need a real cgroup and the real binary, as far as a sandbox can answer them.
ALIVE = r"""
  polyseatd_alive() { [[ $1 =~ ^[0-9]+$ ]] && kill -0 "$1" 2>/dev/null; }
  canary_watchdog_check() {
    [[ ! -e $CANARY_SESSION.reason && -s $CANARY_SESSION ]] && kill -0 "$(jq -r .pid "$CANARY_SESSION")" 2>/dev/null &&
      (( $(jq -r .expires_at "$CANARY_SESSION") > $(date +%s) ))
  }
"""
VERB = r"""
  POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths; shift
  PLAY_EXTEND_WAIT=${WAIT:-20} POLYSEATD_TEARDOWN_SECONDS=${TEARDOWN:-240}
""" + ALIVE


class SessionCase(unittest.TestCase):
    def session(self, seconds, teardown=3, issued=-5, env=None):
        box = Box(self)
        now = int(time.time())
        box.issued, box.first = now + issued, now + seconds
        box.approve(box.issued, box.first)
        script = SESSION + ALIVE + 'exec 9> "$LOCKFILE"; flock 9; cmd_polyseatd_play; owner_session_end $?'
        box.proc = subprocess.Popen(["bash", "-c", "source <(sed '$d' \"$1\")\nshift\n" + script, "session", str(CTL), str(box.dir), str(teardown)],
                                    env={**ENV, **(env or {})}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        self.addCleanup(self.clean, box)
        self.assertTrue(wait_until(box.status.exists, 10), box.log.read_text() if box.log.exists() else "")
        return box

    def clean(self, box):
        pids = [box.proc.pid]
        for f in (box.run / "polyseatd.pid", box.run / "canary-guardian.pid"):
            if f.exists() and f.read_text().split():
                pids.append(int(f.read_text().split()[0]))
        if box.record.exists():
            pids.append(json.loads(box.record.read_text())["pid"])
        for pid in pids:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        box.proc.communicate()

    def extend(self, box, *args, teardown=3, wait=20, pre=""):
        return subprocess.run(["bash", "-c", "source <(sed '$d' \"$1\")\nshift\n" + VERB + pre + '\ncmd_play_extend "$@"', "verb", str(CTL), str(box.dir),
                               *map(str, args)], env={**ENV, "TEARDOWN": str(teardown), "WAIT": str(wait)}, capture_output=True, text=True, timeout=60)


class WholeSessionTests(SessionCase):
    """The real session loop with its real supervisor and witness; play-extend as a process of its own, as in life."""

    def test_more_time_reaches_every_loop_and_the_session_outlives_its_first_end(self):
        box = self.session(9)
        before = json.loads(box.record.read_text())
        begin = time.monotonic()
        res = self.extend(box, 2)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(json.loads(res.stdout), {"ok": True, "expires_at": box.first + 120})
        self.assertEqual(res.stdout.count("\n"), 1, "one JSON line")
        self.assertLess(time.monotonic() - begin, 8, "visible within a few seconds")
        self.assertEqual(json.loads(box.status.read_text())["expires_at"], box.first + 120, "what play-status shows")
        after = json.loads(box.record.read_text())
        self.assertEqual((after["expires_at"], after["deadline_monotonic"]), (box.first + 120, before["deadline_monotonic"] + 120))
        self.assertEqual((after["pid"], after["starttime"]), (before["pid"], before["starttime"]))
        self.assertIn("play-extend: 2 min more asked for", box.log.read_text())
        self.assertIn("the session now ends by itself at", box.log.read_text())
        time.sleep(max(0, box.first + 2.5 - time.time()))
        self.assertIsNone(box.proc.poll(), "the session ended at its first end")
        self.assertFalse(box.kill.exists(), "a supervisor or witness killed at the first end")
        # The ordinary stop still works, and nothing of the approval is left afterwards.
        (box.run / "polyseatd-stop").write_text("")
        self.assertEqual(box.proc.wait(timeout=15), 0, box.log.read_text())
        self.assertTrue((box.dir / "clean-stop").exists())
        self.assertFalse(box.kill.exists())
        self.assertFalse(box.approval.exists())
        res = self.extend(box, 30)
        self.assertEqual((res.returncode, res.stdout), (2, ""))
        self.assertIn("no play session is running; nothing was changed", res.stderr)
        self.assertFalse(box.approval.exists())

    def test_the_graceful_stop_moves_along_and_still_comes_before_the_hard_one(self):
        box = self.session(9, teardown=4)
        box.approve(box.issued, box.first + 5)  # as play-extend writes it, only shorter than a minute
        self.assertEqual(box.proc.wait(timeout=25), 0, box.log.read_text())
        stopped = int((box.dir / "clean-stop").read_text())
        self.assertGreaterEqual(stopped, box.first + 5 - 4)
        self.assertLess(stopped, box.first + 5, "the clean stop must be over before the hard end")
        self.assertFalse(box.kill.exists())
        self.assertEqual(json.loads((box.run / "play-last-end.json").read_text())["reason"], "expired")

    def test_a_session_whose_supervisor_does_not_follow_keeps_its_end_and_says_so(self):
        box = self.session(12, teardown=4, env={"OLD_WATCHERS": "1"})
        res = self.extend(box, 30, teardown=4, wait=3)
        self.assertEqual((res.returncode, res.stdout), (4, ""), res.stderr)
        self.assertIn("has not taken the new end within 3s", res.stderr)
        self.assertEqual(json.loads(box.status.read_text())["expires_at"], box.first)
        # The session goes by what its supervisor enforces: a clean stop at the old time, not a hard one half an hour early.
        self.assertEqual(box.proc.wait(timeout=20), 0, box.log.read_text())
        self.assertLess(int((box.dir / "clean-stop").read_text()), box.first)
        self.assertFalse(box.kill.exists())
        self.assertFalse(box.approval.exists())


# --------------------------------------------------------------------------------------------------------------- the verb
class VerbTests(SessionCase):
    """cmd_play_extend against the files of a session; a stand-in holds the controller lock as the session does."""

    def setUp(self):
        self.box = box = Box(self)
        self.now = int(time.time())
        self.session_proc = subprocess.Popen(["flock", str(box.lock), "sleep", "120"], start_new_session=True)
        self.addCleanup(self.release)
        self.assertTrue(wait_until(box.lock.exists, 5))
        self.follower = None
        self.files()

    def release(self):
        """The session's process is gone, and with it the lock (flock's child holds it too)."""
        if self.session_proc.poll() is None:
            os.killpg(self.session_proc.pid, signal.SIGKILL)
            self.session_proc.wait()

    def files(self, issued=-600, left=3600):
        box = self.box
        box.approve(self.now + issued, self.now + left)
        box.put(box.status, json.dumps({"ok": True, "alive": True, "expires_at": self.now + left}))
        box.put(box.record, json.dumps({"schema": 1, "pid": os.getpid(), "starttime": "1", "expires_at": self.now + left, "deadline_monotonic": 1}))
        box.put(box.run / "polyseatd.pid", f"{os.getpid()}\n")
        for name in ("polyseatd-stop", "play-end-reason", "canary-emergency-stop", "canary-session.json.reason"):
            (box.run / name).unlink(missing_ok=True)

    def follow(self, delay=0.0):
        """What the session does with a new end, without the session."""
        def loop():
            while not self.done.wait(0.1):
                try:
                    end, shown = self.box.end(), self.box.end(self.box.status)
                except (OSError, ValueError, KeyError):
                    continue
                if end > shown:
                    time.sleep(delay)
                    self.box.put(self.box.status, json.dumps({"ok": True, "expires_at": end}))
        self.done = threading.Event()
        thread = threading.Thread(target=loop)
        thread.start()
        self.addCleanup(lambda: (self.done.set(), thread.join()))

    def run_verb(self, *args, **kw):
        return self.extend(self.box, *args, teardown=240, **kw)

    def refused(self, needle, *args, code=2, **kw):
        before = self.box.approval.read_bytes() if self.box.approval.is_file() else None
        res = self.run_verb(*(args or ("30",)), **kw)
        self.assertEqual((res.returncode, res.stdout), (code, ""), res.stderr)
        self.assertIn(needle, res.stderr)
        self.assertEqual(self.box.approval.read_bytes() if self.box.approval.is_file() else None, before, "a refusal must change nothing")

    def test_whole_minutes_from_1_to_720_and_nothing_else(self):
        for args in ((), ("",), ("0",), ("000",), ("721",), ("9999",), ("-5",), ("+5",), ("1.5",), ("5m",), ("0x10",), (" 5",), ("5 ",), ("5\n",), ("30", "30"),
                     ("--wait", "5"), ("a[0]",)):
            with self.subTest(args=args):
                before = self.box.approval.read_bytes()
                res = self.run_verb(*args)
                self.assertEqual((res.returncode, res.stdout), (1, ""))
                self.assertIn("usage: play-extend MINUTES (whole minutes, 1..720)", res.stderr)
                self.assertEqual(self.box.approval.read_bytes(), before)
        self.follow()
        for text, minutes in (("1", 1), ("08", 8), ("720", 720)):  # a leading zero is no octal
            with self.subTest(text):
                self.files()
                self.assertEqual(json.loads(self.run_verb(text).stdout), {"ok": True, "expires_at": self.now + 3600 + minutes * 60})

    def test_the_new_end_is_the_shown_end_plus_the_minutes_and_nothing_else_changes(self):
        self.follow()
        before = json.loads(self.box.approval.read_text())
        self.assertEqual(self.run_verb("30").returncode, 0)
        self.assertEqual(json.loads(self.box.approval.read_text()), {**before, "expires_at": self.now + 3600 + 1800})
        self.assertEqual(oct(self.box.approval.stat().st_mode & 0o777), "0o600")
        self.assertEqual(self.run_verb("60").returncode, 0)
        self.assertEqual(self.box.end(), self.now + 3600 + 1800 + 3600)

    def test_never_beyond_24_hours_after_the_start_and_it_says_so(self):
        self.follow()
        self.files(issued=-20 * 3600, left=3600)  # 4 h are possible, 3 of them are left to ask for
        res = self.run_verb("720")
        cap = self.now - 20 * 3600 + DAY
        self.assertEqual(json.loads(res.stdout), {"ok": True, "expires_at": cap, "capped": True, "note": "a session ends 24 h after its start at the latest"})
        self.assertEqual(self.box.end(), cap)
        self.refused("already ends 24 h after its start")
        self.files(issued=-20 * 3600, left=3600)
        self.assertEqual(json.loads(self.run_verb("180").stdout), {"ok": True, "expires_at": cap}, "exactly the most is no cut")

    def test_the_time_a_clean_stop_needs_is_not_for_sale(self):
        self.files(left=239)
        self.refused("less than 4 minutes are left")
        self.follow()
        self.files(left=int(time.time()) - self.now + 243)
        self.assertEqual(self.run_verb("1").returncode, 0)

    def test_only_a_session_that_is_up_can_be_extended(self):
        box = self.box
        for name in ("polyseatd-stop", "play-end-reason", "canary-emergency-stop", "canary-session.json.reason"):
            with self.subTest(name):
                self.files()
                (box.run / name).write_text("memory-floor\n")
                self.refused("already ending")
        self.files()
        box.status.unlink()
        self.refused("no play session is up yet")
        self.files()
        box.approval.unlink()
        self.refused("no play session is up yet")
        self.assertFalse(box.approval.exists())
        self.files()
        box.approval.chmod(0o644)
        self.refused("no play session is up yet")
        self.files()
        (box.run / "polyseatd.pid").unlink()
        self.refused("not healthy")
        gone = subprocess.Popen(["true"])
        gone.wait()
        (box.run / "polyseatd.pid").write_text(f"{gone.pid}\n")
        self.refused("not healthy")
        self.files()
        self.refused("not healthy", pre="canary_watchdog_check() { return 1; }")
        self.files()
        self.release()
        self.assertTrue(wait_until(lambda: subprocess.run(["flock", "-n", str(box.lock), "true"]).returncode == 0, 5))
        self.refused("no play session is running")  # the files of a killed session are no session
        shutil.rmtree(box.run)
        self.refused("no play session is running")

    def test_an_end_or_an_approval_that_cannot_be_read_is_refused(self):
        box = self.box
        for label, change in (("status without an end", lambda: box.put(box.status, '{"ok": true}')),
                              ("status with a null end", lambda: box.put(box.status, '{"expires_at": null}')),
                              ("status with a string", lambda: box.put(box.status, f'{{"expires_at": "{self.now + 3600}"}}')),
                              ("status that is no JSON", lambda: box.put(box.status, "up\n")),
                              ("another schema", lambda: box.approve(self.now, self.now + 3600, schema=2)),
                              ("another mode", lambda: box.approve(self.now, self.now + 3600, mode="signed")),
                              ("no start", lambda: box.put(box.approval, '{"schema":1,"mode":"owner","expires_at":1}')),
                              ("an approval that is no JSON", lambda: box.put(box.approval, "yes\n"))):
            with self.subTest(label):
                self.files()
                change()
                self.refused("cannot be read", code=3)

    def test_ok_means_that_the_session_shows_it(self):
        begin = time.monotonic()
        res = self.run_verb("30", wait=2)
        self.assertEqual((res.returncode, res.stdout), (4, ""))
        self.assertIn("has not taken the new end within 2s", res.stderr)
        self.assertGreaterEqual(time.monotonic() - begin, 2)
        # Pressed again: the wish is still half an hour from the end that is shown, not an hour.
        self.assertEqual(self.run_verb("30", wait=1).returncode, 4)
        self.assertEqual(self.box.end(), self.now + 3600 + 1800)
        self.follow(delay=1)
        self.assertEqual(json.loads(self.run_verb("30").stdout), {"ok": True, "expires_at": self.now + 3600 + 1800})

    def test_two_presses_at_once_add_up(self):
        self.follow(delay=0.5)
        results = []
        threads = [threading.Thread(target=lambda: results.append(self.run_verb("30"))) for _ in range(2)]
        [t.start() for t in threads]
        [t.join() for t in threads]
        self.assertEqual([r.returncode for r in results], [0, 0], [r.stderr for r in results])
        self.assertEqual(sorted(json.loads(r.stdout)["expires_at"] for r in results), [self.now + 3600 + 1800, self.now + 3600 + 3600])
        self.assertEqual(self.box.end(), self.now + 3600 + 3600)

    def test_a_session_that_ends_meanwhile_is_reported_at_once(self):
        def end():
            time.sleep(1)
            self.box.status.unlink()
        thread = threading.Thread(target=end)
        thread.start()
        begin = time.monotonic()
        res = self.run_verb("30")
        thread.join()
        self.assertEqual((res.returncode, res.stdout), (2, ""))
        self.assertIn("the end was not moved in time", res.stderr)
        self.assertLess(time.monotonic() - begin, 6)

    def test_no_approval_outlives_its_session_even_when_both_happen_at_once(self):
        """The verb is held between its look at the approval and its write; the session ends right then."""
        box = self.box
        slow = 'eval "real_$(declare -f write_json_atomic)"; write_json_atomic() { : > "$ROOT/writing"; sleep 1.5; real_write_json_atomic "$@"; }'
        results = []
        thread = threading.Thread(target=lambda: results.append(self.run_verb("30", pre=slow)))
        thread.start()
        self.assertTrue(wait_until((box.dir / "writing").exists, 10))
        box.status.unlink()  # what the end of cmd_polyseatd_play does before owner_session_end
        res = source_ctl('POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths; owner_session_end 7; echo "rc=$?"', str(box.dir))
        self.assertEqual(res.stdout.strip(), "rc=7", res.stderr)
        thread.join()
        self.assertNotEqual(results[0].returncode, 0)
        self.assertFalse(box.approval.exists(), "an approval stands without a session")

    def test_the_end_of_a_session_does_not_wait_long_for_a_stuck_play_extend(self):
        holder = subprocess.Popen(["flock", str(self.box.run / "play-extend.lock"), "sleep", "30"], start_new_session=True)
        self.addCleanup(lambda: (os.killpg(holder.pid, signal.SIGKILL), holder.wait()))
        self.assertTrue(wait_until((self.box.run / "play-extend.lock").exists, 5))
        begin = time.monotonic()
        res = source_ctl('POLYSEAT_ROOT="$1" POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths; owner_session_end 0; echo "rc=$?"', str(self.box.dir))
        self.assertEqual(res.stdout.strip(), "rc=0", res.stderr)
        self.assertLess(time.monotonic() - begin, 9)
        self.assertFalse(self.box.approval.exists())


class DispatchTests(unittest.TestCase):
    def test_it_does_not_queue_behind_the_session_that_holds_the_lock(self):
        main = CTL.read_text().split("\nmain() {", 1)[1]
        early = main[:main.index("  acquire_lock\n")]
        self.assertIn('play-extend) cmd_play_extend "${args[@]}"; return ;;', early)

    def test_a_build_without_sessions_of_its_own_refuses_it(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        res = sb.ctl("play-extend", "30")
        self.assertEqual(res.code, 2)
        self.assertIn("play-extend needs an owner-mode canary build", res.err)

    def test_the_gate_lets_it_pass_in_owner_builds_only(self):
        script = r"""
          POLYSEAT_RELEASE_GATE=$1 POLYSEAT_APPROVAL_MODE=$2 ROOT=""
          id() { printf '0\n'; }; canary_approval_for() { echo TOKEN-ASKED; }
          require_mutation_allowed play-extend 30; echo passed
        """
        self.assertEqual(source_ctl(script, "canary", "owner").stdout, "passed\n")
        for gate, mode, needle in (("canary", "signed", "exists only in an owner-mode build"), ("closed", "signed", "gate is closed"),
                                   ("open", "owner", "is not allowed with release gate")):
            with self.subTest(gate=gate, mode=mode):
                res = source_ctl(script, gate, mode)
                self.assertEqual((res.returncode, res.stdout), (2, ""))
                self.assertIn(needle, res.stderr)

    def test_the_signed_builds_window_is_untouched(self):
        text = CTL.read_text()
        self.assertIn("PLAY_MAX_WINDOW=21600", text)
        self.assertIn("PLAY_OWNER_MAX_WINDOW=86400", text)
        self.assertEqual(len(re.findall(r"PLAY_OWNER_MAX_WINDOW \)\)", text)), 2, "the cap is computed in two places: the loops' and the verb's")


if __name__ == "__main__":
    unittest.main()
