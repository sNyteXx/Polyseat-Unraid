"""What controller.sh runs: the controller's verbs for the phone board, answered by the real program. `--list PART` names the
tests; the argument otherwise is one of these names."""

from __future__ import annotations

import hashlib
import http.client
import json
import os
import re
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from unraid.tests import test_board as apart  # noqa: E402

PROGRAM, CERTS, HASH = (os.environ.get(n, "") for n in ("BOARD", "CERTS", "HASH"))
IP, OTHER = "10.77.0.1", "10.77.1.1"
SSL, INI = Path("/boot/config/ssl/certs"), Path("/var/local/emhttp/nginx.ini")


def name(ip):
    return f"{ip.replace('.', '-')}.{HASH}.myunraid.net"


def address(ip=IP, port=8443):
    return f"https://{name(ip)}:{port}/"


def read_qr(size, path):
    """What a camera makes of it: the text of a QR code (up to version 9) from its SVG path."""
    assert re.fullmatch(r"(M\d+ \d+h(\d+)v1h-\2z)+", path), "only runs in one row"
    runs = [tuple(map(int, r)) for r in re.findall(r"M(\d+) (\d+)h(\d+)", path)]
    dark = {(x + i, y) for x, y, n in runs for i in range(n)}
    assert max(map(max, dark)) < size
    version, rest = divmod(size - 17, 4)
    assert rest == 0
    # The format, next to the pattern in the upper left corner: the level of the error correction and the mask.
    bits = [(8, i) for i in range(6)] + [(8, 7), (8, 8), (7, 8)] + [(14 - i, 8) for i in range(9, 15)]
    form = sum((b in dark) << i for i, b in enumerate(bits)) ^ 0x5412
    mask = [
        lambda x, y: (x + y) % 2,
        lambda x, y: y % 2,
        lambda x, y: x % 3,
        lambda x, y: (x + y) % 3,
        lambda x, y: (x // 3 + y // 2) % 2,
        lambda x, y: x * y % 2 + x * y % 3,
        lambda x, y: (x * y % 2 + x * y % 3) % 2,
        lambda x, y: ((x + y) % 2 + x * y % 3) % 2,
    ][form >> 10 & 7]
    # Everything that is no data: the corners, the lines between them, the small squares, the version.
    corner = lambda x, y: x < 9 and y < 9 or x >= size - 8 and y < 9 or x < 9 and y >= size - 8  # noqa: E731
    fixed = {(x, y) for x in range(size) for y in range(size) if x == 6 or y == 6 or corner(x, y)}
    ways = [6, *{2: [18], 3: [22], 4: [26], 5: [30], 6: [34], 7: [22, 38], 8: [24, 42], 9: [26, 46]}.get(version, [])]
    for cx, cy in ((a, b) for a in ways for b in ways if version > 1):
        if (cx, cy) not in ((6, 6), (6, ways[-1]), (ways[-1], 6)):
            fixed |= {(cx + i, cy + j) for i in range(-2, 3) for j in range(-2, 3)}
    if version > 6:
        far = {(x, y) for x in range(6) for y in range(size - 11, size - 8)}
        fixed |= far | {(y, x) for x, y in far}
    # Two columns at a time, from the right, up and down in turns.
    stream, up = [], True
    for right in [x if x > 6 else x - 1 for x in range(size - 1, 0, -2)]:
        for y in range(size - 1, -1, -1) if up else range(size):
            stream += [((x, y) in dark) ^ (mask(x, y) == 0) for x in (right, right - 1) if (x, y) not in fixed]
        up = not up
    words = iter(int("".join("01"[b] for b in stream[i : i + 8]), 2) for i in range(0, len(stream) - 7, 8))
    # The level of error correction that is asked for, and the next one, which a short text gets where it still fits.
    m = {1: [16], 2: [28], 3: [44], 4: [32] * 2, 5: [43] * 2, 6: [27] * 4, 7: [31] * 4, 8: [38, 38, 39, 39], 9: [36] * 3 + [37] * 2}
    q = {1: [13], 2: [22], 3: [17] * 2}
    sizes = {0: m, 3: q}[form >> 13][version]
    blocks = [[] for _ in sizes]
    for i in range(max(sizes)):
        for block, n in zip(blocks, sizes):
            if i < n:
                block.append(next(words))
    text = "".join(f"{w:08b}" for block in blocks for w in block)
    assert text[:4] == "0100", "bytes"
    n = int(text[4:12], 2)
    return bytes(int(text[12 + 8 * i : 20 + 8 * i], 2) for i in range(n)).decode()


class Seam(apart.Fixture):
    def setUp(self):
        super().setUp()
        for place in (SSL, INI.parent):
            shutil.rmtree(place, ignore_errors=True)
            place.mkdir(parents=True)

    # -- in place of the stand-ins

    def build(self, version=""):
        """The package's program. Other bytes behind it make another version of it."""
        self.bin.unlink(missing_ok=True)
        self.bin.write_bytes(Path(PROGRAM).read_bytes() + version.encode())
        self.bin.chmod(0o755)
        self.sha = hashlib.sha256(self.bin.read_bytes()).hexdigest()
        self.version = subprocess.run([self.bin, "version"], capture_output=True, text=True, check=True).stdout.strip()

    def listeners(self, *_, **__):
        for one in ("tcp", "tcp6"):
            (self.root / "proc/net" / one).symlink_to(f"/proc/net/{one}")

    def kill_boards(self):
        for pid in self.boards():
            os.kill(pid, signal.SIGKILL)

    # -- the host

    def boards(self):
        """The processes of the program. The service starts through /proc/self/exe, so its name says nothing."""

        def runs(p):
            try:
                return "polyseat-board" in os.readlink(p / "exe") and apart.alive(int(p.name))
            except OSError:
                return False

        return sorted(int(p.name) for p in Path("/proc").iterdir() if p.name.isdigit() and runs(p))

    def service(self):
        """The one with the port, and not its supervisor."""
        return next(p for p in self.boards() if p != self.pid())

    def unraid(self, ip=IP, proper=True, own=True):
        """What Unraid says about its own pages, and its certificates."""
        if proper:
            shutil.copy(f"{CERTS}/bundle.pem", SSL / "certificate_bundle.pem")
        if own:
            shutil.copy(f"{CERTS}/own.pem", SSL / "Testturm_unraid_bundle.pem")
        INI.write_text(
            f'NGINX_LANIP="{ip}"\nNGINX_LANIP6=""\nNGINX_LANNAME="Testturm"\nNGINX_LANMDNS="Testturm.local"\n'
            f'NGINX_LANFQDN="{name(ip) if proper else ""}"\nNGINX_CERTPATH="{SSL}/certificate_bundle.pem"\n'
        )

    # -- a device

    def ask(self, method, path, key=None, body=None, host=name(IP), trust=True):
        context = ssl.create_default_context(cafile=f"{CERTS}/ca.pem")
        # The authority of these tests says nothing about what its key is for. Names, chain and dates still count.
        context.verify_flags &= ~ssl.VERIFY_X509_STRICT
        if not trust:
            context.check_hostname = False
            context.verify_mode = ssl.CERT_NONE
        c = http.client.HTTPSConnection(host, 8443, context=context, timeout=10)
        try:
            c.request(method, path, body and json.dumps(body), {"Authorization": f"Bearer {key}"} if key else {})
            r = c.getresponse()
            return r.status, r.read().decode()
        finally:
            c.close()

    def join(self, code, called, **kw):
        return self.ask("POST", "/api/join", body={"code": code, "name": called}, **kw)

    def connect(self, called, code=None, **kw):
        status, text = self.join(code or self.invite()["code"], called, **kw)
        self.assertEqual(status, 200, text)
        return json.loads(text)

    def known(self, device):
        return self.ask("GET", "/api/state", device["key"])[0] == 200

    # -- what is asked for and what is said

    def invite(self):
        res = self.ok("board-invite")
        self.assertEqual((res.stderr, res.stdout.count("\n")), ("", 1))
        return json.loads(res.stdout)

    def ids(self):
        return [d["id"] for d in self.status()["devices"]]

    def refused(self, verb, *args, needle, code=4):
        res = self.verb(verb, *args)
        self.assertEqual((res.returncode, res.stdout), (code, ""), res.stderr)
        self.assertIn(needle, res.stderr.splitlines()[-1])

    def assertOpen(self, *where):
        """These addresses and no other of the ones that are looked at."""
        looked = [(ip, port) for ip in (IP, OTHER, "127.0.0.1") for port in (8443, 8444, 8500)]
        found = []
        for place in looked:
            with socket.socket() as s:
                s.settimeout(2)
                if s.connect_ex(place) == 0:
                    found.append(place)
        self.assertEqual(found, list(where))

    def assertNothingRuns(self):
        self.assertEqual(self.boards(), [])
        self.assertFalse((self.run_dir / "board.pid").exists())
        self.assertFalse(self.sock.exists())
        self.assertOpen()

    def assertSoon(self, what, why=None):
        self.assertTrue(apart.wait_until(what, 9), why)

    # ---------------------------------------------------------------- the way of a device

    def test_the_whole_way(self):
        self.unraid()
        self.assertStatus(state="off", url=None, devices=[], note=None, version=self.version)
        self.assertEqual(self.on(), address())
        st = self.assertStatus(state="running", url=address(), trusted=True, note=None, devices=[], port=8443, pid=self.pid())
        self.assertEqual(st["version"], self.version)
        self.assertGreater(st["rss_kb"], 1000)
        self.assertOpen((IP, 8443))
        self.assertIn("<title", self.ask("GET", "/")[1])
        self.assertEqual(self.ask("GET", "/api/state")[0], 401)

        v = self.invite()
        code = v["code"].replace("-", "")
        self.assertEqual((v["url"], v["short"]), (f"{address()}#{code}", f"{IP}:8443"))
        self.assertLess(abs(v["until"] - time.time() - 600), 5)
        self.assertEqual(read_qr(**v["qr"]), v["url"])
        one = self.connect("<img src=x onerror=alert(1)>", v["code"])
        self.assertEqual(self.join(v["code"], "x")[0], 403, "a code is for one device")
        two = self.connect("\u05de\u05d8\u05d1\u05d7 \u202e" + "W" * 60 + "\u0007")

        devices = self.status()["devices"]
        self.assertEqual([d["id"] for d in devices], [one["id"], two["id"]])
        self.assertEqual((devices[0]["name"], len(devices[1]["name"])), ("<img src=x onerror=alert(1)>", 40))
        for d in devices:
            self.assertEqual((d["helper"], d["notify"]), (False, False))
            self.assertLess(max(abs(d[t] - time.time()) for t in ("added", "seen")), 10)
        self.ok("board-disconnect", one["id"])
        self.assertEqual((self.ids(), self.known(one), self.known(two)), ([two["id"]], False, True))
        self.refused("board-disconnect", one["id"], needle="there is no such device")

        written = [p for d in (self.log_dir, self.run_dir, self.flash) for p in d.rglob("*") if p.is_file()]
        said = "".join(p.read_text(errors="replace") for p in written)
        for secret in (code, v["code"], one["key"], two["key"]):
            self.assertNotIn(secret, said)
        for private in (self.sock, self.flash / "board/board.json"):
            self.assertEqual(private.stat().st_mode & 0o777, 0o600, private)

        self.ok("board-off")
        self.assertNothingRuns()
        self.refused("board-invite", needle="the phone board is turned off", code=2)
        self.on()
        self.assertTrue(self.known(two), "whoever was connected still is")
        self.ctl("board_uninstall")
        self.assertNothingRuns()
        self.assertTrue((self.flash / "board/board.json").exists())

    def test_as_many_devices_as_there_can_be(self):
        self.unraid()
        self.on()
        ids = [self.connect(f"Device {i}")["id"] for i in range(24)]
        self.assertEqual(self.ids(), ids)
        self.assertEqual(self.join(self.invite()["code"], "one too many")[0], 403)

    # ---------------------------------------------------------------- the door

    def test_another_port(self):
        self.unraid()
        self.on()
        one, before = self.connect("Pixel"), self.pid()
        self.assertEqual(self.on("8500"), address(port=8500))
        self.assertNotEqual(self.pid(), before)
        self.assertOpen((IP, 8500))
        self.assertStatus(port=8500, url=address(port=8500), note=None)
        self.assertEqual((self.ids(), self.invite()["short"]), ([one["id"]], f"{IP}:8500"))
        self.assertEqual(self.on(), address(port=8500), "without a port it keeps the one it has")

    def test_a_port_that_is_taken(self):
        self.unraid()
        for ip in (IP, "127.0.0.1", "0.0.0.0"):
            with self.subTest(ip=ip), socket.create_server((ip, 8443)):
                self.refused("board-on", "8443", needle="port 8443 is in use by another program on this server", code=2)
                self.assertEqual(self.boards(), [])
                self.assertEqual(self.on(), address(port=8444))
                self.ok("board-off")

    def test_a_port_that_was_taken_meanwhile(self):
        self.unraid()
        self.on()
        self.ok("board-stop")
        taken = "port 8443 is in use by another program"
        with socket.create_server((IP, 8443)):
            self.assertIn(f"the phone board runs, but no device can reach it yet: {taken}", self.ok("board-start").stderr)
            self.assertStatus(state="running", url=None, trusted=None, note=taken)
            self.refused("board-invite", needle=taken)
            self.refused("board-on", needle=f"{taken} on this server", code=2)
        self.assertSoon(lambda: self.status()["url"], "it takes the port as soon as it is free")

    def test_no_address_yet(self):
        self.extra_env = {"TEST_ADDRESS": "2"}
        nowhere = "this server has no LAN address yet"
        self.refused("board-on", needle=f"{nowhere}; the phone board stays off")
        self.assertNothingRuns()
        self.assertFalse(self.enabled.exists())
        # At boot it starts all the same, and waits.
        self.turned_on()
        self.assertIn(f"no device can reach it yet: {nowhere}", self.ok("board-start").stderr)
        self.assertStatus(state="running", url=None, trusted=None, note=nowhere, port=8443)
        self.refused("board-invite", needle=nowhere)
        self.unraid("10.77.0.99")
        self.assertSoon(lambda: "10.77.0.99" in (self.status()["note"] or ""), "Unraid is ahead of the network")
        self.unraid()
        self.assertSoon(lambda: self.status()["url"] == address())
        self.unraid(OTHER)
        self.assertSoon(lambda: self.status()["url"] == address(OTHER), "it moves with the server")
        self.assertOpen((OTHER, 8443))
        self.assertEqual(self.on(), address(OTHER))

    def test_only_the_certificate_unraid_made_itself(self):
        self.unraid(proper=False)
        warning, last = self.ok("board-on").stderr.splitlines()[-2:]
        self.assertIn("Unraid has only a self-signed certificate", warning)
        self.assertTrue(last.endswith(f"is on: https://{IP}:8443/"), last)
        st = self.assertStatus(state="running", url=f"https://{IP}:8443/", trusted=False)
        self.assertIn("Management Access", st["note"])
        v = self.invite()
        self.assertEqual(read_qr(**v["qr"]), v["url"])
        self.assertTrue(v["url"].startswith(f"https://{IP}:8443/#"))
        self.connect("Pixel", v["code"], host=IP, trust=False)
        self.unraid()
        self.assertSoon(lambda: self.status()["trusted"], "and takes the proper one as soon as there is one")
        self.assertStatus(url=address(), note=None)

    def test_no_certificate_at_all(self):
        self.extra_env = {"TEST_ADDRESS": "2"}
        self.unraid(proper=False, own=False)
        self.refused("board-on", needle="Unraid has no certificate")
        self.assertNothingRuns()

    # ---------------------------------------------------------------- trouble

    def test_a_service_that_hangs(self):
        self.unraid()
        self.on()
        one, before = self.connect("Pixel"), self.pid()
        for pid in self.boards():
            os.kill(pid, signal.SIGSTOP)
        start = time.monotonic()
        self.assertStatus(state="running", url=None, devices=[], note=apart.SILENT)
        self.assertLess(time.monotonic() - start, 11)
        self.refused("board-invite", needle=apart.SILENT)
        self.assertEqual(self.on(), address(), "turned on again, it is repaired")
        self.assertNotEqual(self.pid(), before)
        self.assertEqual(self.ids(), [one["id"]])

    def test_a_service_that_dies(self):
        self.unraid()
        self.on()
        leader = self.pid()
        os.kill(self.service(), signal.SIGKILL)
        self.assertSoon(lambda: self.status()["url"], "its supervisor starts it again")
        self.assertEqual(self.pid(), leader)
        os.kill(leader, signal.SIGKILL)
        self.assertSoon(lambda: self.boards() == [], "no service without its supervisor")
        self.assertStatus(state="stopped", url=None, pid=None, port=8443)
        self.refused("board-invite", needle="the phone board is not running; turn it on again")
        self.ok("board-start")
        self.assertStatus(state="running", url=address())

    def test_another_version(self):
        self.unraid()
        self.on()
        one, before = self.connect("Pixel"), self.pid()
        self.build(" a later one")
        self.assertStatus(state="running", note="the version before the last update still runs", url=address())
        self.assertIn("the plugin brought another version; restarting it", self.ok("board-start").stderr)
        self.assertNotEqual(self.pid(), before)
        self.assertStatus(state="running", note=None, url=address())
        self.assertTrue(self.known(one))

    def test_what_the_program_gets(self):
        self.unraid()
        self.on()
        leader = self.pid()
        for pid in (leader, self.service()):
            self.assertNotIn(b"SECRET_OF_THE_CALLER", Path(f"/proc/{pid}/environ").read_bytes())
            place = os.getpgid(pid), os.getsid(pid), os.getpriority(os.PRIO_PROCESS, pid)
            self.assertEqual(place, (leader, leader, min(os.nice(0) + 5, 19)))


if __name__ == "__main__":
    if sys.argv[1] == "--list":
        print("\n".join(t for t in unittest.TestLoader().getTestCaseNames(Seam) if sys.argv[2] in t))
    else:
        unittest.main(argv=[sys.argv[0], f"Seam.{sys.argv[1]}"], verbosity=0)
