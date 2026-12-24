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


if __name__ == "__main__":
    unittest.main()
