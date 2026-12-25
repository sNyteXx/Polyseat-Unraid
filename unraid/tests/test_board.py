"""The phone board's verbs: board-on, board-off, board-start, board-stop, board-status, board-invite, board-disconnect (docs/board.md).

The controller is real. The board is a stand-in: a small program with the real one's command line, which binds the real
socket, answers through it, and can be told to misbehave. It opens no port; what the kernel lists as taken is a file here.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from unraid.tests.test_desktop_canary import CTL, source_ctl
from unraid.tests.test_polyseatctl import Sandbox

HOST = "192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net"
EVENTS = CTL.parents[1] / "event"
NO_SENSE = "the phone board's answer makes no sense; its log may say more"
SILENT = "the phone board does not answer at the moment; its log says why"
NOT_OPEN = "its address in the LAN is not open yet"

# The board. `supervise` binds the socket, answers there what the other verbs ask, and ends on SIGTERM. Files next to the
# program steer it: "mode" makes it do something else, "says" is what a verb prints instead of an answer, "devices" is the
# list of its devices.
BOARD = r'''#!@PYTHON@ -I
import json, os, signal, socket, sys, time
here = os.path.dirname(os.path.abspath(__file__))
def near(name):
    try: return open(os.path.join(here, name)).read()
    except OSError: return None
def mode(name): return name in (near("mode") or "").split()
args = sys.argv[1:]
sock = args[2]
fds = {}
for fd in os.listdir("/proc/self/fd"):
    try: fds[fd] = os.readlink("/proc/self/fd/" + fd)
    except OSError: pass
with open(os.path.join(here, "started" if args[0] == "supervise" else "asked"), "a") as f:
    f.write(json.dumps({"args": args, "env": dict(os.environ), "nice": os.nice(0), "cwd": os.getcwd(), "pid": os.getpid(),
                        "sid": os.getsid(0), "pgid": os.getpgid(0), "fds": fds, "version": "@VERSION@"}) + "\n")

if args[0] != "supervise":
    assert args[1] == "--socket" and (args[0] in ("status", "invite") and len(args) == 3 or args[0] == "disconnect" and args[3:-1] == ["--id"]), args
    if mode("hangs"): time.sleep(60)
    if near("says") is not None:
        sys.stdout.write(near("says"))
        sys.exit(0)
    s = socket.socket(socket.AF_UNIX)
    try: s.connect(sock)
    except OSError: sys.exit("The phone board is not running.")
    s.sendall(json.dumps(args).encode())
    s.shutdown(socket.SHUT_WR)
    failed, text = json.load(s.makefile())
    if failed: sys.exit(text)
    if text: print(text)
    sys.exit(0)

assert args[1::2] == ["--socket", "--state", "--port", "--log"], args
port = args[6]
print("last words", file=sys.stderr, flush=True)
if mode("dies"): sys.exit(1)
if mode("stubborn"): signal.signal(signal.SIGTERM, signal.SIG_IGN)
else: signal.signal(signal.SIGTERM, lambda *a: (os.path.exists(sock) and os.unlink(sock), os._exit(0)))
while mode("silent"): time.sleep(60)
s = socket.socket(socket.AF_UNIX); s.bind(sock); s.listen(4)
if mode("falls-silent"): s.close(); time.sleep(3600)
born, codes = time.monotonic(), iter("ABCDEFGHJKLMNPQRSTUVWXYZ")

def closed():
    if mode("taken-" + port): return "port " + port + " is in use by another program"
    if mode("no-address") or mode("late") and time.monotonic() < born + 1.5: return "this server has no LAN address yet"

def answer(verb, *rest):
    devices = json.loads(near("devices") or "[]")
    url = "https://" + ("192.168.1.10" if mode("self-signed") else "@HOST@") + ":" + port + "/"
    if verb == "status":
        warns = ("Unraid has only a self-signed certificate, so browsers warn about this address and phones get no notifications; "
                 "Settings, Management Access has a button that gets a proper one")
        return False, json.dumps({"url": None if closed() else url, "address": None if closed() else "192.168.1.10",
                                  "trusted": not closed() and not mode("self-signed"),
                                  "why": closed() or (warns if mode("self-signed") else ""), "devices": devices})
    if verb == "invite":
        if closed(): return True, closed()
        code = "K7QF3MX" + next(codes)
        return False, json.dumps({"url": url + "#" + code, "short": "192.168.1.10:" + port, "code": code[:4] + "-" + code[4:],
                                  "until": int(time.time()) + 600, "qr": {"size": 33, "path": "M0 0h7v1h-7zM9 0h2v1h-2z"}})
    if rest[-1] not in [d["id"] for d in devices]: return True, "there is no such device"
    with open(os.path.join(here, "devices"), "w") as f: json.dump([d for d in devices if d["id"] != rest[-1]], f)
    return False, ""

while True:
    c = s.accept()[0]
    if mode("deaf"): time.sleep(60)
    c.sendall(json.dumps(answer(*json.load(c.makefile()))).encode())
    c.close()
'''


def alive(pid: int) -> bool:
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1][0] not in "ZX"
    except OSError:
        return False


def wait_until(what, seconds=10.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(0.05)
    return False


class Fixture(unittest.TestCase):
    """A host in a directory: flash, run and log directories, and the package with its program."""

    PHONE = {"id": "4f0c9a1be27d", "name": "Pixel", "added": 1766570000, "seen": 1766580000, "helper": False, "notify": True}
    PC = {"id": "0123456789ab", "name": "Gaming PC", "added": 1766571000, "seen": 1766581000, "helper": True, "notify": False}

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="polyseat-ctl-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.flash = self.root / "boot/config/plugins/polyseat-unraid"
        self.run_dir = self.root / "var/run/polyseat-unraid"
        self.log_dir = self.root / "var/log/polyseat-unraid"
        self.enabled = self.flash / "board/enabled"
        self.sock = self.run_dir / "board.sock"
        self.bin = self.root / "pkg/bin/polyseat-board"
        self.bin.parent.mkdir(parents=True)
        self.flash.mkdir(parents=True)
        self.build()
        proc = self.root / "proc/net"
        proc.mkdir(parents=True)
        (proc / "unix").symlink_to("/proc/net/unix")
        self.listeners()
        self.extra_env = {}
        self.addCleanup(self.kill_boards)

    def kill_boards(self):
        for run in self.started() + self.asked():
            if alive(run["pid"]):
                os.kill(run["pid"], signal.SIGKILL)

    # -- the host

    def build(self, version="0.1.0"):
        """The package brings this version of the board; the controller of that package knows its hash."""
        text = BOARD.replace("@PYTHON@", sys.executable).replace("@VERSION@", version).replace("@HOST@", HOST)
        self.bin.unlink(missing_ok=True)
        self.bin.write_text(text)
        self.bin.chmod(0o755)
        self.sha, self.version = hashlib.sha256(text.encode()).hexdigest(), version

    def near(self, name, text):
        """One of the files that steer the board; None removes it."""
        file = self.bin.parent / name
        file.unlink(missing_ok=True)
        if text is not None:
            file.write_text(text)

    def mode(self, *names):
        self.near("mode", " ".join(names))

    def says(self, answer):
        self.near("says", answer if answer is None or isinstance(answer, str) else json.dumps(answer) + "\n")

    def devices(self, *devices):
        self.near("devices", json.dumps(devices))

    def runs(self, name):
        f = self.bin.parent / name
        return [json.loads(l) for l in f.read_text().splitlines()] if f.exists() else []

    def started(self):
        return self.runs("started")

    def asked(self, verb=None):
        return [run for run in self.runs("asked") if verb in (None, run["args"][0])]

    def listeners(self, *ports, v6=(), missing6=False):
        head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n"
        line = "   {n}: {addr}:{port:04X} {rem}:0000 {st} 00000000:00000000 00:00000000 00000000     0        0 1 1 0 100 0 0 10 0\n"
        four = [line.format(n=i, addr="0100007F", port=p, rem="00000000", st="0A") for i, p in enumerate(ports)]
        # an outgoing connection from port 8443 is not a listener, nor is a peer's port 8443
        four += [line.format(n=90, addr="0100007F", port=8443, rem="0100007F", st="01"),
                 "  91: 0100007F:C350 0100007F:20FB 0A 0:0 0:0 0 0 0 1 1\n"]
        (self.root / "proc/net/tcp").write_text(head + "".join(four))
        six = self.root / "proc/net/tcp6"
        six.unlink(missing_ok=True)
        if not missing6:
            six.write_text(head + "".join(line.format(n=i, addr="0" * 32, port=p, rem="0" * 32, st="0A") for i, p in enumerate(v6)))

    # -- the controller

    def ctl(self, body, *args, pins=True, pre="", timeout=60):
        """Sources the controller as an owner's canary build and runs one of its functions."""
        script = (f'{pre}\nPOLYSEAT_ROOT=$1; shift; POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths\n'
                  + (f'BOARD_SHA256={self.sha} BOARD_VERSION={self.version}\n' if pins else "")
                  + f'BOARD_BIN={self.bin} BOARD_START_SECONDS=${{TEST_START:-15}} BOARD_STOP_SECONDS=${{TEST_STOP:-5}}\n'
                  + 'BOARD_ASK_SECONDS=${TEST_ASK:-15} BOARD_ADDRESS_SECONDS=${TEST_ADDRESS:-15}\n' + body)
        return subprocess.run(["bash", "-c", 'source <(sed \'$d\' "$1")\nshift\n' + script, "board-test", str(CTL), str(self.root), *args],
                              env={"PATH": "/usr/bin:/bin", "SECRET_OF_THE_CALLER": "x", **self.extra_env},
                              capture_output=True, text=True, check=False, timeout=timeout)

    def verb(self, name, *args, **kw):
        return self.ctl(f'( cmd_{name.replace("-", "_")} "$@" )', *args, **kw)

    def ok(self, name, *args, **kw):
        res = self.verb(name, *args, **kw)
        self.assertEqual(res.returncode, 0, res.stderr)
        return res

    def on(self, *args):
        """board-on, and the address that its last line ends with."""
        res = self.ok("board-on", *args)
        self.assertEqual(res.stdout, "")
        last = res.stderr.splitlines()[-1]
        self.assertRegex(last, r"^\S+ \[info\] the phone board is on: https://\S+$")
        return last.split(" is on: ")[1]

    def turned_on(self, port=8443):
        """The switch alone, as a reboot finds it."""
        self.enabled.parent.mkdir(parents=True, exist_ok=True)
        self.enabled.write_text(json.dumps({"schema": 1, "port": port}))

    def status(self, **kw):
        res = self.ok("board-status", **kw)
        self.assertEqual(res.stderr, "")
        self.assertEqual(res.stdout.count("\n"), 1, "one line")
        data = json.loads(res.stdout)
        self.assertEqual(list(data), ["state", "url", "pid", "rss_kb", "version", "port", "trusted", "note", "devices"])
        return data

    def assertStatus(self, **expected):
        st = self.status()
        self.assertEqual({k: st[k] for k in expected}, expected)
        return st

    def pid(self):
        return int((self.run_dir / "board.pid").read_text().split()[0])

    def assertNothingRuns(self):
        self.assertEqual([r["pid"] for r in self.started() if alive(r["pid"])], [])
        self.assertFalse((self.run_dir / "board.pid").exists())
        self.assertFalse(self.sock.exists())


def url(port=8443, host=HOST):
    return f"https://{host}:{port}/"


class OnAndOffTests(Fixture):
    def test_on_starts_the_service_waits_for_its_address_and_remembers_it(self):
        self.assertEqual(self.on(), url())
        self.assertEqual(json.loads(self.enabled.read_text()), {"schema": 1, "port": 8443})
        self.assertTrue(alive(self.pid()))
        st = self.assertStatus(state="running", url=url(), pid=self.pid(), version="0.1.0", port=8443, trusted=True, note=None, devices=[])
        self.assertGreater(st["rss_kb"], 1000)

    def test_an_address_that_takes_its_time_is_waited_for(self):
        self.mode("late")
        self.assertEqual(self.on(), url())
        self.assertGreater(len(self.asked("status")), 1)
        self.assertEqual(len(self.started()), 1)

    def test_a_certificate_that_phones_warn_about_is_said_and_no_failure(self):
        self.mode("self-signed")
        res = self.ok("board-on")
        warning, last = res.stderr.splitlines()[-2:]
        self.assertIn("[warn] board: Unraid has only a self-signed certificate", warning)
        self.assertTrue(last.endswith("the phone board is on: https://192.168.1.10:8443/"), last)
        st = self.assertStatus(state="running", url="https://192.168.1.10:8443/", trusted=False)
        self.assertIn("Settings, Management Access", st["note"])

    def test_off_ends_it(self):
        self.on()
        pid = self.pid()
        res = self.ok("board-off")
        self.assertTrue(res.stderr.endswith("the phone board is off\n"), res.stderr)
        self.assertFalse(alive(pid))
        self.assertNothingRuns()
        self.assertFalse(self.enabled.exists())
        self.assertEqual(self.status(), {"state": "off", "url": None, "pid": None, "rss_kb": None, "version": "0.1.0", "port": None,
                                         "trusted": None, "note": None, "devices": []})

    def test_both_can_be_repeated(self):
        self.on()
        pid = self.pid()
        self.assertEqual(self.on(), url())
        self.assertEqual((self.pid(), len(self.started())), (pid, 1), "a running board is left alone")
        self.ok("board-off")
        self.ok("board-off")
        self.assertNothingRuns()

    def test_settings_of_the_board_survive_turning_it_off(self):
        self.on()
        (self.flash / "board/board.json").write_text("{}")
        self.ok("board-off")
        self.assertEqual(sorted(p.name for p in (self.flash / "board").iterdir()), ["board.json"])

    def test_files_and_directories_are_private(self):
        self.on()
        for path, mode in ((self.run_dir, 0o700), (self.flash / "board", 0o700), (self.enabled, 0o600), (self.run_dir / "board.pid", 0o600),
                           (self.log_dir / "board.log", 0o600)):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), mode, path)


class PortTests(Fixture):
    def test_the_owners_port_is_used_and_kept(self):
        self.assertEqual(self.on("9443"), url(9443))
        self.assertEqual(json.loads(self.enabled.read_text())["port"], 9443)
        self.assertEqual(self.on(), url(9443))
        self.assertStatus(port=9443, url=url(9443))

    def test_only_a_plain_port_is_accepted(self):
        for bad in (["0"], ["80"], ["1023"], ["65536"], ["99999"], ["08443"], ["8443x"], ["-1"], [""], ["8443", "8444"], ["--port=1"], ["8443\n"]):
            with self.subTest(bad=bad):
                res = self.verb("board-on", *bad)
                self.assertEqual(res.returncode, 1, res.stderr)
                self.assertIn("usage: board-on [PORT] (1024..65535)", res.stderr)
        for verb in ("board-off", "board-start", "board-stop", "board-status", "board-invite"):
            self.assertEqual(self.verb(verb, "x").returncode, 1)
        self.assertEqual((self.started(), self.asked(), self.run_dir.exists()), ([], [], False))
        for good in ("1024", "65535"):
            self.assertEqual(self.on(good), url(good))

    def test_a_port_another_program_listens_on_is_refused_and_nothing_changes(self):
        for kw in ({"ports": (9000,)}, {"ports": (9000,), "missing6": True}, {"ports": (), "v6": (9000,)}):
            with self.subTest(**kw):
                self.listeners(*kw.pop("ports"), **kw)
                res = self.verb("board-on", "9000")
                self.assertEqual(res.returncode, 2)
                self.assertIn("port 9000 is in use by another program on this server (board-on PORT takes another one); nothing was changed", res.stderr)
        self.assertEqual((self.started(), self.enabled.exists()), ([], False))

    def test_without_a_port_the_next_free_one_is_taken(self):
        self.listeners(8443, 8444, v6=(8445,))
        self.assertEqual(self.on(), url(8446))

    def test_no_free_port_is_said_and_nothing_changes(self):
        self.listeners(*range(8443, 8453))
        res = self.verb("board-on")
        self.assertEqual(res.returncode, 2)
        self.assertIn("ports 8443 to 8452 are all in use (board-on PORT takes another one); nothing was changed", res.stderr)
        self.assertEqual((self.started(), self.enabled.exists()), ([], False))

    def test_the_port_of_the_running_board_is_not_another_programs(self):
        self.on()
        pid = self.pid()
        self.listeners(8443)  # that is the board itself
        self.assertEqual(self.on(), url())
        self.ok("board-start")
        self.assertEqual(self.pid(), pid)

    def test_a_port_that_the_running_board_did_not_get_is_another_programs(self):
        self.turned_on()
        self.mode("taken-8443")
        self.listeners(8443)
        self.ok("board-start")
        pid = self.pid()
        self.assertStatus(state="running", url=None, note="port 8443 is in use by another program")
        res = self.verb("board-on")
        self.assertEqual(res.returncode, 2)
        self.assertIn("port 8443 is in use by another program on this server (board-on PORT takes another one); nothing was changed", res.stderr)
        self.assertEqual(self.pid(), pid)
        self.assertEqual(self.on("9443"), url(9443))

    def test_a_new_port_replaces_the_old_one(self):
        self.on()
        old = self.pid()
        self.assertEqual(self.on("9443"), url(9443))
        self.assertFalse(alive(old))
        self.assertEqual([r["args"][6] for r in self.started()], ["8443", "9443"])
        self.assertStatus(state="running", url=url(9443), port=9443)

    def test_an_unreadable_choice_still_means_on(self):
        self.enabled.parent.mkdir(parents=True)
        for text in ("", "{", "[]", '{"schema":2,"port":9443}', '{"schema":1,"port":80}', '{"schema":1,"port":"9443"}', '{"schema":1,"port":9443.5}',
                     '{"schema":1,"port":1e9}'):
            with self.subTest(text=text):
                self.enabled.write_text(text)
                self.assertStatus(state="stopped", port=8443)


class RefusalTests(Fixture):
    """Every refusal comes before the first change, says what to do, and the next try works."""

    def refused(self, text, **kw):
        res = self.verb("board-on", **kw)
        self.assertEqual(res.returncode, 2, res.stderr)
        self.assertIn(text, res.stderr)
        self.assertIn("nothing was changed", res.stderr)
        self.assertEqual((res.stdout, self.started(), self.enabled.exists()), ("", [], False))

    def test_the_boards_program_missing_or_changed(self):
        self.bin.write_text("#!/bin/sh\nexit 0\n")
        self.refused("is not the one this plugin was built with")
        self.bin.chmod(0o644)
        self.refused("program is missing; install the plugin again")
        self.bin.unlink()
        self.refused("program is missing; install the plugin again")
        self.refused("this build has no phone board", pins=False)
        self.build()
        self.on()

    def test_the_flash_drive_cannot_be_written(self):
        (self.flash / "board").write_text("a file")
        self.refused("the choice cannot be written to the flash drive")
        (self.flash / "board").unlink()
        self.on()


class FailureTests(Fixture):
    """What fails after the first change is taken back."""

    def fails(self, text, *args, **env):
        self.extra_env = {k: str(v) for k, v in env.items()}
        res = self.verb("board-on", *args)
        self.extra_env = {}
        self.assertEqual(res.returncode, 4, res.stderr)
        self.assertTrue(res.stderr.endswith(f"[error] {text}\n"), res.stderr)
        self.assertEqual(res.stdout, "")

    def test_a_board_that_does_not_start_stays_off(self):
        for mode in ("dies", "silent"):
            with self.subTest(mode):
                self.mode(mode)
                self.fails("the phone board did not start; polyseatctl logs board says more; the phone board stays off", TEST_START=1)
                self.assertFalse(self.enabled.exists())
                self.assertNothingRuns()
        self.assertIn("last words", (self.log_dir / "board.log").read_text())
        self.mode()
        self.on()

    def test_an_address_that_does_not_open_stays_off_and_says_why(self):
        for mode, why in (("no-address", "this server has no LAN address yet"), ("taken-8443", "port 8443 is in use by another program")):
            with self.subTest(mode):
                self.mode(mode)
                self.fails(f"{why}; the phone board stays off", TEST_ADDRESS=1)
                self.assertFalse(self.enabled.exists())
                self.assertNothingRuns()
        self.mode()
        self.on()

    def test_a_board_that_says_nothing_usable_stays_off(self):
        for answer, why in (("", NO_SENSE), ("yes\n", NO_SENSE), ("[]\n", NO_SENSE), ("{} {}\n", NO_SENSE), ("{}\n", NOT_OPEN),
                            ({"url": "https://tower.local/", "why": ""}, NOT_OPEN)):
            with self.subTest(answer=answer):
                self.says(answer)
                self.fails(f"{why}; the phone board stays off", TEST_ADDRESS=0)
                self.assertNothingRuns()

    def test_a_board_that_hangs_holds_nobody_up(self):
        self.mode("hangs")
        started = time.monotonic()
        self.fails(f"{SILENT}; the phone board stays off", TEST_ADDRESS=1, TEST_ASK=1)
        self.assertLess(time.monotonic() - started, 30)
        self.assertNothingRuns()

    def test_a_new_port_that_fails_brings_the_old_one_back(self):
        self.on()
        self.mode("taken-9443")
        self.fails("port 9443 is in use by another program; the phone board stays turned on for port 8443", "9443", TEST_ADDRESS=1)
        self.assertEqual(json.loads(self.enabled.read_text())["port"], 8443)
        self.assertStatus(state="running", url=url(), port=8443, note=None)
        self.assertEqual([r["args"][6] for r in self.started()], ["8443", "9443", "8443"])

    def test_a_repair_that_fails_leaves_it_on(self):
        self.on()
        pid = self.pid()
        self.mode("no-address")
        self.fails("this server has no LAN address yet; the phone board stays turned on for port 8443", TEST_ADDRESS=1)
        self.assertEqual((self.pid(), len(self.started()), self.enabled.exists()), (pid, 1, True))
        self.mode()
        self.assertStatus(url=url())

    def test_what_the_program_complains_about_becomes_one_clean_sentence(self):
        for text, why in (("it broke.\n", "it broke"), ("first\n\x1b[31mred\x1b[0m\ttext\n", " [31mred [0m text"), ("x" * 5000, "x" * 300), ("", SILENT)):
            with self.subTest(text=text[:20]):
                self.bin.write_text(f"#!{sys.executable} -I\nimport sys\nsys.stderr.write({text!r})\nsys.exit(1)\n")
                res = self.ctl('board_ask status; echo "rc=$? [$BOARD_WHY] [$BOARD_ANSWER]"')
                self.assertEqual((res.stdout, res.stderr), (f"rc=1 [{why}] []\n", ""))


class ServiceTests(Fixture):
    def test_start_does_nothing_unless_it_is_turned_on(self):
        res = self.ok("board-start")
        self.assertIn("turned off; nothing was started", res.stdout)
        self.assertEqual((self.started(), self.asked(), self.run_dir.exists()), ([], [], False))

    def test_start_brings_up_the_service_on_the_chosen_port_once(self):
        self.turned_on(9443)
        res = self.ok("board-start")
        self.assertTrue(res.stderr.endswith(f"[info] the phone board runs: {url(9443)}\n"), res.stderr)
        pid = self.pid()
        self.ok("board-start")
        self.assertEqual((self.pid(), len(self.started())), (pid, 1), "what is right is left alone")
        self.assertStatus(state="running", url=url(9443))

    def test_start_does_not_wait_for_an_address(self):
        for mode, why in (("no-address", "this server has no LAN address yet"), ("taken-8443", "port 8443 is in use by another program")):
            with self.subTest(mode):
                self.turned_on()
                self.mode(mode)
                started = time.monotonic()
                res = self.ok("board-start")
                self.assertLess(time.monotonic() - started, 20)
                self.assertTrue(res.stderr.endswith(f"[warn] the phone board runs, but no device can reach it yet: {why}\n"), res.stderr)
                self.assertStatus(state="running", url=None, note=why, pid=self.pid())
                self.mode()
                self.assertStatus(url=url(), note=None)
                self.ok("board-stop")

    def test_a_service_with_another_port_than_the_chosen_one_is_replaced(self):
        self.on()
        old = self.pid()
        self.turned_on(9443)
        self.ok("board-start")
        self.assertFalse(alive(old))
        self.assertStatus(state="running", url=url(9443))

    def test_stop_ends_the_service_and_nothing_else(self):
        self.on()
        self.ok("board-stop")
        self.assertNothingRuns()
        self.assertTrue(self.enabled.exists())
        self.assertStatus(state="stopped", pid=None, url=None, port=8443, note=None)
        self.ok("board-start")
        self.assertStatus(state="running")

    def test_an_update_replaces_the_running_program(self):
        self.on()
        old = self.pid()
        self.build("0.2.0")
        self.assertStatus(state="running", version=None, url=url(), note="the version before the last update still runs")
        self.assertIn("another version; restarting", self.ok("board-start").stderr)
        self.assertFalse(alive(old))
        self.assertEqual([r["version"] for r in self.started()], ["0.1.0", "0.2.0"])
        self.assertStatus(version="0.2.0", pid=self.pid(), note=None)
        self.assertNotEqual(self.pid(), old)

    def test_an_update_to_a_build_without_a_board_leaves_none_running(self):
        self.on()
        res = self.ok("board-start", pins=False)
        self.assertIn("this build has no phone board", res.stderr)
        self.assertNothingRuns()
        st = self.status(pins=False)
        self.assertEqual((st["state"], st["version"], st["note"], st["url"]), ("missing", None, None, None))
        self.ok("board-off", pins=False)
        self.assertFalse(self.enabled.exists())

    def test_a_program_that_is_not_the_packages_is_never_run(self):
        self.on()
        self.bin.write_text(self.bin.read_text() + "#\n")
        asked = len(self.asked())
        st = self.assertStatus(state="running", url=None, trusted=None, devices=[])
        self.assertIn("is not the one this plugin was built with; install the plugin again", st["note"])
        for verb in (["board-invite"], ["board-disconnect", self.PHONE["id"]]):
            res = self.verb(*verb)
            self.assertEqual((res.returncode, res.stdout), (2, ""))
            self.assertIn("is not the one this plugin was built with", res.stderr)
        self.ok("board-stop")
        res = self.verb("board-start")
        self.assertEqual(res.returncode, 4)
        self.assertIn("is not the one this plugin was built with", res.stderr)
        self.assertEqual((len(self.started()), len(self.asked())), (1, asked))
        st = self.assertStatus(state="missing")
        self.assertIn("install the plugin again", st["note"])

    def test_the_service_gets_nothing_from_whoever_started_it(self):
        self.turned_on()
        (self.root / "hold").write_text("")
        self.ok("board-start", pre=f'exec 9> "{self.root}/lock9" 8> "{self.root}/lock8" 7> "{self.root}/lock7" 13< "{self.root}/hold" 200<> "{self.root}/hold"')
        run = self.started()[0]
        log = str(self.log_dir / "board.log")
        self.assertEqual(run["args"], ["supervise", "--socket", str(self.sock), "--state", str(self.flash / "board"), "--port", "8443", "--log", log])
        self.assertEqual(sorted(k for k in run["env"] if k not in ("LC_CTYPE",)), ["HOME", "PATH"])
        self.assertEqual((run["env"]["PATH"], run["env"]["HOME"]), ("/usr/sbin:/usr/bin:/sbin:/bin", "/root"))
        self.assertEqual((run["cwd"], run["nice"]), ("/", min(os.nice(0) + 5, 19)))
        self.assertEqual((run["sid"], run["pgid"]), (run["pid"], run["pid"]))
        self.assertEqual(run["pid"], self.pid())
        held = {fd: to for fd, to in run["fds"].items() if to != f"/proc/{run['pid']}/fd" and not to.endswith("/polyseat-board")}
        self.assertEqual(held, {"0": "/dev/null", "1": log, "2": log})

    def test_a_question_carries_no_lock_and_nothing_of_the_caller(self):
        self.devices(self.PHONE)
        self.on()
        self.status()
        self.ok("board-invite")
        self.ok("board-disconnect", self.PHONE["id"])
        self.assertEqual({run["args"][0] for run in self.asked()}, {"status", "invite", "disconnect"})
        for run in self.asked():
            self.assertEqual(sorted(k for k in run["env"] if k not in ("LC_CTYPE",)), ["HOME", "PATH"])
            self.assertEqual(run["fds"]["0"], "/dev/null")
            self.assertNotIn(str(self.run_dir / "board.lock"), run["fds"].values())

    def test_the_lock_is_free_again_while_the_service_runs(self):
        self.ok("board-on")
        self.assertEqual(subprocess.run(["flock", "-n", str(self.run_dir / "board.lock"), "true"]).returncode, 0)

    def test_two_starts_at_once_make_one_service(self):
        self.turned_on()
        procs = [subprocess.Popen(["bash", "-c", 'source <(sed \'$d\' "$1")\nPOLYSEAT_ROOT=$2 POLYSEAT_RELEASE_GATE=canary POLYSEAT_APPROVAL_MODE=owner; init_paths\n'
                                   f'BOARD_SHA256={self.sha} BOARD_BIN={self.bin} BOARD_START_SECONDS=20 BOARD_ASK_SECONDS=20\n( cmd_board_start )',
                                   "x", str(CTL), str(self.root)], env={"PATH": "/usr/bin:/bin"}, stderr=subprocess.PIPE, text=True) for _ in range(5)]
        for p in procs:
            err = p.communicate(timeout=60)[1]
            self.assertEqual(p.returncode, 0, err)
        self.assertEqual(len(self.started()), 1)
        self.assertStatus(state="running")

    def test_a_verb_that_waits_too_long_for_the_lock_says_so(self):
        self.turned_on()
        self.run_dir.mkdir(parents=True)
        res = self.ctl('flock() { [[ $* == "-w 30 6" ]] || echo "WRONG $*"; return 1; }\n( cmd_board_start )')
        self.assertEqual((res.returncode, res.stdout), (7, ""))
        self.assertIn("being turned on or off already", res.stderr)

    def test_a_board_that_does_not_end_is_killed(self):
        self.mode("stubborn")
        self.on()
        pid = self.pid()
        self.extra_env = {"TEST_STOP": "1"}
        res = self.ok("board-off")
        self.assertIn("it did not end within 1 s; killing it", res.stderr)
        self.assertFalse(alive(pid))
        self.assertNothingRuns()

    def replaced(self, first, state):
        """What is wrong is said, and the next start puts another process in its place."""
        self.assertStatus(state=state, pid=first, url=None, trusted=None, note=SILENT, devices=[])
        self.mode()
        self.ok("board-start")
        self.assertFalse(alive(first))
        self.extra_env = {}
        self.assertStatus(state="running", url=url())

    def test_a_board_that_falls_silent_is_replaced(self):
        self.mode("falls-silent")
        self.turned_on()
        self.extra_env = {"TEST_START": "1"}
        self.assertEqual(self.verb("board-start").returncode, 4)
        self.assertNothingRuns()
        # as a crash loop leaves it: the supervisor lives, nobody listens
        self.mode("silent")
        self.extra_env = {}
        self.ctl('board_enter; pid=$(board_launch 8443); sleep 0.5; '
                 'printf "%s %s %s 8443\\n" "$pid" "$(canary_process_starttime "$pid")" "$BOARD_SHA256" > "$BOARD_PIDFILE"')
        self.replaced(self.pid(), "stopped")

    def test_a_board_that_listens_and_says_nothing_is_replaced(self):
        self.on()
        self.mode("deaf")
        self.extra_env = {"TEST_ASK": "1"}
        self.replaced(self.pid(), "running")

    def test_what_a_crash_left_behind_is_no_obstacle(self):
        self.turned_on()
        self.run_dir.mkdir(parents=True)
        s = socket.socket(socket.AF_UNIX)
        s.bind(str(self.sock))
        s.close()  # the file stays
        # a pid file whose number belongs to another process now, which has another start time
        other = subprocess.Popen(["sleep", "60"])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (self.run_dir / "board.pid").write_text(f"{other.pid} 12345 {self.sha} 8443\n")
        (self.run_dir / "board.pid").chmod(0o600)
        self.assertStatus(state="stopped")
        self.ok("board-start")
        self.assertIsNone(other.poll())
        self.assertStatus(state="running")

    def test_the_remains_of_a_process_are_not_a_board(self):
        child = subprocess.Popen(["sleep", "60"])
        self.addCleanup(child.wait)
        check = f'board_alive {child.pid} "$(canary_process_starttime {child.pid})" && echo ALIVE || echo GONE'
        self.assertIn("ALIVE", self.ctl(check).stdout)
        child.kill()
        self.assertTrue(wait_until(lambda: not alive(child.pid)))  # ended, but not collected by its parent yet
        self.assertTrue(Path(f"/proc/{child.pid}").exists())
        self.assertIn("GONE", self.ctl(check).stdout)

    def test_only_a_socket_that_accepts_connections_counts(self):
        self.run_dir.mkdir(parents=True)
        ask = lambda: self.ctl("board_listening && echo YES || echo NO").stdout.strip()
        self.assertEqual(ask(), "NO")
        door = socket.socket(socket.AF_UNIX)
        self.addCleanup(door.close)
        door.bind(str(self.sock))
        self.assertEqual(ask(), "NO")
        door.listen(1)
        self.assertEqual(ask(), "YES")
        phone = socket.socket(socket.AF_UNIX)
        self.addCleanup(phone.close)
        phone.connect(str(self.sock))
        served = door.accept()[0]
        self.addCleanup(served.close)
        door.close()  # a connection that is still open carries the same path
        self.assertEqual(ask(), "NO")

    def test_a_pid_file_that_is_not_ours_or_makes_no_sense_is_not_believed(self):
        self.on()
        file = self.run_dir / "board.pid"
        good = file.read_text()
        pid, start, sha, port = good.split()
        self.assertEqual(port, "8443")
        for bad in ("", "x", f"{pid}", f"{pid} {start}", f"{pid} {start} {sha}", f"{pid} {start} {sha} x", f"{pid} {start} {sha} 8443 8444",
                    f"{pid} {start} abc 8443", f"{pid} 0 {sha} 8443", f"1 {start} {sha} 8443", f"-{pid} {start} {sha} 8443"):
            file.write_text(bad)
            self.assertIsNone(self.status()["pid"], bad)
        file.write_text(good)
        file.chmod(0o644)
        self.assertIsNone(self.status()["pid"], "somebody else could have written it")
        file.chmod(0o600)
        self.assertEqual(self.status()["pid"], int(pid))

    def test_somebody_elses_socket_is_not_removed(self):
        self.turned_on()
        self.run_dir.mkdir(parents=True)
        s = socket.socket(socket.AF_UNIX)
        self.addCleanup(s.close)
        s.bind(str(self.sock))
        s.listen(1)
        res = self.verb("board-start")
        self.assertEqual(res.returncode, 4)
        self.assertIn("still uses the phone board's socket", res.stderr)
        self.assertTrue(self.sock.exists())
        self.assertEqual(self.started(), [])

    def test_the_log_is_never_written_through_a_link(self):
        self.turned_on()
        self.log_dir.mkdir(parents=True)
        (self.log_dir / "board.log").symlink_to(self.root / "elsewhere")
        res = self.verb("board-start")
        self.assertEqual(res.returncode, 4)
        self.assertIn("log is not usable", res.stderr)
        self.assertFalse((self.root / "elsewhere").exists())
        self.assertEqual(self.started(), [])


class StatusTests(Fixture):
    def test_only_a_board_that_runs_is_asked(self):
        self.assertStatus(state="off", url=None, devices=[])
        self.turned_on()
        self.assertStatus(state="stopped", url=None, trusted=None, note=None, devices=[])
        self.assertEqual(self.asked(), [])

    def test_status_changes_nothing(self):
        self.on()
        tree = lambda: {p: (p.stat().st_mtime_ns, p.stat().st_size) for p in self.root.rglob("*")
                        if p.is_file() and p.name != "asked" and "proc" not in p.parts}
        before = tree()
        self.status()
        self.assertEqual(before, tree())

    def test_the_devices_are_listed(self):
        self.on()
        self.devices(self.PHONE, self.PC)
        self.assertStatus(devices=[self.PHONE, self.PC], note=None)

    def test_a_running_board_that_cannot_be_reached_says_why(self):
        self.on()
        for mode, note in (("no-address", "this server has no LAN address yet"), ("taken-8443", "port 8443 is in use by another program")):
            self.mode(mode)
            self.assertStatus(state="running", url=None, trusted=None, note=note, pid=self.pid())
        self.mode("hangs")
        self.extra_env = {"TEST_ASK": "1"}
        self.assertStatus(state="running", url=None, trusted=None, note=SILENT, pid=self.pid())

    def test_an_answer_that_makes_no_sense_is_no_answer(self):
        self.on()
        for answer in ("", "\n", "yes\n", "null\n", "[]\n", '"text"\n', "{} {}\n", '{"url":"' + url() + '"'):
            with self.subTest(answer=answer):
                self.says(answer)
                self.assertStatus(state="running", url=None, trusted=None, note=NO_SENSE, devices=[])

    def test_only_an_address_of_this_kind_is_one(self):
        # one shell for all of them: board_ask is what the program would have said
        good = [url(), "https://192.168.1.10:8443/", "https://tower.local:9443/"]
        bad = ["http://192.168.1.10:8443/", "https://192.168.1.10/", "https://192.168.1.10:8443", "https://192.168.1.10:8443/x", "https://192.168.1.10:8443/#x",
               "https://192.168.1.10:8443/\n", "\nhttps://192.168.1.10:8443/", "https://192.168.1.10:08443/", "https://192.168.1.10:844300/",
               "https://a b:8443/", "https://me@192.168.1.10:8443/", "https://[::1]:8443/", "https://<b>:8443/", "javascript:alert(1)//https://192.168.1.10:8443/",
               "HTTPS://192.168.1.10:8443/", "", 5, True, None, [url()], {"a": url()}]
        cases = self.root / "cases"
        cases.write_text("".join(json.dumps({"url": u}) + "\n" for u in good + bad))
        res = self.ctl('board_ask() { return 0; }; while IFS= read -r BOARD_ANSWER; do board_facts; echo "$? $BOARD_URL|$BOARD_WHY"; done < "$1"', str(cases))
        self.assertEqual(res.stdout.splitlines(), [f"0 {u}|" for u in good] + [f"0 |{NOT_OPEN}"] * len(bad), res.stderr)

    def test_known_fields_of_the_right_kind_and_nothing_else(self):
        self.on()
        odd = {"id": "aaaaaaaaaaaa", "name": 5, "added": "1766570000", "seen": -1, "helper": "true", "notify": 1, "key": "secret"}
        self.says({"url": url(), "trusted": "yes", "why": "one\n\x1b[31mtwo" + "x" * 400, "secret": "x", "address": "x", "devices": [
            self.PHONE, "x", None, [], {}, {"id": "4F0C9A1BE27D"}, {"id": "4f0c9a1be27"}, {"id": "4f0c9a1be27d\n"}, {"id": 5}, odd,
            {"id": "bbbbbbbbbbbb", "name": "<img src=x onerror=alert(1)>\x00\x1b\x7f\x85", "added": 1.5, "seen": 1e300},
            {"id": "cccccccccccc", "name": "名" * 90}]})
        nothing = {"added": None, "seen": None, "helper": False, "notify": False}
        st = self.assertStatus(state="running", url=url(), trusted=None, devices=[
            self.PHONE, {"id": "aaaaaaaaaaaa", "name": "", **nothing}, {"id": "bbbbbbbbbbbb", "name": "<img src=x onerror=alert(1)>", **nothing},
            {"id": "cccccccccccc", "name": "名" * 40, **nothing}])
        self.assertEqual((st["note"][:14], len(st["note"])), ("one[31mtwoxxxx", 300))
        for devices in ("x", {"id": "4f0c9a1be27d"}, None, 5):
            self.says({"url": url(), "devices": devices})
            self.assertStatus(url=url(), devices=[])


class DeviceTests(Fixture):
    """The two verbs about devices ask the service, and change nothing on the host."""

    def test_every_invitation_is_a_new_code(self):
        self.on()
        codes = []
        for _ in range(2):
            res = self.ok("board-invite")
            self.assertEqual((res.stderr, res.stdout.count("\n")), ("", 1))
            data = json.loads(res.stdout)
            self.assertEqual((list(data), list(data["qr"])), (["url", "short", "code", "until", "qr"], ["size", "path"]))
            self.assertEqual((data["url"], data["short"]), (url() + "#" + data["code"].replace("-", ""), "192.168.1.10:8443"))
            codes.append(data["code"])
        self.assertNotEqual(*codes)
        for file in self.log_dir.iterdir():
            for code in codes:
                self.assertNotIn(code, file.read_text())
                self.assertNotIn(code.replace("-", ""), file.read_text())

    def test_disconnect_removes_one_device_and_prints_nothing(self):
        self.on()
        self.devices(self.PHONE, self.PC)
        res = self.ok("board-disconnect", self.PHONE["id"])
        self.assertEqual((res.stdout, res.stderr), ("", ""))
        self.assertStatus(devices=[self.PC])
        res = self.verb("board-disconnect", self.PHONE["id"])
        self.assertEqual((res.returncode, res.stdout), (4, ""))
        self.assertIn("there is no such device", res.stderr)

    def test_only_an_id_is_passed_on(self):
        self.on()
        self.devices(self.PHONE)
        for bad in ([], [""], ["4F0C9A1BE27D"], ["4f0c9a1be27"], ["4f0c9a1be27d0"], ["4f0c9a1be27g"], ["4f0c9a1be27d\n"], ["Pixel"], ["--socket"], ["*"],
                    ["4f0c9a1be27d", "0123456789ab"]):
            with self.subTest(bad=bad):
                res = self.verb("board-disconnect", *bad)
                self.assertEqual((res.returncode, res.stdout), (1, ""))
                self.assertIn("usage: board-disconnect ID", res.stderr)
        self.assertEqual(self.asked("disconnect"), [])
        self.assertStatus(devices=[self.PHONE])

    def test_a_board_that_cannot_answer_is_a_sentence(self):
        def both(code, text):
            for verb in (["board-invite"], ["board-disconnect", self.PHONE["id"]]):
                with self.subTest(verb[0], text=text):
                    res = self.verb(*verb)
                    self.assertEqual((res.returncode, res.stdout), (code, ""))
                    self.assertRegex(res.stderr, rf"^\S+ \[error\] {re.escape(text)}\n$")
        both(2, "the phone board is turned off")
        self.assertEqual((self.asked(), self.run_dir.exists()), ([], False))
        self.turned_on()
        both(4, "the phone board is not running; turn it on again")
        self.assertEqual(self.asked(), [])
        self.on()
        self.extra_env = {"TEST_ASK": "1"}
        self.mode("hangs")
        both(4, SILENT)
        self.extra_env = {}
        self.mode("no-address")
        res = self.verb("board-invite")
        self.assertEqual((res.returncode, res.stdout), (4, ""))
        self.assertIn("this server has no LAN address yet", res.stderr)

    def test_an_invitation_that_makes_no_sense_is_not_passed_on(self):
        self.turned_on()
        good = {"url": url() + "#K7QF3MXN", "short": "192.168.1.10:8443", "code": "K7QF-3MXN", "until": 1766580600,
                "qr": {"size": 33, "path": "M0 0h7v1h-7z"}}
        qr = lambda **change: {"qr": {**good["qr"], **change}}
        bad = ["", "yes", "[]", "{}", json.dumps(good) * 2, *({**good, **change} for change in (
            {"url": url()}, {"url": url() + "#K7QF-3MXN"}, {"url": url() + "#k7qf3mxn"}, {"url": url() + "#K7QF3MXN\n"}, {"url": url() + "?x#K7QF3MXN"},
            {"url": "http://192.168.1.10:8443/#K7QF3MXN"}, {"url": None}, {"code": "K7QF3MXN"}, {"code": "K7QF-3MX0"}, {"code": 5}, {"until": "soon"}, {"until": 1.5},
            {"until": None}, {"qr": None}, {"qr": "M0 0"}, qr(size="33"), qr(size=None), qr(path=""), qr(path='M0 0"/><script>'), qr(path="M0 0\n"), qr(path=5)))]
        cases = self.root / "cases"
        cases.write_text("".join((c if isinstance(c, str) else json.dumps(c)) + "\n" for c in [good, *bad]))
        res = self.ctl('board_reachable() { :; }; board_ask() { :; }; while IFS= read -r BOARD_ANSWER; do ( cmd_board_invite ); echo "rc=$?"; done < "$1"',
                       str(cases))
        self.assertEqual(res.stdout.splitlines(), [json.dumps(good, separators=(",", ":")), "rc=0"] + ["rc=4"] * len(bad), res.stderr)
        self.assertEqual(res.stderr.count(NO_SENSE), len(bad))
        self.assertNotIn("3MX", res.stderr)

    def test_only_known_fields_of_an_invitation_are_passed_on(self):
        self.on()
        said = {"more": 1, "qr": {"path": "M0 0h1v1h-1z", "size": 21, "svg": "<svg>"}, "until": 1, "code": "AAAA-2222", "url": url() + "#AAAA2222"}
        for short in ({}, {"short": None}, {"short": 5}, {"short": "tower:8443"}, {"short": "192.168.1.10"}, {"short": "192.168.1.10:8443/x"}, {"short": "1.1.1.1:80\n"}):
            with self.subTest(short=short):
                self.says({**said, **short})
                self.assertEqual(json.loads(self.ok("board-invite").stdout),
                                 {"url": url() + "#AAAA2222", "short": None, "code": "AAAA-2222", "until": 1, "qr": {"size": 21, "path": "M0 0h1v1h-1z"}})

    def test_neither_waits_for_a_lock(self):
        self.on()
        self.devices(self.PHONE)
        res = self.ctl(f'flock() {{ echo LOCKED; return 1; }}; ( cmd_board_invite ) >/dev/null && ( cmd_board_disconnect {self.PHONE["id"]} ) && echo FREE')
        self.assertEqual((res.stdout, res.stderr), ("FREE\n", ""))


class HostTests(Fixture):
    """Boot, removal, and what the board must not hand on to a session."""

    def test_boot_starts_it_in_the_background_only_when_it_is_on(self):
        boot = r'''
          ensure_state_dirs; acquire_lock; CTL_SELF=/somewhere/scripts/polyseatctl
          setsid() { printf 'DETACHED %s\n' "$*" >> "$ROOT/detached"; readlink /proc/self/fd/9 >> "$ROOT/lock" 2>/dev/null; }
          cmd_boot; echo "rc=$?"'''
        res = self.ctl(boot)
        self.assertIn("rc=0", res.stdout, res.stderr)
        self.assertFalse((self.root / "detached").exists())
        self.assertNotIn("board", res.stderr)
        self.enabled.parent.mkdir()
        self.enabled.write_text("{}")
        res = self.ctl(boot)
        self.assertIn("rc=0", res.stdout, res.stderr)
        self.assertEqual((self.root / "detached").read_text(), "DETACHED -f /somewhere/scripts/polyseatctl board-start\n")
        self.assertIn("the phone board is turned on; starting it (detached)", res.stderr)
        self.assertEqual((self.root / "lock").read_text() if (self.root / "lock").exists() else "", "", "the controller lock must not travel along")

    def test_boot_starts_it_before_anything_that_can_fail(self):
        text = CTL.read_text()
        body = re.search(r"^cmd_boot_owner\(\) \{.*?^\}", text, re.M | re.S).group(0)
        self.assertLess(body.index("board_boot || true"), body.index("read_journal"))
        self.enabled.parent.mkdir()
        self.enabled.write_text("{}")
        res = self.ctl('ensure_state_dirs; acquire_lock; setsid() { echo "DETACHED $*"; }; echo broken > "$STATE_DIR/journal.json"; ( cmd_boot ); echo "rc=$?"')
        self.assertIn("rc=3", res.stdout, res.stderr)
        self.assertIn("starting it (detached)", res.stderr)

    def test_boot_really_detaches(self):
        self.enabled.parent.mkdir()
        self.enabled.write_text("{}")
        copy = self.root / "ctl/scripts/polyseatctl"
        copy.parent.mkdir(parents=True)
        copy.write_text(f'#!/bin/sh\necho "$@ detached=$POLYSEAT_DETACHED" > {self.root}/ran\nls -l /proc/self/fd > {self.root}/ran-fds\n')
        copy.chmod(0o755)
        self.ctl(f'ensure_state_dirs; acquire_lock; CTL_SELF={copy}; cmd_boot')
        self.assertTrue(wait_until(lambda: (self.root / "ran-fds").exists() and (self.root / "ran").read_text()))
        self.assertEqual((self.root / "ran").read_text(), "board-start detached=1\n")
        self.assertNotIn("polyseat-unraid/lock", (self.root / "ran-fds").read_text())

    def test_the_array_events_do_not_touch_it_when_the_array_stops(self):
        self.assertNotRegex((EVENTS / "stopping_svcs").read_text(), r"\bboard\b")

    def uninstall(self, pre=""):
        return self.ctl(f'APPROVED=1; ensure_state_dirs; acquire_lock; svc_pid() {{ return 1; }}; svc_stop() {{ return 0; }}\n{pre}\n( cmd_uninstall ); echo "rc=$?"')

    def test_uninstall_ends_it_and_keeps_its_settings(self):
        self.on()
        (self.flash / "board/board.json").write_text("{}")
        res = self.uninstall()
        self.assertIn("rc=0", res.stdout, res.stderr)
        self.assertNothingRuns()
        self.assertEqual(sorted(p.name for p in (self.flash / "board").iterdir()), ["board.json", "enabled"])

    def test_a_refused_uninstall_leaves_it_running(self):
        self.on()
        pid = self.pid()
        for pre in ("svc_stop() { return 1; }", "wl_runtime_change_guard() { die $EX_PENDING busy; }", "APPROVED=0",
                    'echo "{}" > "$STATE_DIR/journal.json"'):
            with self.subTest(pre):
                res = self.uninstall(pre)
                self.assertNotIn("rc=0", res.stdout)
                self.assertTrue(alive(pid))
                self.assertStatus(state="running", url=url())

    def test_uninstall_finishes_whatever_the_board_does(self):
        self.on()
        for pre in ("board_service_stop() { BOARD_WHY=stuck; return 1; }", "flock() { [[ $* != *' 6' ]]; }", "board_find() { exit 9; }"):
            with self.subTest(pre):
                self.assertIn("rc=0", self.uninstall(pre).stdout)
        (self.run_dir / "board.pid").unlink()  # nobody knows any more which process it is
        res = self.uninstall()
        self.assertIn("rc=0", res.stdout)
        self.assertIn("a process that is not ours to end still uses the phone board's socket", res.stderr)

    def test_uninstall_without_a_board_has_nothing_to_do(self):
        self.turned_on()
        res = self.uninstall()
        self.assertIn("rc=0", res.stdout)
        self.assertNotIn("board", res.stderr)
        self.assertFalse((self.run_dir / "board.lock").exists())

    def test_daemons_started_from_the_phone_run_at_normal_priority(self):
        text = CTL.read_text()
        for name, first in (("cmd_polyseatd_play", "play_gpu_prepare"), ("cmd_workloads_run", "wl_status_write")):
            body = re.search(rf"^{name}\(\) \(.*?^\)", text, re.M | re.S).group(0)
            self.assertLess(body.index("\n  priority_reset\n"), body.index(first), name)
        # the process that asks, not the shell it came from
        res = source_ctl('cd "$1"; renice() { echo "$*" > asked; }; ( priority_reset; [[ $(< asked) == "-n 0 -p $BASHPID" && $BASHPID != "$$" ]] && echo RIGHT )',
                         str(self.root))
        self.assertIn("RIGHT", res.stdout, res.stderr)
        self.assertEqual(source_ctl('renice() { return 1; }; set -e; priority_reset; echo on').stdout, "on\n", "not being root is no fault")


class GateAndDispatchTests(unittest.TestCase):
    VERBS = ("board-on", "board-off", "board-start", "board-stop", "board-status", "board-invite", "board-disconnect")

    def gate(self, mode, gate, cmd):
        return source_ctl('POLYSEAT_APPROVAL_MODE=$1 POLYSEAT_RELEASE_GATE=$2 ROOT=""; id() { printf "0\\n"; }; '
                          'canary_approval_for() { echo APPROVAL-CHECKED; }; shift 2; require_mutation_allowed "$@"; echo ALLOWED', mode, gate, cmd)

    def test_the_verbs_exist_in_owner_builds_only_and_need_no_token(self):
        for cmd in self.VERBS:
            with self.subTest(cmd):
                res = self.gate("owner", "canary", cmd)
                self.assertIn("ALLOWED", res.stdout)
                self.assertNotIn("APPROVAL-CHECKED", res.stdout)
                res = self.gate("signed", "canary", cmd)
                self.assertEqual((res.returncode, res.stdout), (2, ""))
                self.assertIn("the phone board exists only in an owner-mode build", res.stderr)
                for gate in ("closed", "test-host", "open"):
                    self.assertEqual(self.gate("owner", gate, cmd).returncode, 2, (cmd, gate))

    def test_the_verbs_are_dispatched_before_any_lock(self):
        main = CTL.read_text().split("\nmain() {", 1)[1]
        early, late = main[:main.index("  acquire_lock\n")], main[main.index("  acquire_lock\n"):]
        for verb in self.VERBS:
            self.assertIn(f'{verb}) cmd_{verb.replace("-", "_")} "${{args[@]}}"; return ;;', early)
            self.assertIn(verb, main.split("require_mutation_allowed", 1)[0])
        self.assertIn('die $EX_BLOCKED "the phone board needs an owner-mode canary build"', late)

    def test_a_build_without_the_owner_gate_refuses_them_on_the_command_line(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        for verb in self.VERBS:
            res = sb.ctl(verb)
            self.assertEqual(res.code, 2, res.text)
            self.assertIn("the phone board needs an owner-mode canary build", res.text)

    def test_the_committed_controller_has_no_board(self):
        text = CTL.read_text()
        self.assertEqual(len(re.findall(r'^BOARD_SHA256=""$', text, re.M)), 1)
        self.assertEqual(len(re.findall(r'^BOARD_VERSION=""$', text, re.M)), 1)

    def test_the_program_is_the_packages_own(self):
        res = subprocess.run(["bash", "-c", 'source "$1" version; init_paths; echo "$BOARD_BIN"', "x", str(CTL)], capture_output=True, text=True)
        self.assertEqual(res.stdout.splitlines()[-1], str(CTL.parents[1] / "bin/polyseat-board"))

    def test_its_log_can_be_read(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        logs = sb.root / "var/log/polyseat-unraid"
        logs.mkdir(parents=True)
        (logs / "board.log").write_text("2026-12-23T20:15:07Z [board] up\nTOKEN=abc\n")
        res = sb.ctl("logs", "board", "5")
        self.assertEqual(res.code, 0, res.text)
        self.assertIn("[board] up", res.text)
        self.assertNotIn("abc", res.text)


class WordsTests(unittest.TestCase):
    """The board says in German what the controller and polyseatd write in English (board/crates/board/src/words.rs). It knows the
    controller's sentences by a piece of each, and what polyseatd does by its label."""

    def setUp(self):
        self.ctl = CTL.read_text()
        self.words = (CTL.parents[4] / "board/crates/board/src/words.rs").read_text()

    def test_every_piece_is_in_a_sentence_of_the_controller(self):
        table = re.search(r"^const SAYS: .*?^\];", self.words, re.M | re.S).group(0)
        pieces = [json.loads(f'"{piece}"') for piece in re.findall(r'\(\s*"((?:[^"\\]|\\.)*)",', table)]
        self.assertGreater(len(pieces), 40)
        self.assertIn("log error \"gpu-preflight: ${a#*$'\\t'}\"", self.ctl)
        for piece in pieces:
            with self.subTest(piece):
                if piece.startswith("gpu-preflight: "):  # put together from the name of the check and what it found
                    name, _, found = piece.removeprefix("gpu-preflight: ").partition("\t")
                    self.assertIn(f'r FAIL {name} "{found}', self.ctl)
                else:
                    self.assertIn(piece, self.ctl)

    def test_both_pages_know_the_same_ends_of_a_session(self):
        board = re.search(r"^pub fn ending.*?^}", self.words, re.M | re.S).group(0)
        page = re.search(r"var END_TEXT = \{.*?\};", (CTL.parents[1] / "js/psu.js").read_text(), re.S).group(0)
        ends = set(re.findall(r"^\s+'([a-z-]+)': ", page, re.M))
        self.assertIn("memory-floor", ends)
        self.assertEqual(set(re.findall(r'^\s+"([a-z-]+)" => ', board, re.M)), ends)

    def test_everything_polyseatd_does_with_a_seat_has_a_name(self):
        code = "".join(f.read_text() for f in sorted((CTL.parents[5] / "internal/seat").glob("*.go")) if not f.name.endswith("_test.go"))
        labels = set(re.findall(r'\bm\.operate\(name, "([^"]+)"', code))
        self.assertIn("starting", labels)
        work = re.search(r"^pub fn work.*?^}", self.words, re.M | re.S).group(0)
        known = re.findall(r'^\s+"([^"]+)" => ', work, re.M) + [f"{verb} " for verb in re.findall(r'Some\(\("([a-z]+)", what\)\)', work)]
        self.assertEqual(set(known), labels)
        refusal = re.search(r"^pub fn refusal.*?^}", self.words, re.M | re.S).group(0)
        self.assertIn('errors.New("' + re.search(r'error == "([^"]+)"', refusal).group(1) + '")', code)


if __name__ == "__main__":
    unittest.main()
