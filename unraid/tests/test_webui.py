"""WebUI tests: PHP library/handler (php or docker), JS helpers (node), controller/PHP cross-checks."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from unraid.tests.ctl_support import CTL, Sandbox

ROOT = Path(__file__).resolve().parents[2]
UNRAID = ROOT / "unraid"
PHP_RUNNER = UNRAID / "tests" / "php" / "run.php"
STUB = UNRAID / "tests" / "php" / "stubctl.sh"
JS = UNRAID / "plugin" / "src" / "emhttp" / "js" / "psu.js"
EMHTTP = UNRAID / "plugin" / "src" / "emhttp"


def php_command(workdir: Path) -> list[str] | None:
    """Prefer a local php; fall back to the official image. CI has php installed."""
    if shutil.which("php"):
        return ["php"]
    if os.environ.get("CI") == "true":
        raise RuntimeError("php is required in CI")
    if shutil.which("docker"):
        return ["docker", "run", "--rm", "-v", f"{ROOT}:{ROOT}:ro", "-v", f"{workdir}:{workdir}", "-e",
                f"PSU_TEST_DIR={workdir}", "-w", str(ROOT), "php:8.4-cli", "php"]
    return None


class PhpLibraryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="polyseat-webui-test-")
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        os.chmod(self.dir, 0o777)
        shutil.copy(STUB, self.dir / "stubctl")
        os.chmod(self.dir / "stubctl", 0o755)

    def test_php_library_suite(self):
        command = php_command(self.dir)
        if command is None:
            self.skipTest("neither php nor docker available")
        env = dict(os.environ, PSU_TEST_DIR=str(self.dir))
        result = subprocess.run([*command, str(PHP_RUNNER)], capture_output=True, text=True, env=env, timeout=300)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertGreaterEqual(result.stdout.count("\nok ") + result.stdout.startswith("ok "), 14, result.stdout)
        self.assertNotIn("FAIL", result.stdout)

    def test_every_php_file_lints(self):
        command = php_command(self.dir)
        if command is None:
            self.skipTest("neither php nor docker available")
        files = [EMHTTP / "include" / "lib.php", EMHTTP / "include" / "api.php", EMHTTP / "include" / "polyseatd.php"]
        for page in EMHTTP.glob("*.page"):
            body = page.read_text().split("\n---\n", 1)
            if len(body) == 2 and "<?" in body[1]:
                converted = self.dir / (page.stem + ".php")
                converted.write_text(body[1])
                files.append(converted)
        for path in files:
            args = [*command, "-l", str(path)]
            result = subprocess.run(args, capture_output=True, text=True, timeout=120,
                                    env=dict(os.environ, PSU_TEST_DIR=str(self.dir)))
            self.assertEqual(result.returncode, 0, f"{path.name}: {result.stdout}{result.stderr}")


class PolyseatdProxyTests(unittest.TestCase):
    """include/polyseatd.php: the same-origin proxy that embeds polyseatd's own web interface in the Seats tab."""

    PROXY = EMHTTP / "include" / "polyseatd.php"

    def test_proxy_cookie_scope_uploads_csrf_and_streaming(self):
        temp = tempfile.TemporaryDirectory(prefix="polyseat-proxy-test-")
        self.addCleanup(temp.cleanup)
        workdir = Path(temp.name)
        os.chmod(workdir, 0o777)
        command = php_command(workdir)
        if command is None:
            self.skipTest("neither php nor docker available")
        (workdir / "run").mkdir()
        os.chmod(workdir / "run", 0o777)
        result = subprocess.run([*command, str(UNRAID / "tests" / "php" / "proxy_run.php")], capture_output=True, text=True,
                                env=dict(os.environ, PSU_TEST_DIR=str(workdir)), timeout=300)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("FAIL", result.stdout)
        self.assertGreaterEqual(result.stdout.count("\nok ") + result.stdout.startswith("ok "), 12, result.stdout)

    def test_the_proxy_never_switches_certificate_checking_off_and_serves_only_the_listed_methods(self):
        text = self.PROXY.read_text()
        self.assertIn("CURLOPT_SSL_VERIFYPEER] = true", text)
        self.assertIn("CURLOPT_SSL_VERIFYHOST] = 2", text)
        self.assertIn("CURLOPT_CAINFO", text)
        self.assertNotRegex(text, r"VERIFY(PEER|HOST)\]?\s*=>?\s*(false|0)")
        allowed = re.search(r"foreach \(\[('Content-Type'[^\]]*)\] as \$ok\)", text).group(1)
        self.assertNotIn("Cookie", allowed)  # only a short list of response headers is forwarded
        self.assertIn("'GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE'", text)
        self.assertIn("X-Accel-Buffering: no", text)
        self.assertNotIn("HTTP_COOKIE", text)
        self.assertNotIn("HTTP_ORIGIN", text)


class SchemaConsistencyTests(unittest.TestCase):
    """The controller and the PHP/JS layers read the same schema.json; spot-check they agree."""

    def test_controller_and_schema_accept_the_same_values(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        schema = json.loads((EMHTTP / "schema.json").read_text())
        cases = {"SERVICE": (["enabled", "disabled"], ["", "Enabled", "yes"]),
                 "ACCEPT_NO_LSM": (["yes", "no"], ["true", "YES"]),
                 "HEALTH_TIMEOUT": (["10", "300", "60"], ["9", "301", "1e2", "-1", "", " 5"]),
                 "SUBID_COUNT": (["65536", "1000000000"], ["65535", "2000000001", "abc"])}
        for key, (good, bad) in cases.items():
            for value in good:
                self.assertEqual(sb.ctl("config-set", f"{key}={value}").code, 0, (key, value))
            for value in bad:
                self.assertNotEqual(sb.ctl("config-set", f"{key}={value}").code, 0, (key, value))
        # Play settings: the same bounds as the PHP and JS validators (run.php, test_setting_validation_mirrors_schema).
        cases.update({"PLAY_CPU_PERCENT": (["0", "1", "100", "007"], ["101", "-1", "", "5.5", "1e1", " 5"]),
                      "PLAY_MEMORY_MB": (["0", "1024", "4194304"], ["4194305", "-1", "", "8G", "99999999999"]),
                      "PLAY_IDLE_STOP_MINUTES": (["0", "1", "1440", "030"], ["1441", "-1", "", "30m", "1e1", " 5"]),
                      "LIBRARY_PATH": (["", "/mnt/download/polyseat-games", "/mnt/disk1/a.b-c_d"],
                                       ["/etc", "/mnt/", "/mnt/a/../b", "/mnt/a/", "/mnt//a", "/mnt/a b"]),
                      "PLAY_SESSION_HOURS": (["1", "6", "24", "06"], ["0", "25", "", "1.5", "6h", " 6"]),
                      "PLAY_CPU_PERFORMANCE": (["yes", "no"], ["true", "YES", "", "1"]),
                      "PLAY_CPU_POWER_LIMIT_WATTS": (["0", "253", "1000", "0125"], ["1001", "-1", "", "253W", "1e2", " 5", "2.5"]),
                      # shape only here; the host's CPU count is the controller's own check (test_owner_mode)
                      "PLAY_SEAT_CPUS": (["", "0-15", "0,2,4-7", "seat1=0-7;seat2=8-15"],
                                         ["0-", "-3", "seat1=", "Seat1=0-7", "seat1=0-7;", "0-7;seat1=1", "12345", "$(id)"]),
                      # the permanent workloads daemon (owner builds)
                      "WORKLOADS_ENABLED": (["yes", "no"], ["true", "YES", "", "1"]),
                      "WORKLOADS_INSTANCES": (["", "ubuntudev", "ubuntudev ubuntudev-test"],
                                              ["Ubuntudev", "a  b", " a", "a ", "a;b", "-a", "a b c d e f g h i j k l m n o p q"]),
                      "WORKLOADS_MEMORY_MB": (["0", "28672", "4194304"], ["4194305", "-1", "", "28G", "1e3"]),
                      "WORKLOADS_CPUS": (["", "0-15", "0-7,16-19"], ["0-", "0-7;1", "seat1=0-7", "12345", "$(id)"])})
        for key, (good, bad) in cases.items():
            if key not in ("PLAY_CPU_PERCENT", "PLAY_MEMORY_MB", "PLAY_IDLE_STOP_MINUTES", "LIBRARY_PATH", "PLAY_SESSION_HOURS",
                           "PLAY_CPU_PERFORMANCE", "PLAY_CPU_POWER_LIMIT_WATTS", "PLAY_SEAT_CPUS", "WORKLOADS_ENABLED", "WORKLOADS_INSTANCES",
                           "WORKLOADS_MEMORY_MB", "WORKLOADS_CPUS"):
                continue
            for value in good:
                self.assertEqual(sb.ctl("config-set", f"{key}={value}").code, 0, (key, value))
            for value in bad:
                self.assertNotEqual(sb.ctl("config-set", f"{key}={value}").code, 0, (key, value))
        self.assertEqual(set(cases), {k for k in schema if k != "DATA_DIR" and k != "SUBID_START"} | set())

    def test_schema_is_well_formed(self):
        schema = json.loads((EMHTTP / "schema.json").read_text())
        for key, rule in schema.items():
            self.assertRegex(key, r"^[A-Z_]+$")
            self.assertIn(rule["type"], ("enum", "int", "path", "string"))
            self.assertIn("default", rule)
            self.assertIn(rule["tab"], ("general", "storage", "advanced", "play", "workloads"))
            if rule["type"] == "enum":
                self.assertIn(rule["default"], rule["values"])
            if rule["type"] == "int":
                self.assertTrue(rule["min"] <= int(rule["default"]) <= rule["max"])
            if rule["type"] in ("path", "string"):
                self.assertNotIn("~", rule["pattern"])
                self.assertTrue(rule["default"] == "" or re.search(rule["pattern"], rule["default"]), key)


@unittest.skipUnless(shutil.which("node"), "node not available")
class JsTests(unittest.TestCase):
    def run_node(self, script: str):
        result = subprocess.run(["node", "-e", script], capture_output=True, text=True, timeout=60, cwd=ROOT)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return json.loads(result.stdout)

    def test_pure_helpers(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          console.log(JSON.stringify({{
            kb: [PSU.fmtKb(512), PSU.fmtKb(2048), PSU.fmtKb(5*1024*1024), PSU.fmtKb(null)],
            pct: [PSU.pct(50, 200), PSU.pct(5, 0), PSU.pct(300, 100), PSU.pct(null, 10)],
            level: [PSU.level(10), PSU.level(75), PSU.level(95)],
            state: ['RUNNING','ACTIVE','ABSENT','JOURNAL_PENDING','CORRUPT','x'].map(s => PSU.stateView({{state: s}}).cls),
            gate: ['closed','test-host','open'].map(g => PSU.gateView(g).cls),
            phrase: [PSU.confirmPhrase('activate', 'abcdef0123456789'), PSU.confirmPhrase('stop'), PSU.confirmPhrase('start')],
            log: [PSU.classifyLogLine('x [error] y'), PSU.classifyLogLine('[warn] y'), PSU.classifyLogLine('fine')],
            err: PSU.errorText({{error: 'locked'}}), unknown: PSU.errorText({{error: 'zzz'}})
          }}));""")
        self.assertEqual(out["kb"], ["512 KB", "2.0 MB", "5.0 GB", "-"])
        self.assertEqual(out["pct"], [25, 0, 100, 0])
        self.assertEqual(out["level"], ["", "warn", "crit"])
        self.assertEqual(out["state"], ["ok", "muted", "muted", "crit", "crit", "crit"])
        self.assertEqual(out["gate"], ["warn", "warn", "ok"])
        self.assertEqual(out["phrase"], ["ACTIVATE abcdef01", "STOP", ""])
        self.assertEqual(out["log"], ["l-error", "l-warn", ""])
        self.assertIn("release gate", out["err"])
        self.assertEqual(out["unknown"], "The action failed.")

    def test_confirmation_phrases_match_php(self):
        sha = "0123456789abcdef" * 4
        php = {"activate": f"ACTIVATE {sha[:8]}", "rollback": "ROLLBACK", "recover": "RECOVER", "stop": "STOP",
               "restart": "RESTART", "config_reset": "RESET", "play_stop": "STOP", "play_recover": "WIEDERHERSTELLEN",
               "workloads_stop": "STOP WORKLOADS"}
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const a = ['activate','rollback','recover','stop','restart','config_reset','play_stop','play_recover','workloads_stop'];
          console.log(JSON.stringify(Object.fromEntries(a.map(x => [x, PSU.confirmPhrase(x, {json.dumps(sha)})]))));""")
        self.assertEqual(out, php)

    def test_stop_dialog_requires_a_click_and_supplies_the_exact_api_confirmation(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          (async () => {{
            const results = [];
            for (const verb of ['stop', 'play_stop', 'workloads_stop', 'workload_stop', 'play_recover', 'rollback']) {{
              const ask = () => PSU.confirmAction(verb, 'ubuntudev', 'Stop', {{}});
              let dialog;
              PSU.confirm = async opts => {{ dialog = opts; return null; }};
              const cancelled = await ask();
              PSU.confirm = async opts => opts.phrase || '';
              results.push([cancelled, dialog.phrase || '', await ask()]);
            }}
            console.log(JSON.stringify(results));
          }})();""")
        self.assertEqual(out, [[None, "", "STOP"], [None, "", "STOP"], [None, "", "STOP WORKLOADS"],
                               [None, "", "ubuntudev"], [None, "WIEDERHERSTELLEN", "WIEDERHERSTELLEN"],
                               [None, "ROLLBACK", "ROLLBACK"]])

    def test_setting_validation_mirrors_schema(self):
        schema = json.loads((EMHTTP / "schema.json").read_text())
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const s = {json.dumps(schema)};
          const t = (k, v) => PSU.validateSetting(s[k], v);
          console.log(JSON.stringify([t('SERVICE','enabled'), t('SERVICE','x'), t('HEALTH_TIMEOUT','60'), t('HEALTH_TIMEOUT','9'),
            t('DATA_DIR','/mnt/cache/a'), t('DATA_DIR','/etc'), t('DATA_DIR',''), t('NOPE','1'),
            t('PLAY_CPU_PERCENT','0'), t('PLAY_CPU_PERCENT','100'), t('PLAY_CPU_PERCENT','101'), t('PLAY_CPU_PERCENT','5.5'),
            t('PLAY_MEMORY_MB','4194304'), t('PLAY_MEMORY_MB','4194305'), t('PLAY_MEMORY_MB',''),
            t('PLAY_IDLE_STOP_MINUTES','0'), t('PLAY_IDLE_STOP_MINUTES','1440'), t('PLAY_IDLE_STOP_MINUTES','1441'),
            t('PLAY_IDLE_STOP_MINUTES','5.5'),
            t('LIBRARY_PATH','/mnt/download/polyseat-games'), t('LIBRARY_PATH','/etc'), t('LIBRARY_PATH',''),
            t('PLAY_SESSION_HOURS','24'), t('PLAY_SESSION_HOURS','25'), t('PLAY_CPU_PERFORMANCE','yes'), t('PLAY_CPU_PERFORMANCE','true'),
            t('PLAY_SEAT_CPUS',''), t('PLAY_SEAT_CPUS','seat1=0-7;seat2=8-15'), t('PLAY_SEAT_CPUS','seat1='), t('PLAY_SEAT_CPUS','0-15\\n'),
            t('WORKLOADS_ENABLED','yes'), t('WORKLOADS_ENABLED','true'), t('WORKLOADS_INSTANCES','ubuntudev ubuntudev-test'),
            t('WORKLOADS_INSTANCES','Bad'), t('WORKLOADS_INSTANCES',''), t('WORKLOADS_MEMORY_MB','28672'), t('WORKLOADS_MEMORY_MB','4194305'),
            t('WORKLOADS_CPUS','0-7,16-19'), t('WORKLOADS_CPUS','0-'),
            t('PLAY_CPU_POWER_LIMIT_WATTS','253'), t('PLAY_CPU_POWER_LIMIT_WATTS','0'), t('PLAY_CPU_POWER_LIMIT_WATTS','1001'),
            t('PLAY_CPU_POWER_LIMIT_WATTS','253W')]));""")
        self.assertEqual(out, [True, False, True, False, True, False, True, False,
                               True, True, False, False, True, False, False, True, True, False, False, True, False, True,
                               True, False, True, False, True, True, False, False,
                               True, False, True, False, True, True, False, True, False,
                               True, True, False, False])

    def test_play_card_helpers(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const up = {{ok: true, now: 1000, data: {{url: 'https://192.168.178.24:47800', alive: true, expires_at: 1000 + 3 * 3600 + 120,
                      seats: [{{name: 'seat1', status: 'Running'}}, {{name: 'seat2', status: 'Stopped'}}]}}}};
          console.log(JSON.stringify({{
            url: ['https://192.168.178.24:47800', 'javascript:alert(1)', 'http://192.168.1.1:47800', 'https://evil.example:47800',
                  'https://192.168.1.1:47800/x', 'https://192.168.1.1:47800" onclick="x', null].map(PSU.playUrl),
            dur: [PSU.fmtDuration(0), PSU.fmtDuration(-5), PSU.fmtDuration(30), PSU.fmtDuration(600), PSU.fmtDuration(3 * 3600 + 120), PSU.fmtDuration(null)],
            up: PSU.playView(up),
            down: PSU.playView({{ok: true, now: 1, data: {{alive: false, url: 'https://192.168.1.1:47800', seats: [], expires_at: null}}}}),
            none: PSU.playView({{ok: true, data: null}}),
            bad: PSU.playView({{ok: false, error: 'unavailable'}}), nothing: PSU.playView(undefined),
            evil: PSU.playView({{ok: true, now: 1, data: {{alive: true, url: 'javascript:alert(1)', seats: null}}}}),
            empty: PSU.playView({{ok: true, now: 1, data: {{alive: true, url: 'https://10.0.0.1:47800', seats: []}}}}).seats
          }}));""")
        self.assertEqual(out["url"], ["https://192.168.178.24:47800", "", "", "", "", "", ""])
        self.assertEqual(out["dur"], ["ended", "ended", "under 1 min", "10 min", "3 h 2 min", "-"])
        self.assertEqual(out["up"], {"text": "Play session running", "cls": "ok", "url": "https://192.168.178.24:47800",
                                     "seats": "1 of 2 running", "remaining": "3 h 2 min", "note": ""})
        self.assertEqual((out["down"]["cls"], out["down"]["url"]), ("crit", ""))     # nothing to open while it is down
        self.assertEqual((out["none"]["text"], out["none"]["cls"]), ("No play session", "muted"))
        self.assertEqual((out["bad"]["cls"], out["nothing"]["cls"]), ("warn", "warn"))
        self.assertEqual((out["evil"]["url"], out["evil"]["seats"]), ("", "-"))
        self.assertEqual(out["empty"], "none yet")

    def test_play_buttons_follow_mode_gate_and_session(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const st = (mode, state, gate) => ({{release_gate: gate || 'canary', approval_mode: mode, state: state}});
          const idle = {{ok: true, data: null}}, up = {{ok: true, data: {{alive: true}}}};
          console.log(JSON.stringify([
            PSU.playButtons(st('owner', 'ACTIVE'), idle), PSU.playButtons(st('owner', 'ABSENT'), idle),
            PSU.playButtons(st('owner', 'ACTIVE'), up), PSU.playButtons(st('owner', 'RUNNING'), idle),
            PSU.playButtons(st('signed', 'ACTIVE'), idle), PSU.playButtons(st('signed', 'ACTIVE'), up),
            PSU.playButtons(st(undefined, 'ACTIVE'), idle), PSU.playButtons(st('owner', 'ACTIVE', 'closed'), idle),
            PSU.playButtons(st('owner', 'JOURNAL_PENDING'), idle), PSU.playButtons(st('owner', 'CORRUPT'), idle),
            PSU.playButtons(st('owner', 'ACTIVE'), {{ok: false}}), PSU.playButtons(null, idle), PSU.playButtons(st('owner', 'ACTIVE'), undefined)
          ]));""")
        on = {"start": True, "stop": False, "recover": False}
        off = {"start": False, "stop": False, "recover": False}
        self.assertEqual(out, [on, on, {**off, "stop": True}, off,        # owner: idle / no bundle / running / Incus up
                               off, {**off, "stop": True},                 # signed: never starts, can stop
                               off, off, off, off, off, off, off])

    def test_the_recover_button_exists_only_for_an_abnormal_end_in_an_owner_build(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const st = (mode, state, gate) => ({{release_gate: gate || 'canary', approval_mode: mode, state: state}});
          const r = (state, reason) => ({{ok: true, data: null, state: state, reason: reason || null}});
          const b = (status, resp) => PSU.playButtons(status, resp);
          console.log(JSON.stringify({{
            needs: b(st('owner', 'ACTIVE'), r('needs-recovery', 'memory-floor-hard')),
            needsAbsent: b(st('owner', 'ABSENT'), r('needs-recovery', 'no-clean-stop')),
            needsWhateverTheService: b(st('owner', 'RUNNING'), r('needs-recovery', 'x')),
            signed: b(st('signed', 'ACTIVE'), r('needs-recovery', 'x')),
            noMode: b(st(undefined, 'ACTIVE'), r('needs-recovery', 'x')),
            closed: b(st('owner', 'ACTIVE', 'closed'), r('needs-recovery', 'x')),
            idle: b(st('owner', 'ACTIVE'), r('idle')), busy: b(st('owner', 'ACTIVE'), r('busy')),
            running: b(st('owner', 'ACTIVE'), {{ok: true, state: 'running', data: {{alive: true}}}}),
            unknownState: b(st('owner', 'ACTIVE'), r('bogus')),
            failed: b(st('owner', 'ACTIVE'), {{ok: false}}), none: b(st('owner', 'ACTIVE'), undefined)
          }}));""")
        self.assertEqual(out["needs"], {"start": False, "stop": False, "recover": True})   # Start stays off while recovery is needed
        self.assertTrue(out["needsAbsent"]["recover"] and out["needsWhateverTheService"]["recover"])
        for key in ("signed", "noMode", "closed", "idle", "busy", "failed", "none"):
            self.assertFalse(out[key]["recover"], key)
        self.assertEqual(out["idle"]["start"], True)
        self.assertEqual(out["busy"], {"start": False, "stop": False, "recover": False})
        self.assertEqual(out["running"], {"start": False, "stop": True, "recover": False})
        self.assertEqual(out["unknownState"]["recover"], False)

    def test_the_card_says_why_in_the_owners_words(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const v = (resp) => PSU.playView(resp);
          console.log(JSON.stringify({{
            floor: v({{ok: true, data: null, state: 'needs-recovery', reason: 'memory-floor'}}),
            hard: v({{ok: true, data: null, state: 'needs-recovery', reason: 'memory-floor-hard'}}),
            odd: v({{ok: true, data: null, state: 'needs-recovery', reason: 'weird-thing'}}),
            hostile: v({{ok: true, data: null, state: 'needs-recovery', reason: '<img src=x onerror=alert(1)>'}}),
            none: v({{ok: true, data: null, state: 'needs-recovery', reason: null}}),
            idleAfterFloor: v({{ok: true, data: null, state: 'idle', last_end: {{reason: 'memory-floor', clean: true, recovered: false}}}}),
            idleAfterRecovery: v({{ok: true, data: null, state: 'idle', last_end: {{reason: 'memory-floor-hard', clean: false, recovered: true}}}}),
            idle: v({{ok: true, data: null, state: 'idle', last_end: null}}),
            busy: v({{ok: true, data: null, state: 'busy'}}),
            old: v({{ok: true, data: null}}),
            end: [PSU.endText('stop-requested'), PSU.endText('Bad Reason'), PSU.endText(null), PSU.endText('')]
          }}));""")
        self.assertEqual((out["floor"]["text"], out["floor"]["cls"]), ("Wiederherstellung nötig", "crit"))
        self.assertEqual(out["floor"]["note"], "Session wegen Speichermangel beendet")
        self.assertIn("Speichermangel", out["hard"]["note"])
        self.assertEqual(out["odd"]["note"], "Session abnormal beendet (weird-thing)")
        self.assertEqual(out["hostile"]["note"], "Session abnormal beendet")   # not a word: never echoed, and only ever set as text
        self.assertEqual(out["none"]["note"], "Session abnormal beendet")
        self.assertEqual(out["idleAfterFloor"]["note"], "Session wegen Speichermangel beendet")
        self.assertTrue(out["idleAfterFloor"]["text"] == "No play session")
        self.assertEqual(out["idleAfterRecovery"]["note"], "Session wegen Speichermangel beendet (sofort gestoppt, weniger als 2 GiB frei) (wiederhergestellt)")
        self.assertEqual((out["idle"]["note"], out["old"]["note"]), ("", ""))
        self.assertEqual((out["busy"]["text"], out["busy"]["cls"]), ("Controller busy", "warn"))
        self.assertEqual(out["end"], ["Session gestoppt", "", "", ""])

    def test_the_tool_page_and_script_wire_the_button(self):
        page = (EMHTTP / "Incus.page").read_text()
        button = re.search(r'<button[^>]*data-do="play-recover"[^>]*>(.*?)</button>', page).group(0)
        self.assertIn(">Wiederherstellen<", button)
        self.assertIn(" hidden", button)      # not there until the status says so
        self.assertIn(" disabled", button)
        text = JS.read_text()
        self.assertIn("rec.hidden = !play.recover", text)
        self.assertIn("runAction(scope, 'Wiederherstellen', 'play_recover'", text)
        css = (EMHTTP / "css" / "psu.css").read_text()
        self.assertIn(".psu button.psu-btn[hidden] { display: none; }", css)   # a class that sets display must not beat [hidden]

    def test_workloads_card_helpers(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const up = {{ok: true, data: {{state: 'running', enabled: true, policy_ok: true, violations: [], note: '',
                      instances: [{{name: 'ubuntudev', status: 'Running', ips: ['192.168.178.144'], autostart: true}}]}}}};
          const st = (mode, gate) => ({{release_gate: gate || 'canary', approval_mode: mode}});
          const at = (state) => ({{ok: true, data: {{state: state}}}});
          console.log(JSON.stringify({{
            up: PSU.workloadsView(up),
            violation: PSU.workloadsView({{ok: true, data: {{state: 'running', policy_ok: false, violations: ['instance x: device usb']}}}}),
            states: ['stopped', 'starting', 'running', 'degraded', 'stopping', 'failed', 'orphaned', 'nonsense'].map(x => PSU.workloadsView(at(x)).cls),
            absent: PSU.workloadsView({{ok: true, data: null}}), bad: PSU.workloadsView({{ok: false}}), nothing: PSU.workloadsView(undefined),
            buttons: ['stopped', 'failed', 'starting', 'running', 'degraded', 'stopping', 'orphaned'].map(x => PSU.workloadsButtons(st('owner'), at(x))),
            other: [PSU.workloadsButtons(st('signed'), at('stopped')), PSU.workloadsButtons(st(undefined), at('running')),
                    PSU.workloadsButtons(st('owner', 'closed'), at('stopped')), PSU.workloadsButtons(st('owner'), {{ok: true, data: null}}),
                    PSU.workloadsButtons(st('owner'), {{ok: false}}), PSU.workloadsButtons(null, at('stopped')), PSU.workloadsButtons(st('owner'), undefined)]
          }}));""")
        self.assertEqual((out["up"]["text"], out["up"]["cls"], out["up"]["available"]), ("Running", "ok", True))
        self.assertEqual(out["up"]["instances"][0]["name"], "ubuntudev")
        self.assertEqual((out["violation"]["text"], out["violation"]["cls"]), ("Running, outside the policy", "crit"))
        self.assertEqual(out["states"], ["muted", "warn", "ok", "warn", "warn", "crit", "crit", "muted"])
        self.assertEqual((out["absent"]["available"], out["bad"]["cls"], out["nothing"]["cls"]), (False, "warn", "warn"))
        on_start, on_stop, off = {"start": True, "stop": False}, {"start": False, "stop": True}, {"start": False, "stop": False}
        # start only from a stopped (or failed: the controller says why) daemon; stop while anything of it may run
        self.assertEqual(out["buttons"], [on_start, on_start, on_stop, on_stop, on_stop, off, on_stop])
        self.assertEqual(out["other"], [off] * 7)

    def test_the_gate_pill_says_owner_mode_in_an_owner_build_only(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          console.log(JSON.stringify({{
            owner: PSU.gateView('canary', 'owner'), signed: PSU.gateView('canary', 'signed'), none: PSU.gateView('canary'),
            closedOwner: PSU.gateView('closed', 'owner'), open: PSU.gateView('open', 'owner')
          }}));""")
        self.assertEqual(out["owner"], {"text": "Owner mode", "cls": "ok"})
        self.assertEqual(out["signed"]["text"], "Locked (WIP)")     # nothing changes for any other build
        self.assertEqual(out["none"]["text"], "Locked (WIP)")
        self.assertEqual(out["closedOwner"]["text"], "Locked (WIP)")  # owner mode exists only with the canary gate
        self.assertEqual(out["open"]["text"], "Changes enabled")

    def test_the_isolation_texts_are_accurate_for_an_owner_build_and_absent_otherwise(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          console.log(JSON.stringify({{
            owner: PSU.isolationText({{release_gate: 'canary', approval_mode: 'owner'}}),
            signed: PSU.isolationText({{release_gate: 'canary', approval_mode: 'signed'}}),
            closed: PSU.isolationText({{release_gate: 'closed', approval_mode: 'owner'}}), none: PSU.isolationText(null)
          }}));""")
        self.assertIsNone(out["signed"] or out["closed"] or out["none"])
        owner = out["owner"]
        self.assertIn(":47800", owner["network"])
        self.assertIn("while a session runs", owner["network"])
        self.assertNotIn("No management listener", owner["network"])
        self.assertIn("RTX", owner["gpu"])
        self.assertIn("GPU admission guard", owner["gpu"])
        self.assertNotIn("CPU-only", owner["gpu"])
        for path in ("/mnt/cache/polyseat", "LIBRARY_PATH", "/mnt/cache/polyseat/workloads"):
            self.assertIn(path, owner["data"])

    def test_play_phase_tracks_the_controller_and_the_seat(self):
        phases = self.run_node("""
          const p = require(%s);
          const phase = (state, log, seats) => p.playPhase({ok:true,state,data:{alive:true,seats}}, '', log)[0];
          console.log(JSON.stringify([
            phase('busy',''), phase('busy','staged in RAM'), phase('busy','play-start: session launched'),
            phase('running','',[]), phase('running','',[{name:'seat1',status:'Running'}]),
            phase('needs-recovery','outside the seat policy')
          ]));""" % json.dumps(str(JS)))
        self.assertEqual(phases, [1, 2, 3, 4, 5, 0])

    def test_start_and_stop_are_off_and_say_so_until_the_state_changes(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const ok = (state, data) => ({{ok: true, state: state, data: data || null}});
          const t0 = 1000000;
          const p = {{start: t0}}, q = {{stop: t0}};
          console.log(JSON.stringify({{
            view: [PSU.playButtonView('start', true, {{}}), PSU.playButtonView('start', true, p), PSU.playButtonView('stop', true, q),
                   PSU.playButtonView('stop', false, {{}}), PSU.playButtonView('start', true, q)],
            // a start waits while the state is still idle, and is over once it is anything else (busy, running, needs-recovery)
            start: [PSU.settlePending(p, ok('idle'), t0 + 5000), PSU.settlePending(p, ok('busy'), t0 + 5000),
                    PSU.settlePending(p, ok('running', {{alive: true}}), t0 + 5000), PSU.settlePending(p, ok('needs-recovery'), t0 + 5000)],
            // a stop waits while the session still runs
            stop: [PSU.settlePending(q, ok('running', {{alive: true}}), t0 + 5000), PSU.settlePending(q, ok('busy'), t0 + 5000),
                   PSU.settlePending(q, ok('idle'), t0 + 5000)],
            // an unreadable answer is no change; nothing is kept for ever; a hostile or odd map is dropped
            unknown: [PSU.settlePending(p, {{ok: false}}, t0 + 5000), PSU.settlePending(p, undefined, t0 + 5000)],
            late: [PSU.settlePending(p, ok('idle'), t0 + 181000), PSU.settlePending(q, ok('running', {{alive: true}}), t0 + 361000),
                   PSU.settlePending(q, ok('running', {{alive: true}}), t0 + 359000)],
            odd: PSU.settlePending({{start: 'now', evil: t0, stop: null}}, ok('idle'), t0), none: PSU.settlePending(undefined, ok('idle'), t0)
          }}));""")
        self.assertEqual(out["view"], [{"disabled": False, "text": "Start"}, {"disabled": True, "text": "Starting\u2026"},
                                       {"disabled": True, "text": "Stopping\u2026"}, {"disabled": True, "text": "Stop"},
                                       {"disabled": False, "text": "Start"}])
        self.assertEqual(out["start"], [{"start": 1000000}, {}, {}, {}])
        self.assertEqual(out["stop"], [{"stop": 1000000}, {}, {}])
        self.assertEqual(out["unknown"], [{"start": 1000000}, {"start": 1000000}])
        self.assertEqual(out["late"], [{}, {}, {"stop": 1000000}])
        self.assertEqual((out["odd"], out["none"]), ({}, {}))

    def test_the_buttons_are_wired_to_the_pending_state(self):
        text = JS.read_text()
        self.assertIn("pending: 'start'", text)
        self.assertIn("pending: 'stop'", text)
        self.assertIn("if (pending.start) { return; }", text)
        self.assertIn("if (pending.stop) { return; }", text)
        # off before the request is sent, and free again on a refusal
        run = text[text.index("function runAction"):text.index("function renderBundles")]
        self.assertLess(run.index("detail: { key: opts.pending, on: true }"), run.index("PSU.post(action, f)"))
        self.assertIn("detail: { key: opts.pending, on: false }", run)
        self.assertIn("pending = PSU.settlePending(pending, lastPlay, Date.now())", text)

    def test_persistent_directories_are_shown_from_well_formed_rows_only(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          console.log(JSON.stringify({{
            rows: PSU.persistentRows([{{name: 'Seats and Incus', path: '/mnt/cache/polyseat/incus', fstype: 'zfs', total_kb: 1048576, free_kb: 524288}},
              {{name: 'x', path: 1}}, null, 'junk', {{name: 'Games', path: '/mnt/download/polyseat-games', fstype: 'zfs', total_kb: 'a', free_kb: 1}}]),
            none: [PSU.persistentRows(undefined), PSU.persistentRows({{}}), PSU.persistentRows([])]
          }}));""")
        self.assertEqual(out["rows"], [{"name": "Seats and Incus", "path": "/mnt/cache/polyseat/incus", "fstype": "zfs",
                                        "total": "1.0 GB", "free": "512 MB"}])
        self.assertEqual(out["none"], [[], [], []])

    def test_the_page_is_one_tabbed_surface_with_the_overview_cards_and_no_legacy_buttons_in_an_owner_build(self):
        page = (EMHTTP / "Incus.page").read_text()
        tabs = re.findall(r'role="tab"[^>]*data-tab="([a-z]+)"', page)
        self.assertEqual(tabs, ["overview", "seats", "containers", "runtime", "logs"])
        for tab in tabs:
            self.assertIn(f'id="psu-p-{tab}"', page)
            self.assertIn(f'aria-controls="psu-p-{tab}"', page)
        panel = lambda name, nxt: page[page.index(f'id="psu-p-{name}"'):page.index(f'id="psu-p-{nxt}"')]
        overview = panel("overview", "seats")
        order = [overview.index(m) for m in ('data-bind="play-card"', 'data-bind="workloads-card"', 'data-bind="gpu-card"', 'data-bind="incus-card"')]
        self.assertEqual(order, sorted(order))
        self.assertEqual(overview.index('<section'), overview.rindex('<section', 0, order[0]))  # the Play session card leads
        play = overview[order[0]:order[1]]
        for needle in ('data-bind="play-pill"', 'data-bind="play-url"', 'data-bind="play-seats"', 'data-bind="play-remaining"',
                       'data-do="play-start"', 'data-do="play-stop"', 'data-do="play-recover"', 'data-goto="seats"', "Manage seats &amp; pairing",
                       "psu-help"):
            self.assertIn(needle, play)
        self.assertNotIn("Open Polyseat", page)  # polyseatd is embedded, never opened in a tab of its own
        for needle in ('data-bind="gpu-pci"', 'data-bind="gpu-driver"', 'data-bind="gpu-holds"'):
            self.assertIn(needle, overview)
        # Seats: the embedded interface through the proxy, state bar with the play controls, an empty state with Start
        seats = panel("seats", "containers")
        self.assertIn('data-bind="seats-frame"', seats)
        self.assertIn('data-bind="seats-empty"', seats)
        self.assertEqual(seats.count('data-do="play-start" disabled'), 2)
        self.assertEqual(seats.count('data-do="play-start" data-gpu="intel"'), 2)
        self.assertIn("'seats' => '/plugins/polyseat-unraid/include/polyseatd.php?p=%2F'", page)
        # Containers: the workloads rows with per-container buttons (made from the rows) and the daemon controls
        containers = panel("containers", "runtime")
        self.assertIn('data-bind="container-rows"', containers)
        self.assertIn('data-do="workloads-start"', containers)
        # the legacy service buttons sit in a container that an owner build hides (Runtime & updates)
        runtime = panel("runtime", "logs")
        self.assertRegex(runtime, r'data-bind="service-actions"[^>]*>\s*<button[^>]*data-do="start"')
        for needle in ("<h3>Resources</h3>", "<h3>Isolation</h3>", "<h3>Runtime bundles</h3>"):
            self.assertIn(needle, runtime)
        text = JS.read_text()
        self.assertIn("svc.hidden = owner", text)
        self.assertIn(".psu .psu-actions[hidden]", (EMHTTP / "css" / "psu.css").read_text())
        self.assertIn("minmax(min(100%, 320px), 1fr)", (EMHTTP / "css" / "psu.css").read_text())

    def test_the_selected_tab_is_kept_in_the_hash_and_the_old_name_still_works(self):
        text = JS.read_text()
        self.assertIn("history.replaceState(null, '', '#' + id)", text)
        self.assertIn("{ sessions: 'seats' }", text)
        self.assertIn("hashchange", text)

    def test_gpu_view(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const r = (owner, holds, driver) => ({{ok: true, data: {{pci: '0000:01:00.0', driver: driver, owner: owner, holds: holds}}}});
          console.log(JSON.stringify([
            PSU.gpuView(r('host', [], 'nvidia')), PSU.gpuView(r('host', ['polyseat-play'], 'nvidia')),
            PSU.gpuView(r('vm', ['vm-GamingVM'], 'x')), PSU.gpuView(r('vm', [], 'x')), PSU.gpuView(r('none', [], null)),
            PSU.gpuView({{ok: false}}), PSU.gpuView(undefined)].map(v => [v.text, v.cls, v.holds])));""")
        self.assertEqual(out, [["Host, free", "muted", []], ["Play session", "ok", ["polyseat-play"]],
                               ["VM GamingVM", "warn", ["vm-GamingVM"]], ["Passed through to a VM", "warn", []],
                               ["No driver bound", "muted", []], ["Unavailable", "warn", []], ["Unavailable", "warn", []]])

    def test_settings_and_tile_point_to_the_incus_tab_and_the_tile_lists_the_instances(self):
        settings = (EMHTTP / "PolyseatSettings.page").read_text()
        link = re.search(r'<a[^>]*href="/Incus"[^>]*>(.*?)</a>', settings, re.S)
        self.assertIsNotNone(link)
        self.assertIn("Open Incus", link.group(1))
        tile = (EMHTTP / "PolyseatTile.page").read_text()
        self.assertIn("<h3 class='tile-header-main'>Incus</h3>", tile)
        self.assertIn('href="/Incus">Open Incus', tile)
        self.assertIn("psu_play_state(psu_run_ctl(['polyseatd-status'], 8))", tile)
        self.assertRegex(tile, r'data-bind="play-pill">\{\$psu_play_text\}')     # rendered server-side, then polled
        self.assertIn("Wiederherstellung nötig", tile)
        self.assertIn('data-bind="incus-list"', tile)
        self.assertNotIn("data-do=", tile)                                          # read-only
        self.assertNotIn("incus-overview", tile)                                    # the Dashboard never waits for the CPU sampling

    def test_the_incus_tab_is_a_top_level_task_and_tools_polyseat_links_to_it(self):
        def header(name):
            head = (EMHTTP / name).read_text().split("\n---\n", 1)[0]
            return dict(line.split("=", 1) for line in head.splitlines() if "=" in line)
        incus = header("Incus.page")
        self.assertEqual((incus["Menu"], incus["Name"], incus["Type"], incus["Title"]), ('"Tasks:75"', '"Incus"', '"xmenu"', '"Incus"'))
        self.assertIn("is_executable", incus["Cond"])
        small = (EMHTTP / "PolyseatTool.page").read_text()
        self.assertIn('href="/Incus"', small)
        self.assertNotIn("data-do=", small)
        self.assertNotIn("psu_boot_script", small)
        text = (EMHTTP / "Incus.page").read_text()
        for needle in ('data-bind="incus-rows"', "<th>Name</th><th>Type</th><th>Daemon</th><th>Status</th><th>IPv4</th><th>CPU</th>",
                       "<th>RAM (used / limit)</th><th>Autostart</th>", 'data-bind="workloads-memory"', 'data-bind="workloads-cpus"',
                       'data-do="workloads-start"', 'data-do="workloads-stop"', 'id="psu-tool"', "'initTool'"):
            self.assertIn(needle, text)

    def test_incus_table_helpers(self):
        out = self.run_node(f"""
          const PSU = require({json.dumps(str(JS))});
          const resp = {{ok: true, data: {{
            play: {{state: 'running', seats: [{{name: 'seat1', status: 'Running', ips: [], cpu_pct: 12.34, mem_bytes: 1073741824, mem_max: 2147483648}},
                                              {{name: 'seat2', status: 'Stopped', ips: [], cpu_pct: null, mem_bytes: null, mem_max: null}}]}},
            workloads: {{state: 'running', memory_max_mb: 28672, cpus: '0-15', instances: [
              {{name: 'ubuntudev', status: 'Running', autostart: true, ips: ['192.168.178.144'], cpu_pct: 3, mem_bytes: 4294967296, mem_max: null}},
              {{name: 'test', status: 'Stopped', autostart: false, ips: [], cpu_pct: null, mem_bytes: null, mem_max: null}},
              {{name: 'moving', status: 'Stopping', autostart: false, ips: [], cpu_pct: null, mem_bytes: 5242880, mem_max: 10485760}}]}}}}}};
          const st = (mode, gate) => ({{release_gate: gate || 'canary', approval_mode: mode}});
          const rows = PSU.incusRows(resp);
          const btn = (s, r, row) => PSU.incusButtons(s, r, row);
          const down = JSON.parse(JSON.stringify(resp)); down.data.workloads.state = 'starting';
          console.log(JSON.stringify({{
            rows: rows.map(r => [r.name, r.type, r.daemon, r.status, r.cls, r.ips.join(','), r.cpu, r.ram, r.autostart]),
            buttons: rows.map(r => btn(st('owner'), resp, r)),
            closed: rows.map(r => btn(st('owner', 'closed'), resp, r)),
            signed: rows.map(r => btn(st('signed'), resp, r)),
            nodaemon: rows.map(r => btn(st('owner'), down, r)),
            none: [PSU.incusRows(undefined), PSU.incusRows({{ok: false}}), PSU.incusRows({{ok: true, data: null}}), btn(null, resp, rows[2]), btn(st('owner'), undefined, rows[2]), btn(st('owner'), resp, undefined)],
            classes: ['Running', 'Stopped', 'Starting', 'Stopping', 'Frozen', 'Error', undefined].map(PSU.incusStatusClass),
            bytes: [PSU.fmtBytes(1073741824), PSU.fmtBytes(null), PSU.fmtBytes(-1), PSU.fmtBytes('x')],
            summary: [PSU.tileSummary(resp), PSU.tileSummary({{ok: false}}), PSU.tileSummary({{ok: true, data: null}})],
            phrase: [PSU.confirmPhrase('workload_stop', 'ubuntudev'), PSU.confirmPhrase('workload_stop'), PSU.confirmPhrase('workload_start', 'ubuntudev')],
            settle: [PSU.settleRowPending({{ubuntudev: {{action: 'stop', from: 'Running', since: 1000}}}}, rows, 2000),
                     PSU.settleRowPending({{ubuntudev: {{action: 'stop', from: 'Stopped', since: 1000}}}}, rows, 2000),
                     PSU.settleRowPending({{ubuntudev: {{action: 'stop', from: 'Running', since: 1000}}}}, rows, 1000 + 300000),
                     PSU.settleRowPending({{ghost: {{action: 'start', from: 'Stopped', since: 1000}}, seat1: {{action: 'start', from: 'Running', since: 1000}}}}, rows, 2000),
                     PSU.settleRowPending({{ubuntudev: 'x'}}, rows, 2000)]
          }}));""")
        self.assertEqual(out["rows"], [
            ["seat1", "Seat", "Play", "Running", "ok", "", "12.3 %", "1.0 GB / 2.0 GB", "-"],
            ["seat2", "Seat", "Play", "Stopped", "muted", "", "-", "-", "-"],
            ["ubuntudev", "Container", "Workloads", "Running", "ok", "192.168.178.144", "3.0 %", "4.0 GB / 28.0 GB", "yes"],
            ["test", "Container", "Workloads", "Stopped", "muted", "", "-", "-", "no"],
            ["moving", "Container", "Workloads", "Stopping", "warn", "", "-", "5.0 MB / 10.0 MB", "no"]])
        on_stop, on_start, off = {"start": False, "stop": True}, {"start": True, "stop": False}, {"start": False, "stop": False}
        # seats never get a button; a start needs a stopped container, a stop a running one, nothing while it is in motion
        self.assertEqual(out["buttons"], [off, off, on_stop, on_start, off])
        self.assertEqual(out["closed"], [off] * 5)
        self.assertEqual(out["signed"], [off] * 5)
        self.assertEqual(out["nodaemon"], [off] * 5)
        self.assertEqual(out["none"], [[], [], [], off, off, off])
        self.assertEqual(out["classes"], ["ok", "muted", "warn", "warn", "warn", "crit", "warn"])
        self.assertEqual(out["bytes"], ["1.0 GB", "-", "-", "-"])
        self.assertEqual(out["summary"], ["2 of 5 running", "Status unavailable", "Not in this build"])
        self.assertEqual(out["phrase"], ["ubuntudev", "", ""])
        self.assertEqual([sorted(x) for x in out["settle"]], [["ubuntudev"], [], [], ["ghost", "seat1"], []])

    def test_the_table_wires_start_and_stop_through_the_same_guarded_actions(self):
        text = JS.read_text()
        self.assertIn("'workload_start'", text)
        self.assertIn("'workload_stop'", text)
        self.assertIn("PSU.api('incus')", text)
        self.assertNotIn("data-do=\"container", (EMHTTP / "Incus.page").read_text())     # the buttons are made from the rows, one per container
        self.assertIn("kind: 'seat'", text)
        self.assertIn("if (r.kind === 'workload') {", text)                              # a seat row has no button at all

    def test_metrics_list_the_persistent_directories_that_exist(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        for path in ("mnt/cache/polyseat/incus", "mnt/cache/polyseat/workloads", "mnt/download/polyseat-games"):
            (sb.root / path).mkdir(parents=True)
        (sb.root / "mnt/cache/polyseat/workloads").chmod(0o755)
        metrics = json.loads(sb.ctl("metrics").out)
        rows = {r["name"]: r for r in metrics["persistent"]}
        self.assertEqual(sorted(rows), ["Games", "Seats and Incus", "Workloads"])
        self.assertEqual(rows["Seats and Incus"]["path"], "/mnt/cache/polyseat/incus")
        self.assertEqual(rows["Workloads"]["path"], "/mnt/cache/polyseat/workloads")
        self.assertEqual(rows["Games"]["path"], "/mnt/download/polyseat-games")
        for row in rows.values():
            self.assertTrue(isinstance(row["total_kb"], int) and isinstance(row["free_kb"], int) and row["fstype"])
        shutil.rmtree(sb.root / "mnt/cache/polyseat/workloads")
        self.assertEqual(sorted(r["name"] for r in json.loads(sb.ctl("metrics").out)["persistent"]), ["Games", "Seats and Incus"])

    def test_no_dynamic_html_sinks_or_external_requests(self):
        import re
        text = re.sub(r"/\*.*?\*/", "", JS.read_text(), flags=re.S)
        for sink in ("innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function"):
            self.assertNotIn(sink, text)
        self.assertIsNone(re.search(r"https?://", text))
        css = re.sub(r"/\*.*?\*/", "", (EMHTTP / "css" / "psu.css").read_text(), flags=re.S)
        self.assertNotIn("!important", css)
        self.assertIsNone(re.search(r"url\(\s*['\"]?https?:", css))
        self.assertNotIn("@import", css)


class PagesAndControllerIntegrationTests(unittest.TestCase):
    def test_pages_declare_expected_menus_and_never_post_inline(self):
        headers = {}
        for page in EMHTTP.glob("*.page"):
            head = page.read_text().split("\n---\n", 1)[0]
            headers[page.name] = dict(line.split("=", 1) for line in head.splitlines() if "=" in line)
        self.assertEqual(headers["PolyseatSettings.page"]["Menu"], '"Utilities"')
        self.assertEqual(headers["PolyseatTile.page"]["Menu"], '"Dashboard:0"')
        self.assertEqual(headers["Polyseat.page"]["Menu"], '"Tools"')
        self.assertEqual(headers["PolyseatTool.page"]["Menu"], '"Polyseat"')
        self.assertEqual(headers["Incus.page"]["Menu"], '"Tasks:75"')
        for page in EMHTTP.glob("*.page"):
            body = page.read_text()
            for forbidden in ("$_POST", "$_GET", "$_REQUEST", "shell_exec", "exec(", "system(", "passthru", "eval("):
                self.assertNotIn(forbidden, body, f"{page.name}: {forbidden}")
        self.assertIn("is_executable", headers["PolyseatTile.page"]["Cond"])
        self.assertIn("6.11.9", headers["PolyseatTile.page"]["Cond"])

    def test_php_sources_have_no_shell_execution(self):
        for path in (EMHTTP / "include").glob("*.php"):
            text = path.read_text()
            for forbidden in ("shell_exec", "passthru", "popen(", "system(", "`", "eval(", "assert("):
                self.assertNotIn(forbidden, text, f"{path.name}: {forbidden}")
        lib = (EMHTTP / "include" / "lib.php").read_text()
        self.assertEqual(lib.count("@proc_open("), 1)
        self.assertIn("psu_ctl_args_ok($args)", lib)

    def test_real_controller_serves_the_json_the_ui_expects(self):
        sb = Sandbox()
        self.addCleanup(sb.cleanup)
        status = json.loads(sb.ctl("status", "--json").out)
        for key in ("state", "release_gate", "version", "current", "previous", "controller", "data_dir"):
            self.assertIn(key, status)
        metrics = json.loads(sb.ctl("metrics").out)
        for key in ("load", "cpus", "memory", "daemon", "data_dir", "incus"):
            self.assertIn(key, metrics)
        config = json.loads(sb.ctl("config-get").out)
        for entry in config:
            for key in ("key", "type", "tab", "title", "label", "default", "value", "user_set", "locked_while_running"):
                self.assertIn(key, entry)
        self.assertEqual(json.loads(sb.ctl("list").out), [])


@unittest.skipUnless(shutil.which("node"), "node not available")
class PhoneBoardAndExtendTests(unittest.TestCase):
    """The Phone board card with its dialog, and the Extend buttons: the helpers on their own, then the real page with the real script
    in ui/minidom.js. The server's clock (NOW) is another one than the browser's, as it may be."""

    run_node = JsTests.run_node
    URL = "https://192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net:8443/"
    HELPERS = "const PSU = require(%s), URL = %s, NOW = 1766580000;\n" % (json.dumps(str(JS)), json.dumps(URL)) + """
      const board = (change) => ({ok: true, now: NOW, data: {on: true, state: 'running', url: URL, trusted: true, version: '0.1.0', note: '', devices: [], ...change}});
      const off = board({on: false, state: 'off', url: '', trusted: null});
      const device = (change) => ({id: '4f0c9a1be27d', name: 'Pixel', added: NOW - 86400, seen: NOW, helper: false, notify: false, ...change});
      const invitation = (change) => ({ok: true, now: NOW, data: {url: URL + '#K7QF3MXN', address: '192.168.1.10:8443', code: 'K7QF-3MXN', until: NOW + 600,
        qr: {size: 33, path: 'M0 0h7v1h-7z'}, ...change}});
    """
    PAGE = HELPERS + """
      const page = require(%s).openPage(require('fs').readFileSync(%s, 'utf8'), (action, fields) =>
        fields ? post(action, fields) : (typeof answers[action] === 'function' ? answers[action]() : answers[action]));
      const real = setTimeout; globalThis.setTimeout = (fn, ms) => real(fn, ms === 400 ? 0 : ms); // the pause before a refresh
      const session = (left) => ({ok: true, state: 'running', now: 1000, data: {alive: true, url: null, seats: [], expires_at: 1000 + left}});
      const answers = {status: {ok: true, data: {state: 'ACTIVE', release_gate: 'canary', approval_mode: 'owner'}}, metrics: {ok: false}, list: {ok: true, data: []},
                       play: session(7200), workloads: {ok: true, data: null}, incus: {ok: true, data: null}, gpu: {ok: false}, board: board({devices: [device()]})};
      let post = () => ({ok: false, error: 'internal'});
      const asked = [];
      let agree = true;
      PSU.confirm = async (dialog) => { asked.push([dialog.title, dialog.phrase || '', !!dialog.danger, dialog.body]); return agree ? dialog.phrase || '' : null; };
      const settle = () => new Promise((done) => real(done, 15));
      const q = (selector) => page.body.querySelector(selector), all = (selector) => page.body.querySelectorAll(selector);
      const button = (b) => b.hidden ? null : b.textContent + (b.disabled ? ' (off)' : '');
      const card = () => ({hidden: q('[data-bind="board-card"]').hidden, pill: q('[data-bind="board-pill"]').textContent, href: q('[data-bind="board-url"]').getAttribute('href'),
                           on: button(q('[data-do="board-on"]')), connect: button(q('[data-do="board-connect"]')), off: button(q('[data-do="board-off"]')),
                           note: q('[data-bind="board-note"]').textContent});
      const devices = () => q('[data-bind="board-devices"]').hidden ? null : q('[data-bind="board-device-rows"]').children.map((row) =>
        [row.querySelector('bdi').textContent, ...row.querySelectorAll('span').map((s) => s.textContent), button(row.querySelector('button'))]);
      const says = (name) => q('[data-bind="connect-' + name + '"]');
      const dialog = () => ({open: q('[data-bind="connect"]').open, text: says('text').textContent, note: says('note').textContent, again: button(says('again')),
                             shown: says('invitation').hidden ? null : [says('address').textContent, says('code').textContent, says('left').textContent],
                             here: says('here').hidden ? null : says('here').getAttribute('href'), qr: says('qr').querySelector('path').getAttribute('d')});
      const holds = (el, text) => el.childNodes.some((c) => c.childNodes ? holds(c, text) || [...c.attrs.values()].some((v) => v.includes(text)) : c.textContent.includes(text));
      const said = () => says('text').childNodes[0]; // another one whenever the text is set, and a screen reader reads that out
      const extend = () => q('[data-bind="play-extend"]').hidden ? null : all('[data-do="play-extend"]').map(button);
      const notice = () => [q('[data-bind="notice"]').className, q('[data-bind="notice"]').textContent];
      const posts = () => page.requests.filter((r) => r.startsWith('POST ')).map((r) => r.slice(5));
      const polls = () => page.requests.filter((r) => r === 'board').length;
      const poll = async () => { page.intervals[1](); await settle(); };
      const timer = () => page.intervals.slice(2).filter(Boolean); // the page has two of its own, the open dialog one more
      const started = Date.now(); let looks = 0; Date.now = () => started + looks++; // a millisecond for each look, however busy this machine is
      const after = async (seconds) => { Date.now = () => started + 1000 * seconds; timer().forEach((tick) => tick()); await settle(); };
      const later = () => { let give; const wait = new Promise((r) => { give = r; }); return {wait, give}; };
      const open = async () => { PSU.initTool(q('#psu-tool'), {csrf: 'TOKEN'}); await settle(); };
      const click = async (selector) => { q(selector).click(); await settle(); };
      const run = (test) => test().then((out) => { console.log(JSON.stringify(out)); process.exit(0); }, (e) => { console.error(e); process.exit(1); });
    """ % (json.dumps(str(UNRAID / "tests" / "ui" / "minidom.js")), json.dumps(str(EMHTTP / "Incus.page")))
    NOTHING_SHOWN = {"text": "", "note": "", "again": None, "shown": None, "here": None, "qr": ""}

    def test_only_https_on_a_plain_host_with_a_port_becomes_a_link(self):
        good = [self.URL, "https://192.168.1.10:1024/", "https://tower.local:65535/", "https://Tower:8443/"]
        bad = ["http://tower.local:8443/", "https://tower.local/", "https://tower.local:8443", "https://tower.local:8443/x", "https://tower.local:8443/?x",
               self.URL + "#K7QF3MXN", "https://tower.local:80/", "https://tower.local:1023/", "https://tower.local:65536/", "https://tower.local:08443/",
               "https://user@tower.local:8443/", "https://tower.local:8443@evil.example:8443/", "https://evil.example/tower.local:8443/", "https://tower_x:8443/",
               "https://[fe80::1]:8443/", "https://tower local:8443/", "https://:8443/", "https://" + "a" * 254 + ":8443/", self.URL + "\n", "\n" + self.URL,
               "javascript:alert(1)//tower.local:8443/", "", None, [self.URL], 5, {}]
        out = self.run_node(self.HELPERS + f"""
          const of = (list) => list.map((url) => PSU.boardUrl(url)), code = (...a) => PSU.boardUrl(...a);
          console.log(JSON.stringify([of({json.dumps(good)}), of({json.dumps(bad)}),
            [code(URL + '#K7QF3MXN', 'K7QF3MXN'), code(URL, 'K7QF3MXN'), code(URL + '#K7QF3MXM', 'K7QF3MXN'), code(URL + '#K7QF3MXN#', 'K7QF3MXN'), code(URL + 'x#K7QF3MXN', 'K7QF3MXN')]]));""")
        self.assertEqual(out[0], good)
        self.assertEqual(out[1], [""] * len(bad))
        self.assertEqual(out[2], [self.URL + "#K7QF3MXN", "", "", "", ""])

    def test_the_card_says_what_is_the_case_and_offers_what_helps(self):
        out = self.run_node(self.HELPERS + """
          const status = {release_gate: 'canary', approval_mode: 'owner'}, old = {note: 'the version before the last update still runs', version: ''};
          const cases = {
            on: board(), off: off, selfsigned: board({trusted: false, note: 'browsers warn about this address'}),
            closed: board({url: '', trusted: null, note: 'this server has no LAN address yet'}), silent: board({url: '', trusted: null}),
            hostile: board({url: 'https://evil.example/'}), old: board(old), oldselfsigned: board({trusted: false, ...old}),
            stopped: board({state: 'stopped', url: '', trusted: null}), gone: board({state: 'missing', url: '', trusted: null, version: ''}),
            damaged: board({on: false, state: 'missing', url: '', trusted: null, note: 'not the program of this package'}),
            leftover: board({on: false, url: ''}), stuck: board({on: false, state: 'stopped', url: ''}), odd: board({state: 'unknown'}),
            absent: {ok: true, data: null}, failed: {ok: false, error: 'unavailable'}, nothing: undefined};
          console.log(JSON.stringify(Object.fromEntries(Object.entries(cases).map(([name, resp]) => {
            const v = PSU.boardView(resp), b = PSU.boardButtons(status, resp, null), show = (x) => x.hidden ? null : x.text + (x.disabled ? ' (off)' : '');
            return [name, [v.available, v.text, v.cls, v.url, v.note, show(b.on), show(b.connect), show(b.off)]];
          }))));""")
        connect, old = "Connect a device", "The version before the last update still runs."
        self.assertEqual(out, {
            "on": [True, "On", "ok", self.URL, "", None, connect, "Turn off"],
            "off": [True, "Off", "muted", "", "", "Turn on", None, None],
            "selfsigned": [True, "On", "ok", self.URL, "Browsers warn about this address.", None, connect, "Turn off"],   # nothing that turning it on again could change
            "closed": [True, "No address", "warn", "", "This server has no LAN address yet.", "Turn on again", None, "Turn off"],
            "silent": [True, "No address", "warn", "", "", "Turn on again", None, "Turn off"],
            "hostile": [True, "No address", "warn", "", "", "Turn on again", None, "Turn off"],
            "old": [True, "On", "ok", self.URL, old, "Turn on again", None, "Turn off"],
            "oldselfsigned": [True, "On", "ok", self.URL, old, "Turn on again", None, "Turn off"],
            "stopped": [True, "Not running", "crit", "", "", "Turn on again", None, "Turn off"],
            "gone": [True, "Not in this build", "crit", "", "This version of the plugin brings no phone board. Turn it off, or install a version that has one.", None, None, "Turn off"],
            "damaged": [True, "Damaged", "crit", "", "Not the program of this package.", None, None, None],
            "leftover": [True, "Still running", "warn", "", "", "Turn on", None, "Turn off"],
            "stuck": [True, "Still running", "warn", "", "", "Turn on", None, "Turn off"],
            "odd": [True, "Status unavailable", "warn", "", "", "Turn on again", None, "Turn off"],
            "absent": [False, "Status unavailable", "warn", "", "", "Turn on (off)", None, "Turn off (off)"],
            "failed": [False, "Status unavailable", "warn", "", "", "Turn on (off)", None, "Turn off (off)"],
            "nothing": [False, "Status unavailable", "warn", "", "", "Turn on (off)", None, "Turn off (off)"]})

    def test_the_hint_names_the_next_step_only_where_there_is_one(self):
        out = self.run_node(self.HELPERS + """
          console.log(JSON.stringify([off, board(), board({devices: [device()]}), board({url: ''}), board({state: 'stopped', url: ''})].map((resp) => PSU.boardView(resp).hint)));""")
        self.assertIn("in your own network only", out[0])
        self.assertIn("No device is connected yet", out[1])
        self.assertEqual(out[2:], [""] * 3)

    def test_a_device_is_listed_by_its_name_and_when_it_was_there(self):
        out = self.run_node(self.HELPERS + """
          const seen = [0, 659, -5, 660, 3599, 3600, 172799, 172800, 8640000].map((ago) => PSU.fmtSeen(NOW - ago, NOW)).concat([[null, NOW], [NOW, null], ['x', NOW], [undefined, undefined]].map((a) => PSU.fmtSeen(...a)));
          const list = (devices) => PSU.boardView(board({devices})).devices;
          console.log(JSON.stringify({seen, list: list([device({notify: true}), device({id: '00000000000a', name: '', helper: true, seen: NOW - 7200})]),
            odd: [list('x'), list(null), list([null, 5, {}, {id: '../../../..'}, device({id: '4F0C9A1BE27D'}), device({id: '4f0c9a1be27d0'})])]}));""")
        self.assertEqual(out["seen"], ["just now", "just now", "just now", "11 min ago", "59 min ago", "1 h ago", "47 h ago", "2 days ago", "100 days ago"] + ["unknown"] * 4)
        self.assertEqual(out["list"], [{"id": "4f0c9a1be27d", "name": "Pixel", "seen": "just now", "marks": ["notifications"]},
                                       {"id": "00000000000a", "name": "Device without a name", "seen": "2 h ago", "marks": ["Windows helper"]}])
        self.assertEqual(out["odd"], [[], [], []])

    def test_an_invitation_is_shown_whole_or_not_at_all(self):
        wrong = [{"url": self.URL}, {"url": self.URL + "#K7QF3MXM"}, {"url": "http://tower.local:8443/#K7QF3MXN"}, {"url": None}, {"code": "K7QF3MXN"}, {"code": "K7QF-3MX1"},
                 {"code": None}, {"until": None}, {"until": "x"}, {"qr": None}, {"qr": {"size": 20, "path": "M0 0z"}}, {"qr": {"size": 178, "path": "M0 0z"}},
                 {"qr": {"size": 33}}, {"qr": {"size": 33, "path": ""}}, {"qr": {"size": 33, "path": "M0 0z\"/><script>"}}]
        out = self.run_node(self.HELPERS + f"""
          console.log(JSON.stringify([PSU.boardInvitation(invitation()), {json.dumps(wrong)}.map((x) => PSU.boardInvitation(invitation(x))),
            [undefined, {{ok: false, error: 'failed'}}, {{ok: true}}, {{ok: true, data: 'x'}}, {{...invitation(), now: undefined}}].map(PSU.boardInvitation)]));""")
        self.assertEqual(out[0], {"url": self.URL + "#K7QF3MXN", "address": "192.168.1.10:8443", "code": "K7QF-3MXN", "size": 33, "path": "M0 0h7v1h-7z", "left": 600})
        self.assertEqual(out[1:], [[None] * len(wrong), [None] * 5])

    def test_both_features_need_an_owner_build_with_an_open_gate(self):
        out = self.run_node(self.HELPERS + """
          const builds = [['canary', 'owner'], ['canary', 'signed'], ['canary', undefined], ['closed', 'owner']].map(([g, m]) => ({release_gate: g, approval_mode: m}));
          const play = {ok: true, state: 'running', data: {alive: true, expires_at: 5}};
          console.log(JSON.stringify([builds.concat(null, undefined).map(s => [!PSU.boardButtons(s, off, null).on.disabled, !PSU.boardButtons(s, board(), null).connect.disabled, PSU.extendAllowed(s, play)]),
            [{ok: true, state: 'idle', data: null}, {ok: true, state: 'busy', data: null}, {ok: true, state: 'needs-recovery', data: null}, {ok: true, state: 'running', data: null},
             {ok: true, state: 'running', data: {alive: true, expires_at: null}}, {ok: false}, undefined].map(p => PSU.extendAllowed(builds[0], p))]));""")
        self.assertEqual(out[0], [[True, True, True]] + [[False, False, False]] * 5)
        self.assertEqual(out[1], [False] * 7)

    def test_the_buttons_wait_for_a_status_that_was_asked_for_after_the_controller_had_finished(self):
        out = self.run_node(self.HELPERS + """
          const wait = {key: 'on', since: 1000, done: 0}, done = {key: 'on', since: 1000, done: 5000};
          const text = (p) => { const b = PSU.boardButtons({release_gate: 'canary', approval_mode: 'owner'}, board(), p);
            return [b.on.hidden, b.on.disabled, b.on.text, b.off.hidden, b.off.disabled, b.off.text, b.connect.hidden]; };
          console.log(JSON.stringify({kept: [PSU.settleBoard(wait, 2000), PSU.settleBoard(done, 4999), PSU.settleBoard(wait, 301000)],
            over: [PSU.settleBoard(done, 5000), PSU.settleBoard(wait, 301001), PSU.settleBoard(null, 1), PSU.settleBoard(undefined, 1)],
            on: text(wait), off: text({key: 'off', since: 1000, done: 0})}));""")
        self.assertEqual([p and p["since"] for p in out["kept"]], [1000, 1000, 1000])
        self.assertEqual(out["over"], [None] * 4)
        self.assertEqual(out["on"], [False, True, "Turning on\u2026", True, True, "Turn off", True])   # whatever the status in between says
        self.assertEqual(out["off"], [True, True, "Turn on again", False, True, "Turning off\u2026", True])

    def test_the_answers_are_said_in_words(self):
        out = self.run_node(self.HELPERS + """
          const said = (detail) => PSU.boardDone({ok: true, detail: detail}), end = (left, more) => PSU.extendDone({ok: true, now: 1000, expires_at: 1000 + left, ...more});
          console.log(JSON.stringify([said('2026-12-24T01:02:03Z [info] the phone board is on: ' + URL), said('[info] short'), said('done'), said(''), said(undefined),
            end(5400), end(86000, {capped: true}), end(NaN), PSU.extendDone({ok: true, expires_at: null, now: 1})]));""")
        self.assertEqual([(o["kind"], o["text"]) for o in out[:5]],
                         [("ok", "The phone board is on: " + self.URL), ("ok", "Short"), ("ok", "Done."), ("ok", "Done."), ("ok", "Done.")])
        self.assertEqual((out[5]["kind"], out[5]["text"]), ("ok", "The session now ends in 1 h 30 min."))
        self.assertEqual(out[6]["kind"], "warn")
        self.assertRegex(out[6]["text"], r"ends in 23 h 53 min\. That is 24 h after its start")
        self.assertEqual(out[8]["text"], "The session ends later now.")

    def test_the_page_opens_with_both_and_hides_the_card_only_when_told_that_there_is_no_board(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {before: [card().hidden, extend(), dialog().open]};
            await open(); seen.open = card(); seen.extend = extend(); seen.devices = devices(); seen.dialog = dialog().open;
            answers.board = {ok: false, error: 'unavailable'}; await poll(); seen.silent = card(); seen.unknown = devices();
            answers.board = {ok: true, data: null}; answers.play = {ok: true, state: 'idle', data: null}; await poll(); seen.none = [card().hidden, extend()];
            answers.board = {ok: false, error: 'unavailable'}; await poll(); seen.stillNone = card().hidden;
            return seen;
          });""")
        self.assertEqual(out["before"], [True, None, False])      # nothing is offered before the server has said that it is there
        self.assertEqual(out["open"], {"hidden": False, "pill": "On", "href": self.URL, "on": None, "connect": "Connect a device", "off": "Turn off", "note": ""})
        self.assertEqual((out["extend"], out["devices"], out["dialog"]), (["+30 min", "+1 h", "+2 h"], [["Pixel", "Last seen: just now", "Remove"]], False))
        self.assertEqual((out["silent"]["hidden"], out["silent"]["pill"], out["silent"]["href"], out["silent"]["connect"], out["silent"]["off"], out["unknown"]),
                         (False, "Status unavailable", None, None, "Turn off (off)", None))
        self.assertEqual((out["none"], out["stillNone"]), ([True, None], True))

    def test_turning_the_board_off_and_on_from_the_page(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {}, on = answers.board;
            await open();
            agree = false; await click('[data-do="board-off"]'); seen.cancelled = [posts(), card().off];
            agree = true; let answer = later(); post = () => answer.wait;
            for (let i = 0; i < 2; i++) { await click('[data-do="board-off"]'); } seen.sent = [posts(), card(), notice()];
            answers.board = off; await poll(); seen.polled = card();                  // half way: the status is off already, the controller is not done
            answer.give({ok: true, detail: '2026-12-24T01:02:03Z [info] the phone board is off'}); await settle(); await settle(); seen.off = [card(), notice()];
            answer = later(); await click('[data-do="board-on"]'); seen.starting = card();
            answers.board = on; answer.give({ok: true, detail: '2026-12-24T01:02:03Z [info] the phone board is on: x'}); await settle(); await settle(); seen.on = [card(), notice()];
            seen.posts = posts(); seen.asked = asked;
            return seen;
          });""")
        self.assertEqual(out["cancelled"], [[], "Turn off"])
        self.assertEqual(out["sent"][0], ["action=board_off"])           # the second click found the button off
        self.assertEqual((out["sent"][1]["on"], out["sent"][1]["connect"], out["sent"][1]["off"]), (None, None, "Turning off\u2026 (off)"))
        self.assertEqual(out["sent"][2], ["psu-banner ok", "Turn off the phone board..."])
        self.assertEqual((out["polled"]["pill"], out["polled"]["on"], out["polled"]["off"]), ("Off", None, "Turning off\u2026 (off)"))
        self.assertEqual((out["off"][0]["on"], out["off"][0]["off"], out["off"][1]), ("Turn on", None, ["psu-banner ok", "The phone board is off"]))
        self.assertEqual((out["starting"]["on"], out["starting"]["off"]), ("Turning on\u2026 (off)", None))
        self.assertEqual((out["on"][0]["pill"], out["on"][0]["off"], out["on"][1][1]), ("On", "Turn off", "The phone board is on: x"))
        self.assertEqual(out["posts"], ["action=board_off", "action=board_on"])      # a device is connected already, so no dialog opens
        self.assertEqual([a[:3] for a in out["asked"]], [["Turn off the phone board", "", True]] * 2 + [["Turn on the phone board", "", False]])
        for said in ("one port of this server's LAN address", "encrypted", "in your own network only", "one-time code"):
            self.assertIn(said, out["asked"][2][3])

    def test_a_refusal_is_shown_and_the_button_is_free_again(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            answers.board = off; await open();
            post = () => ({ok: false, error: 'failed', exit: 4, detail: '[error] port 8443 is in use by another program; the phone board stays off'});
            await click('[data-do="board-on"]'); const refused = [card(), notice()];
            answers.board = board(); await poll(); const dialogs = dialog().open;     // it is on by some other way: nobody asked for a dialog here
            post = () => ({ok: false, error: 'failed', detail: '[error] less than 10 minutes are left'});
            await click('[data-do="play-extend"]');
            return [refused, extend(), notice(), posts(), dialogs];
          });""")
        self.assertEqual((out[0][0]["on"], out[0][1][0]), ("Turn on", "psu-banner crit"))
        self.assertIn("port 8443 is in use by another program; the phone board stays off", out[0][1][1])
        self.assertEqual(out[1], ["+30 min", "+1 h", "+2 h"])
        self.assertEqual(out[2][0], "psu-banner crit")
        self.assertIn("less than 10 minutes are left", out[2][1])
        self.assertEqual(out[3:], [["action=board_on", "action=play_extend&minutes=30"], False])

    def test_connecting_a_device(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {}; let answer = later(); post = () => answer.wait;
            await open(); await click('[data-do="board-connect"]'); seen.asking = [dialog(), posts()];
            answer.give(invitation()); await settle(); seen.shown = dialog(); seen.viewBox = says('qr').getAttribute('viewBox');
            let before = polls(); await after(1); await after(2); seen.quiet = polls() - before; await after(3); seen.asks = polls() - before; seen.left = dialog().shown[2];
            await after(61); seen.minute = dialog().shown[2];
            before = polls(); document.hidden = true; await after(63); document.hidden = false; seen.unseen = polls() - before;
            const slow = later(); answers.board = () => slow.wait; await after(66); await after(69); await after(72); seen.one = polls() - before;
            answers.board = null; slow.give(board({devices: [device(), device({id: '00000000000b', name: '<img src=x onerror=alert(1)>'})]}));
            await settle(); seen.connected = dialog(); seen.list = devices().map((d) => d[0]); seen.images = all('img').length; seen.kept = holds(page.body, 'K7QF');
            answers.board = board({devices: [device(), device({id: '00000000000b', name: '<img src=x onerror=alert(1)>'})]});
            before = polls(); const once = said(); await after(75); await after(78); await poll(); seen.done = [polls() - before, said() === once];
            answer = later(); await click('[data-bind="connect-again"]'); seen.next = [dialog().text, posts()];
            answer.give(invitation({url: URL + '#ABCDEFGH', code: 'ABCD-EFGH'})); await settle(); seen.second = dialog().shown[1];
            await click('[data-do="connect-close"]'); seen.closed = [dialog(), timer().length, holds(page.body, 'ABCD')];
            return seen;
          });""")
        self.assertEqual(out["asking"], [{**self.NOTHING_SHOWN, "open": True, "text": "Getting a code\u2026"}, ["action=board_invite"]])
        self.assertEqual(out["shown"], {"open": True, "text": "Scan this with the camera of your phone:", "note": "", "again": None,
                                        "shown": ["192.168.1.10:8443", "K7QF-3MXN", "10:00"], "here": self.URL + "#K7QF3MXN", "qr": "M0 0h7v1h-7z"})
        self.assertEqual(out["viewBox"], "-4 -4 41 41")       # 33 modules with 4 of white on each side
        self.assertEqual((out["quiet"], out["asks"], out["left"], out["minute"]), (0, 1, "9:57", "8:59"))
        text = out["connected"].pop("text")
        self.assertTrue(text.startswith("<img src=x onerror=alert(1)> is connected. On a phone, choose Add to Home screen"), text)
        self.assertEqual(out["connected"], {"open": True, "note": "", "again": "Connect another device", "shown": None, "here": None, "qr": ""})
        self.assertEqual((out["unseen"], out["one"]), (0, 1))     # not while nobody looks, and never a second question before the first is answered
        self.assertEqual((out["list"], out["images"], out["kept"]), (["Pixel", "<img src=x onerror=alert(1)>"], 0, False))
        self.assertEqual(out["done"], [1, True])                 # only the page's own poll is left, and it does not announce anybody again
        self.assertEqual(out["next"], ["Getting a code\u2026", ["action=board_invite"] * 2])
        self.assertEqual((out["second"], out["closed"]), ("ABCD-EFGH", [{**self.NOTHING_SHOWN, "open": False}, 0, False]))

    def test_a_code_that_ran_out_makes_room_for_a_new_one(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {}; post = () => invitation({until: NOW + 90});
            await open(); await click('[data-do="board-connect"]'); seen.start = dialog().shown[2];
            await after(89); seen.last = dialog().shown[2]; await after(90); seen.over = dialog();
            const before = polls(), once = said(); await after(93); await after(96); seen.quiet = [polls() - before, said() === once, holds(page.body, 'K7QF')];
            await click('[data-bind="connect-again"]'); seen.again = dialog().shown;
            post = () => invitation({until: NOW - 5}); await click('[data-do="connect-close"]'); await click('[data-do="board-connect"]'); seen.late = dialog();
            return seen;
          });""")
        over = {**self.NOTHING_SHOWN, "open": True, "text": "This code is no longer valid.", "again": "New code"}
        self.assertEqual((out["start"], out["last"], out["over"], out["quiet"]), ("1:30", "0:01", over, [0, True, False]))
        self.assertEqual((out["again"], out["late"]), (["192.168.1.10:8443", "K7QF-3MXN", "1:30"], over))

    def test_the_dialog_says_why_there_is_no_code_and_keeps_none_after_it_was_closed(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {answers: []}; let answer;
            post = () => answer; await open(); answers.board = board({trusted: false, note: 'browsers warn about this address'}); await poll();
            answer = {ok: false, error: 'failed', exit: 4, detail: '2026-12-24T01:02:03Z [error] the phone board is not running; turn it on again'};
            await click('[data-do="board-connect"]'); seen.refused = dialog();
            for (answer of [{ok: false, error: 'csrf'}, {ok: false, error: 'unavailable'}, {ok: true, now: NOW, data: {}}, invitation({url: 'https://evil.example/#K7QF3MXN'})]) {
              await click('[data-bind="connect-again"]'); seen.answers.push(dialog().text); }
            const slow = later(); answer = slow.wait; await click('[data-bind="connect-again"]'); await click('[data-do="connect-close"]');
            slow.give(invitation()); await settle(); seen.late = [dialog(), timer().length];
            answer = invitation(); await click('[data-do="board-connect"]'); seen.works = dialog().shown[1];
            answers.board = board({url: '', trusted: null, note: 'this server has no LAN address yet'}); await after(3); seen.gone = dialog();
            answers.board = {ok: false, error: 'unavailable'}; await click('[data-bind="connect-again"]'); await after(6); seen.unknown = dialog().shown[1];
            return seen;
          });""")
        self.assertEqual(out["refused"], {**self.NOTHING_SHOWN, "open": True, "text": "The phone board is not running; turn it on again.",
                                          "note": "Browsers warn about this address.", "again": "Try again"})
        self.assertEqual(out["answers"], ["Your session token is no longer valid. Reload the page and try again.", "The controller is not available.", "The action failed.", "The action failed."])
        self.assertEqual(out["late"], [{**self.NOTHING_SHOWN, "open": False}, 0])
        self.assertEqual(out["works"], "K7QF-3MXN")
        self.assertEqual(out["gone"], {**self.NOTHING_SHOWN, "open": True, "text": "The phone board cannot be reached at the moment.",
                                       "note": "This server has no LAN address yet.", "again": "Try again"})
        self.assertEqual(out["unknown"], "K7QF-3MXN")           # one status that got lost is no reason to take the code away

    def test_the_first_device_is_asked_for_right_after_turning_the_board_on(self):
        turn_on = """
          run(async () => {
            answers.board = off; post = (action) => action === 'board_invite' ? invitation() : {ok: true, detail: '[info] the phone board is on: ' + URL};
            await open(); q('[data-do="board-on"]').click(); answers.board = %s; %s await settle(); await settle(); await settle();
            return [dialog().open, posts()];
          });"""
        shown = self.run_node(self.PAGE + turn_on % ("board()", ""))
        self.assertEqual(shown, [True, ["action=board_on", "action=board_invite"]])
        for answer, meanwhile in (("board({devices: [device()]})", ""), ("board({url: '', trusted: null})", ""), ("{ok: false, error: 'unavailable'}", ""),
                                  ("board()", "q('#psu-tool').appendChild(document.createElement('dialog')).showModal();")):
            with self.subTest(answer=answer, meanwhile=meanwhile):
                self.assertEqual(self.run_node(self.PAGE + turn_on % (answer, meanwhile)), [False, ["action=board_on"]])

    def test_removing_a_device(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const seen = {}, two = [device({notify: true}), device({id: '00000000000b', name: '<b>Tablet</b>', helper: true, seen: NOW - 7200})];
            const remove = (i) => q('[data-bind="board-device-rows"]').children[i].querySelector('button'), start = async (i) => { remove(i).click(); await settle(); };
            answers.board = board({devices: two}); await open(); seen.list = devices(); seen.markup = all('b').length; seen.label = remove(1).getAttribute('aria-label');
            const count = () => q('[data-bind="board-device-count"]').textContent; seen.count = [count()];
            agree = false; await start(1); seen.cancelled = posts();
            agree = true; let answer = later(); post = () => answer.wait; await start(1); await poll(); seen.sent = [posts(), devices().map((d) => d.pop())];
            answer.give({ok: false, error: 'failed', detail: '[error] there is no such device'}); await settle(); await settle(); seen.refused = [notice(), devices().map((d) => d.pop())];
            answers.board = board({devices: two.slice(0, 1)}); post = () => ({ok: true, detail: ''}); await start(1); await settle(); seen.removed = [notice(), devices().map((d) => d[0])];
            seen.count.push(count()); seen.asked = asked;
            return seen;
          });""")
        self.assertEqual(out["list"], [["Pixel", "Last seen: just now", "notifications", "Remove"], ["<b>Tablet</b>", "Last seen: 2 h ago", "Windows helper", "Remove"]])
        self.assertEqual((out["markup"], out["label"], out["cancelled"]), (0, "Remove <b>Tablet</b>", []))
        self.assertEqual(out["count"], ["2", "1"])
        self.assertEqual(out["sent"], [["action=board_disconnect&id=00000000000b"], ["Remove", "Remove (off)"]])
        self.assertEqual((out["refused"][0][0], out["refused"][1]), ("psu-banner crit", ["Remove", "Remove"]))
        self.assertIn("there is no such device", out["refused"][0][1])
        self.assertEqual(out["removed"], [["psu-banner ok", "<b>Tablet</b> is no longer connected."], ["Pixel"]])
        self.assertEqual([a[:3] for a in out["asked"]], [["Remove device", "", True]] * 3)
        self.assertEqual(out["asked"][0][3], "<b>Tablet</b> loses its access to the phone board. To connect it again, it needs a new code.")

    def test_extending_asks_nothing_sends_once_and_shows_the_confirmed_end(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            await open(); const left = () => q('[data-bind="play-remaining"]').textContent, seen = {before: left()};
            const answer = later(); post = () => answer.wait;
            const buttons = page.body.querySelectorAll('[data-do="play-extend"]');
            buttons[1].click(); buttons[1].click(); buttons[2].click(); await settle(); seen.sent = [posts(), extend(), notice()];
            answers.play = session(10800); answer.give({ok: true, now: 1000, expires_at: 11800, capped: false}); await settle(); await settle();
            seen.done = [left(), extend(), notice()];
            post = () => ({ok: true, now: 1000, expires_at: 11800, capped: true}); buttons[2].click(); await settle(); seen.capped = notice();
            seen.posts = posts(); seen.asked = asked;
            return seen;
          });""")
        self.assertEqual(out["before"], "2 h 0 min")
        self.assertEqual(out["sent"], [["action=play_extend&minutes=60"], ["+30 min (off)", "+1 h (off)", "+2 h (off)"], ["psu-banner ok", "Extend by 1 h..."]])
        self.assertEqual(out["done"], ["3 h 0 min", ["+30 min", "+1 h", "+2 h"], ["psu-banner ok", "The session now ends in 3 h 0 min."]])
        self.assertEqual(out["capped"], ["psu-banner warn", "The session ends in 3 h 0 min. That is 24 h after its start; it cannot run longer."])
        self.assertEqual((out["posts"], out["asked"]), (["action=play_extend&minutes=60", "action=play_extend&minutes=120"], []))

    def test_a_session_that_is_being_stopped_is_not_extended(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            await open(); post = () => later().wait;
            q('[data-do="play-stop"]').click(); await settle(); const stopping = extend();
            page.body.querySelectorAll('[data-do="play-extend"]')[0].click(); await settle();
            return [stopping, posts().map((p) => p.split('&')[0])];
          });""")
        self.assertEqual(out, [["+30 min (off)", "+1 h (off)", "+2 h (off)"], ["action=play_stop"]])

    def test_a_slow_board_holds_up_nothing_else_and_a_late_answer_changes_nothing(self):
        out = self.run_node(self.PAGE + """
          run(async () => {
            const first = later(), seen = {};
            answers.board = () => first.wait; await open(); seen.others = [extend() !== null, card().hidden];
            answers.board = off; await poll(); seen.second = card().pill;
            first.give(board()); await settle(); seen.late = card().pill;
            return seen;
          });""")
        self.assertEqual(out, {"others": [True, True], "second": "Off", "late": "Off"})

    def test_page_script_and_library_offer_the_same(self):
        page = (EMHTTP / "Incus.page").read_text()
        lib = (EMHTTP / "include" / "lib.php").read_text()
        offered = re.findall(r'data-do="play-extend" data-minutes="(\d+)" disabled', page)
        self.assertEqual(offered, re.findall(r"'(\d+)'", re.search(r"PSU_EXTEND_MINUTES = \[(.*?)\]", lib).group(1)))
        logs = re.search(r'data-bind="log-which".*?</select>', page, re.S).group(0)
        self.assertEqual(sorted(re.findall(r'<option value="(\w+)"', logs)), sorted(re.findall(r"'(\w+)'", re.search(r"case 'logs':\s*return .*?\[('controller'.*?)\]", lib, re.S).group(1))))
        overview = page[page.index('id="psu-p-overview"'):page.index('id="psu-p-seats"')]
        order = [overview.index(f'data-bind="{name}-card"') for name in ("play", "workloads", "board", "gpu", "incus")]
        self.assertEqual(order, sorted(order))
        card = overview[order[2]:order[3]]
        self.assertTrue(card.startswith('data-bind="board-card" hidden>'))
        self.assertRegex(card, r'<a data-bind="board-url" target="_blank" rel="noopener noreferrer">-</a>')
        self.assertEqual(re.findall(r'data-do="(board-\w+)"(?: hidden)? disabled', card), ["board-on", "board-connect", "board-off"])
        self.assertIn('data-bind="connect-here" target="_blank" rel="noopener noreferrer" hidden>', page)
        # what the page promises about the network stays true with a board: precise, not "nothing"
        self.assertIn("No management listener on the network", page)
        owner = self.run_node(self.HELPERS + "console.log(JSON.stringify(PSU.isolationText({release_gate: 'canary', approval_mode: 'owner'})));")
        self.assertIn("the phone board, if you turned it on, listens on one port of this server's LAN address, encrypted and for connected devices only", owner["network"])


if __name__ == "__main__":
    unittest.main()
